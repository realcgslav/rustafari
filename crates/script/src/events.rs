//! Zdarzenia: nasłuchy, rozsyłanie przez drzewo i atrybuty `on*`.

use crate::{
    host::Note,
    html,
    iface::{self, Attr, BASE, Iface, Method},
    world::{R, Stage, as_node, world, wrap, wrap_opt},
};
use rf_dom::{Document, NodeId};
use rf_js::{Args, HostClass, INTERNAL, Marker, ObjId, PropKey, Throw, Value, Vm};
use std::any::Any;

// --- Nasłuchy ---

pub(crate) struct Listener {
    kind: PropKey,
    callback: Value,
    id: u32,
    capture: bool,
    once: bool,
    passive: bool,
    /// Zapis przez właściwość `on*`, a nie `addEventListener`.
    handler: bool,
    /// Treść siedzi jeszcze w atrybucie i nie jest skompilowana.
    lazy: bool,
}

/// Lista nasłuchów celu, trzymana w jego ukrytym polu.
pub(crate) struct Listeners;

impl HostClass for Listeners {
    fn trace(&self, data: &dyn Any, m: &mut Marker) {
        for l in data.downcast_ref::<Vec<Listener>>().into_iter().flatten() {
            m.value(l.callback);
            m.key(l.kind);
        }
    }
}

/// Cel, na którym wywołano metodę. Samo `addEventListener(...)` dotyczy okna.
fn this_target(vm: &mut Vm, a: &Args) -> R<ObjId> {
    if a.this.is_undefined() || a.this.is_null() {
        return Ok(vm.global());
    }
    a.this.as_obj().ok_or_else(|| vm.type_error("Illegal invocation"))
}

fn list(vm: &mut Vm, o: ObjId) -> &mut Vec<Listener> {
    let w = world(vm);
    let mut l = vm.hidden(o, w.keys.listeners);
    if l.is_undefined() {
        l = vm.new_host_object(w.classes.listeners.clone(), ObjId::NONE, Box::new(Vec::<Listener>::new())).into();
        vm.set_hidden(o, w.keys.listeners, l);
    }
    vm.host_data_mut(l).unwrap()
}

/// Nobody listens to the window and its document any more.
pub(crate) fn forget(vm: &mut Vm) {
    let doc = wrap(vm, NodeId::ROOT).as_obj();
    for o in doc.into_iter().chain([vm.global()]) {
        if peek(vm, o).is_some() {
            list(vm, o).clear();
        }
    }
}

fn peek(vm: &Vm, o: ObjId) -> Option<&Vec<Listener>> {
    vm.host_data(vm.hidden(o, world(vm).keys.listeners))
}

pub(crate) const TARGET: &[Method] = &[("addEventListener", 2, add), ("dispatchEvent", 1, dispatch_event), ("removeEventListener", 2, remove)];

pub(crate) fn new_target(vm: &mut Vm, a: Args) -> R {
    if !a.is_new() {
        return Err(vm.type_error("Class constructor EventTarget cannot be invoked without 'new'"));
    }
    let p = iface::proto_for(vm, &a, "EventTarget")?;
    Ok(vm.object_with_proto(Some(p)).into())
}

fn option(vm: &mut Vm, o: Value, name: &str) -> R {
    let Some(o) = o.as_obj() else { return Ok(Value::UNDEFINED) };
    let k = vm.key(name);
    vm.get(o, k)
}

fn add(vm: &mut Vm, a: Args) -> R {
    let o = this_target(vm, &a)?;
    vm.need_args(&a, 2, "addEventListener' on 'EventTarget")?;
    let (kind, callback, opts) = (a.at(vm, 0), a.at(vm, 1), a.at(vm, 2));
    let name = vm.to_text(kind)?;
    let kind = vm.key(&name);
    let (capture, mut once, mut passive, mut signal);
    (once, passive, signal) = (false, None, Value::UNDEFINED);
    if opts.is_object() {
        let c = option(vm, opts, "capture")?;
        capture = vm.truthy(c);
        let v = option(vm, opts, "once")?;
        once = vm.truthy(v);
        let p = option(vm, opts, "passive")?;
        passive = (!p.is_undefined()).then(|| vm.truthy(p));
        signal = option(vm, opts, "signal")?;
        if !signal.is_undefined() && !signal.is_object() {
            return Err(vm.type_error("Failed to execute 'addEventListener' on 'EventTarget': member signal is not of type AbortSignal."));
        }
    } else {
        capture = vm.truthy(opts);
    }
    if !callback.is_object() {
        return if callback.is_null() || callback.is_undefined() { Ok(Value::UNDEFINED) } else { Err(vm.type_error("Failed to execute 'addEventListener' on 'EventTarget': parameter 2 is not of type 'Object'.")) };
    }
    let aborted = option(vm, signal, "aborted")?;
    if vm.truthy(aborted) {
        return Ok(Value::UNDEFINED);
    }
    let w = world(vm);
    w.awaited.borrow_mut().insert(kind);
    let id = w.new_id() as u32;
    if list(vm, o).iter().any(|l| l.kind == kind && l.callback == callback && l.capture == capture && !l.handler) {
        return Ok(Value::UNDEFINED);
    }
    // Dotyk i kółko na całej stronie domyślnie nie blokują przewijania.
    let passive = passive.unwrap_or_else(|| {
        let touch = matches!(&*name, "touchstart" | "touchmove" | "wheel" | "mousewheel");
        touch && (o == vm.global() || as_node(vm, o.into()).is_some_and(|n| w.doc(|d| n == NodeId::ROOT || d.is_html(n, "html") || d.is_html(n, "body"))))
    });
    list(vm, o).push(Listener { kind, callback, id, capture, once, passive, handler: false, lazy: false });
    if signal.is_object() {
        let off = vm.native_fn_with("", 0, drop_listener, vec![o.into(), Value::int(id as i32)]);
        let abort = vm.key("abort");
        w.awaited.borrow_mut().insert(abort);
        let id = w.new_id() as u32;
        list(vm, signal.as_obj().unwrap()).push(Listener { kind: abort, callback: off.into(), id, capture: false, once: true, passive: false, handler: false, lazy: false });
    }
    Ok(Value::UNDEFINED)
}

/// Odpina nasłuch, którego sygnał `abort` właśnie zadziałał.
fn drop_listener(vm: &mut Vm, a: Args) -> R {
    let (o, id) = (vm.captured(a.callee, 0), vm.captured(a.callee, 1));
    if let (Some(o), Some(id)) = (o.as_obj(), id.as_int()) {
        list(vm, o).retain(|l| l.id != id as u32);
    }
    Ok(Value::UNDEFINED)
}

fn remove(vm: &mut Vm, a: Args) -> R {
    let o = this_target(vm, &a)?;
    vm.need_args(&a, 2, "removeEventListener' on 'EventTarget")?;
    let (kind, callback, opts) = (a.at(vm, 0), a.at(vm, 1), a.at(vm, 2));
    let kind = vm.to_str(kind)?;
    let kind = vm.to_key(Value::str(kind))?;
    let capture = if opts.is_object() { option(vm, opts, "capture")? } else { opts };
    let capture = vm.truthy(capture);
    if peek(vm, o).is_some() {
        list(vm, o).retain(|l| l.handler || l.kind != kind || l.callback != callback || l.capture != capture);
    }
    Ok(Value::UNDEFINED)
}

// --- Właściwości `on*` ---

/// Zdarzenia z właściwością `on*` na każdym elemencie, dokumencie i oknie.
const EVERYWHERE: &str = "abort animationcancel animationend animationiteration animationstart auxclick beforeinput beforematch beforetoggle blur cancel canplay canplaythrough change click close \
contextmenu copy cuechange cut dblclick drag dragend dragenter dragleave dragover dragstart drop durationchange emptied ended error focus formdata gotpointercapture input invalid keydown keypress keyup \
load loadeddata loadedmetadata loadstart lostpointercapture mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup paste pause play playing pointercancel pointerdown pointerenter \
pointerleave pointermove pointerout pointerover pointerup progress ratechange reset resize scroll scrollend securitypolicyviolation seeked seeking select selectionchange selectstart slotchange stalled submit \
suspend timeupdate toggle touchcancel touchend touchmove touchstart transitioncancel transitionend transitionrun transitionstart volumechange waiting wheel";
const WINDOW: &str = "afterprint beforeprint beforeunload hashchange languagechange message messageerror offline online pagehide pageshow popstate rejectionhandled storage unhandledrejection unload";
/// Te z elementu `<body>` naprawdę należą do okna.
const SHARED: &[&str] = &["blur", "error", "focus", "load", "resize", "scroll"];

/// Whether the global object has a property `on*` for this event. `connect` belongs to shared workers.
pub(crate) fn is_window_event(kind: &str) -> bool {
    EVERYWHERE.split_ascii_whitespace().chain(WINDOW.split_ascii_whitespace()).chain(["connect"]).any(|k| k == kind)
}

pub(crate) fn define(vm: &mut Vm, proto: ObjId, names: &str) {
    for name in names.split_ascii_whitespace() {
        let data = [vm.string(name)];
        vm.add_accessor_with(proto, &format!("on{name}"), handler_get, Some(handler_set), &data);
    }
}

pub(crate) fn handlers(vm: &mut Vm, _: ObjId, proto: ObjId) {
    define(vm, proto, EVERYWHERE);
}

/// Właściwości `on*` okna, które ma też `<body>`.
pub(crate) fn window_handlers(vm: &mut Vm, _: ObjId, proto: ObjId) {
    define(vm, proto, WINDOW);
}

/// Dokument ma też `readystatechange` i `visibilitychange`.
pub(crate) fn document_handlers(vm: &mut Vm, _: ObjId, proto: ObjId) {
    define(vm, proto, EVERYWHERE);
    define(vm, proto, "readystatechange visibilitychange fullscreenchange fullscreenerror");
}

/// Obiekt, w którym naprawdę leży procedura, i element z jej atrybutem.
fn home(vm: &Vm, o: ObjId, kind: &str) -> (ObjId, Option<NodeId>) {
    let w = world(vm);
    let body = |d: &Document| d.children(NodeId::ROOT).find(|&n| d.is_html(n, "html")).and_then(|h| d.children(h).find(|&n| d.is_html(n, "body") || d.is_html(n, "frameset")));
    let ours = SHARED.contains(&kind) || WINDOW.split_ascii_whitespace().any(|k| k == kind);
    if o == vm.global() {
        return (o, w.doc(body).filter(|_| ours));
    }
    match as_node(vm, o.into()) {
        Some(n) if ours && w.doc(|d| d.is_html(n, "body") || d.is_html(n, "frameset")) => (vm.global(), Some(n)),
        n => (o, n),
    }
}

/// Atrybut `on*` się zmienił: przy najbliższym użyciu trzeba go skompilować od nowa.
pub(crate) fn attr_changed(vm: &mut Vm, n: NodeId, kind: &str) {
    let me = wrap(vm, n).as_obj().unwrap();
    let (o, _) = home(vm, me, kind);
    let k = vm.key(kind);
    let w = world(vm);
    let present = w.doc(|d| d.attr(n, &format!("on{kind}")).is_some());
    let id = w.new_id() as u32;
    let l = list(vm, o);
    let at = l.iter().position(|l| l.handler && l.kind == k);
    match (at, present) {
        (Some(i), true) => (l[i].callback, l[i].lazy) = (Value::NULL, true),
        (Some(i), false) => drop(l.remove(i)),
        (None, true) => l.push(Listener { kind: k, callback: Value::NULL, id, capture: false, once: false, passive: false, handler: true, lazy: true }),
        (None, false) => {}
    }
    w.awaited.borrow_mut().insert(k);
}

/// Dopisuje procedurę z atrybutu, który był w HTML, i kompiluje ją przy pierwszym użyciu.
fn ready(vm: &mut Vm, o: ObjId, kind: PropKey, name: &str) -> R<()> {
    let w = world(vm);
    let (home, owner) = home(vm, o, name);
    let Some(n) = owner.filter(|_| home == o) else { return Ok(()) };
    let Some(body) = w.doc(|d| d.attr(n, &format!("on{name}")).map(str::to_owned)) else { return Ok(()) };
    let found = peek(vm, o).and_then(|l| l.iter().find(|l| l.handler && l.kind == kind)).map(|l| (l.id, l.lazy));
    let id = match found {
        Some((_, false)) => return Ok(()),
        Some((id, true)) => id,
        None => {
            // Atrybut był przed każdym `addEventListener`.
            let id = w.new_id() as u32;
            list(vm, o).insert(0, Listener { kind, callback: Value::NULL, id, capture: false, once: false, passive: false, handler: true, lazy: true });
            id
        }
    };
    if !w.host.borrow().scripting() {
        return Ok(());
    }
    let args = if name == "error" && o == vm.global() { "event, source, lineno, colno, error" } else { "event" };
    let src = format!("(function($d,$f,$e){{with($d)with($f)with($e)return function on{name}({args}){{\n{body}\n}}}})");
    let at = w.host.borrow().url().to_string();
    let made = vm.eval(&src, &at).and_then(|maker| {
        let doc = wrap(vm, NodeId::ROOT);
        let form = w.doc(|d| d.form_of(n));
        let empty = vm.object();
        let form = form.map_or(empty.into(), |f| wrap(vm, f));
        let el = if o == vm.global() { empty.into() } else { wrap(vm, n) };
        vm.call(maker, Value::UNDEFINED, &[doc, form, el])
    });
    let f = match made {
        Ok(f) => f,
        Err(e) => {
            report(vm, e)?;
            Value::NULL
        }
    };
    if let Some(l) = list(vm, o).iter_mut().find(|l| l.id == id) {
        (l.callback, l.lazy) = (f, false);
    }
    Ok(())
}

fn handler_get(vm: &mut Vm, a: Args) -> R {
    let o = this_target(vm, &a)?;
    let name = vm.captured(a.callee, 0);
    let name = vm.to_text(name)?;
    let kind = vm.key(&name);
    let (o, _) = home(vm, o, &name);
    ready(vm, o, kind, &name)?;
    Ok(peek(vm, o).and_then(|l| l.iter().find(|l| l.handler && l.kind == kind)).map_or(Value::NULL, |l| l.callback))
}

fn handler_set(vm: &mut Vm, a: Args) -> R {
    let o = this_target(vm, &a)?;
    let name = vm.captured(a.callee, 0);
    let name = vm.to_text(name)?;
    let kind = vm.key(&name);
    let (o, _) = home(vm, o, &name);
    let v = a.at(vm, 0);
    let v = if v.is_object() { v } else { Value::NULL };
    let w = world(vm);
    w.awaited.borrow_mut().insert(kind);
    let id = w.new_id() as u32;
    let l = list(vm, o);
    match l.iter_mut().find(|l| l.handler && l.kind == kind) {
        // Wyłączona procedura wraca na koniec kolejki.
        Some(l) if !l.callback.is_null() || l.lazy => (l.callback, l.lazy) = (v, false),
        _ => {
            l.retain(|l| !l.handler || l.kind != kind);
            l.push(Listener { kind, callback: v, id, capture: false, once: false, passive: false, handler: true, lazy: false });
        }
    }
    Ok(Value::UNDEFINED)
}

// --- Obiekt zdarzenia ---

/// Obiekt na drodze zdarzenia i to, co z niego widać.
#[derive(Clone, Copy)]
struct Step {
    obj: Value,
    target: Value,
    related: Value,
}

pub(crate) struct EventData {
    kind: Option<PropKey>,
    target: Value,
    current: Value,
    related: Value,
    phase: i32,
    path: Vec<Step>,
    time: f64,
    pub bubbles: bool,
    pub cancelable: bool,
    pub composed: bool,
    trusted: bool,
    stop: bool,
    stop_now: bool,
    canceled: bool,
    passive: bool,
    busy: bool,
    /// What a page says before it is left.
    text: String,
}

impl EventData {
    fn new(kind: PropKey, time: f64) -> EventData {
        EventData {
            kind: Some(kind),
            target: Value::NULL,
            current: Value::NULL,
            related: Value::NULL,
            phase: 0,
            path: Vec::new(),
            time,
            bubbles: false,
            cancelable: false,
            composed: false,
            trusted: false,
            stop: false,
            stop_now: false,
            canceled: false,
            passive: false,
            busy: false,
            text: String::new(),
        }
    }
}

pub(crate) struct Event;

impl HostClass for Event {
    fn trace(&self, data: &dyn Any, m: &mut Marker) {
        let Some(e) = data.downcast_ref::<EventData>() else { return };
        [e.target, e.current, e.related].into_iter().for_each(|v| m.value(v));
        e.path.iter().for_each(|s| [s.obj, s.target, s.related].into_iter().for_each(|v| m.value(v)));
        e.kind.into_iter().for_each(|k| m.key(k));
    }
}

fn data<'a>(vm: &'a mut Vm, v: Value) -> R<&'a mut EventData> {
    if vm.host_data::<EventData>(v).is_none() {
        return Err(vm.type_error("Illegal invocation"));
    }
    Ok(vm.host_data_mut(v).unwrap())
}

macro_rules! read {
    ($($name:ident => $e:ident $v:expr;)*) => { $(fn $name(vm: &mut Vm, a: Args) -> R { let $e = data(vm, a.this)?; Ok($v) })* };
}
read! {
    target => e e.target;
    current => e e.current;
    phase => e Value::int(e.phase);
    bubbles => e e.bubbles.into();
    cancelable => e e.cancelable.into();
    composed => e e.composed.into();
    prevented => e e.canceled.into();
    allowed => e (!e.canceled).into();
    stopped => e e.stop.into();
    trusted => e e.trusted.into();
    time => e Value::num(e.time);
    related => e e.related;
}

fn kind(vm: &mut Vm, a: Args) -> R {
    match data(vm, a.this)?.kind {
        Some(k) => Ok(vm.key_value(k)),
        None => Ok(vm.string("")),
    }
}

fn prevent(vm: &mut Vm, a: Args) -> R {
    let e = data(vm, a.this)?;
    e.canceled |= e.cancelable && !e.passive;
    Ok(Value::UNDEFINED)
}

fn set_allowed(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    if vm.truthy(v) { Ok(Value::UNDEFINED) } else { prevent(vm, a) }
}

/// `returnValue` of `BeforeUnloadEvent` is a text, and any but an empty one keeps the reader on the page.
fn leave_text(vm: &mut Vm, a: Args) -> R {
    let s = data(vm, a.this)?.text.clone();
    Ok(vm.string(s))
}
fn set_leave_text(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let s = vm.to_text(v)?;
    let e = data(vm, a.this)?;
    e.canceled |= !s.is_empty() && e.cancelable;
    e.text = s;
    Ok(Value::UNDEFINED)
}

fn stop(vm: &mut Vm, a: Args) -> R {
    data(vm, a.this)?.stop = true;
    Ok(Value::UNDEFINED)
}

fn set_stop(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    if vm.truthy(v) { stop(vm, a) } else { Ok(Value::UNDEFINED) }
}

fn stop_now(vm: &mut Vm, a: Args) -> R {
    let e = data(vm, a.this)?;
    (e.stop, e.stop_now) = (true, true);
    Ok(Value::UNDEFINED)
}

fn composed_path(vm: &mut Vm, a: Args) -> R {
    let e = data(vm, a.this)?;
    let (all, current): (Vec<Value>, Value) = (e.path.iter().map(|s| s.obj).collect(), e.current);
    let w = world(vm);
    let visible = |vm: &Vm, v: Value| {
        let (Some(n), false) = (as_node(vm, v), w.closed.borrow().is_empty()) else { return true };
        let here = as_node(vm, current);
        w.doc(|d| {
            let mut root = d.root(n);
            while let Some(host) = d.host(root) {
                if w.closed.borrow().contains(&root) && !here.is_some_and(|h| inside(d, root, h)) {
                    return false;
                }
                root = d.root(host);
            }
            true
        })
    };
    let out = all.into_iter().filter(|&v| visible(vm, v)).collect();
    Ok(vm.array(out).into())
}

fn init_event(vm: &mut Vm, a: Args) -> R {
    let name = a.at(vm, 0);
    let name = vm.to_text(name)?;
    let kind = vm.key(&name);
    let (b, c) = (a.at(vm, 1), a.at(vm, 2));
    let (b, c) = (vm.truthy(b), vm.truthy(c));
    let e = data(vm, a.this)?;
    if !e.busy {
        *e = EventData { bubbles: b, cancelable: c, composed: e.composed, ..EventData::new(kind, e.time) };
    }
    Ok(Value::UNDEFINED)
}

/// Stare metody `init*Event`: po trzech wspólnych argumentach idą pola w podanej kolejności.
fn init_fields(vm: &mut Vm, a: Args, names: &[&str]) -> R {
    init_event(vm, a)?;
    let o = a.this.as_obj().unwrap();
    for (i, name) in names.iter().enumerate() {
        let v = a.at(vm, 3 + i);
        put(vm, o, name, v);
    }
    Ok(Value::UNDEFINED)
}

fn init_custom(vm: &mut Vm, a: Args) -> R {
    init_fields(vm, a, &["detail"])
}
fn init_ui(vm: &mut Vm, a: Args) -> R {
    init_fields(vm, a, &["view", "detail"])
}
fn init_mouse(vm: &mut Vm, a: Args) -> R {
    init_fields(vm, a, &["view", "detail", "screenX", "screenY", "clientX", "clientY", "ctrlKey", "altKey", "shiftKey", "metaKey", "button"])
}
fn init_key(vm: &mut Vm, a: Args) -> R {
    init_fields(vm, a, &["view", "key", "location", "ctrlKey", "altKey", "shiftKey", "metaKey"])
}

fn modifier(vm: &mut Vm, a: Args) -> R {
    let name = a.at(vm, 0);
    let field = match &*vm.to_text(name)? {
        "Control" => "ctrlKey",
        "Shift" => "shiftKey",
        "Alt" => "altKey",
        "Meta" => "metaKey",
        _ => return Ok(false.into()),
    };
    let k = vm.key(field);
    vm.get_v(a.this, k)
}

pub(crate) const ATTRS: &[Attr] = &[
    ("type", kind, None), ("target", target, None), ("srcElement", target, None), ("currentTarget", current, None), ("eventPhase", phase, None), ("bubbles", bubbles, None),
    ("cancelable", cancelable, None), ("defaultPrevented", prevented, None), ("composed", composed, None), ("isTrusted", trusted, None), ("timeStamp", time, None),
    ("returnValue", allowed, Some(set_allowed)), ("cancelBubble", stopped, Some(set_stop)),
];
pub(crate) const METHODS: &[Method] =
    &[("composedPath", 0, composed_path), ("stopPropagation", 0, stop), ("stopImmediatePropagation", 0, stop_now), ("preventDefault", 0, prevent), ("initEvent", 1, init_event)];

/// Suma pól zdarzenia myszy, np. `pageX` = `clientX` + przewinięcie.
fn mouse_sum(vm: &mut Vm, a: Args, field: &str, extra: impl Fn(&mut Vm, &Args) -> f64) -> R {
    let k = vm.key(field);
    let v = vm.get_v(a.this, k)?;
    let v = vm.to_number(v)?;
    let more = extra(vm, &a);
    Ok(Value::num(v + more))
}
fn page_x(vm: &mut Vm, a: Args) -> R {
    mouse_sum(vm, a, "clientX", |vm, _| world(vm).host.borrow().scroll().0 as f64)
}
fn page_y(vm: &mut Vm, a: Args) -> R {
    mouse_sum(vm, a, "clientY", |vm, _| world(vm).host.borrow().scroll().1 as f64)
}
fn client_x(vm: &mut Vm, a: Args) -> R {
    mouse_sum(vm, a, "clientX", |_, _| 0.0)
}
fn client_y(vm: &mut Vm, a: Args) -> R {
    mouse_sum(vm, a, "clientY", |_, _| 0.0)
}
/// Odległość od wewnętrznej krawędzi obramowania celu.
fn edge(vm: &mut Vm, a: &Args, axis: usize) -> f64 {
    let Ok(e) = data(vm, a.this) else { return 0.0 };
    let t = e.target;
    let Some(n) = as_node(vm, t) else { return 0.0 };
    let w = world(vm);
    let mut h = w.host.borrow_mut();
    let border = h.metrics(n).map_or(0.0, |m| m.border[if axis == 0 { 3 } else { 0 }]);
    -h.rects(n).first().map_or(0.0, |r| (r[axis] + border) as f64)
}
fn offset_x(vm: &mut Vm, a: Args) -> R {
    mouse_sum(vm, a, "clientX", |vm, a| edge(vm, a, 0))
}
fn offset_y(vm: &mut Vm, a: Args) -> R {
    mouse_sum(vm, a, "clientY", |vm, a| edge(vm, a, 1))
}
fn which(vm: &mut Vm, a: Args) -> R {
    mouse_sum(vm, a, "button", |_, _| 1.0)
}
/// Where the pointer came from or went to; the other end is the target.
fn other_end(vm: &mut Vm, a: Args, from: bool) -> R {
    let key = vm.key("type");
    let kind = vm.get_v(a.this, key)?;
    let leaves = matches!(&*vm.to_text(kind)?, "mouseout" | "mouseleave" | "pointerout" | "pointerleave");
    if leaves == from { target(vm, a) } else { related(vm, a) }
}
fn from_element(vm: &mut Vm, a: Args) -> R {
    other_end(vm, a, true)
}
fn to_element(vm: &mut Vm, a: Args) -> R {
    other_end(vm, a, false)
}
/// Old pages count turns of the wheel in steps of 120, upwards.
fn wheel(vm: &mut Vm, a: &Args, name: &str) -> R<f64> {
    let k = vm.key(name);
    let v = vm.get_v(a.this, k)?;
    Ok(vm.to_number(v)? * -1.2)
}
fn wheel_x(vm: &mut Vm, a: Args) -> R {
    wheel(vm, &a, "deltaX").map(Value::num)
}
fn wheel_y(vm: &mut Vm, a: Args) -> R {
    wheel(vm, &a, "deltaY").map(Value::num)
}
fn wheel_delta(vm: &mut Vm, a: Args) -> R {
    let (x, y) = (wheel(vm, &a, "deltaX")?, wheel(vm, &a, "deltaY")?);
    Ok(Value::num(if y != 0.0 { y } else { x }))
}
/// How a pen leans, worked out from the two tilts: the angle above the screen and the direction on it.
fn pen(vm: &mut Vm, a: &Args) -> R<(f64, f64)> {
    let mut tilt = |name: &str| {
        let k = vm.key(name);
        let v = vm.get_v(a.this, k)?;
        vm.to_number(v).map(|v| v.to_radians().tan())
    };
    let (x, y) = (tilt("tiltX")?, tilt("tiltY")?);
    let round = if x == 0.0 && y == 0.0 { 0.0 } else { y.atan2(x).rem_euclid(std::f64::consts::TAU) };
    Ok(((1.0 / x.hypot(y)).atan(), round))
}
fn altitude(vm: &mut Vm, a: Args) -> R {
    pen(vm, &a).map(|p| Value::num(p.0))
}
fn azimuth(vm: &mut Vm, a: Args) -> R {
    pen(vm, &a).map(|p| Value::num(p.1))
}
fn no_list(vm: &mut Vm, _: Args) -> R {
    Ok(vm.array(vec![]).into())
}

/// Pozostałe zdarzenia. `fields` to pola słownika konstruktora z wartością domyślną, z której wynika też typ.
pub(crate) const KINDS: &[Iface] = &[
    Iface { name: "CustomEvent", fields: "detail=null", methods: &[&[("initCustomEvent", 1, init_custom)]], ..EVENT },
    Iface { name: "UIEvent", fields: "view=null detail=0 which=0", methods: &[&[("initUIEvent", 1, init_ui)]], ..EVENT },
    Iface {
        name: "MouseEvent",
        parent: "UIEvent",
        fields: "screenX=0 screenY=0 clientX=0 clientY=0 ctrlKey=false shiftKey=false altKey=false metaKey=false button=0 buttons=0 relatedTarget=null movementX=0 movementY=0",
        attrs: &[&[("pageX", page_x, None), ("pageY", page_y, None), ("x", client_x, None), ("y", client_y, None), ("offsetX", offset_x, None), ("offsetY", offset_y, None), ("which", which, None), ("relatedTarget", related, None), ("layerX", offset_x, None), ("layerY", offset_y, None), ("fromElement", from_element, None), ("toElement", to_element, None)]],
        methods: &[&[("getModifierState", 1, modifier), ("initMouseEvent", 1, init_mouse)]],
        ..EVENT
    },
    Iface {
        name: "PointerEvent",
        parent: "MouseEvent",
        fields: "pointerId=0 width=1 height=1 pressure=0 tangentialPressure=0 tiltX=0 tiltY=0 twist=0 pointerType='' isPrimary=false",
        attrs: &[&[("altitudeAngle", altitude, None), ("azimuthAngle", azimuth, None)]],
        methods: &[&[("getCoalescedEvents", 0, no_list), ("getPredictedEvents", 0, no_list)]],
        ..EVENT
    },
    Iface { name: "WheelEvent", parent: "MouseEvent", fields: "deltaX=0 deltaY=0 deltaZ=0 deltaMode=0", attrs: &[&[("wheelDelta", wheel_delta, None), ("wheelDeltaX", wheel_x, None), ("wheelDeltaY", wheel_y, None)]], consts: "DOM_DELTA_PIXEL=0 DOM_DELTA_LINE=1 DOM_DELTA_PAGE=2", ..EVENT },
    Iface { name: "DragEvent", parent: "MouseEvent", fields: "dataTransfer=null", ..EVENT },
    Iface {
        name: "KeyboardEvent",
        parent: "UIEvent",
        fields: "key='' code='' location=0 repeat=false isComposing=false charCode=0 keyCode=0 ctrlKey=false shiftKey=false altKey=false metaKey=false",
        methods: &[&[("getModifierState", 1, modifier), ("initKeyboardEvent", 1, init_key)]],
        consts: "DOM_KEY_LOCATION_STANDARD=0 DOM_KEY_LOCATION_LEFT=1 DOM_KEY_LOCATION_RIGHT=2 DOM_KEY_LOCATION_NUMPAD=3",
        ..EVENT
    },
    Iface { name: "FocusEvent", parent: "UIEvent", fields: "relatedTarget=null", attrs: &[&[("relatedTarget", related, None)]], ..EVENT },
    Iface { name: "InputEvent", parent: "UIEvent", fields: "data=null isComposing=false inputType='' dataTransfer=null", methods: &[&[("getTargetRanges", 0, target_ranges)]], ..EVENT },
    Iface { name: "CompositionEvent", parent: "UIEvent", fields: "data=''", ..EVENT },
    Iface { name: "TouchEvent", parent: "UIEvent", fields: "touches=null targetTouches=null changedTouches=null ctrlKey=false shiftKey=false altKey=false metaKey=false", ..EVENT },
    Iface { name: "ErrorEvent", fields: "message='' filename='' lineno=0 colno=0 error=undefined", ..EVENT },
    Iface { name: "PromiseRejectionEvent", fields: "promise=undefined reason=undefined", ..EVENT },
    Iface { name: "MessageEvent", fields: "data=null origin='' lastEventId='' source=null ports=null", ..EVENT },
    Iface { name: "ProgressEvent", fields: "lengthComputable=false loaded=0 total=0", ..EVENT },
    Iface { name: "SubmitEvent", fields: "submitter=null", ..EVENT },
    Iface { name: "FormDataEvent", fields: "formData=null", ..EVENT },
    Iface { name: "HashChangeEvent", fields: "oldURL='' newURL=''", ..EVENT },
    Iface { name: "PopStateEvent", fields: "state=null hasUAVisualTransition=false", ..EVENT },
    Iface { name: "PageTransitionEvent", fields: "persisted=false", ..EVENT },
    Iface { name: "BeforeUnloadEvent", attrs: &[&[("returnValue", leave_text, Some(set_leave_text))]], ..EVENT },
    Iface { name: "StorageEvent", fields: "key=null oldValue=null newValue=null url='' storageArea=null", ..EVENT },
    Iface { name: "IDBVersionChangeEvent", fields: "oldVersion=0 newVersion=null", ..EVENT },
    Iface { name: "AnimationEvent", fields: "animationName='' elapsedTime=0 pseudoElement=''", ..EVENT },
    Iface { name: "AnimationPlaybackEvent", fields: "currentTime=null timelineTime=null", ..EVENT },
    Iface { name: "TransitionEvent", fields: "propertyName='' elapsedTime=0 pseudoElement=''", ..EVENT },
    Iface { name: "ToggleEvent", fields: "oldState='' newState=''", ..EVENT },
    Iface { name: "CloseEvent", fields: "wasClean=false code=0 reason=''", ..EVENT },
    Iface { name: "MediaQueryListEvent", fields: "media='' matches=false", ..EVENT },
    Iface { name: "ClipboardEvent", fields: "clipboardData=null", ..EVENT },
    Iface { name: "TrackEvent", fields: "track=null", ..EVENT },
    Iface { name: "SecurityPolicyViolationEvent", fields: "documentURI='' referrer='' blockedURI='' violatedDirective='' effectiveDirective='' originalPolicy='' sourceFile='' sample='' disposition='enforce' statusCode=0 lineNumber=0 columnNumber=0", ..EVENT },
];

const EVENT: Iface = Iface { parent: "Event", ctor: (1, new_event), ..BASE };

/// Pola z tabeli jako właściwości tylko do odczytu.
pub(crate) fn define_fields(vm: &mut Vm, proto: ObjId, fields: &str) {
    for (name, default) in fields.split_ascii_whitespace().filter_map(|f| f.split_once('=')) {
        let key = vm.key(name);
        if vm.owns(proto, key) {
            continue;
        }
        let data = [vm.string(name), constant(vm, default)];
        vm.add_accessor_with(proto, name, field, None, &data);
    }
}

fn constant(vm: &mut Vm, s: &str) -> Value {
    match s {
        "null" => Value::NULL,
        "undefined" => Value::UNDEFINED,
        "false" => Value::FALSE,
        "''" => vm.string(""),
        n => Value::int(n.parse().unwrap_or(0)),
    }
}

/// The ranges which the edit is about to change, given by `edit.js`.
fn target_ranges(vm: &mut Vm, a: Args) -> R {
    let key = vm.key("targetRanges");
    Ok(match part(vm, &a, key)? {
        Some(list) => list,
        None => vm.array(vec![]).into(),
    })
}
/// What an event has under a name, apart from the things common to all events.
fn part(vm: &mut Vm, a: &Args, key: PropKey) -> R<Option<Value>> {
    data(vm, a.this)?;
    let parts = world(vm).keys.parts;
    match vm.hidden(a.this.as_obj().unwrap(), parts).as_obj() {
        Some(p) if vm.owns(p, key) => vm.get(p, key).map(Some),
        _ => Ok(None),
    }
}
fn field(vm: &mut Vm, a: Args) -> R {
    let name = vm.captured(a.callee, 0);
    let key = vm.to_key(name)?;
    Ok(match part(vm, &a, key)? {
        Some(v) => v,
        None => vm.captured(a.callee, 1),
    })
}

/// Zapisuje pole zdarzenia, które różni się od domyślnego.
pub(crate) fn put(vm: &mut Vm, e: ObjId, name: &str, v: Value) {
    let w = world(vm);
    if name == "relatedTarget"
        && let Some(d) = vm.host_data_mut::<EventData>(e)
    {
        d.related = v;
        return;
    }
    let mut p = vm.hidden(e, w.keys.parts);
    if p.is_undefined() {
        p = vm.object_with_proto(None).into();
        vm.set_hidden(e, w.keys.parts, p);
    }
    let k = vm.key(name);
    vm.put_own(p.as_obj().unwrap(), k, v);
}

pub(crate) fn new_event(vm: &mut Vm, a: Args) -> R {
    let w = world(vm);
    let at = w.ifaces.borrow().iter().position(|i| i.is_some_and(|i| i.0 == a.callee));
    let Some(at) = at.filter(|_| a.is_new()) else { return Err(vm.type_error("Please use the 'new' operator, this DOM object constructor cannot be called as a function.")) };
    let name = iface::entry(at).name;
    vm.need_args(&a, 1, &format!("new {name}"))?;
    let kind = a.at(vm, 0);
    let kind = vm.to_str(kind)?;
    let kind = vm.to_key(Value::str(kind))?;
    let proto = iface::proto_for(vm, &a, name)?;
    let init = a.at(vm, 1);
    if !init.is_object() && !init.is_undefined() && !init.is_null() {
        return Err(vm.type_error(&format!("Failed to construct '{name}': The provided value is not of type '{name}Init'.")));
    }
    let time = w.now();
    let e = vm.new_host_object(w.classes.event.clone(), proto, Box::new(EventData::new(kind, time)));
    if init.is_object() {
        let flags = ["bubbles", "cancelable", "composed"].map(|n| option(vm, init, n));
        let [b, c, p] = flags;
        let (b, c, p) = (b?, c?, p?);
        let (b, c, p) = (vm.truthy(b), vm.truthy(c), vm.truthy(p));
        let d = data(vm, e.into())?;
        (d.bubbles, d.cancelable, d.composed) = (b, c, p);
        let mut i = Some(at);
        while let Some(at) = i {
            let f = iface::entry(at);
            for (name, default) in f.fields.split_ascii_whitespace().filter_map(|f| f.split_once('=')) {
                let v = option(vm, init, name)?;
                if v.is_undefined() {
                    continue;
                }
                let v = match default {
                    "false" => vm.truthy(v).into(),
                    "''" => Value::str(vm.to_str(v)?),
                    d if d.as_bytes()[0].is_ascii_digit() => {
                        let n = vm.to_number(v)?;
                        if name.starts_with("delta") || name.ends_with("Time") || n.is_finite() { Value::num(n) } else { Value::ZERO }
                    }
                    _ => v,
                };
                put(vm, e, name, v);
            }
            i = iface::find(f.parent);
        }
    }
    Ok(e.into())
}

/// `document.createEvent(nazwa)`.
pub(crate) fn create_legacy(vm: &mut Vm, name: &str) -> Option<ObjId> {
    let iface = match &*name.to_ascii_lowercase() {
        "event" | "events" | "htmlevents" | "svgevents" => "Event",
        "customevent" => "CustomEvent",
        "uievent" | "uievents" => "UIEvent",
        "mouseevent" | "mouseevents" => "MouseEvent",
        "keyboardevent" => "KeyboardEvent",
        "focusevent" => "FocusEvent",
        "compositionevent" | "textevent" => "CompositionEvent",
        "messageevent" => "MessageEvent",
        "hashchangeevent" => "HashChangeEvent",
        "storageevent" => "StorageEvent",
        "beforeunloadevent" => "BeforeUnloadEvent",
        "dragevent" => "DragEvent",
        "touchevent" => "TouchEvent",
        _ => return None,
    };
    let e = make(vm, iface, "", (false, false, false), &[]);
    let d = vm.host_data_mut::<EventData>(e)?;
    (d.kind, d.trusted) = (None, false);
    Some(e)
}

/// Zdarzenie utworzone przez przeglądarkę.
pub(crate) fn make(vm: &mut Vm, iface: &str, kind: &str, (bubbles, cancelable, composed): (bool, bool, bool), fields: &[(&str, Value)]) -> ObjId {
    let w = world(vm);
    let proto = iface::proto(vm, iface);
    let kind = vm.key(kind);
    let d = EventData { bubbles, cancelable, composed, trusted: true, ..EventData::new(kind, w.now()) };
    let e = vm.new_host_object(w.classes.event.clone(), proto, Box::new(d));
    for (name, v) in fields {
        put(vm, e, name, *v);
    }
    e
}

/// Tworzy i rozsyła zdarzenie. Zwraca, czy nikt go nie zatrzymał przez `preventDefault`.
pub(crate) fn fire(vm: &mut Vm, target: Value, iface: &str, kind: &str, flags: (bool, bool, bool), fields: &[(&str, Value)]) -> R<bool> {
    if !wanted(vm, kind) {
        return Ok(true);
    }
    let e = make(vm, iface, kind, flags, fields);
    dispatch(vm, target, e)
}

pub(crate) fn fire_simple(vm: &mut Vm, target: Value, kind: &str, bubbles: bool) -> R<bool> {
    fire(vm, target, "Event", kind, (bubbles, false, false), &[])
}

/// Czy ktokolwiek może czekać na zdarzenie tego typu.
pub(crate) fn wanted(vm: &mut Vm, kind: &str) -> bool {
    let k = vm.key(kind);
    let w = world(vm);
    w.awaited.borrow().contains(&k) || w.doc(|d| d.names.get(&format!("on{kind}")).is_some())
}

// --- Rozsyłanie ---

/// Czy `root` jest korzeniem złożonego drzewa, w którym leży `n`.
fn inside(d: &Document, root: NodeId, n: NodeId) -> bool {
    let mut r = d.root(n);
    loop {
        if r == root {
            return true;
        }
        match d.host(r) {
            Some(h) => r = d.root(h),
            None => return false,
        }
    }
}

/// Cel widziany z węzła `from`: elementy obcych cieni zastępuje ich gospodarz.
fn retarget(d: &Document, mut n: NodeId, from: NodeId) -> NodeId {
    loop {
        let root = d.root(n);
        match d.host(root) {
            Some(h) if !inside(d, root, from) => n = h,
            _ => return n,
        }
    }
}

fn route(vm: &mut Vm, target: Value, related: Value, composed: bool, load: bool) -> Vec<Step> {
    let w = world(vm);
    let Some(n) = as_node(vm, target) else {
        let around = std::iter::successors(target.as_obj(), |&o| vm.hidden(o, w.keys.outside).as_obj());
        return around.map(|o| Step { obj: o.into(), target, related }).collect();
    };
    let from = as_node(vm, related);
    let (nodes, page) = w.doc(|d| {
        let home = d.root(n);
        let shadows = d.has_shadows();
        let mut out = Vec::new();
        let mut cur = Some(n);
        let mut last = n;
        while let Some(c) = cur {
            let t = if shadows { retarget(d, n, c) } else { n };
            let r = from.map(|r| if shadows { retarget(d, r, c) } else { r });
            // Przejście między częściami jednego komponentu nie wychodzi poza niego.
            if r == Some(t) && c != n {
                break;
            }
            out.push((c, t, r));
            last = c;
            cur = match d.host(c) {
                Some(h) => (composed || home != c).then_some(h),
                None => d.assigned_slot(c).or_else(|| d.parent(c)),
            };
        }
        (out, last == NodeId::ROOT)
    });
    let mut steps: Vec<Step> = nodes
        .into_iter()
        .map(|(c, t, r)| Step { obj: wrap(vm, c), target: wrap(vm, t), related: r.map_or(related, |r| wrap(vm, r)) })
        .collect();
    if page && !load {
        let s = *steps.last().unwrap();
        steps.push(Step { obj: vm.global().into(), ..s });
    }
    steps
}

fn dispatch_event(vm: &mut Vm, a: Args) -> R {
    let o = this_target(vm, &a)?;
    let e = a.at(vm, 0);
    if vm.host_data::<EventData>(e).is_none() {
        return Err(vm.type_error("Failed to execute 'dispatchEvent' on 'EventTarget': parameter 1 is not of type 'Event'."));
    }
    let d = data(vm, e)?;
    if d.busy || d.kind.is_none() {
        return Err(crate::world::dom_err(vm, "InvalidStateError", "The event is already being dispatched."));
    }
    d.trusted = false;
    dispatch(vm, o.into(), e.as_obj().unwrap()).map(Value::from)
}

/// Rozsyła zdarzenie i uruchamia działanie elementu, np. zaznaczenie pola po kliknięciu.
pub(crate) fn dispatch(vm: &mut Vm, target: Value, e: ObjId) -> R<bool> {
    let w = world(vm);
    let (kind, related, composed, bubbles, trusted) = {
        let d = vm.host_data::<EventData>(e).unwrap();
        (d.kind.unwrap(), d.related, d.composed, d.bubbles, d.trusted)
    };
    let name = vm.key_text(kind);
    let path = route(vm, target, related, composed, name == "load");
    let click = name == "click" && {
        let p = iface::proto(vm, "MouseEvent");
        let mut proto = vm.prototype(e);
        while proto.is_some_and(|x| x != p) {
            proto = vm.prototype(proto.unwrap());
        }
        proto.is_some()
    };
    let nodes: Vec<NodeId> = if click { path.iter().filter_map(|s| as_node(vm, s.obj)).take(if bubbles { usize::MAX } else { 1 }).collect() } else { vec![] };
    let action = html::before_click(vm, &nodes);
    {
        let d = vm.host_data_mut::<EventData>(e).unwrap();
        (d.busy, d.target) = (true, path[0].target);
        d.path = path.clone();
    }
    let mut out = Ok(());
    let listened = w.awaited.borrow().contains(&kind) || w.doc(|d| d.names.get(&format!("on{name}")).is_some());
    if listened {
        out = run(vm, &path, e, kind, &name, bubbles);
    }
    let shadowed = path.last().zip(path.first()).is_some_and(|(l, f)| l.target != f.target);
    let d = vm.host_data_mut::<EventData>(e).unwrap();
    let canceled = d.canceled;
    (d.busy, d.stop, d.stop_now, d.phase, d.current) = (false, false, false, 0, Value::NULL);
    d.path = Vec::new();
    if shadowed {
        (d.target, d.related) = (path.last().unwrap().target, Value::NULL);
    }
    out?;
    html::after_click(vm, action, canceled, trusted)?;
    Ok(!canceled)
}

fn run(vm: &mut Vm, path: &[Step], e: ObjId, kind: PropKey, name: &str, bubbles: bool) -> R<()> {
    for (capture, i) in (0..path.len()).rev().map(|i| (true, i)).chain((0..path.len()).map(|i| (false, i))) {
        let s = path[i];
        let here = s.obj == s.target;
        if !capture && !here && !bubbles {
            continue;
        }
        let Some(o) = s.obj.as_obj() else { continue };
        if !capture {
            ready(vm, o, kind, name)?;
        }
        let ids: Vec<u32> = peek(vm, o).into_iter().flatten().filter(|l| l.kind == kind && l.capture == capture).map(|l| l.id).collect();
        if ids.is_empty() {
            continue;
        }
        let d = vm.host_data_mut::<EventData>(e).unwrap();
        if d.stop {
            return Ok(());
        }
        d.phase = if here { 2 } else if capture { 1 } else { 3 };
        (d.current, d.target, d.related) = (s.obj, s.target, s.related);
        for id in ids {
            // Nasłuch mógł zniknąć przez poprzedni.
            let Some((callback, once, passive, handler)) = peek(vm, o).and_then(|l| l.iter().find(|l| l.id == id)).map(|l| (l.callback, l.once, l.passive, l.handler)) else { continue };
            if once {
                list(vm, o).retain(|l| l.id != id);
            }
            vm.host_data_mut::<EventData>(e).unwrap().passive = passive;
            call(vm, callback, s.obj, e, name, handler)?;
            let d = vm.host_data_mut::<EventData>(e).unwrap();
            d.passive = false;
            if d.stop_now {
                return Ok(());
            }
        }
    }
    Ok(())
}

fn call(vm: &mut Vm, callback: Value, this: Value, e: ObjId, name: &str, handler: bool) -> R<()> {
    if callback.is_null() {
        return Ok(());
    }
    let w = world(vm);
    let shadow = as_node(vm, this).is_some_and(|n| w.doc(|d| d.host(d.root(n)).is_some()));
    let old = w.event.replace(if shadow { Value::UNDEFINED } else { e.into() });
    let keep = vm.handle(old);
    let outer = w.outer.replace(false);
    let out = if handler {
        let error = name == "error" && this == vm.global().into();
        let args = if error {
            let mut args = Vec::new();
            for f in ["message", "filename", "lineno", "colno", "error"] {
                let k = vm.key(f);
                args.push(vm.get(e, k)?);
            }
            // Zwykłe zdarzenie `error`, np. od obrazu, nie ma tych pól.
            if args[0].is_undefined() { vec![e.into()] } else { args }
        } else {
            vec![e.into()]
        };
        let out = if vm.is_function(callback) { vm.call(callback, this, &args) } else { Ok(Value::UNDEFINED) };
        out.map(|r| {
            let d = vm.host_data_mut::<EventData>(e).unwrap();
            let stop = match name {
                "beforeunload" => !r.is_null() && !r.is_undefined(),
                _ if args.len() > 1 => r == Value::TRUE,
                _ => r == Value::FALSE,
            };
            d.canceled |= stop && d.cancelable;
        })
    } else if vm.is_function(callback) {
        vm.call(callback, this, &[e.into()]).map(drop)
    } else {
        vm.get_v(callback, w.keys.handle_event).and_then(|f| {
            if !vm.is_function(f) {
                return Err(vm.type_error("EventListener.handleEvent is not a function"));
            }
            vm.call(f, callback, &[e.into()]).map(drop)
        })
    };
    w.event.set(keep.get(vm));
    w.outer.set(outer);
    if let Err(t) = out {
        report(vm, t)?;
    }
    // Poza skryptem mikrozadania biegną po każdym nasłuchu.
    if outer { crate::checkpoint(vm) } else { Ok(()) }
}

// --- Błędy ---

/// An uncaught exception as another thread can see it.
pub(crate) struct Failure {
    message: String,
    file: String,
    line: u32,
    column: u32,
    /// The text for the console.
    pub shown: String,
}

impl Failure {
    /// One with no place in the code.
    pub fn plain(message: &str) -> Failure {
        Failure { message: message.into(), file: String::new(), line: 0, column: 0, shown: message.into() }
    }
}

/// The event `error` with an uncaught exception. Tells whether nobody handled it.
pub(crate) fn fail(vm: &mut Vm, target: Value, f: &Failure, error: Value) -> R<bool> {
    let fields = [("message", vm.string(&*f.message)), ("filename", vm.string(&*f.file)), ("lineno", Value::int(f.line as i32)), ("colno", Value::int(f.column as i32)), ("error", error)];
    fire(vm, target, "ErrorEvent", "error", (false, true, false), &fields)
}

/// Reports a failure to the window, and what a worker doesn't handle to the page that started it.
pub(crate) fn failed(vm: &mut Vm, f: Failure, error: Value) -> R<()> {
    let w = world(vm);
    // An error in the handler of errors only goes to the console.
    if !w.reporting.replace(true) {
        let window = vm.global().into();
        let out = fail(vm, window, &f, error);
        w.reporting.set(false);
        if !out? {
            return Ok(());
        }
    }
    w.print("error", &f.shown);
    if let (Some(inside), Some(agent)) = (w.worker.get(), w.agent.upgrade()) {
        inside.tell(&agent, crate::messages::Parcel::Error(f));
    }
    Ok(())
}

/// Reports an uncaught exception as the event `error` of the window. An interruption of the script goes on.
pub(crate) fn report(vm: &mut Vm, t: Throw) -> R<()> {
    if t.is_termination() {
        return Err(t);
    }
    let value = t.value();
    let f = describe(vm, t);
    // A plain value has no place in the code, but while a script runs for the first time, it is known which one that is.
    let w = world(vm);
    if w.is_muted(&f.file) || f.file.is_empty() && w.scripts.borrow().quiet {
        return failed(vm, Failure { shown: f.shown, ..Failure::plain("Script error.") }, Value::NULL);
    }
    failed(vm, f, value)
}

pub(crate) fn describe(vm: &mut Vm, t: Throw) -> Failure {
    let info = vm.describe(t);
    let shown = if info.stack.is_empty() { &info.message } else { &info.stack };
    let file = if info.file.starts_with(INTERNAL) { "" } else { &info.file };
    Failure { message: format!("Uncaught {}", info.message), file: file.to_owned(), line: info.line, column: info.column, shown: format!("Uncaught {shown}") }
}

/// How long nothing may move before a scroll counts as finished, in milliseconds.
const SCROLLED: f64 = 100.0;

/// Orders `scrollend` for when `target` comes to rest: every further movement puts it off.
fn end_scroll_later(vm: &mut Vm, target: Value) {
    let (w, Some(o)) = (world(vm), target.as_obj()) else { return };
    let old = vm.hidden(o, w.keys.scrolled).as_int();
    let f = vm.native_fn_with("", 0, end_scroll, vec![]).into();
    let mut t = w.timers.borrow_mut();
    old.into_iter().for_each(|id| t.stop(id as u32));
    let id = t.later(w.now(), SCROLLED, f, target);
    drop(t);
    vm.set_hidden(o, w.keys.scrolled, Value::int(id as i32));
}

fn end_scroll(vm: &mut Vm, a: Args) -> R {
    let target = a.at(vm, 0);
    let page = as_node(vm, target) == Some(NodeId::ROOT);
    fire_simple(vm, target, "scrollend", page)?;
    Ok(Value::UNDEFINED)
}

/// Rozsyła zdarzenia, które strona wywołała sama. Środek skryptu widzi od razu tylko zmianę fokusu, reszta czeka na koniec zadania.
pub(crate) fn notes(vm: &mut Vm) -> R<()> {
    let w = world(vm);
    // Nasłuch, który znów przesuwa stronę, nie może trzymać nas tu w nieskończoność.
    for _ in 0..20 {
        let outer = w.outer.get();
        let mut list = if outer { w.later.take() } else { vec![] };
        list.extend(w.host.borrow_mut().notes());
        if list.is_empty() {
            break;
        }
        for n in list {
            match n {
                Note::Focus { from, to } => focus_moved(vm, from, to)?,
                n if !outer => w.later.borrow_mut().push(n),
                Note::Scroll(n) => {
                    let target = wrap(vm, n.unwrap_or(NodeId::ROOT));
                    fire_simple(vm, target, "scroll", n.is_none())?;
                    end_scroll_later(vm, target);
                }
                Note::Resource { node, ok } => crate::scripts::resource(vm, node, ok)?,
                Note::Blob(url) => {
                    let content = rf_net::Url::parse(&url).and_then(|u| crate::net::blob(vm, &u));
                    w.host.borrow_mut().blob(&url, content);
                }
                Note::Fonts if w.exports.borrow().contains_key("fontsTick") => _ = crate::call_export(vm, "fontsTick", &[])?,
                Note::Fonts => {}
                Note::Painted => {
                    w.reach(Stage::Painted);
                    if w.exports.borrow().contains_key("paintTick") {
                        crate::call_export(vm, "paintTick", &[])?;
                    }
                }
                Note::Changed(n) => {
                    let target = wrap(vm, n);
                    fire_simple(vm, target, "change", true)?;
                }
                Note::Media { node, event } => crate::media::happened(vm, node, event)?,
                Note::Motion(e) => moved(vm, &e)?,
            }
        }
    }
    Ok(())
}

/// Zdarzenie przejścia albo animacji.
fn moved(vm: &mut Vm, e: &rf_css::motion::Event) -> R<()> {
    let (iface, name) = if e.kind.starts_with("animation") { ("AnimationEvent", "animationName") } else { ("TransitionEvent", "propertyName") };
    let target = wrap(vm, e.place.0);
    let list = [(name, vm.string(&*e.name)), ("elapsedTime", Value::num(e.elapsed)), ("pseudoElement", vm.string(e.place.1.map_or("", |p| p.css())))];
    fire(vm, target, iface, e.kind, (true, e.kind == "transitionend", false), &list).map(drop)
}

fn focus_moved(vm: &mut Vm, from: Option<NodeId>, to: Option<NodeId>) -> R<()> {
    for (n, other, kinds) in [(from, to, ["blur", "focusout"]), (to, from, ["focus", "focusin"])] {
        let Some(n) = n else { continue };
        for (kind, bubbles) in kinds.into_iter().zip([false, true]) {
            if wanted(vm, kind) {
                let (target, other) = (wrap(vm, n), wrap_opt(vm, other));
                fire(vm, target, "FocusEvent", kind, (bubbles, false, true), &[("relatedTarget", other)])?;
            }
        }
    }
    Ok(())
}

/// Zgłasza obietnice odrzucone bez obsługi. Wywoływane po mikrozadaniach.
pub(crate) fn rejections(vm: &mut Vm) -> R<()> {
    for (promise, reason) in vm.take_rejections() {
        let (p, r) = (promise.get(vm), reason.get(vm));
        let window = vm.global().into();
        let w = world(vm);
        let muted = !w.muted.borrow().is_empty() && w.is_muted(&vm.describe(Throw::new(r)).file);
        if muted || fire(vm, window, "PromiseRejectionEvent", "unhandledrejection", (false, true, false), &[("promise", p), ("reason", r)])? {
            let info = vm.describe(Throw::new(r));
            let shown = if info.stack.is_empty() { info.message } else { info.stack };
            w.print("error", &format!("Uncaught (in promise) {shown}"));
        }
    }
    Ok(())
}
