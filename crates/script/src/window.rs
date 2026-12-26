//! Obiekt `window`. Właściwości powstają dopiero, gdy skrypt o nie zapyta, więc strona płaci tylko za to, czego używa.

use crate::{
    canvas, chunks, document, element, events, frames, iface, net, nothing, storage, style, timers, url, windows,
    host::Travel,
    iface::{Attr, Method},
    messages::{self, Mail}, mutate, serialize, worker, zip,
    world::{Job, R, World, arg_text, as_node, dom_err, part, world, wrap, wrap_opt},
};
use rf_dom::{FastMap, NodeId};
use rf_js::{Args, HostClass, ObjId, PropKey, Value, Vm};
use rf_net::Url;
use std::{rc::Rc, sync::Arc};

/// Obiekt w łańcuchu prototypów okna (`WindowProperties`). Odpowiada za nazwy, których okno jeszcze nie ma.
struct Names;

impl HostClass for Names {
    fn exotic(&self) -> bool {
        true
    }
    fn overrides(&self) -> bool {
        true
    }
    fn writable(&self) -> bool {
        true
    }
    fn names_enumerable(&self) -> bool {
        false
    }
    fn get(&self, vm: &mut Vm, _: ObjId, key: PropKey) -> R<Option<Value>> {
        if vm.is_symbol(key) {
            return Ok(None);
        }
        if key.as_index().is_some() {
            return Ok(frames::nested(vm, key));
        }
        let name = vm.key_text(key);
        if make(vm, key, &name)? {
            let g = vm.global();
            return vm.get(g, key).map(Some);
        }
        if let Some(f) = frames::nested(vm, key) {
            return Ok(Some(f));
        }
        let n = document::window_named(&world(vm), &name);
        Ok(n.map(|n| wrap(vm, n)))
    }
}

pub(crate) fn setup(vm: &mut Vm) {
    dress(vm, "Window", "Window");
}

/// Makes the global object one of interface `class`. The object which makes names on demand comes after `base`.
pub(crate) fn dress(vm: &mut Vm, class: &str, base: &str) {
    let (_, proto) = iface::get(vm, iface::index(base));
    let (_, target) = iface::get(vm, iface::index("EventTarget"));
    let names = vm.new_host_object(Rc::new(Names), target, Box::new(()));
    vm.set_prototype(proto, Some(names));
    let g = vm.global();
    let (_, own) = iface::get(vm, iface::index(class));
    vm.set_prototype(g, Some(own));
}

/// Tworzy w oknie właściwość o podanej nazwie, jeśli należy ona do przeglądarki.
fn make(vm: &mut Vm, key: PropKey, name: &str) -> R<bool> {
    let g = vm.global();
    // Raz usunięta przez stronę nie wraca.
    if world(vm).made.borrow().contains(&key) {
        return Ok(false);
    }
    let (attrs, methods) = match worker::names(world(vm).worker.get(), name) {
        Some(own) => own,
        None => return Ok(false),
    };
    if let Some(&(name, get, set)) = attrs.iter().chain(ATTRS).find(|a| a.0 == name) {
        let fixed = FIXED.contains(&name) || name == "self" && world(vm).worker.get().is_some();
        if set.is_some() || fixed {
            vm.add_accessor(g, name, get, set);
        } else {
            let data = [vm.string(name)];
            vm.add_accessor_with(g, name, get, Some(replace), &data);
        }
    } else if let Some(&(name, len, f)) = methods.iter().chain(METHODS).find(|m| m.0 == name) {
        vm.add_method(g, name, len, f);
    } else if let Some(kind) = name.strip_prefix("on").filter(|k| events::is_window_event(k)) {
        events::define(vm, g, kind);
    } else if let Some(i) = iface::find(name) {
        let (ctor, _) = iface::get(vm, i);
        vm.add_value(g, key, ctor.into(), false);
    } else if let Some(alias) = ALIASES.iter().find(|a| a.0 == name) {
        let k = vm.key(alias.1);
        let v = vm.get(g, k)?;
        vm.add_value(g, key, v, false);
    } else if name == "WebAssembly" {
        let answer = |vm: &mut Vm, answer| {
            let f = chunks::export(vm, "moduleBytes")?;
            vm.call(f, Value::UNDEFINED, &[answer])
        };
        let apart = |vm: &mut Vm, work: Job, done| apart(vm, done, move || {
            work();
            Some(vec![])
        });
        let o = vm.web_assembly(rf_js::WasmHost { answer, apart });
        vm.add_value(g, key, o.into(), false);
    } else if chunks::is_global(name) && (!SECURE.contains(&name) || world(vm).host.borrow().secure()) {
        let v = chunks::export(vm, name)?;
        vm.add_value(g, key, v, false);
    } else {
        return Ok(false);
    }
    world(vm).made.borrow_mut().insert(key);
    Ok(true)
}

/// Interfaces which only secure contexts have.
const SECURE: &[&str] = &["Clipboard", "ClipboardItem", "CryptoKey", "Lock", "LockManager", "MediaDevices", "StorageManager", "SubtleCrypto"];

const ALIASES: &[(&str, &str)] = &[("webkitURL", "URL"), ("WebKitMutationObserver", "MutationObserver"), ("SVGPoint", "DOMPoint"), ("SVGMatrix", "DOMMatrix"), ("WebKitCSSMatrix", "DOMMatrix"), ("SVGRect", "DOMRect")];

/// Zapis do właściwości tylko do odczytu zastępuje ją zwykłą, np. `var screen = ...`.
fn replace(vm: &mut Vm, a: Args) -> R {
    let name = vm.captured(a.callee, 0);
    let name = vm.to_text(name)?;
    let g = vm.global();
    vm.define_value(g, &name, a.at(vm, 0), true);
    Ok(Value::UNDEFINED)
}

/// Tych strona nie może podmienić.
const FIXED: &[&str] = &["window", "document", "top", "location"];

fn window(vm: &mut Vm, _: Args) -> R {
    Ok(vm.global().into())
}
fn the_document(vm: &mut Vm, _: Args) -> R {
    Ok(wrap(vm, NodeId::ROOT))
}
fn event(vm: &mut Vm, _: Args) -> R {
    Ok(world(vm).event.get())
}
fn width(vm: &mut Vm, _: Args) -> R {
    Ok(Value::int(world(vm).host.borrow().viewport().0.round() as i32))
}
fn height(vm: &mut Vm, _: Args) -> R {
    Ok(Value::int(world(vm).host.borrow().viewport().1.round() as i32))
}
fn scroll_x(vm: &mut Vm, _: Args) -> R {
    Ok(Value::num(world(vm).host.borrow().scroll().0 as f64))
}
fn scroll_y(vm: &mut Vm, _: Args) -> R {
    Ok(Value::num(world(vm).host.borrow().scroll().1 as f64))
}
fn ratio(vm: &mut Vm, _: Args) -> R {
    Ok(Value::num(world(vm).host.borrow().ratio() as f64))
}
fn zero(_: &mut Vm, _: Args) -> R {
    Ok(Value::ZERO)
}
fn no(_: &mut Vm, _: Args) -> R {
    Ok(false.into())
}
fn secure(vm: &mut Vm, _: Args) -> R {
    Ok(world(vm).host.borrow().secure().into())
}
fn origin(vm: &mut Vm, _: Args) -> R {
    let s = {
        let w = world(vm);
        w.host.borrow().origin()
    };
    Ok(vm.string(frames::shown(&s)))
}
fn local_storage(vm: &mut Vm, _: Args) -> R {
    let g = vm.global().into();
    part(vm, g, "localStorage", |vm| storage::open(vm, false))
}
fn session_storage(vm: &mut Vm, _: Args) -> R {
    let g = vm.global().into();
    part(vm, g, "sessionStorage", |vm| storage::open(vm, true))
}
fn text(vm: &mut Vm, name: &str, set: Option<Value>) -> R {
    let g: Value = vm.global().into();
    let empty = vm.string("");
    let old = part(vm, g, name, |_| Ok(empty))?;
    if let Some(v) = set {
        let v = Value::str(vm.to_str(v)?);
        let parts = vm.hidden(vm.global(), world(vm).keys.parts).as_obj().unwrap();
        let k = vm.key(name);
        vm.put_own(parts, k, v);
    }
    Ok(old)
}
fn name(vm: &mut Vm, _: Args) -> R {
    if let Some(s) = frames::name(vm) {
        return Ok(vm.string(s));
    }
    text(vm, "name", None)
}
fn set_name(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let s = vm.to_text(v)?;
    if frames::rename(vm, &s) { Ok(Value::UNDEFINED) } else { text(vm, "name", Some(v)).map(|_| Value::UNDEFINED) }
}
fn status(vm: &mut Vm, _: Args) -> R {
    text(vm, "status", None)
}
fn set_status(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    text(vm, "status", Some(v)).map(|_| Value::UNDEFINED)
}
fn location(vm: &mut Vm, _: Args) -> R {
    chunks::export(vm, "location")
}

const ATTRS: &[Attr] = &[
    ("window", window, None), ("self", window, None), ("frames", window, None), ("top", frames::top, None), ("parent", frames::parent, None), ("document", the_document, None), ("location", location, Some(frames::set_location)),
    ("event", event, None), ("innerWidth", width, None), ("innerHeight", height, None), ("outerWidth", width, None), ("outerHeight", height, None), ("scrollX", scroll_x, None), ("scrollY", scroll_y, None),
    ("pageXOffset", scroll_x, None), ("pageYOffset", scroll_y, None), ("screenX", zero, None), ("screenY", zero, None), ("screenLeft", zero, None), ("screenTop", zero, None), ("devicePixelRatio", ratio, None),
    ("length", frames::length, None), ("closed", frames::closed, None), ("opener", windows::opener, Some(forget_opener)), ("frameElement", frames::frame_element, None), ("isSecureContext", secure, None), ("crossOriginIsolated", no, None), ("origin", origin, None),
    ("localStorage", local_storage, None), ("sessionStorage", session_storage, None), ("name", name, Some(set_name)), ("status", status, Some(set_status)),
];

fn microtask(vm: &mut Vm, a: Args) -> R {
    let f = a.at(vm, 0);
    if !vm.is_function(f) {
        return Err(vm.type_error("Failed to execute 'queueMicrotask' on 'Window': parameter 1 is not of type 'Function'."));
    }
    vm.queue_microtask(f, &[]);
    Ok(Value::UNDEFINED)
}
fn scroll_to(vm: &mut Vm, a: Args) -> R {
    let t = element::target(vm, &a)?;
    let w = world(vm);
    let from = w.host.borrow().scroll();
    w.host.borrow_mut().scroll_to(None, (t[0].unwrap_or(from.0), t[1].unwrap_or(from.1)));
    Ok(Value::UNDEFINED)
}
fn scroll_by(vm: &mut Vm, a: Args) -> R {
    let t = element::target(vm, &a)?;
    let w = world(vm);
    let from = w.host.borrow().scroll();
    w.host.borrow_mut().scroll_to(None, (from.0 + t[0].unwrap_or(0.0), from.1 + t[1].unwrap_or(0.0)));
    Ok(Value::UNDEFINED)
}
/// Asks the reader. Only for the site that the address bar names: a dialog of an advert would speak in the page's name.
fn ask(vm: &mut Vm, a: Args, kind: &str, q: crate::Question) -> Result<Option<String>, rf_js::Throw> {
    let v = a.at(vm, 0);
    let s = if v.is_undefined() { String::new() } else { vm.to_text(v)?.replace("\r\n", "\n") };
    let w = world(vm);
    w.print(kind, &s);
    let Some(ask) = crate::ASK.get() else { return Ok(None) };
    let mine = w.host.borrow().origin();
    let Some(frame) = w.host.borrow().frame() else { return Ok(None) };
    let outer = std::iter::successors(frame.parent(), |f| f.parent()).all(|f| f.page().borrow().origin() == mine);
    if !outer {
        return Ok(None);
    }
    // A page that has never been laid out has nothing to show behind the question.
    w.host.borrow_mut().node_at((0.0, 0.0));
    Ok(vm.apart(|| ask(&s, &q)))
}
fn alert(vm: &mut Vm, a: Args) -> R {
    ask(vm, a, "alert", crate::Question::Tell).map(|_| Value::UNDEFINED)
}
fn confirm(vm: &mut Vm, a: Args) -> R {
    ask(vm, a, "confirm", crate::Question::Sure).map(|s| s.is_some().into())
}
fn prompt(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 1);
    let first = if v.is_undefined() { String::new() } else { vm.to_text(v)? };
    Ok(match ask(vm, a, "prompt", crate::Question::Text(first))? {
        Some(s) => vm.string(&*s),
        None => Value::NULL,
    })
}
/// Nowe okno tylko w odpowiedzi na działanie użytkownika, inaczej strona zasypałaby go kartami.
fn open(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let s = if v.is_undefined() { String::new() } else { vm.to_text(v)? };
    let target = a.at(vm, 1);
    let target = if target.is_undefined() { String::new() } else { vm.to_text(target)? };
    // Without a tie to the new window the page gets nothing that it could hold on to.
    let features = a.at(vm, 2);
    let features = if features.is_undefined() { String::new() } else { vm.to_text(features)?.to_ascii_lowercase() };
    let on = |name: &str| features.split([',', ' ']).any(|f| f.split_once('=').map_or(f == name, |(k, v)| k == name && !matches!(v, "0" | "no" | "false")));
    let apart = on("noopener") || on("noreferrer");
    let w = world(vm);
    let u = w.host.borrow().base().join(&s).filter(|_| !s.is_empty());
    let mine = w.host.borrow().frame();
    if let Some(f) = mine.filter(|_| !target.is_empty() && target != "_blank").and_then(|f| crate::find_frame(f, &target)) {
        if let Some(u) = u {
            f.go(u, false, &w.host);
        }
        return if apart { Ok(Value::NULL) } else { Ok(frames::window_of(vm, &f)) };
    }
    if !apart {
        return windows::open(vm, &target, u);
    }
    if let Some(u) = u.filter(|u| u.is_http() && w.host.borrow().active(false)) {
        w.host.borrow_mut().travel(Travel::Open(u, on("noreferrer")));
    }
    Ok(Value::NULL)
}
fn forget_opener(vm: &mut Vm, a: Args) -> R {
    if a.at(vm, 0).is_null() { windows::part_ways(vm) } else { Ok(Value::UNDEFINED) }
}
/// `$.active(ever)`: whether the user has just, or ever, done something on the page.
fn active(vm: &mut Vm, a: Args) -> R {
    let ever = a.at(vm, 0);
    let ever = vm.truthy(ever);
    let yes = world(vm).host.borrow().active(ever);
    Ok(yes.into())
}
/// `$.mayCopy()`: whether the policies let the page write to the clipboard.
fn may_copy(vm: &mut Vm, _: Args) -> R {
    Ok(world(vm).host.borrow().may_copy().into())
}
/// `$.copy(text)`: writes to the clipboard, if the policies allow it and the user has just done something.
fn copy(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "copy")?;
    let w = world(vm);
    let yes = w.host.borrow().may_copy() && w.host.borrow().active(false);
    if yes {
        w.host.borrow_mut().travel(Travel::Copy(s));
    }
    Ok(yes.into())
}
fn stop(_: &mut Vm, _: Args) -> R {
    Ok(Value::UNDEFINED)
}

const METHODS: &[Method] = &[
    ("setTimeout", 1, timers::set_timeout), ("setInterval", 1, timers::set_interval), ("clearTimeout", 0, timers::clear), ("clearInterval", 0, timers::clear), ("requestAnimationFrame", 1, timers::request_frame),
    ("cancelAnimationFrame", 1, timers::cancel_frame), ("webkitRequestAnimationFrame", 1, timers::request_frame), ("webkitCancelAnimationFrame", 1, timers::cancel_frame), ("queueMicrotask", 1, microtask),
    ("getComputedStyle", 1, style::get_computed), ("scroll", 0, scroll_to), ("scrollTo", 0, scroll_to), ("scrollBy", 0, scroll_by), ("alert", 0, alert), ("confirm", 0, confirm), ("prompt", 0, prompt), ("open", 0, open),
    ("close", 0, windows::close), ("stop", 0, stop), ("focus", 0, frames::focus), ("blur", 0, stop), ("print", 0, stop), ("moveTo", 0, stop), ("moveBy", 0, stop), ("resizeTo", 0, stop), ("resizeBy", 0, stop),
    ("postMessage", 1, messages::post_message), ("structuredClone", 1, messages::structured_clone), ("getSelection", 0, document::get_selection), ("atob", 1, atob), ("btoa", 1, btoa), ("captureEvents", 0, nothing), ("releaseEvents", 0, nothing),
];

fn atob(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "atob' on 'Window")?;
    match net::base64(s.as_bytes()) {
        Some(b) => Ok(vm.string(rf_js::JsStr::latin1(&b))),
        None => Err(dom_err(vm, "InvalidCharacterError", "Failed to execute 'atob' on 'Window': The string to be decoded is not correctly encoded.")),
    }
}
fn btoa(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "btoa' on 'Window")?;
    let Some(b) = s.chars().map(|c| u8::try_from(c as u32).ok()).collect::<Option<Vec<u8>>>() else {
        return Err(dom_err(vm, "InvalidCharacterError", "Failed to execute 'btoa' on 'Window': The string to be encoded contains characters outside of the Latin1 range."));
    };
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i > c.len() { '=' } else { ABC[(v >> (18 - 6 * i)) as usize & 63] as char });
        }
    }
    Ok(vm.string(out))
}

// --- Funkcje dla plików JS ---

/// `$.fire(target, interface, type, fields, bubbles, cancelable, composed)`.
fn fire(vm: &mut Vm, a: Args) -> R {
    let target = a.at(vm, 0);
    let (iface, kind) = (arg_text(vm, &a, 1, "fire")?, arg_text(vm, &a, 2, "fire")?);
    if !events::wanted(vm, &kind) {
        return Ok(true.into());
    }
    let flags = [4, 5, 6].map(|i| a.at(vm, i)).map(|v| vm.truthy(v)).into();
    let e = events::make(vm, &iface, &kind, flags, &[]);
    if let Some(o) = a.at(vm, 3).as_obj() {
        for k in vm.own_keys(o)? {
            let v = vm.get(o, k)?;
            let name = vm.key_text(k);
            events::put(vm, e, &name, v);
        }
    }
    events::dispatch(vm, target, e).map(Value::from)
}
/// `$.handlers(prototyp, "load error")` dodaje właściwości `onload`, `onerror`.
fn handlers(vm: &mut Vm, a: Args) -> R {
    let names = arg_text(vm, &a, 1, "handlers")?;
    events::define(vm, a.at(vm, 0).as_obj().unwrap(), &names);
    Ok(Value::UNDEFINED)
}
/// `$.nest(object, around)`: events that bubble go from the first to the second.
fn nest(vm: &mut Vm, a: Args) -> R {
    let key = world(vm).keys.outside;
    vm.set_hidden(a.at(vm, 0).as_obj().unwrap(), key, a.at(vm, 1));
    Ok(Value::UNDEFINED)
}
/// `$.brand(klasa, ...)`: metody klas stają się wyliczalne, a obiekty dostają nazwę, jak w interfejsach WebIDL.
fn brand(vm: &mut Vm, a: Args) -> R {
    for c in a.rest(vm, 0) {
        let c = c.as_obj().unwrap();
        let (proto, name) = (world(vm).keys.prototype, vm.key("name"));
        let (p, name) = (vm.get(c, proto)?.as_obj().unwrap(), vm.get(c, name)?);
        vm.make_enumerable(p)?;
        let tag = vm.well_known("toStringTag");
        vm.add_value(p, tag, name, false);
    }
    Ok(Value::UNDEFINED)
}
/// `$.attributes(class, "a b")`: read-only attributes on the prototype, where pages look for them to learn what a browser has.
/// The values lie in hidden fields of the object, so they cost no more than ordinary ones. Gives a function that writes them, in
/// the same order: `keep(object, a, b)`.
fn attributes(vm: &mut Vm, a: Args) -> R {
    let (proto, names) = (world(vm).keys.prototype, arg_text(vm, &a, 1, "attributes")?);
    let proto = vm.get(a.at(vm, 0).as_obj().unwrap(), proto)?.as_obj().unwrap();
    let keys: Vec<_> = names.split_ascii_whitespace().map(|n| (n.to_owned(), attribute(vm, n))).collect();
    for (name, key) in keys.clone() {
        let get = move |vm: &mut Vm, a: Args| match a.this.as_obj().map(|o| vm.hidden(o, key)) {
            Some(v) if !v.is_undefined() => Ok(v),
            _ => Err(vm.type_error("Illegal invocation")),
        };
        vm.define_accessor(proto, &name, get, None);
    }
    let keep = move |vm: &mut Vm, a: Args| {
        let o = a.at(vm, 0).as_obj().unwrap();
        for (i, k) in keys.iter().enumerate() {
            let v = a.at(vm, i + 1);
            vm.set_hidden(o, k.1, v);
        }
        Ok(Value::UNDEFINED)
    };
    Ok(vm.function("", 0, keep).into())
}
/// The hidden field of an attribute from [`attributes`].
pub(crate) fn attribute(vm: &mut Vm, name: &str) -> PropKey {
    vm.private_key(&format!("@{name}"))
}
fn report(vm: &mut Vm, a: Args) -> R {
    let e = a.at(vm, 0);
    events::report(vm, rf_js::Throw::new(e))?;
    Ok(Value::UNDEFINED)
}
fn print(vm: &mut Vm, a: Args) -> R {
    let (level, s) = (arg_text(vm, &a, 0, "print")?, arg_text(vm, &a, 1, "print")?);
    world(vm).print(&level, &s);
    Ok(Value::UNDEFINED)
}
fn now(vm: &mut Vm, _: Args) -> R {
    Ok(Value::num(world(vm).now()))
}
fn stages(vm: &mut Vm, _: Args) -> R {
    let all = world(vm).stages.get().map(Value::num);
    Ok(vm.array(all.to_vec()).into())
}
/// `$.selected()`: the ends of what the user selected, an empty list when they cleared it, and nothing when it hasn't changed.
fn selected(vm: &mut Vm, _: Args) -> R {
    let Some(now) = world(vm).host.borrow_mut().selected() else { return Ok(Value::UNDEFINED) };
    let mut out = vec![];
    for (n, i) in now.into_iter().flatten() {
        out.extend([wrap(vm, n), Value::num(i as f64)]);
    }
    Ok(vm.array(out).into())
}
/// `$.edits()`: a number that changes with every change of the document.
fn edits(vm: &mut Vm, _: Args) -> R {
    Ok(Value::num(world(vm).doc(|d| d.version) as f64))
}
/// `$.selectedText()`: with lines as they are shown. `undefined` when the page shows nothing.
fn selected_text(vm: &mut Vm, _: Args) -> R {
    let text = world(vm).host.borrow_mut().selected_text();
    Ok(text.map_or(Value::UNDEFINED, |t| vm.string(t)))
}
/// `$.select(start, offset, end, offset, backwards)`, or nothing to clear the selection.
fn select(vm: &mut Vm, a: Args) -> R {
    let v: [Value; 5] = std::array::from_fn(|i| a.at(vm, i));
    let (from, to) = (as_node(vm, v[0]), as_node(vm, v[2]));
    let range = match (from, to) {
        (Some(from), Some(to)) => Some(([(from, vm.to_int32(v[1])? as usize), (to, vm.to_int32(v[3])? as usize)], vm.truthy(v[4]))),
        _ => None,
    };
    world(vm).host.borrow_mut().select(range);
    Ok(Value::UNDEFINED)
}
/// `$.caretBox(node, offset)`: `[x, y, height]` of the caret in this place, in the window, or `null`.
fn caret_box(vm: &mut Vm, a: Args) -> R {
    let (n, i) = (a.at(vm, 0), a.at(vm, 1));
    let i = vm.to_int32(i)? as usize;
    let found = as_node(vm, n).and_then(|n| world(vm).host.borrow_mut().caret_box((n, i)));
    Ok(match found {
        Some(b) => vm.array(b.map(|v| Value::num(v as f64)).to_vec()).into(),
        None => Value::NULL,
    })
}
/// `$.placeAt(element, x, y)`: the place `[node, offset]` nearest to a point of the window, in the element or under the point.
fn place_at(vm: &mut Vm, a: Args) -> R {
    let (inside, x, y) = (a.at(vm, 0), a.at(vm, 1), a.at(vm, 2));
    let (inside, at) = (as_node(vm, inside), (vm.to_number(x)? as f32, vm.to_number(y)? as f32));
    let found = world(vm).host.borrow_mut().place_at(at, inside);
    Ok(match found {
        Some((n, i)) => {
            let n = wrap(vm, n);
            vm.array(vec![n, Value::num(i as f64)]).into()
        }
        None => Value::NULL,
    })
}
/// `$.rangeBoxes(start, offset, end, offset)`: `[x, y, width, height]` of every piece of text between two places.
fn range_boxes(vm: &mut Vm, a: Args) -> R {
    let v: [Value; 4] = std::array::from_fn(|i| a.at(vm, i));
    let (Some(from), Some(to)) = (as_node(vm, v[0]), as_node(vm, v[2])) else { return Ok(vm.array(vec![]).into()) };
    let ends = [(from, vm.to_int32(v[1])? as usize), (to, vm.to_int32(v[3])? as usize)];
    let all = world(vm).host.borrow_mut().range_boxes(ends);
    let all = all.into_iter().map(|b| vm.array(b.map(|v| Value::num(v as f64)).to_vec()).into()).collect();
    Ok(vm.array(all).into())
}
/// `$.highlight(name, start, offset, end, offset, ...)`: all ranges at once.
fn highlight(vm: &mut Vm, a: Args) -> R {
    let mut out = vec![];
    for i in (0..a.len()).step_by(5) {
        let name = arg_text(vm, &a, i, "highlight")?;
        let ends = [i + 1, i + 3].map(|k| (as_node(vm, a.at(vm, k)), a.at(vm, k + 1)));
        let [(Some(from), x), (Some(to), y)] = ends else { continue };
        out.push((rf_css::highlight(&name), [(from, vm.to_int32(x)? as usize), (to, vm.to_int32(y)? as usize)]));
    }
    world(vm).host.borrow_mut().highlight(out);
    Ok(Value::UNDEFINED)
}
fn start(vm: &mut Vm, _: Args) -> R {
    Ok(Value::num(world(vm).wall))
}
/// `$.go(adres, zastąp)` rozpoczyna przejście na inną stronę.
fn go(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "go")?;
    let replace = a.at(vm, 1);
    let replace = vm.truthy(replace);
    if let Some(code) = s.get(..11).filter(|p| p.eq_ignore_ascii_case("javascript:")).map(|_| s[11..].to_owned()) {
        let code = vm.string(code);
        let f = vm.native_fn("", 1, |vm, a| {
            let c = arg_text(vm, &a, 0, "go")?;
            crate::scripts::run_url(vm, &c)?;
            Ok(Value::UNDEFINED)
        });
        world(vm).timers.borrow_mut().queue(f.into(), vec![code]);
    } else if let Some(url) = rf_net::Url::parse(&s).filter(|u| match &*u.scheme {
        "http" | "https" => true,
        "file" => world(vm).host.borrow().url().scheme == "file",
        "data" | "about" | "blob" => frames::embedded(&world(vm)),
        _ => false,
    }) {
        if url.scheme == "blob" {
            return frames::go_blob(vm, url).map(|_| Value::UNDEFINED);
        }
        if frames::sent(vm, &url, replace)? {
            return Ok(Value::UNDEFINED);
        }
        world(vm).host.borrow_mut().travel(Travel::Go { url, replace });
    }
    Ok(Value::UNDEFINED)
}
fn reload(vm: &mut Vm, _: Args) -> R {
    world(vm).host.borrow_mut().travel(Travel::Reload);
    Ok(Value::UNDEFINED)
}
fn step(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let n = vm.to_int32(v)?;
    world(vm).host.borrow_mut().travel(Travel::Step(n));
    Ok(Value::UNDEFINED)
}
/// `$.state(adres, zastąp, przewiń)`: nowy adres bez wczytywania strony.
fn state(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "state")?;
    let (replace, scroll) = (a.at(vm, 1), a.at(vm, 2));
    let (replace, scroll) = (vm.truthy(replace), vm.truthy(scroll));
    if let Some(url) = rf_net::Url::parse(&s) {
        world(vm).host.borrow_mut().travel(Travel::State { url, replace, scroll });
    }
    Ok(Value::UNDEFINED)
}
fn history_length(vm: &mut Vm, _: Args) -> R {
    Ok(Value::int(world(vm).host.borrow().history_len() as i32))
}
fn page_url(vm: &mut Vm, _: Args) -> R {
    let s = world(vm).host.borrow().url().to_string();
    // What a link asks the browser to find on the page is not for the page.
    let s = s.split_once(":~:").filter(|p| p.0.contains('#')).map_or(&*s, |p| p.0.strip_suffix('#').unwrap_or(p.0)).to_owned();
    Ok(vm.string(s))
}
fn base_url(vm: &mut Vm, _: Args) -> R {
    let s = world(vm).host.borrow().base().to_string();
    Ok(vm.string(s))
}
fn agent(vm: &mut Vm, _: Args) -> R {
    let s = rf_net::agent(&world(vm).host.borrow().url().host);
    Ok(vm.string(s))
}
/// `$.random(n)`: that many random bytes. `$.random(view)`: fills the view with them.
fn random(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    if let Some(b) = v.as_obj().and_then(|o| vm.bytes_mut(o)) {
        rf_net::random(b);
        return Ok(v);
    }
    let mut b = vec![0; vm.to_int32(v)?.clamp(0, 65536) as usize];
    rf_net::random(&mut b);
    Ok(vm.uint8_array(b).into())
}
/// `$.crypt(operation, name, ...)`: `rf_net::crypto`. The answer is bytes, a verdict, or `null` when it can't be done.
fn crypt(vm: &mut Vm, a: Args) -> R {
    use rf_net::crypto as c;
    let (op, name) = (a.at(vm, 0), a.at(vm, 1));
    let (op, name) = (vm.to_text(op)?, vm.to_text(name)?);
    let rest = a.rest(vm, 2);
    let nums: Vec<usize> = rest.iter().filter_map(|v| v.as_num()).map(|n| n as usize).collect();
    let b: Vec<&[u8]> = rest.iter().filter_map(|v| v.as_obj().and_then(|o| vm.bytes(o))).collect();
    let out = match (op.as_str(), &b[..], &nums[..]) {
        ("sha", [d], _) => c::sha(&name, d),
        ("hmac", [k, d], _) => c::hmac(&name, k, d),
        ("hkdf", [k, salt, info], [len]) => c::hkdf(&name, k, salt, info, *len),
        ("pbkdf2", [k, salt], [rounds, len]) => c::pbkdf2(&name, k, salt, *rounds as u32, *len),
        ("seal", [k, iv, extra, d], _) => c::seal(k, iv, extra, d),
        ("unseal", [k, iv, extra, d], _) => c::unseal(k, iv, extra, d),
        ("ecNew", ..) => c::ec_new(&name),
        ("ecSign", [k, d], _) => c::ec_sign(&name, k, d),
        ("rsaSign", [k, d], _) => c::rsa_sign(&name, k, d),
        ("hmacCheck", [k, d, s], _) => return Ok(c::hmac_check(&name, k, d, s).into()),
        ("ecCheck", [k, d, s], _) => return Ok(c::ec_check(&name, k, d, s).into()),
        ("rsaCheck", [n, e, d, s], _) => return Ok(c::rsa_check(&name, n, e, d, s).into()),
        _ => None,
    };
    Ok(out.map_or(Value::NULL, |b| vm.uint8_array(b).into()))
}
/// `$.later(operation, name, key, data, rounds, length, done)`: `pbkdf2`, which can take seconds, and `rsaSign`, away from the thread of the page.
/// All of them wait for one thread, so a page can't take the whole processor.
fn later(vm: &mut Vm, a: Args) -> R {
    let v: [Value; 7] = std::array::from_fn(|i| a.at(vm, i));
    let (sign, name) = (vm.to_text(v[0])? == "rsaSign", vm.to_text(v[1])?);
    let bytes = |vm: &Vm, v: Value| v.as_obj().and_then(|o| vm.bytes(o)).map(<[u8]>::to_vec).unwrap_or_default();
    let (key, data) = (bytes(vm, v[2]), bytes(vm, v[3]));
    // The script has checked the range.
    let (rounds, length) = (vm.to_number(v[4])? as u32, (vm.to_number(v[5])? as usize).min(1 << 20));
    apart(vm, v[6], move || if sign { rf_net::crypto::rsa_sign(&name, &key, &data) } else { rf_net::crypto::pbkdf2(&name, &key, &data, rounds, length) });
    Ok(Value::UNDEFINED)
}
/// Does work away from the thread of the page, and then calls `done` with the bytes it gave.
fn apart(vm: &mut Vm, done: Value, work: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) {
    let w = world(vm);
    let id = w.new_id();
    w.waiting.borrow_mut().insert(id, net::Waiting::Work(done));
    let inbox = Arc::downgrade(&w.inbox());
    let bench = w.bench.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        // Without a thread the jobs are lost with the receiver, and are done right here.
        _ = std::thread::Builder::new().name("bench".into()).spawn(move || rx.into_iter().for_each(|j| j()));
        tx
    });
    let job: Job = Box::new(move || {
        // The page may be gone by now.
        if inbox.strong_count() == 0 {
            return;
        }
        let out = work();
        if let Some(inbox) = inbox.upgrade() {
            let reply = out.map(|b| rf_net::Response { url: Url::parse("about:blank").unwrap(), status: 200, headers: vec![], body: b.into() });
            inbox.put(Mail::Reply(id, reply.ok_or_else(String::new)));
        }
    });
    if let Err(lost) = bench.send(job) {
        lost.0();
    }
}
/// `$.files(pole)`: numer, nazwa, typ, rozmiar i czas zmiany każdego wybranego pliku, jeden za drugim.
fn files(vm: &mut Vm, a: Args) -> R {
    let w = world(vm);
    let list = as_node(vm, a.at(vm, 0)).map(|n| w.doc(|d| d.files(n).to_vec())).unwrap_or_default();
    let mut out = Vec::new();
    for f in list {
        out.extend([Value::num(f.id as f64), vm.string(f.name.as_str()), vm.string(f.kind), Value::num(f.size as f64), Value::num(f.modified as f64)]);
        w.files.borrow_mut().insert(f.id, f);
    }
    Ok(vm.array(out).into())
}
/// `$.slice(numer pliku, od, do)`: bajty albo `null`, gdy pliku nie da się już przeczytać albo zmienił się od wyboru.
fn slice(vm: &mut Vm, a: Args) -> R {
    let mut n = [0.0; 3];
    for (i, n) in n.iter_mut().enumerate() {
        let v = a.at(vm, i);
        *n = vm.to_number(v)?;
    }
    let file = world(vm).files.borrow().get(&(n[0] as u64)).cloned();
    let read = |f: rf_dom::Picked| -> std::io::Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::fs::File::open(&f.path)?;
        if file.metadata()?.len() != f.size {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        file.seek(SeekFrom::Start(n[1] as u64))?;
        let mut out = vec![0; (n[2] - n[1]).clamp(0.0, f.size as f64) as usize];
        file.read_exact(&mut out)?;
        Ok(out)
    };
    Ok(match file.map(read) {
        Some(Ok(b)) => vm.uint8_array(b).into(),
        _ => Value::NULL,
    })
}
/// `$.encode(napis)`: bajty UTF-8.
fn encode(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let s = vm.to_text(v)?;
    Ok(vm.uint8_array(s.into_bytes()).into())
}
/// `$.decode(bajty, kodowanie, błąd przy złych, zostaw BOM)` albo `null`, gdy tekst jest zły.
fn decode(vm: &mut Vm, a: Args) -> R {
    let label = arg_text(vm, &a, 1, "decode")?;
    let (fatal, keep) = (a.at(vm, 2), a.at(vm, 3));
    let (fatal, keep) = (vm.truthy(fatal), vm.truthy(keep));
    let e = encoding_rs::Encoding::for_label(label.as_bytes()).unwrap_or(encoding_rs::UTF_8);
    let (text, bad) = {
        let b = a.at(vm, 0).as_obj().and_then(|o| vm.bytes(o)).unwrap_or_default();
        let (t, bad) = if keep { e.decode_without_bom_handling(b) } else { e.decode_with_bom_removal(b) };
        (t.into_owned(), bad)
    };
    Ok(if bad && fatal { Value::NULL } else { vm.string(text) })
}
/// Nazwa kodowania albo `null`.
fn encoding(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "encoding")?;
    let e = encoding_rs::Encoding::for_label(s.trim().as_bytes()).map(|e| e.name().to_ascii_lowercase());
    Ok(crate::world::opt_text(vm, e))
}
fn is_node(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    Ok(frames::is_node(vm, v).into())
}
/// `$.overlaps(size, observers)`: how much of their targets the observers see. An observer comes as its root (`null`
/// for the window), four margins with a flag for percents, limits, targets and by the same index the numbers of limits
/// crossed so far. The answer for each of them is the rectangle of the root and those targets that crossed a limit now:
/// `[index, limits crossed, ratio, box, what is seen of it]`.
fn overlaps(vm: &mut Vm, a: Args) -> R {
    crate::save_sheets(vm)?;
    // The lists are read without the iterator of arrays, which a page may replace.
    let (size, observers) = (numbers(vm, a.at(vm, 0)), a.at(vm, 1));
    let &[width, height] = &size[..] else { return Ok(Value::NULL) };
    let w = world(vm);
    let mut cuts = Cuts::default();
    let mut out = Vec::new();
    for o in vm.elements(observers).to_vec() {
        let &[root, margins, limits, targets, levels] = vm.elements(o) else { continue };
        let (margins, limits, levels) = (numbers(vm, margins), numbers(vm, limits), numbers(vm, levels));
        let targets = vm.elements(targets).to_vec();
        if margins.len() != 8 {
            continue;
        }
        let page = root.is_null();
        let root = as_node(vm, root);
        let base = match root {
            None if page => [0.0, 0.0, width, height],
            root => root.and_then(|n| outline(&w, n)).unwrap_or_default(),
        };
        let m = |i: usize, size: f64| if margins[2 * i + 1] != 0.0 { margins[2 * i] * size / 100.0 } else { margins[2 * i] };
        let (left, top) = (base[0] - m(3, base[2]), base[1] - m(0, base[3]));
        let view = [left, top, base[0] + base[2] + m(1, base[2]), base[1] + base[3] + m(2, base[3])];
        let mut found = vec![list(vm, sized(view))];
        for (i, &t) in targets.iter().enumerate() {
            let n = as_node(vm, t);
            let r = n.and_then(|n| outline(&w, n));
            let inside = |n: NodeId| root.is_none_or(|r| w.doc(|d| d.ancestors(n).any(|p| p == r)));
            let seen = n.zip(r).filter(|&(n, _)| inside(n)).map(|(n, r)| {
                let up = w.doc(|d| d.parent(n));
                common(common(edges(r), up.map_or(EVERYTHING, |p| cuts.above(&w, p, root))), view)
            });
            let seen = seen.filter(|c| c[2] >= c[0] && c[3] >= c[1]).map(sized);
            let r = r.unwrap_or_default();
            let area = r[2] * r[3];
            let ratio = seen.map_or(0.0, |s| if area != 0.0 { (s[2] * s[3] / area).min(1.0) } else { 1.0 });
            let level = seen.map_or(0, |_| 1 + limits.iter().position(|&l| l > ratio).unwrap_or(limits.len()));
            if levels.get(i) != Some(&(level as f64)) {
                let (r, seen) = (list(vm, r), list(vm, seen.unwrap_or_default()));
                found.push(vm.array(vec![Value::int(i as i32), Value::int(level as i32), Value::num(ratio), r, seen]).into());
            }
        }
        out.push(vm.array(found).into());
    }
    Ok(vm.array(out).into())
}
fn numbers(vm: &Vm, v: Value) -> Vec<f64> {
    // Percents come with a flag.
    vm.elements(v).iter().map(|&v| if v == Value::TRUE { 1.0 } else { v.as_num().unwrap_or(0.0) }).collect()
}
fn list(vm: &mut Vm, r: [f64; 4]) -> Value {
    vm.array(r.map(Value::num).to_vec()).into()
}
/// The outline of an element in the window: x, y, width, height.
fn outline(w: &World, n: NodeId) -> Option<[f64; 4]> {
    let r = if w.doc(|d| d.is_connected(n)) { w.host.borrow_mut().rects(n) } else { vec![] };
    (!r.is_empty()).then(|| element::bounds(&r).map(|v| v as f64))
}
fn edges([x, y, w, h]: [f64; 4]) -> [f64; 4] {
    [x, y, x + w, y + h]
}
fn sized([x0, y0, x1, y1]: [f64; 4]) -> [f64; 4] {
    [x0, y0, x1 - x0, y1 - y0]
}
fn common(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}
const EVERYTHING: [f64; 4] = [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY];
/// What boxes that cut their content leave of it, by the box and the root at which the way up ends.
#[derive(Default)]
struct Cuts(FastMap<(NodeId, Option<NodeId>), [f64; 4]>);
impl Cuts {
    /// What is left inside `n`, with everything above it up to the root.
    fn above(&mut self, w: &World, n: NodeId, root: Option<NodeId>) -> [f64; 4] {
        let mut path = Vec::new();
        let (mut at, mut left) = (Some(n), EVERYTHING);
        while let Some(p) = at.filter(|&p| Some(p) != root && w.doc(|d| d.element_name(p).is_some() && !d.is_html(p, "body") && !d.is_html(p, "html"))) {
            if let Some(&known) = self.0.get(&(p, root)) {
                left = known;
                break;
            }
            path.push(p);
            at = w.doc(|d| d.parent(p));
        }
        for p in path.into_iter().rev() {
            let cuts = w.host.borrow_mut().cuts(p);
            if let Some(r) = cuts.then(|| outline(w, p)).flatten() {
                left = common(left, edges(r));
            }
            self.0.insert((p, root), left);
        }
        left
    }
}
/// `$.version()`: stays the same as long as the document does, and never beyond the running task.
fn version(vm: &mut Vm, _: Args) -> R {
    Ok(Value::num(world(vm).version.get() as f64))
}
/// `$.unsaved()`: sheets wait for `saveSheets`.
fn unsaved(vm: &mut Vm, _: Args) -> R {
    world(vm).unsaved.set(true);
    Ok(Value::UNDEFINED)
}
/// The size of a box: its content, its border and the place of the content. A part of a drawing has only the size of its shape.
fn sizes(vm: &mut Vm, a: Args) -> R {
    let w = world(vm);
    let Some(n) = as_node(vm, a.at(vm, 0)).filter(|&n| w.doc(|d| d.is_connected(n))) else { return Ok(Value::NULL) };
    crate::save_sheets(vm)?;
    let Some(m) = w.host.borrow_mut().metrics(n) else {
        let place = w.host.borrow_mut().place_in_drawing(n);
        let all = |[_, _, w, h]: [f32; 4]| [w, h, w, h, 0.0, 0.0].map(|v| Value::num(v as f64)).to_vec();
        return Ok(place.map_or(Value::NULL, |p| vm.array(all(p.0)).into()));
    };
    let (p, b) = (m.padding, m.border);
    let all = if m.inline { [0.0; 6] } else { [m.rect[2] - b[1] - b[3] - p[1] - p[3], m.rect[3] - b[0] - b[2] - p[0] - p[2], m.rect[2], m.rect[3], p[3], p[0]] };
    Ok(vm.array(all.map(|v| Value::num(v.max(0.0) as f64)).to_vec()).into())
}
/// `$.watch(tak)`: czy przed klatką wołać `layoutTick`.
fn watch(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let w = world(vm);
    w.watching.set(vm.truthy(v));
    w.look.set(w.watching.get());
    Ok(Value::UNDEFINED)
}
fn media(vm: &mut Vm, a: Args) -> R {
    let s = arg_text(vm, &a, 0, "matchMedia")?;
    Ok(world(vm).host.borrow().media(&s).into())
}
fn accepts(vm: &mut Vm, a: Args) -> R {
    let (k, v) = (arg_text(vm, &a, 0, "supports")?, arg_text(vm, &a, 1, "supports")?);
    Ok(rf_css::sheet::accepts(&k, &v).into())
}
/// Treść arkusza elementu `<style>` albo `<link>`, a z drugim argumentem jej zmiana.
fn sheet_text(vm: &mut Vm, a: Args) -> R {
    let w = world(vm);
    let Some(n) = as_node(vm, a.at(vm, 0)) else { return Ok(Value::NULL) };
    if a.len() > 1 {
        let s = if a.at(vm, 1).is_null() { None } else { Some(arg_text(vm, &a, 1, "sheet")?) };
        w.host.borrow_mut().set_sheet(n, s);
        return Ok(Value::UNDEFINED);
    }
    let s = w.host.borrow().sheet(n);
    Ok(if s == Some(None) { false.into() } else { crate::world::opt_text(vm, s.flatten()) })
}
/// `$.adopt(dokument lub cień, treść)`: arkusze z `adoptedStyleSheets`.
fn adopt(vm: &mut Vm, a: Args) -> R {
    if let Some(n) = as_node(vm, a.at(vm, 0)) {
        let s = arg_text(vm, &a, 1, "adopt")?;
        world(vm).host.borrow_mut().adopt(n, s);
    }
    Ok(Value::UNDEFINED)
}
/// `$.focus()` elementu z fokusem.
fn focused(vm: &mut Vm, _: Args) -> R {
    let f = world(vm).host.borrow().focus();
    Ok(wrap_opt(vm, f))
}
fn image(vm: &mut Vm, a: Args) -> R {
    let Some(n) = as_node(vm, a.at(vm, 0)) else { return Ok(Value::NULL) };
    let s = world(vm).host.borrow().image(n);
    Ok(match s {
        None => Value::NULL,
        Some((0.0, 0.0)) => Value::ZERO,
        Some((w, h)) => vm.array(vec![Value::num(w as f64), Value::num(h as f64)]).into(),
    })
}
fn wall(vm: &mut Vm, _: Args) -> R {
    let s = world(vm).host.borrow().modified();
    Ok(s.map_or(Value::NULL, |s| vm.string(s)))
}

/// `$.live(czy)`: od teraz zmiany drzewa mają przesuwać zakresy.
fn live(vm: &mut Vm, a: Args) -> R {
    let on = a.at(vm, 0);
    world(vm).live.set(vm.truthy(on));
    Ok(Value::UNDEFINED)
}

pub(crate) const PRIMITIVES: &[Method] = &[
    ("fire", 0, fire), ("handlers", 0, handlers), ("nest", 0, nest), ("brand", 0, brand), ("attributes", 0, attributes), ("report", 0, report), ("print", 0, print), ("now", 0, now), ("start", 0, start), ("stages", 0, stages), ("selected", 0, selected), ("selectedText", 0, selected_text), ("edits", 0, edits), ("select", 0, select), ("highlight", 0, highlight), ("caretBox", 0, caret_box), ("placeAt", 0, place_at), ("rangeBoxes", 0, range_boxes), ("task", 0, timers::task), ("go", 0, go), ("reload", 0, reload),
    ("step", 0, step), ("state", 0, state), ("historyLength", 0, history_length), ("pageURL", 0, page_url), ("baseURL", 0, base_url), ("url", 0, url::parse), ("urlSet", 0, url::set), ("fetch", 0, net::fetch),
    ("abort", 0, net::abort), ("pull", 0, net::pull), ("zipNew", 0, zip::new), ("zip", 0, zip::step), ("socket", 0, net::socket), ("socketSend", 0, net::socket_send), ("socketClose", 0, net::socket_close), ("socketSize", 0, net::socket_size), ("agent", 0, agent), ("random", 0, random), ("active", 0, active), ("copy", 0, copy), ("mayCopy", 0, may_copy), ("trace", 0, crate::svg::trace), ("placeInDrawing", 0, crate::svg::place), ("letters", 0, crate::svg::letters), ("touches", 0, crate::svg::touches), ("crypt", 0, crypt), ("later", 0, later), ("files", 0, files), ("slice", 0, slice), ("encode", 0, encode), ("decode", 0, decode), ("encoding", 0, encoding), ("isNode", 0, is_node), ("overlaps", 0, overlaps), ("sizes", 0, sizes), ("watch", 0, watch),
    ("media", 0, media), ("accepts", 0, accepts), ("sheetText", 0, sheet_text), ("adopt", 0, adopt), ("focused", 0, focused), ("image", 0, image), ("modified", 0, wall), ("observe", 0, mutate::observe),
    ("unobserve", 0, mutate::unobserve), ("takeRecords", 0, mutate::take_records), ("define", 0, mutate::define), ("upgrade", 0, mutate::upgrade_all), ("parseHTML", 0, document::parse_html), ("xml", 0, serialize::to_xml),
    ("joinPorts", 0, messages::join_ports), ("portPost", 0, messages::port_post), ("portStart", 0, messages::port_start), ("portClose", 0, messages::port_close), ("channel", 0, messages::channel), ("broadcast", 0, messages::broadcast),
    ("worker", 0, worker::begin), ("workerStop", 0, worker::terminate), ("workerReady", 0, worker::ready), ("wait", 0, net::wait), ("shareBlob", 0, worker::share_blob), ("sharedBlob", 0, worker::shared_blob),
    ("clone", 0, messages::structured_clone), ("cloneKept", 0, messages::clone_kept), ("live", 0, live), ("unsaved", 0, unsaved), ("version", 0, version), ("context2d", 0, canvas::context), ("contextShow", 0, canvas::context_show), ("contextSize", 0, canvas::context_size),
    ("contextTake", 0, canvas::context_take), ("canvasBytes", 0, canvas::encode), ("openImage", 0, canvas::open), ("fontsReady", 0, canvas::fonts_ready), ("rule", 0, style::of_rule), ("supports", 0, style::supports), ("selector", 0, style::selector), ("registered", 0, style::registered), ("word", 0, style::word), ("registrable", 0, style::registrable),
];
