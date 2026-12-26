//! Web Workers. A worker is a thread with an engine, a loop and a queue of its own; nothing in it is shared with the page
//! but pipes for messages. It asks the network by itself, so a page that is busy doesn't hold up its workers.

use crate::{
    Agent, Runtime, call_export, chunks,
    events::{self, Failure},
    frames,
    host::{Change, Fetch, Fit, Host, Metrics, Note, Reply, Shared, Socket, Travel},
    iface::{Attr, Method},
    messages::{self, End, Hub, Inbox, Mail, Parcel, SharedBlob, lock},
    net, window,
    world::{R, World, arg_text, dom_err, world},
    shelf::{self, Shelves},
    tables,
};
use rf_dom::{Document, NodeId};
use rf_js::{Args, Throw, Value, Vm};
use rf_net::{Credentials, Redirects, Response, Url};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashSet,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// The network as a worker sees it. When the last copy is gone, its requests are cancelled.
pub trait Net: Send + Sync {
    /// The answer comes from another thread.
    fn fetch(&self, f: Fetch, done: Box<dyn FnOnce(Reply) + Send>);
    fn abort(&self, id: u64);
    fn socket(&self, s: Socket);
    /// The network for a worker started by this one at the address `worker`.
    fn fork(&self, worker: &Url) -> Arc<dyn Net>;
}

/// A tab with more workers than that made a mistake. Every one of them is a thread.
const MOST: usize = 256;
/// The memory of all workers of a tab together, with messages they have sent and nobody has received. One of them may
/// have as much as a page.
pub(crate) const MEMORY: usize = 1 << 30;

/// A heap that is worth giving back to the system at once.
const LARGE: usize = 32 << 20;

/// A place among [`MOST`] workers, free again however the worker ends.
struct Seat(Arc<Hub>);

impl Seat {
    fn take(hub: &Arc<Hub>) -> Option<Seat> {
        let seat = Seat(hub.clone());
        (hub.alive.fetch_add(1, Ordering::Relaxed) < MOST).then_some(seat)
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.0.alive.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The stack of a worker. Only the part that is used takes memory.
const STACK: usize = 4 << 20;

/// How a page stops its worker.
struct Control {
    stop: AtomicBool,
    interrupt: OnceLock<Arc<AtomicBool>>,
    inbox: Arc<Inbox>,
}

impl Control {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
    fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.interrupt.get().iter().for_each(|i| i.store(true, Ordering::SeqCst));
        self.inbox.ring();
    }
}

/// A worker seen by the page that started it. It stops together with the page, and a shared one with the last of its pages.
pub(crate) struct Outside(Arc<Control>);

/// A shared worker as the pages of its site find it.
pub(crate) struct Meeting {
    worker: Weak<Outside>,
    /// Pages leave their ends of pipes here, in ordinary parcels.
    door: End,
    module: bool,
}

impl Outside {
    /// The thread holds the other copy.
    pub fn runs(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// A worker seen from inside.
pub(crate) struct Inside {
    /// The port that `postMessage` of the global object sends from.
    pub port: u32,
    control: Arc<Control>,
    module: bool,
    /// The top module hasn't been asked for yet.
    top: Cell<bool>,
    /// Whether the top module could not be read, together with all that it imports. Known before it runs.
    pub broken: OnceCell<bool>,
    /// The script called `close`.
    pub closing: Cell<bool>,
    /// It serves all pages of its site, and `port` is where they come in.
    pub shared: bool,
}

impl Inside {
    /// Whether the module asked for now is the top one. Only the first is.
    pub fn takes_top(&self) -> bool {
        self.top.replace(false)
    }
    /// Says what went wrong to the page. A shared worker has no one page, and only those that wait to get in learn that
    /// there is nothing to wait for.
    pub fn tell(&self, agent: &Agent, p: Parcel) {
        match p {
            Parcel::Failed if self.shared => messages::refuse(agent, self.port),
            _ if self.shared => {}
            p => messages::send(agent, self.port, p),
        }
    }
}

/// All that a new worker gets from its page.
struct Start {
    url: Url,
    /// The script, when the page has it under a `blob:` address.
    source: Option<Response>,
    name: String,
    module: bool,
    shared: bool,
    origin: String,
    /// Where the site keeps its data, and the shelves with it.
    site: Option<String>,
    shelves: Arc<Shelves>,
    /// Whether the page that starts it is a secure context: a worker is one exactly then.
    secure: bool,
    net: Arc<dyn Net>,
    hub: Arc<Hub>,
    end: End,
    control: Arc<Control>,
    console: bool,
}

/// `$.worker(object, address, name, module)`, and for a shared one also its `port`.
pub(crate) fn begin(vm: &mut Vm, a: Args) -> R {
    let object = a.at(vm, 0).as_obj().unwrap();
    let (address, name, module) = (arg_text(vm, &a, 1, "Worker")?, arg_text(vm, &a, 2, "Worker")?, a.at(vm, 3));
    let module = vm.truthy(module);
    let guest = a.at(vm, 4).as_obj();
    let w = world(vm);
    let agent = w.agent.upgrade().expect("the engine runs");
    let Some(url) = Url::parse(&address) else { return Ok(Value::UNDEFINED) };
    let mine = w.host.borrow().origin();
    // The page may forget a `blob:` address right away, so the script goes with the worker.
    let source = if url.scheme == "blob" { net::blob(vm, &url) } else { None };
    let near = match &*url.scheme {
        "blob" => source.is_some(),
        "data" => true,
        _ => *url.origin() == *mine,
    };
    let net = w.host.borrow().net(&url);
    let (outer, inner) = End::pair();
    let port = messages::settle(vm, outer, object, false);
    messages::start(vm, port);
    let site = w.host.borrow().place().filter(|_| url.scheme != "data");
    let key = (site.clone().unwrap_or_else(|| format!("only {port}")), address, name.clone());
    let launch = |end: End| {
        let net = net.filter(|_| near)?;
        let inbox = Inbox::new(Arc::new(|| {}));
        let control = Arc::new(Control { stop: AtomicBool::new(false), interrupt: OnceLock::new(), inbox });
        // A worker from `data:` belongs to no server.
        let origin = if url.scheme == "data" { url.origin() } else { mine.to_string() };
        let secure = w.host.borrow().secure();
        let s = Start { url, source, name, module, shared: guest.is_some(), origin, secure, site, shelves: shelf::mine(), net, hub: agent.hub.clone(), end, control: control.clone(), console: w.console };
        let seat = Seat::take(&agent.hub)?;
        let made = std::thread::Builder::new().name("worker".into()).stack_size(STACK).spawn(move || {
            // Until the last word is said, the worker counts as running.
            let (_seat, _runs, alarm) = (seat, s.control.clone(), s.end.alarm());
            // A bug in the engine costs one worker, and its page learns about it.
            match catch_unwind(AssertUnwindSafe(|| run(s))) {
                Ok(heap) if heap > LARGE => crate::RELEASED.get().iter().for_each(|f| f()),
                Ok(_) => {}
                Err(_) => alarm.send(Parcel::Error(Failure::plain("The worker was stopped: an error in the browser"))),
            }
        }).is_ok();
        made.then(|| Outside(control))
    };
    let started = match guest {
        None => launch(inner).map(|o| w.workers.borrow_mut().insert(port, o)).is_some(),
        Some(guest) => {
            let (own, theirs) = End::pair();
            messages::settle(vm, own, guest, true);
            let all = shelf::mine();
            let mut all = lock(&all.workers);
            all.retain(|_, m| m.worker.upgrade().is_some_and(|o| o.runs() && !o.0.stopped()));
            // With the lock held, two pages that come at the same time meet in one worker.
            let worker = match all.get(&key) {
                Some(m) => m.worker.upgrade().filter(|_| m.module == module),
                None => {
                    let (door, inside) = End::pair();
                    launch(inside).map(Arc::new).inspect(|o| drop(all.insert(key.clone(), Meeting { worker: Arc::downgrade(o), door, module })))
                }
            };
            match worker {
                Some(o) => {
                    w.shared.borrow_mut().push(o);
                    messages::enter(vm, &all[&key].door, [theirs, inner])?;
                    true
                }
                None => false,
            }
        }
    };
    if !started {
        let f = vm.native_fn("", 1, |vm, a| {
            let target = a.at(vm, 0);
            events::fire_simple(vm, target, "error", false)?;
            Ok(Value::UNDEFINED)
        });
        w.timers.borrow_mut().queue(f.into(), vec![object.into()]);
    }
    Ok(Value::UNDEFINED)
}

/// `$.workerStop(object)`: `terminate()`. What the worker has already sent is lost too.
pub(crate) fn terminate(vm: &mut Vm, a: Args) -> R {
    let w = world(vm);
    let agent = w.agent.upgrade().expect("the engine runs");
    if let Some(port) = a.at(vm, 0).as_obj().and_then(|o| messages::number(vm, o)) {
        w.workers.borrow_mut().remove(&port);
        let gone = agent.ports.borrow_mut().remove(&port);
        // Nobody will take these any more, and they count as memory of the page.
        gone.iter().for_each(|p| p.end.unsend());
        drop(gone);
    }
    Ok(Value::UNDEFINED)
}

// --- Inside ---

/// Runs a worker to its end and says how large its heap was then.
fn run(s: Start) -> usize {
    shelf::share(s.shelves);
    let pool = s.hub.pool.clone();
    let agent = Agent::beside(s.hub, s.console);
    agent.vm.borrow_mut().join_pool(pool);
    let interrupt = agent.vm.borrow().interrupter();
    s.control.interrupt.get_or_init(|| interrupt);
    if s.control.stopped() {
        return 0;
    }
    let place = Place { doc: Document::new(), url: s.url.clone(), origin: s.origin.into(), secure: s.secure, site: s.site, net: s.net, inbox: s.control.inbox.clone(), sent: HashSet::new() };
    let host: Shared = Rc::new(RefCell::new(place));
    let (end, control, module, shared, name) = (s.end, s.control.clone(), s.module, s.shared, s.name);
    let w = agent.vm.borrow_mut().scope(|vm| {
        let dress: fn(&mut Vm) = if shared { |vm| window::dress(vm, "SharedWorkerGlobalScope", "WorkerGlobalScope") } else { |vm| window::dress(vm, "DedicatedWorkerGlobalScope", "WorkerGlobalScope") };
        let w = frames::attach_as(vm, &agent, host, dress);
        vm.in_realm(w.realm, |vm| {
            w.receive_in(control.inbox.clone());
            let global = vm.global();
            let port = messages::settle(vm, end, global, false);
            _ = w.worker.set(Inside { port, control, module, top: Cell::new(module), broken: OnceCell::new(), closing: Cell::new(false), shared });
            let name = vm.string(name);
            vm.define_value(global, "name", name, true);
        });
        w
    });
    let me = Runtime::of(&agent, &w);
    let inside = w.worker.get().unwrap();
    // A module comes the way other modules do.
    let mut address = s.url;
    let source = if s.module {
        None
    } else {
        // The worker speaks for the page, so no other server may give it its script.
        let came = s.source.or_else(|| fetch(&w, address.clone(), true).filter(|r| net::near(&address.to_string(), r)));
        let Some(r) = came.filter(good) else {
            inside.tell(&agent, Parcel::Failed);
            return 0;
        };
        // From now on the worker is where the script really came from.
        address = Url { fragment: address.fragment, ..r.url.clone() };
        w.host.borrow_mut().travel(Travel::State { url: address.clone(), replace: true, scroll: false });
        Some(net::decode(&r.body, None))
    };
    let address = address.to_string();
    let begun = me.task(|vm| {
        let Some(source) = source else {
            let args = [vm.string(&*address)];
            return call_export(vm, "loadModule", &args).map(drop);
        };
        let known = tables::known(vm, &source, false);
        let script = match vm.compile_known(&source, &address, known) {
            Ok(s) => s,
            // A script that can't be read is the same as one that isn't there.
            Err(t) => {
                world(vm).print("error", &events::describe(vm, t).shown);
                inside.tell(&agent, Parcel::Failed);
                return Ok(());
            }
        };
        crate::enter(vm, |vm| vm.run(&script).map(drop))?;
        messages::start(vm, inside.port);
        Ok(())
    });
    let over = || inside.control.stopped() || inside.closing.get();
    let mut alive = begun.is_some();
    while alive && !over() {
        for (id, reply) in messages::sort(&w, inside.control.inbox.take()) {
            alive &= me.task(|vm| net::deliver(vm, id, reply)).is_some() && !over();
        }
        match me.task(|vm| crate::timers::run_one(vm, None)) {
            None => alive = false,
            Some(true) => {}
            Some(false) => {
                agent.vm.borrow_mut().tell_pool();
                let time = w.timers.borrow().wait(&w);
                inside.control.inbox.wait(time, || inside.control.stopped());
            }
        }
    }
    if !alive && !over() {
        // It ran out of memory, and nothing more can be asked of it.
        let f = Failure::plain("The worker was stopped: out of memory");
        inside.tell(&agent, Parcel::Error(f));
    }
    // Its workers stop with it, and the page sees that nothing more will come.
    w.workers.take();
    messages::leave(&agent, &w);
    w.locks.take();
    agent.heap_bytes()
}

/// Waits for an answer from the network, while other mail is put aside. `None`: it took longer than `limit`.
pub(crate) fn wait(w: &World, id: u64, limit: Option<Duration>) -> Option<Reply> {
    let end = limit.map(|l| Instant::now() + l);
    let control = &w.worker.get().expect("only a worker can wait").control;
    let mut aside = Vec::new();
    loop {
        let mut found = None;
        control.inbox.wait(end.map(|e| e.saturating_duration_since(Instant::now())), || control.stopped());
        for m in control.inbox.take() {
            match m {
                Mail::Reply(n, r) if n == id => found = Some(r),
                m => aside.push(m),
            }
        }
        let stopped = control.stopped();
        if found.is_some() || stopped || end.is_some_and(|e| Instant::now() >= e) {
            control.inbox.put_back(aside);
            return found.or_else(|| stopped.then(|| Err("The worker was stopped".into())));
        }
    }
}

/// Asks for a script and waits. With `stay` only the server asked may answer.
fn fetch(w: &World, url: Url, stay: bool) -> Option<Response> {
    let id = w.new_id();
    w.host.borrow_mut().fetch(Fetch { id, url, method: "GET".into(), headers: vec![], body: vec![], cors: false, own: stay, dest: if stay { "worker" } else { "script" }, credentials: Credentials::Include, asks: false, redirects: Redirects::Follow, urgent: false, flow: None });
    wait(w, id, None)?.ok()
}

/// Whether the answer is a script. Data of a server must not run as one.
pub(crate) fn good(r: &Response) -> bool {
    !r.url.is_http() || (200..300).contains(&r.status) && scripty(r)
}
pub(crate) fn scripty(r: &Response) -> bool {
    let kind = r.header("content-type").unwrap_or_default().split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    kind.split_once('/').is_some_and(|(a, b)| matches!(a, "text" | "application") && (b.starts_with("javascript") || matches!(b, "x-javascript" | "ecmascript" | "x-ecmascript" | "jscript" | "livescript")))
}

/// `$.workerReady(done, error)`: the module is done, so messages can come. An error in it changes nothing about that,
/// unless it could not be read at all.
pub(crate) fn ready(vm: &mut Vm, a: Args) -> R {
    let w = world(vm);
    let inside = w.worker.get().unwrap();
    let done = a.at(vm, 0);
    if !vm.truthy(done) {
        let e = Throw::new(a.at(vm, 1));
        if inside.broken.get() == Some(&true) {
            w.print("error", &events::describe(vm, e).shown);
            inside.tell(&w.agent.upgrade().expect("the engine runs"), Parcel::Failed);
            inside.closing.set(true);
            return Ok(Value::UNDEFINED);
        }
        events::report(vm, e)?;
    }
    messages::start(vm, inside.port);
    Ok(Value::UNDEFINED)
}

/// `$.shareBlob(address, bytes, type)` for other threads, or just the address to forget it.
pub(crate) fn share_blob(vm: &mut Vm, a: Args) -> R {
    let url = arg_text(vm, &a, 0, "createObjectURL")?;
    let w = world(vm);
    let hub = w.agent.upgrade().expect("the engine runs").hub.clone();
    match a.at(vm, 1).as_obj().and_then(|o| vm.bytes(o)).map(Arc::<[u8]>::from) {
        Some(data) => {
            let blob = SharedBlob { data, kind: arg_text(vm, &a, 2, "createObjectURL")?, origin: (&*w.host.borrow().origin()).into() };
            lock(&hub.blobs).insert(url, blob);
        }
        None => drop(lock(&hub.blobs).remove(&url)),
    }
    Ok(Value::UNDEFINED)
}
/// `$.sharedBlob(address)`: `[bytes, type]` or `null`.
pub(crate) fn shared_blob(vm: &mut Vm, a: Args) -> R {
    let url = arg_text(vm, &a, 0, "fetch")?;
    let hub = world(vm).agent.upgrade().expect("the engine runs").hub.clone();
    // The tab may hold pages of other servers.
    let mine = world(vm).host.borrow().origin();
    let found = lock(&hub.blobs).get(&url).filter(|b| *b.origin == *mine).cloned();
    let Some(b) = found else { return Ok(Value::NULL) };
    let list = vec![vm.uint8_array(b.data.to_vec()).into(), vm.string(b.kind)];
    Ok(vm.array(list).into())
}

// --- The global object ---

fn post_message(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 1, "postMessage' on 'DedicatedWorkerGlobalScope")?;
    let port = world(vm).worker.get().map(|i| i.port);
    let (data, list) = (a.at(vm, 0), a.at(vm, 1));
    messages::post(vm, port, data, list)
}
fn close(vm: &mut Vm, _: Args) -> R {
    let w = world(vm);
    let inside = w.worker.get().unwrap();
    inside.closing.set(true);
    // The next page that asks for a shared worker gets a new one.
    if inside.shared {
        inside.control.stop.store(true, Ordering::SeqCst);
    }
    Ok(Value::UNDEFINED)
}
fn import_scripts(vm: &mut Vm, a: Args) -> R {
    let w = world(vm);
    if w.worker.get().unwrap().module {
        return Err(vm.type_error("Failed to execute 'importScripts' on 'WorkerGlobalScope': Module scripts don't support importScripts()."));
    }
    let base = w.host.borrow().base().clone();
    let mut list = Vec::new();
    for v in a.rest(vm, 0) {
        let s = vm.to_text(v)?;
        match base.join(&s).or_else(|| Url::parse(&s)).filter(|u| !u.host.contains([' ', '%'])) {
            // The first script may forget the address of the second.
            Some(u) if u.scheme == "blob" => list.push((net::blob(vm, &u), u)),
            Some(u) => list.push((None, u)),
            None => return Err(dom_err(vm, "SyntaxError", &format!("Failed to execute 'importScripts' on 'WorkerGlobalScope': The URL '{s}' is invalid."))),
        }
    }
    for (known, u) in list {
        let address = u.to_string();
        let failed = |vm: &mut Vm| dom_err(vm, "NetworkError", &format!("Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at '{address}' failed to load."));
        let Some(r) = known.or_else(|| fetch(&w, u, false)).filter(|r| good(r) && scripty(r)) else { return Err(failed(vm)) };
        // What goes wrong in a script of another server is not for this one to know.
        let far = r.url.is_http() && net::is_cross(&w, &r.url);
        w.mute(address.clone(), far);
        match tables::run(vm, &net::decode(&r.body, None), &address) {
            Err(t) if far && !t.is_termination() => {
                w.print("error", &events::describe(vm, t).shown);
                return Err(failed(vm));
            }
            r => r?,
        };
    }
    Ok(Value::UNDEFINED)
}
fn location(vm: &mut Vm, _: Args) -> R {
    chunks::export(vm, "workerLocation")
}
fn navigator(vm: &mut Vm, _: Args) -> R {
    chunks::export(vm, "workerNavigator")
}

const ATTRS: &[Attr] = &[("location", location, None), ("navigator", navigator, None)];
const METHODS: &[Method] = &[("postMessage", 1, post_message), ("close", 0, close), ("importScripts", 0, import_scripts)];

/// Interfaces that pages don't have. Scripts ask for them to learn where they run.
const INSIDE: &str = "WorkerGlobalScope DedicatedWorkerGlobalScope SharedWorkerGlobalScope WorkerLocation WorkerNavigator FileReaderSync onconnect";
/// What only workers of one page have, and what only shared ones have.
const KINDS: [&str; 2] = ["DedicatedWorkerGlobalScope onmessage onmessageerror postMessage", "SharedWorkerGlobalScope onconnect"];
/// What a worker has in common with a page.
const COMMON: &str = "self origin isSecureContext crossOriginIsolated setTimeout setInterval clearTimeout clearInterval queueMicrotask structuredClone atob btoa console \
onerror onunhandledrejection onrejectionhandled onlanguagechange ononline onoffline \
EventTarget Event CustomEvent MessageEvent ErrorEvent PromiseRejectionEvent ProgressEvent CloseEvent DOMException AbortController AbortSignal URL URLSearchParams webkitURL \
DOMRectReadOnly DOMRect DOMPointReadOnly DOMPoint DOMMatrixReadOnly DOMMatrix performance Performance PerformanceObserver PerformanceEntry PerformanceMark PerformanceMeasure PerformanceResourceTiming \
ReadableStream ReadableStreamDefaultReader ReadableStreamBYOBReader ReadableStreamDefaultController ReadableByteStreamController ReadableStreamBYOBRequest \
WritableStream WritableStreamDefaultWriter WritableStreamDefaultController TransformStream TransformStreamDefaultController CountQueuingStrategy ByteLengthQueuingStrategy \
TextEncoderStream TextDecoderStream CompressionStream DecompressionStream crypto Crypto SubtleCrypto CryptoKey MessageChannel MessagePort BroadcastChannel reportError Headers Request Response fetch WebSocket EventSource XMLHttpRequest XMLHttpRequestEventTarget XMLHttpRequestUpload Blob File FileList FileReader FormData \
TextEncoder TextDecoder ImageData Worker Lock LockManager \
indexedDB IDBKeyRange DOMStringList IDBRequest IDBOpenDBRequest IDBTransaction IDBObjectStore IDBIndex IDBCursor IDBCursorWithValue IDBDatabase IDBFactory IDBVersionChangeEvent";

/// Names of the global object that differ from those of a window, or `None` when it has no such name.
pub(crate) fn names(worker: Option<&Inside>, name: &str) -> Option<(&'static [Attr], &'static [Method])> {
    let has = |list: &str| list.split_ascii_whitespace().any(|n| n == name);
    let Some(worker) = worker else { return (!has(INSIDE)).then_some((&[], &[])) };
    let [own, other] = [worker.shared, !worker.shared].map(|s| has(KINDS[s as usize]));
    if own || other {
        return own.then_some((&[], METHODS));
    }
    let own = ATTRS.iter().any(|a| a.0 == name) || METHODS.iter().any(|m| m.0 == name);
    (own || has(COMMON) || has(INSIDE)).then_some((ATTRS, METHODS))
}

/// The host of a worker: an address and the network. It has no document, so all questions about one get an empty answer.
struct Place {
    doc: Document,
    url: Url,
    origin: Rc<str>,
    site: Option<String>,
    secure: bool,
    net: Arc<dyn Net>,
    inbox: Arc<Inbox>,
    /// Requests on their way, so that one given up doesn't come back.
    sent: HashSet<u64>,
}

impl Host for Place {
    fn origin(&self) -> Rc<str> {
        self.origin.clone()
    }
    fn place(&self) -> Option<String> {
        self.site.clone()
    }
    fn secure(&self) -> bool {
        self.secure
    }
    /// The address of the server, which `blob:` hides.
    fn site(&self) -> Url {
        Url::parse(&self.origin).unwrap_or_else(|| self.url.clone())
    }
    fn net(&self, worker: &Url) -> Option<Arc<dyn Net>> {
        Some(self.net.fork(worker))
    }
    fn fetch(&mut self, f: Fetch) {
        let (id, inbox) = (f.id, self.inbox.clone());
        self.sent.insert(id);
        self.net.fetch(f, Box::new(move |r| inbox.put(Mail::Reply(id, r))));
    }
    fn abort(&mut self, id: u64) {
        if self.sent.remove(&id) {
            self.net.abort(id);
        }
    }
    fn socket(&mut self, s: Socket) {
        self.sent.insert(s.id);
        self.net.socket(s);
    }
    fn doc(&self) -> &Document {
        &self.doc
    }
    fn doc_mut(&mut self) -> &mut Document {
        &mut self.doc
    }
    fn url(&self) -> &Url {
        &self.url
    }
    fn base(&self) -> &Url {
        &self.url
    }

    fn changed(&mut self, _: Change) {}
    fn referrer(&self) -> String {
        String::new()
    }
    fn viewport(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
    fn ratio(&self) -> f32 {
        1.0
    }
    fn media(&self, _: &str) -> bool {
        false
    }
    fn scroll(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
    fn scroll_to(&mut self, _: Option<NodeId>, _: (f32, f32)) {}
    fn reveal(&mut self, _: NodeId, _: [Fit; 2]) {}
    fn extent(&mut self) -> (f32, f32) {
        (0.0, 0.0)
    }
    fn metrics(&mut self, _: NodeId) -> Option<Metrics> {
        None
    }
    fn rects(&mut self, _: NodeId) -> Vec<[f32; 4]> {
        vec![]
    }
    fn cuts(&mut self, _: NodeId) -> bool {
        false
    }
    fn node_at(&mut self, _: (f32, f32)) -> Option<NodeId> {
        None
    }
    fn css(&mut self, _: NodeId, _: &str, _: &str) -> Option<String> {
        None
    }
    fn has_box(&mut self, _: NodeId) -> bool {
        false
    }
    fn motion(&self) -> rf_css::motion::Handle {
        Default::default()
    }
    fn flush(&mut self) {}
    fn image(&self, _: NodeId) -> Option<(f32, f32)> {
        None
    }
    fn set_sheet(&mut self, _: NodeId, _: Option<String>) {}
    fn sheet(&self, _: NodeId) -> Option<Option<String>> {
        None
    }
    fn adopt(&mut self, _: NodeId, _: String) {}
    fn state(&self) -> rf_css::State {
        Default::default()
    }
    fn focus(&self) -> Option<NodeId> {
        None
    }
    fn set_focus(&mut self, _: Option<NodeId>) {}
    fn set_value(&mut self, _: NodeId, _: &str) {}
    fn set_checked(&mut self, _: NodeId, _: bool) {}
    fn selection(&self, _: NodeId) -> (usize, usize) {
        (0, 0)
    }
    fn set_selection(&mut self, _: NodeId, _: usize, _: usize) {}
    fn selected(&mut self) -> Option<Option<[(NodeId, usize); 2]>> {
        None
    }
    fn select(&mut self, _: Option<([(NodeId, usize); 2], bool)>) {}
    fn highlight(&mut self, _: Vec<(u64, [(NodeId, usize); 2])>) {}
    fn notes(&mut self) -> Vec<Note> {
        vec![]
    }
    fn want_image(&mut self, _: NodeId) {}
    fn follow(&mut self, _: NodeId) -> Option<Url> {
        None
    }
    fn reset(&mut self, _: NodeId) {}
    fn travel(&mut self, t: Travel) {
        if let Travel::State { url, .. } = t {
            self.url = url;
        }
    }
    fn cookies(&self) -> String {
        String::new()
    }
    fn set_cookie(&mut self, _: &str) {}
    fn tab(&self) -> u64 {
        0
    }
    fn modified(&self) -> Option<String> {
        None
    }
    fn history_len(&self) -> u32 {
        0
    }
    fn styled(&mut self) -> bool {
        true
    }
    fn settled(&mut self) -> bool {
        true
    }
}
