//! Żądania skryptów: pochodzenie, CORS i oddawanie odpowiedzi.

use crate::{
    enter,
    flow::{Flow, Sip, Tap},
    host::{Fetch, Reply},
    scripts,
    worker::{self, Inside},
    world::{R, World, arg_opt, arg_text, world},
};
use rf_js::{Args, Value, Vm};
use rf_net::{Heard, Response, Socket, Url};

/// Kto czeka na odpowiedź.
pub(crate) enum Waiting {
    /// `cors`: another server had to allow the page to read the script.
    Script { id: u64, name: String, cors: bool },
    /// `stay`: the top module of a worker, which has to come from the server it was asked from.
    Module { url: String, ty: String, stay: bool },
    /// Funkcja z pliku JS. `blind` to tryb `no-cors`: odpowiedzi obcego serwera skrypt nie może czytać.
    /// `tap`: the content may come in parts.
    Js { call: Value, blind: bool, tap: Option<Tap> },
    /// The script has the answer without its content, and `ask` waits for a part of that or, with `true`, for the whole.
    Body { tap: Tap, ask: Option<(Value, bool)> },
    /// A line for messages and the function that gets them.
    Line { call: Value, socket: Socket },
    /// Pytanie do obcego serwera, czy wolno wysłać właściwe żądanie.
    Preflight { call: Value, request: Box<Fetch> },
}

impl Waiting {
    pub fn value(&self) -> Option<Value> {
        match self {
            Waiting::Body { ask, .. } => ask.map(|a| a.0),
            Waiting::Js { call, .. } | Waiting::Line { call, .. } | Waiting::Preflight { call, .. } => Some(*call),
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

fn get(vm: &Vm, url: Url, cors: bool, urgent: bool) -> Fetch {
    Fetch { id: world(vm).new_id(), url, method: "GET".into(), headers: vec![], body: vec![], cors, stay: false, urgent, flow: None }
}

/// Skrypt z atrybutu `src`. `cors` oznacza atrybut `crossorigin`.
pub(crate) fn script(vm: &mut Vm, url: Url, id: u64, cors: bool, urgent: bool) {
    let name = url.to_string();
    let f = get(vm, url, cors, urgent);
    send(vm, f, Waiting::Script { id, name, cors });
}

pub(crate) fn module(vm: &mut Vm, u: Url, url: String, ty: String) {
    let mut f = get(vm, u, true, false);
    f.stay = world(vm).worker.get().is_some_and(Inside::takes_top);
    let stay = f.stay;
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

/// Nagłówki, które wolno wysłać obcemu serwerowi bez pytania.
fn simple(name: &str, value: &str) -> bool {
    match &*name.to_ascii_lowercase() {
        "accept" | "accept-language" | "content-language" => value.len() <= 128,
        "content-type" => {
            let m = value.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
            matches!(&*m, "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain")
        }
        "range" => value.starts_with("bytes="),
        _ => false,
    }
}

/// Nagłówki odpowiedzi z obcego serwera widoczne bez jego osobnej zgody.
const EXPOSED: &[&str] = &["cache-control", "content-language", "content-length", "content-type", "expires", "last-modified", "pragma"];

/// `$.fetch(funkcja, adres, metoda, nagłówki, treść, tryb, czy treść może przychodzić częściami)`. Funkcja dostaje
/// `(błąd)` albo `(null, status, adres, nagłówki, bufor, rodzaj, numer dla $.pull)`.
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
    let refuse = |vm: &mut Vm, msg: &str| {
        w.print("error", &format!("fetch {url}: {msg}"));
        let msg = vm.string(msg);
        w.timers.borrow_mut().queue(call, vec![msg]);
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
    let f = Fetch { id, url: u, method, headers, body, cors: !blind, stay: mode == "same-origin", urgent: false, flow };
    let plain = matches!(&*f.method, "GET" | "HEAD" | "POST") && f.headers.iter().all(|(k, v)| simple(k, v));
    if blind && cross && !plain {
        return refuse(vm, "The request is not allowed in \"no-cors\" mode.");
    }
    if cross && !plain {
        let mut names: Vec<String> = f.headers.iter().filter(|(k, v)| !simple(k, v)).map(|h| h.0.to_ascii_lowercase()).collect();
        names.sort();
        names.dedup();
        let mut ask = vec![("Access-Control-Request-Method".to_owned(), f.method.clone())];
        if !names.is_empty() {
            ask.push(("Access-Control-Request-Headers".into(), names.join(",")));
        }
        let q = Fetch { method: "OPTIONS".into(), headers: ask, url: f.url.clone(), body: vec![], flow: None, ..f };
        send(vm, q, Waiting::Preflight { call, request: Box::new(f) });
    } else {
        let tap = f.flow.clone().map(Tap);
        send(vm, f, Waiting::Js { call, blind, tap });
    }
    Ok(Value::num(id as f64))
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

/// Czy serwer zgodził się na metodę i nagłówki właściwego żądania.
fn agreed(r: &Response, f: &Fetch) -> bool {
    let list = |name: &str| -> Vec<String> { r.header(name).unwrap_or_default().split(',').map(|s| s.trim().to_ascii_lowercase()).collect() };
    let (methods, headers) = (list("access-control-allow-methods"), list("access-control-allow-headers"));
    let any = |l: &[String]| l.iter().any(|x| x == "*");
    let method = matches!(&*f.method, "GET" | "HEAD" | "POST") || any(&methods) || methods.contains(&f.method.to_ascii_lowercase());
    let fits = |k: &str| headers.contains(&k.to_ascii_lowercase()) || any(&headers) && !k.eq_ignore_ascii_case("authorization");
    (200..300).contains(&r.status) && method && f.headers.iter().all(|(k, v)| simple(k, v) || fits(k))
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
        Waiting::Preflight { call, request } => match reply {
            Ok(r) if agreed(&r, &request) => {
                let tap = request.flow.clone().map(Tap);
                send(vm, *request, Waiting::Js { call, blind: false, tap });
                Ok(())
            }
            _ => {
                w.print("error", &format!("Access to fetch at '{}' has been blocked by CORS policy: preflight request failed.", request.url));
                answer(vm, call, Err("Failed to fetch".into()), false, None)
            }
        },
        Waiting::Js { call, blind, tap } => {
            // The end can come before the news that it began. A connection that broke after that is still an answer.
            let head = tap.as_ref().and_then(|t| {
                t.finish(reply.is_ok());
                t.head()
            });
            match head {
                Some((r, true)) => answer(vm, call, Ok(r), blind, None),
                Some((r, false)) => {
                    w.waiting.borrow_mut().insert(id, Waiting::Body { tap: tap.unwrap(), ask: None });
                    answer(vm, call, Ok(r), blind, Some(id))
                }
                None => answer(vm, call, reply, blind, None),
            }
        }
        Waiting::Body { tap, ask } => {
            tap.finish(reply.is_ok());
            w.waiting.borrow_mut().insert(id, Waiting::Body { tap, ask });
            serve(vm, id)
        }
        Waiting::Line { .. } => Ok(()),
    }
}

/// An answer began, or more of it came.
pub(crate) fn flowed(vm: &mut Vm, id: u64) -> R<()> {
    let w = world(vm);
    let mut all = w.waiting.borrow_mut();
    let Some(Waiting::Js { call, blind, tap: Some(tap) }) = all.get(&id) else {
        drop(all);
        return serve(vm, id);
    };
    let (call, blind) = (*call, *blind);
    let Some((r, done)) = tap.head() else { return Ok(()) };
    if let Some(Waiting::Js { tap: Some(tap), .. }) = all.remove(&id)
        && !done
    {
        all.insert(id, Waiting::Body { tap, ask: None });
    }
    drop(all);
    answer(vm, call, Ok(r), blind, (!done).then_some(id))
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

/// `$.socket(function, address, protocols)`: opens a line for messages. The function gets `('open', protocol)`,
/// `('message', data)` and at the end `('close', code, reason, clean)`.
pub(crate) fn socket(vm: &mut Vm, a: Args) -> R {
    let (call, url, list) = (a.at(vm, 0), arg_text(vm, &a, 1, "WebSocket")?, a.at(vm, 2));
    let protocols = vm.iterate(list)?.into_iter().map(|v| vm.to_text(v)).collect::<R<Vec<_>>>()?;
    let w = world(vm);
    let id = w.new_id();
    // The first step of such a line is an HTTP request.
    let url = url.strip_prefix("ws").and_then(|rest| Url::parse(&format!("http{rest}")));
    let socket = url.and_then(|u| w.host.borrow_mut().socket(id, u, protocols));
    match socket {
        Some(socket) => _ = w.waiting.borrow_mut().insert(id, Waiting::Line { call, socket }),
        None => {
            let args = vec![vm.string("close"), Value::int(1006), vm.string(""), Value::FALSE];
            w.timers.borrow_mut().queue(call, args);
        }
    }
    Ok(Value::num(id as f64))
}

/// `$.say(id, data)` sends a text or bytes, and `$.say(id, null, code, reason)` closes the line.
pub(crate) fn say(vm: &mut Vm, a: Args) -> R {
    let (id, data, code, reason) = (a.at(vm, 0), a.at(vm, 1), a.at(vm, 2), arg_opt(vm, &a, 3)?);
    let id = vm.to_number(id)? as u64;
    let bytes = data.as_obj().and_then(|o| vm.bytes(o)).map(<[u8]>::to_vec);
    let text = if data.is_null() || bytes.is_some() { None } else { Some(vm.to_text(data)?) };
    let w = world(vm);
    if let Some(Waiting::Line { socket, .. }) = w.waiting.borrow().get(&id) {
        match (bytes, text) {
            (Some(b), _) => socket.binary(b),
            (_, Some(s)) => socket.text(s),
            _ => socket.close(code.as_num().map(|c| c as u16), &reason.unwrap_or_default()),
        }
    }
    Ok(Value::UNDEFINED)
}

pub(crate) fn hear(vm: &mut Vm, id: u64, heard: Heard) -> R<()> {
    let w = world(vm);
    let Some(call) = w.waiting.borrow().get(&id).and_then(Waiting::value) else { return Ok(()) };
    let args = match heard {
        Heard::Open(protocol) => vec![vm.string("open"), vm.string(protocol)],
        Heard::Text(s) => vec![vm.string("message"), vm.string(s)],
        Heard::Binary(b) => vec![vm.string("message"), vm.array_buffer(b).into()],
        Heard::Closed { code, reason, clean } => vec![vm.string("close"), Value::int(code as i32), vm.string(reason), clean.into()],
    };
    let r = enter(vm, |vm| vm.call(call, Value::UNDEFINED, &args).map(drop));
    // The function lives in the table of lines, so the line leaves it only after the last call.
    if vm.to_text(args[0])? == "close" {
        w.waiting.borrow_mut().remove(&id);
    }
    r
}

/// `rest`: the number to ask for the content with, when it isn't in the answer.
fn answer(vm: &mut Vm, call: Value, reply: Reply, blind: bool, rest: Option<u64>) -> R<()> {
    // Liczy się adres po przekierowaniach.
    let cross = reply.as_ref().is_ok_and(|r| is_cross(&world(vm), &r.url));
    let args = match reply {
        Err(e) => {
            world(vm).print("error", &format!("fetch: {e}"));
            vec![vm.string(e)]
        }
        Ok(_) if blind && cross => {
            let (url, headers, body) = (vm.string(""), vm.array(vec![]), vm.array_buffer(vec![]));
            vec![Value::NULL, Value::ZERO, url, headers.into(), body.into(), vm.string("opaque")]
        }
        Ok(r) => {
            let extra = r.header("access-control-expose-headers").unwrap_or_default().to_ascii_lowercase();
            let shown = |k: &str| {
                let k = k.to_ascii_lowercase();
                k != "set-cookie" && k != "set-cookie2" && (!cross || EXPOSED.contains(&&*k) || extra.split(',').any(|e| e.trim() == k || e.trim() == "*"))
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
    fn base64() {
        assert_eq!(super::base64(b"SGVs bG8=").unwrap(), b"Hello");
        assert_eq!(super::base64(b"SGVsbG8").unwrap(), b"Hello");
        assert!(super::base64(b"A").is_none() && super::base64(b"ab=").is_none());
    }
}
