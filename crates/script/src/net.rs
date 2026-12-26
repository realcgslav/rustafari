//! Żądania skryptów: pochodzenie, CORS i oddawanie odpowiedzi.

use crate::{
    Agent, Reader, enter,
    flow::{Flow, Handset, Sip, Tap, Wire},
    host::{Fetch, Reply, Socket, trustworthy},
    scripts,
    worker::{self, Inside, Net},
    world::{R, World, arg_opt, arg_text, world},
};
use rf_js::{Args, Value, Vm};
use rf_net::{Credentials, News, REFUSED, Refer, Redirects, Response, Url, is_simple, listed};
use std::{
    cell::Cell,
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, channel},
    },
    time::{Duration, Instant},
};

/// A request that a script of a page stops for. It has a line of its own, so nothing else that comes to the page can get
/// in between, and dropping it breaks the connection.
pub(crate) struct Line {
    answer: Receiver<Reply>,
    _net: Arc<dyn Net>,
}

/// The longest that one task may wait for such requests altogether. Other browsers wait without end. Chrome once had a limit
/// of 10 s by mistake, and pages with slow servers broke.
const PATIENCE: Duration = Duration::from_secs(30);
/// All tabs run on one thread, so a page that nobody looks at holds up the one being read. It gets this much, and all such
/// pages together no more than this either.
const UNSEEN: Duration = Duration::from_secs(1);
/// What was used comes back this many times slower, which is also the share of the time that hidden pages can take at most.
const SLOWER: u32 = 10;
/// A page that has used all of it gets nothing until it has asked for nothing for so long.
const QUIET: Duration = Duration::from_secs(10);

/// How much of [`UNSEEN`] has been used.
#[derive(Clone, Copy, Default)]
pub(crate) struct Share {
    used: Duration,
    at: Option<Instant>,
}

impl Share {
    /// What still counts as used, when the last `busy` of the time was spent waiting.
    fn used(self, busy: Duration) -> Duration {
        let rested = self.at.map_or(Duration::ZERO, |t| t.elapsed().saturating_sub(busy));
        self.used.saturating_sub(rested / SLOWER)
    }
    fn left(self) -> Duration {
        UNSEEN.saturating_sub(self.used(Duration::ZERO))
    }
    fn take(self, time: Duration) -> Share {
        Share { used: self.used(time) + time, at: Some(Instant::now()) }
    }
}

thread_local! {
    /// What the hidden pages of all tabs have used together.
    static ALL: Cell<Share> = Cell::default();
}

/// Whether a page may stop for a synchronous request now.
fn may_wait(a: &Agent) -> bool {
    if a.reader() != Reader::Elsewhere {
        return true;
    }
    if a.barred.get().is_some_and(|t| t.elapsed() < QUIET) {
        a.barred.set(Some(Instant::now()));
        return false;
    }
    a.barred.set(None);
    !ALL.get().left().is_zero()
}

/// How often the reader is looked after meanwhile.
const LOOK: Duration = Duration::from_millis(8);

/// Kto czeka na odpowiedź.
pub(crate) enum Waiting {
    /// `cors`: another server had to allow the page to read the script.
    Script { id: u64, name: String, cors: bool },
    /// `stay`: the top module of a worker, which has to come from the server it was asked from.
    Module { url: String, ty: String, stay: bool },
    /// Funkcja z pliku JS. `blind` to tryb `no-cors`: odpowiedzi obcego serwera skrypt nie może czytać.
    /// `strict`: cookies may go along, so an asterisk in the consent of a server means nothing.
    /// `tap`: the content may come in parts.
    Js { call: Value, blind: bool, strict: bool, tap: Option<Tap> },
    /// The script has the answer without its content, and `ask` waits for a part of that or, with `true`, for the whole.
    Body { tap: Tap, ask: Option<(Value, bool)> },
    /// A long calculation in the background. The function gets its bytes, or `null` when it can't be done.
    Work(Value),
    /// A WebSocket. The function gets all that happens to it.
    Socket { call: Value, hand: Handset },
}

impl Waiting {
    pub fn value(&self) -> Option<Value> {
        match self {
            Waiting::Body { ask, .. } => ask.map(|a| a.0),
            Waiting::Js { call, .. } | Waiting::Socket { call, .. } | Waiting::Work(call) => Some(*call),
            _ => None,
        }
    }
}

fn send(vm: &mut Vm, f: Fetch, who: Waiting) {
    let w = world(vm);
    w.waiting.borrow_mut().insert(f.id, who);
    if f.url.scheme == "blob" {
        let reply = blob(vm, &f.url).ok_or_else(|| "Failed to fetch".into());
        return w.timers.borrow_mut().reply(f.id, reply);
    }
    w.host.borrow_mut().fetch(f);
}

/// What is under a `blob:` address, as if a server gave it.
pub(crate) fn blob(vm: &mut Vm, url: &Url) -> Option<Response> {
    let args = [vm.string(url.to_string())];
    let data = crate::call_export(vm, "blobData", &args).ok()?.as_obj()?;
    let body = vm.bytes(data)?.into();
    let kind = crate::call_export(vm, "blobType", &args).ok()?;
    Some(Response { url: url.clone(), status: 200, headers: vec![("content-type".into(), vm.to_text(kind).ok()?)], body })
}

fn get(vm: &Vm, url: Url, dest: &'static str, (cors, credentials): (bool, Credentials), urgent: bool) -> Fetch {
    Fetch { id: world(vm).new_id(), url, method: "GET".into(), headers: vec![], body: vec![], cors, own: false, dest, credentials, asks: false, redirects: Redirects::Follow, refer: Refer::default(), urgent, flow: None }
}

/// Skrypt z atrybutu `src`. `consent` is what its attribute `crossorigin` means.
pub(crate) fn script(vm: &mut Vm, url: Url, id: u64, consent: (bool, Credentials), urgent: bool) {
    let (name, cors) = (url.to_string(), consent.0);
    let f = get(vm, url, "script", consent, urgent);
    send(vm, f, Waiting::Script { id, name, cors });
}

pub(crate) fn module(vm: &mut Vm, u: Url, url: String, ty: String, credentials: Credentials, dynamic: bool) {
    let stay = world(vm).worker.get().is_some_and(Inside::takes_top);
    let dest = match &*ty {
        "json" => "json",
        "css" => "style",
        _ if stay || !dynamic && world(vm).worker.get().is_some() => "worker",
        _ => "script",
    };
    let mut f = get(vm, u, dest, (true, credentials), false);
    f.own = stay;
    send(vm, f, Waiting::Module { url, ty, stay });
}

/// Base64 według reguł `atob`: białe znaki się nie liczą, a dopełnienie jest nieobowiązkowe.
pub(crate) fn base64(s: &[u8]) -> Option<Vec<u8>> {
    let mut b: Vec<u8> = s.iter().copied().filter(|c| !matches!(c, b' ' | b'\t' | b'\n' | b'\x0C' | b'\r')).collect();
    if b.len().is_multiple_of(4) {
        for _ in 0..2 {
            if b.last() == Some(&b'=') {
                b.pop();
            }
        }
    }
    if b.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(b.len() * 3 / 4);
    for four in b.chunks(4) {
        let mut v = 0u32;
        for &c in four {
            let d = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            v = v << 6 | d as u32;
        }
        v <<= 6 * (4 - four.len());
        out.extend_from_slice(&v.to_be_bytes()[1..four.len()]);
    }
    Some(out)
}

/// Kodowanie z nagłówka `Content-Type`.
pub(crate) fn charset(kind: &str) -> Option<String> {
    let i = kind.to_ascii_lowercase().find("charset=")? + 8;
    let v = kind[i..].trim_start_matches(['"', '\'']);
    Some(v[..v.find([';', '"', '\'', ' ']).unwrap_or(v.len())].to_owned())
}

pub(crate) fn decode(body: &[u8], charset: Option<&str>) -> String {
    let e = charset.and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes())).unwrap_or(encoding_rs::UTF_8);
    e.decode(body).0.into_owned()
}

// --- fetch ---

/// Nagłówki, które ustawia tylko przeglądarka.
fn forbidden(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("sec-")
        || n.starts_with("proxy-")
        || matches!(
            &*n,
            "accept-charset" | "accept-encoding" | "access-control-request-headers" | "access-control-request-method" | "connection" | "content-length" | "cookie" | "cookie2" | "date" | "dnt" | "expect" | "host" | "keep-alive"
                | "origin" | "referer" | "set-cookie" | "te" | "trailer" | "transfer-encoding" | "upgrade" | "via"
        )
}

/// Nagłówki odpowiedzi z obcego serwera widoczne bez jego osobnej zgody.
const EXPOSED: &[&str] = &["cache-control", "content-language", "content-length", "content-type", "expires", "last-modified", "pragma"];

/// `$.fetch(function, address, method, headers, content, mode, whether the content may come in parts, credentials,
/// what to do with redirects, whether the script is going to stop for it in $.wait, the policy for `Referer`)`. The function gets
/// `(error, whether asking again makes no sense)` albo `(null, status, adres, nagłówki, bufor, rodzaj, numer dla $.pull)`.
pub(crate) fn fetch(vm: &mut Vm, a: Args) -> R {
    let call = a.at(vm, 0);
    let url = arg_text(vm, &a, 1, "fetch")?;
    let method = arg_text(vm, &a, 2, "fetch")?;
    let list = a.at(vm, 3);
    let list = vm.iterate(list)?.into_iter().map(|v| vm.to_text(v)).collect::<R<Vec<_>>>()?;
    let headers: Vec<(String, String)> = list.chunks_exact(2).filter(|p| !forbidden(&p[0])).map(|p| (p[0].clone(), p[1].clone())).collect();
    let body = a.at(vm, 4).as_obj().and_then(|o| vm.bytes(o).map(<[u8]>::to_vec)).unwrap_or_default();
    let mode = arg_opt(vm, &a, 5)?.unwrap_or_default();
    let w = world(vm);
    let id = w.new_id();
    let sync = a.at(vm, 9);
    let sync = vm.truthy(sync);
    let refuse = |vm: &mut Vm, msg: &str| {
        w.print("error", &format!("fetch {url}: {msg}"));
        if sync {
            return Ok(Value::num(id as f64));
        }
        let msg = vm.string(msg);
        w.timers.borrow_mut().queue(call, vec![msg, Value::bool(true)]);
        Ok(Value::num(id as f64))
    };
    let Some(u) = Url::parse(&url) else { return refuse(vm, "Invalid URL") };
    if !u.is_http() && u.scheme != "data" {
        return refuse(vm, "URL scheme is not supported.");
    }
    let cross = is_cross(&w, &u);
    if cross && mode == "same-origin" {
        return refuse(vm, "Request mode is \"same-origin\" but the URL's origin is not same as the request origin.");
    }
    let blind = mode == "no-cors";
    let flows = a.at(vm, 6);
    let flow = vm.truthy(flows).then(|| Flow::new(id, w.inbox()));
    let credentials = match &*arg_opt(vm, &a, 7)?.unwrap_or_default() {
        "omit" => Credentials::Omit,
        "include" => Credentials::Include,
        _ => Credentials::Same,
    };
    let redirects = match arg_opt(vm, &a, 8)?.as_deref() {
        Some("error") => Redirects::Never,
        _ => Redirects::Follow,
    };
    let refer = arg_opt(vm, &a, 10)?.and_then(|p| Refer::read(&p)).unwrap_or_default();
    if blind && cross && !is_simple(&method, &headers) {
        return refuse(vm, "The request is not allowed in \"no-cors\" mode.");
    }
    // What the browser asks for by itself in `EventSource` needs no permission in advance.
    let asks = !blind && mode != "events";
    let tap = flow.clone().map(Tap);
    let f = Fetch { id, url: u, method, headers, body, cors: !blind, own: mode == "same-origin", dest: "empty", credentials, asks, redirects, refer, urgent: false, flow };
    let who = Waiting::Js { call, blind, strict: credentials == Credentials::Include, tap };
    if sync && w.worker.get().is_none() {
        let agent = w.agent.upgrade().expect("the engine runs");
        if !may_wait(&agent) {
            agent.starved.set(true);
            return refuse(vm, "A page that nobody looks at has waited too long for synchronous requests.");
        }
        let from = Url::parse("about:blank").expect("an address");
        let Some(net) = w.host.borrow().net(&from) else { return refuse(vm, "There is no network here.") };
        w.waiting.borrow_mut().insert(id, who);
        let (tell, answer) = channel();
        net.fetch(f, Box::new(move |r| _ = tell.send(r)));
        *agent.line.borrow_mut() = Some(Line { answer, _net: net });
        return Ok(Value::num(id as f64));
    }
    send(vm, f, who);
    Ok(Value::num(id as f64))
}

/// `$.wait(id, limit)`: stops the script until the request with this number is answered, and says whether that took longer
/// than `limit` in milliseconds (0: any time will do).
///
/// There is no loop of events inside. Firefox had one, and handlers of other requests, timers and promises ran in the
/// middle of a script that relied on nothing changing. Here only the browser's own window lives on, as in a long script.
pub(crate) fn wait(vm: &mut Vm, a: Args) -> R {
    let (id, limit) = (a.at(vm, 0), a.at(vm, 1));
    let (id, limit) = (vm.to_number(id)? as u64, vm.to_number(limit)?);
    let limit = (limit >= 1.0).then(|| Duration::from_millis(limit as u64));
    let w = world(vm);
    // It was refused at once.
    if !w.waiting.borrow().contains_key(&id) {
        return Ok(Value::FALSE);
    }
    let reply = if w.worker.get().is_some() {
        worker::wait(&w, id, limit)
    } else {
        let agent = w.agent.upgrade().expect("the engine runs");
        let Some(line) = agent.line.take() else { return Ok(Value::FALSE) };
        let mut last = Instant::now();
        // Counts the time since the last call, and says how much is left. The reader may come and go during one request.
        let mut count = || {
            let time = std::mem::replace(&mut last, Instant::now()).elapsed();
            agent.waited.set(agent.waited.get() + time);
            let left = PATIENCE.saturating_sub(agent.waited.get());
            match agent.reader() {
                Reader::Leaving => None,
                Reader::Here => Some(left),
                Reader::Elsewhere => {
                    agent.share.set(agent.share.get().take(time));
                    ALL.set(ALL.get().take(time));
                    Some(left.min(agent.share.get().left()).min(ALL.get().left()))
                }
            }
        };
        let reply = vm.apart(|| {
            loop {
                let Some(rest) = count() else { return Some(Err("The page is being left".into())) };
                match line.answer.recv_timeout(rest.min(LOOK)) {
                    Ok(r) => return Some(r),
                    Err(RecvTimeoutError::Disconnected) => return Some(Err("Failed to fetch".into())),
                    Err(RecvTimeoutError::Timeout) if rest.is_zero() => return None,
                    Err(RecvTimeoutError::Timeout) => crate::pause(),
                }
            }
        });
        count();
        if reply.is_none() {
            if agent.reader() == Reader::Elsewhere {
                agent.starved.set(true);
                // Another page may have used the patience up, and that is not held against this one.
                if agent.share.get().left() < LOOK {
                    agent.barred.set(Some(Instant::now()));
                }
            }
            w.print("error", "A script waited too long for synchronous requests, and gets no more time");
        }
        reply
    };
    let late = reply.is_none();
    match reply {
        Some(r) => deliver(vm, id, r)?,
        None => _ = w.waiting.borrow_mut().remove(&id),
    }
    Ok(late.into())
}

/// Whether an answer came from the server that was asked for `url`.
pub(crate) fn near(url: &str, r: &Response) -> bool {
    Url::parse(url).is_some_and(|u| u.scheme == r.url.scheme && u.origin() == r.url.origin())
}

/// Czy adres należy do innego serwera niż strona.
pub(crate) fn is_cross(w: &World, u: &Url) -> bool {
    u.scheme != "data" && *u.origin() != *w.host.borrow().origin()
}

/// `$.abort(id)`.
pub(crate) fn abort(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let id = vm.to_number(v)? as u64;
    let w = world(vm);
    if w.waiting.borrow_mut().remove(&id).is_some() {
        w.host.borrow_mut().abort(id);
    }
    Ok(Value::UNDEFINED)
}

pub(crate) fn deliver(vm: &mut Vm, id: u64, reply: Reply) -> R<()> {
    let w = world(vm);
    let Some(who) = w.waiting.borrow_mut().remove(&id) else { return Ok(()) };
    match who {
        Waiting::Script { id, name, cors } => {
            let far = !cors && reply.as_ref().is_ok_and(|r| is_cross(&w, &r.url));
            // Komunikaty błędów mają wskazywać adres z atrybutu, a nie po przekierowaniu.
            let reply = reply.map(|r| Response { url: Url::parse(&name).unwrap_or(r.url), ..r });
            if let Ok(r) = &reply {
                w.mute(r.url.to_string(), far);
            }
            scripts::arrived(vm, id, reply);
            Ok(())
        }
        Waiting::Module { url, ty, stay } => {
            let reply = reply.and_then(|r| if stay && !(near(&url, &r) && worker::good(&r)) { Err("not a script of this server".into()) } else { Ok(r) });
            scripts::module_arrived(vm, url, ty, reply)
        }
        Waiting::Work(call) => {
            let out = reply.map_or(Value::NULL, |r| vm.uint8_array(r.body.to_vec()).into());
            vm.call(call, Value::UNDEFINED, &[out]).map(drop)
        }
        Waiting::Js { call, blind, strict, tap } => {
            // The end can come before the news that it began. A connection that broke after that is still an answer.
            let head = tap.as_ref().and_then(|t| {
                t.finish(reply.is_ok());
                t.head()
            });
            match head {
                Some((r, true)) => answer(vm, call, Ok(r), (blind, strict), None),
                Some((r, false)) => {
                    w.waiting.borrow_mut().insert(id, Waiting::Body { tap: tap.unwrap(), ask: None });
                    answer(vm, call, Ok(r), (blind, strict), Some(id))
                }
                None => answer(vm, call, reply, (blind, strict), None),
            }
        }
        Waiting::Body { tap, ask } => {
            tap.finish(reply.is_ok());
            w.waiting.borrow_mut().insert(id, Waiting::Body { tap, ask });
            serve(vm, id)
        }
        // Only a refusal comes this way.
        Waiting::Socket { call, hand } => {
            let size = hand.0.outbox.size();
            tell(vm, call, News::Closed { code: 1006, reason: String::new(), clean: false }, size)
        }
    }
}

/// An answer began, or more of it came.
pub(crate) fn flowed(vm: &mut Vm, id: u64) -> R<()> {
    let w = world(vm);
    let mut all = w.waiting.borrow_mut();
    if let Some(Waiting::Socket { call, hand }) = all.get(&id) {
        let Some((news, more)) = hand.take() else { return Ok(()) };
        let (call, size) = (*call, hand.0.outbox.size());
        if let News::Closed { .. } = news {
            all.remove(&id);
        } else if more {
            w.timers.borrow_mut().flow(id);
        }
        drop(all);
        return tell(vm, call, news, size);
    }
    let Some(Waiting::Js { call, blind, strict, tap: Some(tap) }) = all.get(&id) else {
        drop(all);
        return serve(vm, id);
    };
    let (call, sight) = (*call, (*blind, *strict));
    let Some((r, done)) = tap.head() else { return Ok(()) };
    if let Some(Waiting::Js { tap: Some(tap), .. }) = all.remove(&id)
        && !done
    {
        all.insert(id, Waiting::Body { tap, ask: None });
    }
    drop(all);
    answer(vm, call, Ok(r), sight, (!done).then_some(id))
}

/// Gives the script the bytes it waits for, if they came.
fn serve(vm: &mut Vm, id: u64) -> R<()> {
    let w = world(vm);
    let mut all = w.waiting.borrow_mut();
    let Some(Waiting::Body { tap, ask }) = all.get_mut(&id) else { return Ok(()) };
    let Some((call, whole)) = *ask else { return Ok(()) };
    let Some(sip) = tap.take(whole) else { return Ok(()) };
    *ask = None;
    if whole || !matches!(sip, Sip::Bytes(_)) {
        all.remove(&id);
    }
    drop(all);
    let part = match sip {
        Sip::Bytes(b) => vm.uint8_array(b).into(),
        Sip::End => Value::NULL,
        Sip::Broken => Value::UNDEFINED,
    };
    enter(vm, |vm| vm.call(call, Value::UNDEFINED, &[part]).map(drop))
}

/// `$.pull(id, function, whole)` asks for bytes of an answer. The function gets them, `null` at the end and `undefined`
/// when the connection broke.
pub(crate) fn pull(vm: &mut Vm, a: Args) -> R {
    let (id, call, whole) = (a.at(vm, 0), a.at(vm, 1), a.at(vm, 2));
    let (id, whole) = (vm.to_number(id)? as u64, vm.truthy(whole));
    let w = world(vm);
    if let Some(Waiting::Body { ask, .. }) = w.waiting.borrow_mut().get_mut(&id) {
        *ask = Some((call, whole));
        w.timers.borrow_mut().flow(id);
    }
    Ok(Value::UNDEFINED)
}

/// Whether a page would open a line that others could listen to, though nobody could listen to the page. One that comes from
/// this computer may still talk to devices nearby, as in other browsers.
fn overheard(secure: bool, site: &Url, to: &Url) -> bool {
    secure && !matches!(&*site.scheme, "http" | "file") && !trustworthy(to)
}

/// `$.socket(function, address, protocols)` opens a WebSocket at an address with the scheme of HTTP and gives its number.
/// `null` means that a secure page asked for a connection that others could listen to. The function gets `(0, protocol)`, then `(1, data)` for every message and at last `(2, code, reason, clean, unsent)`.
pub(crate) fn socket(vm: &mut Vm, a: Args) -> R {
    let (call, url, list) = (a.at(vm, 0), arg_text(vm, &a, 1, "WebSocket")?, a.at(vm, 2));
    let protocols = vm.iterate(list)?.into_iter().map(|v| vm.to_text(v)).collect::<R<Vec<_>>>()?;
    let w = world(vm);
    let url = Url::parse(&url);
    // The host knows who made a page without an address of its own, so `about:blank` and `blob:` can't get around this.
    let (secure, site) = (w.host.borrow().secure(), w.host.borrow().site());
    if url.as_ref().is_some_and(|u| overheard(secure, &site, u)) {
        return Ok(Value::NULL);
    }
    let id = w.new_id();
    let wire = Wire::new(id, w.inbox());
    w.waiting.borrow_mut().insert(id, Waiting::Socket { call, hand: Handset(wire.clone()) });
    match url {
        Some(url) => w.host.borrow_mut().socket(Socket { id, url, protocols, wire }),
        None => w.timers.borrow_mut().reply(id, Err("the address is wrong".into())),
    }
    Ok(Value::num(id as f64))
}

fn tell(vm: &mut Vm, call: Value, news: News, size: usize) -> R<()> {
    let args = match news {
        News::Open { protocol } => vec![Value::int(0), vm.string(protocol)],
        News::Text(s) => vec![Value::int(1), vm.string(s)],
        News::Binary(b) => vec![Value::int(1), vm.array_buffer(b).into()],
        News::Closed { code, reason, clean } => vec![Value::int(2), Value::int(code as i32), vm.string(reason), Value::bool(clean), Value::num(size as f64)],
    };
    enter(vm, |vm| vm.call(call, Value::UNDEFINED, &args).map(drop))
}

fn wire(vm: &mut Vm, a: &Args) -> R<Option<std::sync::Arc<Wire>>> {
    let id = a.at(vm, 0);
    let id = vm.to_number(id)? as u64;
    Ok(match world(vm).waiting.borrow().get(&id) {
        Some(Waiting::Socket { hand, .. }) => Some(hand.0.clone()),
        _ => None,
    })
}

/// `$.socketSend(number, text or bytes)`. Returns `false` when too much waits already.
pub(crate) fn socket_send(vm: &mut Vm, a: Args) -> R {
    let Some(w) = wire(vm, &a)? else { return Ok(Value::bool(true)) };
    let data = a.at(vm, 1);
    let done = match data.as_obj().and_then(|o| vm.bytes(o)) {
        Some(b) => w.outbox.binary(b),
        None => w.outbox.text(&vm.to_text(data)?),
    };
    Ok(Value::bool(done))
}

/// `$.socketClose(number, code, reason)`.
pub(crate) fn socket_close(vm: &mut Vm, a: Args) -> R {
    let (code, reason) = (a.at(vm, 1), arg_text(vm, &a, 2, "close")?);
    let code = if code.is_undefined() { None } else { Some(vm.to_number(code)? as u16) };
    if let Some(w) = wire(vm, &a)? {
        w.outbox.close(code, &reason);
    }
    Ok(Value::UNDEFINED)
}

/// `$.socketSize(number)`: how many bytes have not gone out.
pub(crate) fn socket_size(vm: &mut Vm, a: Args) -> R {
    Ok(Value::num(wire(vm, &a)?.map_or(0, |w| w.outbox.size()) as f64))
}

/// `rest`: the number to ask for the content with, when it isn't in the answer.
fn answer(vm: &mut Vm, call: Value, reply: Reply, (blind, strict): (bool, bool), rest: Option<u64>) -> R<()> {
    // Liczy się adres po przekierowaniach.
    let cross = reply.as_ref().is_ok_and(|r| is_cross(&world(vm), &r.url));
    let args = match reply {
        Err(e) => {
            world(vm).print("error", &format!("fetch: {e}"));
            let last = Value::bool(e == REFUSED);
            vec![vm.string(e), last]
        }
        Ok(_) if blind && cross => {
            let (url, headers, body) = (vm.string(""), vm.array(vec![]), vm.array_buffer(vec![]));
            vec![Value::NULL, Value::ZERO, url, headers.into(), body.into(), vm.string("opaque")]
        }
        Ok(r) => {
            let extra = listed(&r.headers, "access-control-expose-headers").unwrap_or_default();
            let shown = |k: &str| {
                let k = k.to_ascii_lowercase();
                k != "set-cookie" && k != "set-cookie2" && (!cross || EXPOSED.contains(&&*k) || extra.iter().any(|e| e.eq_ignore_ascii_case(&k) || e == "*" && !strict))
            };
            let mut list = Vec::new();
            for (k, v) in r.headers.iter().filter(|h| shown(&h.0)) {
                list.extend([vm.string(k.to_ascii_lowercase()), vm.string(&**v)]);
            }
            let (url, headers, body) = (vm.string(r.url.to_string()), vm.array(list), vm.array_buffer(r.body.to_vec()));
            vec![Value::NULL, Value::int(r.status as i32), url, headers.into(), body.into(), vm.string(if cross { "cors" } else { "basic" }), rest.map_or(Value::UNDEFINED, |id| Value::num(id as f64))]
        }
    };
    enter(vm, |vm| vm.call(call, Value::UNDEFINED, &args).map(drop))
}

#[cfg(test)]
mod tests {
    #[test]
    fn lines_that_others_could_hear() {
        let u = |s: &str| super::Url::parse(s).unwrap();
        for (secure, site, to, bad) in [
            (true, "https://a.pl/", "http://b.pl/", true),
            (true, "https://a.pl/", "https://b.pl/", false),
            (true, "https://a.pl/", "http://localhost:1/", false),
            // This one hides its server.
            (true, "null:1", "http://b.pl/", true),
            (true, "http://localhost:1/", "http://192.168.1.5/", false),
            (true, "file:///a.html", "http://192.168.1.5/", false),
            (false, "http://a.pl/", "http://b.pl/", false),
        ] {
            assert_eq!(super::overheard(secure, &u(site), &u(to)), bad, "{site} {to}");
        }
    }

    #[test]
    fn base64() {
        assert_eq!(super::base64(b"SGVs bG8=").unwrap(), b"Hello");
        assert_eq!(super::base64(b"SGVsbG8").unwrap(), b"Hello");
        assert!(super::base64(b"A").is_none() && super::base64(b"ab=").is_none());
    }
}
