//! Messages between pages, ports and workers: copying of the browser's objects, the queues they travel through and the
//! mail that comes from other threads.
//!
//! Two ports joined together are the ends of one [`Pipe`], whichever threads they are in. A pipe keeps the messages, and
//! the receiver learns only that something came, so an end moves to another page or thread together with what waits in it.
//! Between pages of one tab that news is a task put straight into the queue of the receiver, without any lock taken
//! twice; other threads leave it in an [`Inbox`].

use crate::{
    Agent, call_export, canvas, chunks, events,
    frames::{frame, shown, window_of},
    host::{Frame, Reply, Travel},
    locks::News,
    shelf,
    windows::{self, Stored},
    worker,
    world::{R, World, dom_err, world},
};
use rf_js::{Args, ObjId, Packed, Pool, PropKey, Value, Vm};
use rf_net::Url;
use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    rc::{Rc, Weak},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    },
    time::Duration,
};

// --- Copying ---

/// An object of the browser taken apart for the way to another page.
enum Thing {
    Blob { bytes: Vec<u8>, kind: String, file: Option<(String, f64)> },
    /// A `CryptoKey` as text.
    Key(String),
    /// A class and the numbers for its constructor.
    Numbers(&'static str, Vec<f64>),
    Exception(String, String),
    /// Files of a `FileList`.
    Files(Vec<Thing>),
    /// The number of a port on the list of those that move.
    Port(usize),
    Pixels(u32, u32, Vec<u8>),
    /// A stream and the number of its first port. Its content goes on through the port.
    Stream(&'static str, usize),
    /// `ImageBitmap` or `OffscreenCanvas`.
    Canvas(&'static str, canvas::Moved),
}

impl Thing {
    fn bytes(&self) -> usize {
        match self {
            Thing::Blob { bytes, .. } | Thing::Pixels(.., bytes) => bytes.len(),
            Thing::Files(l) => l.iter().map(Thing::bytes).sum(),
            Thing::Canvas(_, m) => m.size.0 as usize * m.size.1 as usize * 4,
            _ => 0,
        }
    }
}

/// Bytes on their way, counted as the sender's until somebody takes them.
struct Weight(Arc<AtomicUsize>, usize);

impl Weight {
    fn new(vm: &Vm, bytes: usize) -> Weight {
        let all = vm.outside();
        all.fetch_add(bytes, Ordering::Relaxed);
        Weight(all, bytes)
    }
}

impl Drop for Weight {
    fn drop(&mut self) {
        self.0.fetch_sub(self.1, Ordering::Relaxed);
    }
}

/// A copied value on its way. It belongs to no engine.
pub(crate) struct Load {
    _weight: Weight,
    data: Packed,
    /// Taken out one by one, when a value is put together.
    things: Vec<Option<Thing>>,
    /// Ports that move with it, in the order of the list, and after the first `shown` those of streams.
    ports: Vec<End>,
    shown: usize,
}

/// A message to a window, in the queue of its page.
pub(crate) struct Letter {
    load: Load,
    origin: String,
    source: Option<Rc<dyn Frame>>,
    /// The number of the tab it came from, when that is another one.
    far: Option<u64>,
    /// The origin the receiver has to have.
    only: Option<String>,
}

pub(crate) fn clone_error(vm: &mut Vm) -> rf_js::Throw {
    dom_err(vm, "DataCloneError", "The object could not be cloned.")
}

fn is_port(vm: &mut Vm, v: Value) -> bool {
    v.as_obj().is_some_and(|o| number(vm, o).is_some())
}

/// The class of a stream.
fn stream(vm: &mut Vm, v: Value) -> Option<&'static str> {
    let o = v.as_obj()?;
    let w = world(vm);
    let chain: Vec<ObjId> = std::iter::successors(vm.prototype(o), |&p| vm.prototype(p)).take(8).collect();
    ["ReadableStream", "WritableStream", "TransformStream"].into_iter().find(|c| {
        // Until the file with streams is loaded, there are none.
        let class = w.exports.borrow().get(*c).and_then(|c| c.as_obj());
        class.and_then(|c| vm.get(c, w.keys.prototype).ok()).and_then(Value::as_obj).is_some_and(|p| chain.contains(&p))
    })
}

/// Takes apart an object written in our JS files. `None` means an ordinary object of the page.
fn thing(vm: &mut Vm, o: ObjId, moved: &[Value], out: &mut Vec<Option<Thing>>) -> R<Option<usize>> {
    const CLASSES: &[&str] = &["MessagePort", "CryptoKey", "File", "Blob", "FileList", "DOMRect", "DOMRectReadOnly", "DOMPoint", "DOMPointReadOnly", "DOMException", "ImageData", "ImageBitmap", "OffscreenCanvas", "ReadableStream", "WritableStream", "TransformStream"];
    let w = world(vm);
    let chain: Vec<ObjId> = std::iter::successors(vm.prototype(o), |&p| vm.prototype(p)).take(8).collect();
    // An object with nothing but `Object.prototype` belongs to the page.
    if chain.len() < 2 {
        return Ok(None);
    }
    let ctors: Vec<(String, ObjId)> = w.exports.borrow().iter().filter_map(|(k, v)| Some((k.clone(), v.as_obj()?))).collect();
    let known: Vec<String> = ctors.into_iter().filter(|c| vm.is_ctor(c.1.into()) && vm.get(c.1, w.keys.prototype).ok().and_then(Value::as_obj).is_some_and(|p| chain.contains(&p))).map(|c| c.0).collect();
    let Some(&class) = CLASSES.iter().find(|c| known.iter().any(|k| k == *c)) else {
        // Events, `Headers` and other objects of the browser can't be copied.
        let ours = !known.is_empty() || w.ifaces.borrow().iter().flatten().any(|i| chain.contains(&i.1));
        return if ours { Err(clone_error(vm)) } else { Ok(None) };
    };
    let num = |vm: &mut Vm, k: &str| -> R<f64> {
        let k = vm.key(k);
        let v = vm.get(o, k)?;
        vm.to_number(v)
    };
    let t = match class {
        "MessagePort" if moved.contains(&o.into()) => Thing::Port(moved.iter().filter(|&&v| is_port(vm, v)).position(|&v| v == o.into()).unwrap()),
        "Blob" | "File" => {
            let b = call_export(vm, "blobBytes", &[o.into()])?;
            let bytes = b.as_obj().and_then(|b| vm.bytes(b)).unwrap_or_default().to_vec();
            let mut text = |k: &str| -> R<String> {
                let k = vm.key(k);
                let v = vm.get(o, k)?;
                vm.to_text(v)
            };
            let (kind, name) = (text("type")?, if class == "File" { Some(text("name")?) } else { None });
            let file = name.map(|n| num(vm, "lastModified").map(|t| (n, t))).transpose()?;
            Thing::Blob { bytes, kind, file }
        }
        "CryptoKey" => {
            let t = call_export(vm, "keyData", &[o.into()])?;
            Thing::Key(vm.to_text(t)?)
        }
        "DOMRect" | "DOMRectReadOnly" => Thing::Numbers(class, vec![num(vm, "x")?, num(vm, "y")?, num(vm, "width")?, num(vm, "height")?]),
        "DOMPoint" | "DOMPointReadOnly" => Thing::Numbers(class, vec![num(vm, "x")?, num(vm, "y")?, num(vm, "z")?, num(vm, "w")?]),
        "FileList" => {
            let k = world(vm).keys.length;
            let n = vm.get(o, k)?.as_int().unwrap_or(0);
            let files = (0..n).map(|i| vm.get(o, PropKey::index(i as u32))?.as_obj().map_or(Ok(None), |f| thing(vm, f, moved, out))).collect::<R<Vec<_>>>()?;
            Thing::Files(files.into_iter().flatten().filter_map(|i| out[i].take()).collect())
        }
        "DOMException" => {
            let mut text = |k: &str| -> R<String> {
                let k = vm.key(k);
                let v = vm.get(o, k)?;
                vm.to_text(v)
            };
            Thing::Exception(text("message")?, text("name")?)
        }
        "ImageBitmap" | "OffscreenCanvas" => {
            let gone = moved.contains(&o.into());
            if class == "OffscreenCanvas" && !gone {
                return Err(clone_error(vm));
            }
            let Some(m) = canvas::lift(vm, o.into()).filter(|m| m.size != (0, 0) || class == "OffscreenCanvas") else { return Err(clone_error(vm)) };
            if gone {
                call_export(vm, "detach", &[o.into()])?;
            }
            Thing::Canvas(class, m)
        }
        "ImageData" => {
            let k = vm.key("data");
            let data = vm.get(o, k)?.as_obj().and_then(|d| vm.bytes(d)).unwrap_or_default().to_vec();
            Thing::Pixels(num(vm, "width")? as u32, num(vm, "height")? as u32, data)
        }
        "ReadableStream" | "WritableStream" | "TransformStream" if moved.contains(&o.into()) => {
            let before = moved.iter().take_while(|&&v| v != o.into());
            let at = before.map(|&v| stream(vm, v).map_or(0, |c| 1 + usize::from(c == "TransformStream"))).sum();
            Thing::Stream(class, at)
        }
        _ => return Err(clone_error(vm)),
    };
    out.push(Some(t));
    Ok(Some(out.len() - 1))
}

/// Puts an object of the browser together from classes of the current page.
fn build(vm: &mut Vm, t: Thing, ports: &[Value], shown: usize) -> R {
    let make = |vm: &mut Vm, class: &str, args: &[Value]| -> R {
        let c = chunks::export(vm, class)?.as_obj().unwrap();
        vm.construct(c, args, c).map(Value::from)
    };
    match t {
        Thing::Port(i) => Ok(ports[i]),
        Thing::Stream(class, i) => {
            let rest = &ports[shown + i..];
            let args = [vm.string(class), rest[0], rest.get(1).copied().unwrap_or(Value::UNDEFINED)];
            call_export(vm, "streamIn", &args)
        }
        Thing::Numbers(class, list) => {
            let args: Vec<Value> = list.into_iter().map(Value::num).collect();
            make(vm, class, &args)
        }
        Thing::Files(list) => {
            let list = list.into_iter().map(|t| build(vm, t, ports, shown)).collect::<R<Vec<_>>>()?;
            let args = [chunks::export(vm, "$")?, vm.array(list).into()];
            make(vm, "FileList", &args)
        }
        Thing::Exception(message, name) => {
            let args = [vm.string(message), vm.string(name)];
            make(vm, "DOMException", &args)
        }
        Thing::Pixels(w, h, data) => {
            let data = vm.array_buffer(data);
            call_export(vm, "imageData", &[data.into(), Value::num(w as f64), Value::num(h as f64)])
        }
        Thing::Canvas(class, m) => {
            let size = [Value::num(m.size.0 as f64), Value::num(m.size.1 as f64)];
            let o = call_export(vm, if class == "ImageBitmap" { "bitmap" } else { "offscreen" }, &size)?;
            canvas::drop_in(vm, o, m);
            Ok(o)
        }
        Thing::Key(text) => {
            let text = vm.string(text);
            call_export(vm, "keyOf", &[text])
        }
        Thing::Blob { bytes, kind, file } => {
            let (bytes, kind) = (vm.uint8_array(bytes), vm.string(kind));
            let (name, time) = file.map_or((Value::NULL, Value::ZERO), |(n, t)| (vm.string(n), Value::num(t)));
            call_export(vm, "blobOf", &[bytes.into(), kind, name, time])
        }
    }
}

/// The objects that move: an array or, where allowed (`options`), also `{ transfer }`.
fn transfer(vm: &mut Vm, v: Value, options: bool) -> R<Vec<Value>> {
    let k = vm.well_known("iterator");
    let list = match v.as_obj().filter(|_| options) {
        Some(o) if vm.get(o, k)?.is_undefined() => {
            let k = vm.key("transfer");
            vm.get(o, k)?
        }
        None if options => return Ok(vec![]),
        _ => v,
    };
    if list.is_undefined() {
        return Ok(vec![]);
    }
    let list = vm.iterate(list)?;
    let agent = world(vm).agent.upgrade().expect("the engine runs");
    for (i, &v) in list.iter().enumerate() {
        if !v.is_object() {
            return Err(vm.type_error("The transfer list contains a value that is not an object."));
        }
        if v.as_obj().is_some_and(|o| vm.is_wasm_buffer(o)) {
            return Err(vm.type_error("The buffer of a WebAssembly.Memory cannot be transferred."));
        }
        let fits = canvas::loose(vm, v) || stream(vm, v).is_some() && call_export(vm, "streamFree", &[v])? == Value::from(true) || v.as_obj().is_some_and(|o| vm.is_buffer(o) || number(vm, o).is_some_and(|n| agent.ports.borrow().get(&n).is_some_and(|p| p.moves)));
        if !fits || list[..i].contains(&v) {
            return Err(clone_error(vm));
        }
    }
    Ok(list)
}

/// Takes a value apart in the realm of the sender.
fn pack(vm: &mut Vm, data: Value, list: Vec<Value>) -> R<Load> {
    pack_for(vm, data, list, false)
}
/// `kept` is for what outlives the page, where a module of WebAssembly can't go.
fn pack_for(vm: &mut Vm, data: Value, list: Vec<Value>, kept: bool) -> R<Load> {
    // Messages nobody takes count as the sender's memory. Without this, a page that floods a worker would stay over its limit, and
    // every later script of it, also one that stops the worker, would be interrupted at once.
    if vm.outside().load(Ordering::Relaxed) > crate::MEMORY / 2 {
        return Err(clone_error(vm));
    }
    let (buffers, moved): (Vec<Value>, Vec<Value>) = list.into_iter().partition(|v| v.as_obj().is_some_and(|o| vm.is_buffer(o)));
    let buffers: Vec<ObjId> = buffers.into_iter().filter_map(Value::as_obj).collect();
    let mut things = Vec::new();
    let mut thing = |vm: &mut Vm, o| if kept && vm.is_wasm_module(o) { Err(clone_error(vm)) } else { thing(vm, o, &moved, &mut things) };
    let data = vm.pack(data, &buffers, &mut thing)?;
    let agent = world(vm).agent.upgrade().expect("the engine runs");
    // Nothing can fail any more, so ports leave their page now.
    let (streams, moved): (Vec<Value>, Vec<Value>) = moved.into_iter().partition(|&v| stream(vm, v).is_some());
    let mut ports: Vec<End> = moved.into_iter().filter_map(|p| detach(vm, &agent, p.as_obj()?)).collect();
    let shown = ports.len();
    for s in streams {
        let list = call_export(vm, "streamOut", &[s])?;
        let list = vm.iterate(list)?;
        ports.extend(list.into_iter().filter_map(|p| detach(vm, &agent, p.as_obj()?)));
    }
    let blobs: usize = things.iter().flatten().map(Thing::bytes).sum();
    Ok(Load { _weight: Weight::new(vm, data.bytes() + blobs), data, things, ports, shown })
}

/// Puts a value together in the realm of the receiver. Gives it and the new ports.
fn unpack(vm: &mut Vm, load: Load) -> R<(Value, Vec<Value>)> {
    let mut ports = load.ports.into_iter().map(|e| attach(vm, e)).collect::<R<Vec<Value>>>()?;
    let mut things = load.things;
    let v = vm.unpack(load.data, &mut |vm, i| build(vm, things[i].take().unwrap(), &ports, load.shown))?;
    ports.truncate(load.shown);
    Ok((v, ports))
}

const KEY: &[u8] = b"key";

/// The bytes of a value for `IndexedDB`. Besides plain data only files and keys can be kept.
pub(crate) fn freeze(vm: &mut Vm, v: Value) -> R<Vec<u8>> {
    let load = pack_for(vm, v, vec![], true)?;
    let mut out = Vec::new();
    let mut put = |b: &[u8]| {
        out.extend((b.len() as u32).to_le_bytes());
        out.extend(b);
    };
    let Some(data) = load.data.written() else { return Err(clone_error(vm)) };
    put(&data);
    for t in load.things.iter().flatten() {
        // Four fields each. The last one is the time of a file, nothing for other data, `KEY` for a key.
        let four: [&[u8]; 4] = match t {
            Thing::Blob { bytes, kind, file: None } => [bytes, kind.as_bytes(), b"", b""],
            Thing::Blob { bytes, kind, file: Some((name, time)) } => [bytes, kind.as_bytes(), name.as_bytes(), &time.to_le_bytes()],
            Thing::Key(text) => [text.as_bytes(), b"", b"", KEY],
            _ => return Err(clone_error(vm)),
        };
        four.into_iter().for_each(&mut put);
    }
    Ok(out)
}

/// The value from [`freeze`], or `undefined` when the file it was in is damaged.
pub(crate) fn thaw(vm: &mut Vm, bytes: &[u8]) -> R {
    let mut rest = bytes;
    let fields: Vec<&[u8]> = std::iter::from_fn(|| {
        let (n, b) = rest.split_first_chunk::<4>()?;
        let (field, b) = b.split_at_checked(u32::from_le_bytes(*n) as usize)?;
        rest = b;
        Some(field)
    })
    .collect();
    let Some((data, files)) = fields.split_first() else { return Ok(Value::UNDEFINED) };
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let mut things: Vec<Option<Thing>> = files.as_chunks().0.iter().map(|&[bytes, kind, name, time]| {
        Some(if time == KEY { Thing::Key(text(bytes)) } else { Thing::Blob { bytes: bytes.to_vec(), kind: text(kind), file: time.try_into().ok().map(|t| (text(name), f64::from_le_bytes(t))) } })
    }).collect();
    let Some(data) = Packed::read(data) else { return Ok(Value::UNDEFINED) };
    vm.unpack(data, &mut |vm, i| things.get_mut(i).and_then(Option::take).map_or(Ok(Value::NULL), |t| build(vm, t, &[], 0)))
}

/// `$.cloneKept(value)`: a copy as it would come back from a database or from the history.
pub(crate) fn clone_kept(vm: &mut Vm, a: Args) -> R {
    let load = pack_for(vm, a.at(vm, 0), vec![], true)?;
    unpack(vm, load).map(|x| x.0)
}
/// `structuredClone(value, { transfer })`.
pub(crate) fn structured_clone(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 1, "structuredClone' on 'Window")?;
    let list = {
        let o = a.at(vm, 1);
        transfer(vm, o, true)?
    };
    let load = pack(vm, a.at(vm, 0), list)?;
    unpack(vm, load).map(|x| x.0)
}

/// `window.postMessage(data, origin, transfer)` or `postMessage(data, { targetOrigin, transfer })`.
pub(crate) fn post_message(vm: &mut Vm, a: Args) -> R {
    // The sender is the page whose code calls this function, not the one the function belongs to.
    let from = vm.caller_realm();
    let to = vm.host_data::<Rc<dyn Frame>>(a.this).cloned();
    let home = world(vm);
    vm.in_realm(from, |vm| {
        let (load, origin, only) = address(vm, &a, 0)?;
        let target = match &to {
            Some(f) => {
                let page = f.page();
                // In a foreign page without scripts nobody waits for a message.
                let r = page.borrow().runtime().and_then(|r| r.world());
                r
            }
            None => Some(home),
        };
        if let Some(t) = target {
            let letter = Letter { load, origin, source: frame(&world(vm)), far: None, only };
            t.timers.borrow_mut().mail(letter);
        }
        Ok(Value::UNDEFINED)
    })
}

/// The arguments of `postMessage` of a window, from the one with number `first`: the message, the origin of the sender
/// and the one that the receiver has to have.
pub(crate) fn address(vm: &mut Vm, a: &Args, first: usize) -> R<(Load, String, Option<String>)> {
    vm.need_args(a, first + 1, "postMessage' on 'Window")?;
    let me = world(vm);
    let (second, third) = (a.at(vm, first + 1), a.at(vm, first + 2));
    let options = second.as_obj().is_some();
    let target = match second.as_obj() {
        Some(o) => {
            let k = vm.key("targetOrigin");
            vm.get(o, k)?
        }
        None => second,
    };
    let target = if target.is_undefined() || target.is_null() && options { "/".to_owned() } else { vm.to_text(target)? };
    let mine = me.host.borrow().origin();
    let only = match &*target {
        "*" => None,
        "/" => Some(mine.to_string()),
        t => match Url::parse(t) {
            Some(u) => Some(u.origin()),
            None => return Err(dom_err(vm, "SyntaxError", &format!("Failed to execute 'postMessage' on 'Window': Invalid target origin '{t}' in a call to 'postMessage'."))),
        },
    };
    let list = if options {
        let k = vm.key("transfer");
        let v = vm.get(second.as_obj().unwrap(), k)?;
        transfer(vm, v, false)?
    } else {
        transfer(vm, third, false)?
    };
    let load = pack(vm, a.at(vm, first), list)?;
    Ok((load, shown(&mine).to_owned(), only))
}

/// Gives a message to the window.
pub(crate) fn deliver(vm: &mut Vm, l: Letter) -> R<()> {
    if l.only.as_ref().is_some_and(|o| **o != *world(vm).host.borrow().origin()) {
        return Ok(());
    }
    let window = vm.global().into();
    let source = match (l.far, l.source) {
        (Some(id), _) => windows::seen(vm, id)?,
        (None, Some(f)) => window_of(vm, &f),
        _ => window,
    };
    arrive(vm, window, l.load, &l.origin, source)
}

/// The event with a message.
fn arrive(vm: &mut Vm, target: Value, mut load: Load, origin: &str, mut source: Value) -> R<()> {
    let origin = vm.string(origin);
    let entry = target == vm.global().into() && world(vm).worker.get().is_some_and(|i| i.shared);
    // Whoever came in no longer needs bad news.
    drop(entry.then(|| load.ports.pop()));
    let (kind, data, ports) = match unpack(vm, load) {
        Ok((d, p)) if entry => {
            source = p[0];
            ("connect", d, p)
        }
        Ok((d, p)) => ("message", d, p),
        Err(t) if t.is_termination() => return Err(t),
        Err(_) => ("messageerror", Value::NULL, vec![]),
    };
    let ports = vm.array(ports);
    vm.freeze(ports, true)?;
    events::fire(vm, target, "MessageEvent", kind, (false, false, true), &[("data", data), ("origin", origin), ("source", source), ("ports", ports.into())]).map(drop)
}

/// A page comes in through the door of a shared worker: `port` of its object, and the pipe that carries bad news.
pub(crate) fn enter(vm: &mut Vm, door: &End, ends: [End; 2]) -> R<()> {
    let empty = vm.string("");
    let mut load = pack(vm, empty, vec![])?;
    (load.ports, load.shown) = (ends.into(), 1);
    if let Some(h) = door.send(Parcel::Message(load)) {
        h.inbox.put(Mail::Port(h.port));
    }
    Ok(())
}
/// Turns away the pages at the door.
pub(crate) fn refuse(agent: &Agent, door: u32) {
    let came = agent.ports.borrow().get(&door).map(|p| std::mem::take(&mut p.end.mine().queue));
    for p in came.into_iter().flatten() {
        if let Parcel::Message(mut load) = p
            && let Some(news) = load.ports.pop()
        {
            news.alarm().send(Parcel::Failed);
        }
    }
}

// --- Pipes ---

/// What goes through a pipe.
pub(crate) enum Parcel {
    Message(Load),
    /// An error nobody handled in a worker: what went wrong and where.
    Error(events::Failure),
    /// The script of a worker could not be loaded.
    Failed,
}

/// Something for a page or a worker from another thread.
pub(crate) enum Mail {
    /// A parcel waits for the port with this number.
    Port(u32),
    /// A message from a `BroadcastChannel` for the channel with this number, and the origin of the sender.
    Channel(u32, Load, Arc<str>),
    /// An answer from the network.
    Reply(u64, Reply),
    /// A message to the window from the tab `from`.
    Window { load: Load, origin: String, from: u64, only: Option<String> },
    /// A window that this page opened from a frame leads it to an address of the same origin's choice, or reloads it.
    Lead(Option<Url>),
    /// Another page of the origin changed `localStorage`.
    Stored(Stored),
    /// Something happened with the lock with this number.
    Lock(u32, News, Box<str>),
    /// The answer to the request with this number began, or more of its content came.
    Flow(u64),
}

/// A thread that fell over while holding a lock leaves whole lists behind, so the others can go on with them.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// So much mail from other tabs one that doesn't read it keeps.
const FULL: usize = 10_000;

/// Where threads leave mail for one page or one worker.
pub(crate) struct Inbox {
    list: Mutex<Vec<Mail>>,
    bell: Condvar,
    /// Wakes the loop of the window. A worker waits for the bell.
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Inbox {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Arc<Inbox> {
        Arc::new(Inbox { list: Mutex::default(), bell: Condvar::new(), wake })
    }
    pub fn put(&self, m: Mail) {
        let mut l = lock(&self.list);
        // A tab that sleeps takes nothing out, and what other tabs tell it must not pile up without end.
        if l.len() >= FULL && matches!(m, Mail::Stored(_) | Mail::Channel(..) | Mail::Window { .. }) {
            return;
        }
        l.push(m);
        // The first one wakes the receiver, and it takes all.
        if l.len() == 1 {
            drop(l);
            self.bell.notify_one();
            (self.wake)();
        }
    }
    pub fn is_empty(&self) -> bool {
        lock(&self.list).is_empty()
    }
    pub fn take(&self) -> Vec<Mail> {
        std::mem::take(&mut lock(&self.list))
    }
    /// Mail that nobody could handle yet comes back ahead of the newer.
    pub fn put_back(&self, m: Vec<Mail>) {
        lock(&self.list).splice(0..0, m);
    }
    /// Waits at most `time` for mail or for `awake` after [`Inbox::ring`], and leaves the mail in the box.
    pub fn wait(&self, time: Option<Duration>, awake: impl Fn() -> bool) {
        let l = lock(&self.list);
        let idle = |l: &mut Vec<Mail>| l.is_empty() && !awake();
        match time {
            Some(t) => drop(self.bell.wait_timeout_while(l, t, idle).unwrap_or_else(PoisonError::into_inner)),
            None => drop(self.bell.wait_while(l, idle).unwrap_or_else(PoisonError::into_inner)),
        }
    }
    /// Makes [`Inbox::wait`] look at its condition again.
    pub fn ring(&self) {
        drop(self.list.lock());
        self.bell.notify_all();
    }
}

/// Where the port at one end of a pipe is.
#[derive(Clone)]
struct Home {
    port: u32,
    inbox: Arc<Inbox>,
}

/// What one end of a pipe receives.
#[derive(Default)]
struct Side {
    queue: VecDeque<Parcel>,
    /// Empty while the end is on its way.
    home: Option<Home>,
    closed: bool,
}

type Pipe = [Mutex<Side>; 2];

/// One end of a pipe. When it goes away, the pipe is closed.
pub(crate) struct End {
    pipe: Arc<Pipe>,
    side: usize,
}

impl End {
    pub fn pair() -> (End, End) {
        let pipe = Arc::new(Pipe::default());
        (End { pipe: pipe.clone(), side: 0 }, End { pipe, side: 1 })
    }
    fn mine(&self) -> MutexGuard<'_, Side> {
        lock(&self.pipe[self.side])
    }
    fn other(&self) -> MutexGuard<'_, Side> {
        lock(&self.pipe[1 - self.side])
    }
    /// Where the other end is, unless it is closed or on its way.
    fn peer(&self) -> Option<u32> {
        self.other().home.as_ref().map(|h| h.port)
    }
    /// Puts a parcel in the queue of the other end and tells where that end is.
    fn send(&self, p: Parcel) -> Option<Home> {
        put(&mut self.other(), p)
    }
    /// Throws away what the other end hasn't taken yet.
    pub fn unsend(&self) {
        // Parcels may hold ends of other pipes, so they go away without the lock.
        let left = std::mem::take(&mut self.other().queue);
        drop(left);
    }
    pub fn alarm(&self) -> Alarm {
        Alarm(self.pipe.clone(), 1 - self.side)
    }
}

fn put(to: &mut Side, p: Parcel) -> Option<Home> {
    if to.closed {
        return None;
    }
    to.queue.push_back(p);
    to.home.clone()
}

/// The last word of a worker whose engine is gone together with its end of the pipe.
pub(crate) struct Alarm(Arc<Pipe>, usize);

impl Alarm {
    pub fn send(self, p: Parcel) {
        let home = put(&mut lock(&self.0[self.1]), p);
        if let Some(h) = home {
            h.inbox.put(Mail::Port(h.port));
        }
    }
}

impl Drop for End {
    fn drop(&mut self) {
        let left = {
            let mut s = self.mine();
            (s.closed, s.home) = (true, None);
            std::mem::take(&mut s.queue)
        };
        // Parcels may hold ends of other pipes, so they go away without the lock.
        drop(left);
    }
}

// --- Ports ---

/// A port of a page or a worker, or an object that behaves like one: `Worker` and the scope of a worker.
pub(crate) struct Port {
    pub(crate) end: End,
    pub object: ObjId,
    pub world: Weak<World>,
    /// It has not started to receive yet.
    waits: Cell<bool>,
    /// Whether it can go to another page or thread. A worker stays with its port.
    moves: bool,
}

pub(crate) type PortMap = HashMap<u32, Port>;

/// Numbers of ports are unique in the whole process, so a number says whether a port belongs to this tab.
fn next() -> u32 {
    static LAST: AtomicU32 = AtomicU32::new(1);
    LAST.fetch_add(1, Ordering::Relaxed) & i32::MAX as u32
}

/// The number of the port that an object is.
pub(crate) fn number(vm: &mut Vm, o: ObjId) -> Option<u32> {
    let k = vm.private_key("port");
    vm.hidden(o, k).as_int().map(|n| n as u32)
}

/// Gives an end of a pipe to an object of the current page. It receives nothing until [`start`].
pub(crate) fn settle(vm: &mut Vm, end: End, object: ObjId, moves: bool) -> u32 {
    let w = world(vm);
    let agent = w.agent.upgrade().expect("the engine runs");
    let id = next();
    end.mine().home = Some(Home { port: id, inbox: w.inbox() });
    let peer = end.peer();
    let k = vm.private_key("port");
    vm.set_hidden(object, k, Value::int(id as i32));
    // Ports of one tab hold each other, so they live and go away together.
    let peer = peer.and_then(|p| agent.ports.borrow().get(&p).map(|p| p.object));
    if let Some(p) = peer {
        let k = vm.private_key("port.other");
        vm.set_hidden(object, k, p.into());
        vm.set_hidden(p, k, object.into());
    }
    agent.ports.borrow_mut().insert(id, Port { end, object, world: Rc::downgrade(&w), waits: Cell::new(true), moves });
    id
}

/// Takes the end away from a port that moves or closes.
fn detach(vm: &mut Vm, agent: &Agent, port: ObjId) -> Option<End> {
    let p = agent.ports.borrow_mut().remove(&number(vm, port)?)?;
    p.end.mine().home = None;
    let k = vm.private_key("port.other");
    if let Some(o) = vm.hidden(port, k).as_obj() {
        vm.set_hidden(o, k, Value::UNDEFINED);
        vm.set_hidden(port, k, Value::UNDEFINED);
    }
    Some(p.end)
}

/// A new port of the current page for an end that came from elsewhere.
fn attach(vm: &mut Vm, end: End) -> R {
    let port = call_export(vm, "newPort", &[])?;
    settle(vm, end, port.as_obj().unwrap(), true);
    Ok(port)
}

/// Whether nothing in the heap may hold the object, but a message can still come to it.
pub(crate) fn expects(agent: &Agent, p: &Port) -> bool {
    if p.waits.get() {
        return false;
    }
    let peer = {
        let to = p.end.other();
        if to.closed { None } else { Some(to.home.as_ref().map(|h| h.port)) }
    };
    // A port of the same tab holds this one by itself.
    peer.is_some_and(|p| p.is_none_or(|p| !agent.ports.borrow().contains_key(&p))) || !p.end.mine().queue.is_empty()
}

/// Sends a parcel from a port.
pub(crate) fn send(agent: &Agent, from: u32, p: Parcel) {
    let ports = agent.ports.borrow();
    let Some(home) = ports.get(&from).and_then(|x| x.end.send(p)) else { return };
    match ports.get(&home.port) {
        Some(to) if to.waits.get() => {}
        Some(to) => to.world.upgrade().iter().for_each(|w| w.timers.borrow_mut().parcel(home.port)),
        None => home.inbox.put(Mail::Port(home.port)),
    }
}

/// Puts mail from other threads into the queue of tasks. Answers from the network are left for the caller.
pub(crate) fn sort(w: &World, mail: Vec<Mail>) -> Vec<(u64, Reply)> {
    let mut replies = Vec::new();
    let Some(agent) = w.agent.upgrade() else { return replies };
    for m in mail {
        match m {
            Mail::Port(n) if agent.ports.borrow().get(&n).is_some_and(|p| !p.waits.get()) => w.timers.borrow_mut().parcel(n),
            Mail::Port(_) => {}
            Mail::Channel(n, load, origin) => w.timers.borrow_mut().cast(n, load, origin),
            Mail::Lead(to) => w.host.borrow_mut().travel(to.map_or(Travel::Reload, |url| Travel::Go { url, replace: false })),
            Mail::Stored(s) => w.timers.borrow_mut().stored(s),
            Mail::Window { load, origin, from, only } => w.timers.borrow_mut().mail(Letter { load, origin, source: None, far: Some(from), only }),
            Mail::Reply(id, r) => replies.push((id, r)),
            Mail::Lock(id, news, note) => w.timers.borrow_mut().lock(id, news, note),
            Mail::Flow(id) => w.timers.borrow_mut().flow(id),
        }
    }
    replies
}

/// Gives one parcel to the port with this number. It may have moved in the meantime together with its parcels.
pub(crate) fn receive(vm: &mut Vm, port: u32) -> R<()> {
    let agent = world(vm).agent.upgrade().expect("the engine runs");
    let found = agent.ports.borrow().get(&port).map(|p| (p.object.into(), p.end.mine().queue.pop_front()));
    let Some((target, Some(parcel))) = found else { return Ok(()) };
    match parcel {
        Parcel::Message(load) => arrive(vm, target, load, "", Value::NULL),
        Parcel::Failed => events::fire_simple(vm, target, "error", false).map(drop),
        // An error the `Worker` object doesn't handle goes on to its window.
        Parcel::Error(f) => {
            if events::fail(vm, target, &f, Value::NULL)? { events::failed(vm, f, Value::NULL) } else { Ok(()) }
        }
    }
}

/// `$.joinPorts(a, b)`.
pub(crate) fn join_ports(vm: &mut Vm, a: Args) -> R {
    let (a, b) = (a.at(vm, 0).as_obj().unwrap(), a.at(vm, 1).as_obj().unwrap());
    let (x, y) = End::pair();
    settle(vm, x, a, true);
    settle(vm, y, b, true);
    Ok(Value::UNDEFINED)
}

/// `$.portPost(port, data, transfer)`.
pub(crate) fn port_post(vm: &mut Vm, a: Args) -> R {
    let Some(p) = a.at(vm, 0).as_obj() else { return Ok(Value::UNDEFINED) };
    let (data, list) = (a.at(vm, 1), a.at(vm, 2));
    let n = number(vm, p);
    post(vm, n, data, list)
}

/// `postMessage` of anything that has a port with number `from`.
pub(crate) fn post(vm: &mut Vm, from: Option<u32>, data: Value, list: Value) -> R {
    let list = transfer(vm, list, true)?;
    let agent = world(vm).agent.upgrade().expect("the engine runs");
    let (own, far, pipe) = match from.and_then(|n| agent.ports.borrow().get(&n).map(|p| (p.object, p.end.peer(), p.end.pipe.clone()))) {
        Some((o, peer, pipe)) => (Some(o), peer.is_some_and(|p| !agent.ports.borrow().contains_key(&p)), Some(pipe)),
        None => (None, false, None),
    };
    if own.is_some_and(|o| list.contains(&o.into())) {
        return Err(dom_err(vm, "DataCloneError", "Port at index 0 contains the source port."));
    }
    // A worker has no canvas yet. A page that learns it now can draw by itself, and later it could not.
    if far && list.iter().any(|&v| canvas::loose(vm, v)) {
        return Err(clone_error(vm));
    }
    let load = pack(vm, data, list)?;
    if far && load.things.iter().any(|t| matches!(t, Some(Thing::Canvas(..)))) {
        return Err(clone_error(vm));
    }
    // A port sent to itself would never be received, and its pipe would hold itself.
    if pipe.is_none_or(|p| load.ports.iter().any(|e| Arc::ptr_eq(&e.pipe, &p))) {
        return Ok(Value::UNDEFINED);
    }
    send(&agent, from.unwrap(), Parcel::Message(load));
    Ok(Value::UNDEFINED)
}

/// `$.portStart(port)`: from now on messages become events.
pub(crate) fn port_start(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    if let Some(n) = v.as_obj().and_then(|o| number(vm, o)) {
        start(vm, n);
    }
    Ok(Value::UNDEFINED)
}
pub(crate) fn start(vm: &mut Vm, port: u32) {
    let w = world(vm);
    let agent = w.agent.upgrade().expect("the engine runs");
    let ports = agent.ports.borrow();
    if let Some(p) = ports.get(&port).filter(|p| p.waits.replace(false)) {
        // What came before goes ahead of the rest.
        let n = p.end.mine().queue.len();
        w.timers.borrow_mut().parcels_first(port, n);
    }
}
pub(crate) fn port_close(vm: &mut Vm, a: Args) -> R {
    let agent = world(vm).agent.upgrade().expect("the engine runs");
    if let Some(p) = a.at(vm, 0).as_obj() {
        drop(detach(vm, &agent, p));
    }
    Ok(Value::UNDEFINED)
}

// --- Channels ---

/// What pages of one tab and their workers share.
pub(crate) struct Hub {
    /// Workers that run now.
    pub alive: AtomicUsize,
    /// The memory of all of them.
    pub pool: Arc<Pool>,
    /// What is under `blob:` addresses, once there is a worker that may ask for it.
    pub blobs: Mutex<HashMap<String, SharedBlob>>,
}

impl Default for Hub {
    fn default() -> Hub {
        Hub { alive: AtomicUsize::new(0), pool: Pool::new(worker::MEMORY), blobs: Mutex::default() }
    }
}

#[derive(Clone)]
pub(crate) struct SharedBlob {
    pub data: Arc<[u8]>,
    pub kind: String,
    pub origin: Arc<str>,
}

/// An open `BroadcastChannel`.
#[derive(Clone)]
pub(crate) struct Channel {
    origin: Arc<str>,
    /// A foreign site in a frame has channels of its own on every site that shows it, like its storage.
    place: Arc<str>,
    name: Arc<str>,
    home: Home,
}

/// `$.channel(channel, name)` opens a channel, and without a name closes it. Tells whether it was open.
pub(crate) fn channel(vm: &mut Vm, a: Args) -> R {
    let (me, name) = (a.at(vm, 0).as_obj().unwrap(), a.at(vm, 1));
    let w = world(vm);
    let k = vm.private_key("port");
    if !name.is_undefined() {
        let (name, id) = (vm.to_text(name)?, next());
        vm.set_hidden(me, k, Value::int(id as i32));
        w.channels.borrow_mut().push((id, me));
        let (origin, place) = (w.host.borrow().origin(), w.host.borrow().place());
        lock(&shelf::mine().channels).push(Channel { origin: (&*origin).into(), place: place.as_deref().unwrap_or(&origin).into(), name: name.into(), home: Home { port: id, inbox: w.inbox() } });
        return Ok(true.into());
    }
    let Some(id) = number(vm, me) else { return Ok(false.into()) };
    let mut list = w.channels.borrow_mut();
    let n = list.len();
    list.retain(|c| c.0 != id);
    lock(&shelf::mine().channels).retain(|c| c.home.port != id);
    Ok((list.len() < n).into())
}

/// `$.broadcast(channel, data)` to all channels of this name in pages and workers of the same origin.
pub(crate) fn broadcast(vm: &mut Vm, a: Args) -> R {
    let me = a.at(vm, 0).as_obj().unwrap();
    let w = world(vm);
    let agent = w.agent.upgrade().expect("the engine runs");
    let id = number(vm, me).unwrap_or_default();
    let all = lock(&shelf::mine().channels).clone();
    let Some(from) = all.iter().find(|c| c.home.port == id) else { return Ok(false.into()) };
    // Without receivers the data still has to be such that it can be copied.
    pack(vm, a.at(vm, 1), vec![])?;
    // A worker that has closed itself only finishes its code.
    let closing = w.worker.get().is_some_and(|i| i.closing.get());
    for c in all.iter().filter(|c| !closing && c.home.port != id && c.name == from.name && c.origin == from.origin && c.place == from.place) {
        let load = pack(vm, a.at(vm, 1), vec![])?;
        let near = agent.each().find(|w| w.channels.borrow().iter().any(|x| x.0 == c.home.port));
        match near {
            Some(w) => w.timers.borrow_mut().cast(c.home.port, load, from.origin.clone()),
            None => c.home.inbox.put(Mail::Channel(c.home.port, load, from.origin.clone())),
        }
    }
    Ok(true.into())
}

/// Gives a message to a channel of the current page, unless it is closed.
pub(crate) fn heard(vm: &mut Vm, channel: u32, load: Load, origin: &str) -> R<()> {
    let to = world(vm).channels.borrow().iter().find(|c| c.0 == channel).map(|c| c.1);
    to.map_or(Ok(()), |o| arrive(vm, o.into(), load, shown(origin), Value::NULL))
}

/// Nobody will read this box any more.
pub(crate) fn close_box(inbox: &Arc<Inbox>) {
    lock(&shelf::mine().channels).retain(|c| !Arc::ptr_eq(&c.home.inbox, inbox));
}

/// The page or the worker is gone, with everything that could receive something in it.
pub(crate) fn leave(agent: &Agent, w: &Rc<World>) {
    let gone: Vec<Port> = {
        let mut ports = agent.ports.borrow_mut();
        let ids: Vec<u32> = ports.iter().filter(|p| p.1.world.ptr_eq(&Rc::downgrade(w))).map(|p| *p.0).collect();
        ids.iter().filter_map(|i| ports.remove(i)).collect()
    };
    drop(gone);
    w.channels.take();
    if let Some(i) = w.mail() {
        close_box(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_outlives_a_thread_that_fell_over_with_the_box_open() {
        let inbox = Inbox::new(Arc::new(|| {}));
        let theirs = inbox.clone();
        let thread = std::thread::spawn(move || {
            let _open = theirs.list.lock();
            std::panic::resume_unwind(Box::new("on purpose"));
        });
        assert!(thread.join().is_err() && inbox.list.is_poisoned());
        inbox.put(Mail::Port(1));
        inbox.wait(None, || false);
        assert_eq!(inbox.take().len(), 1);
    }
}
