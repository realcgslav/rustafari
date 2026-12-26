//! `HTMLElement` i interfejsy poszczególnych elementów, w tym pola formularzy i skutki kliknięcia.

use crate::{
    chunks, element, events, frames,
    host::{Fit, Travel},
    iface::{self, Attr, BASE, Iface, Method},
    lists::{self, Query},
    mutate, node, scripts, style,
    world::{R, arg_text, as_node, dom_err, part, this_element, world, wrap, wrap_as, wrap_opt},
};
use rf_css::style::Position;
use rf_dom::{Control, Document, NodeData, NodeId, Ns};
use rf_js::{Args, HostClass, Marker, ObjId, PropKey, Value, Vm};
use std::any::Any;

/// Funkcje, których treść jest w plikach JS. Element idzie jako pierwszy argument.
macro_rules! forward {
    ($($name:ident $export:literal;)*) => { $(fn $name(vm: &mut Vm, a: Args) -> R { chunks::forward(vm, a, $export) })* };
}

fn text_of(vm: &mut Vm, n: NodeId, attr: &str) -> String {
    world(vm).doc(|d| d.attr(n, attr).unwrap_or_default().to_owned())
}

/// Metoda elementów, w których może leżeć inna strona.
const GET_SVG: &[Method] = &[("getSVGDocument", 0, frames::content_document)];

// --- Konstruktor ---

/// `HTMLElement()` działa tylko w klasie zarejestrowanej przez `customElements.define`.
pub(crate) fn new_element(vm: &mut Vm, a: Args) -> R {
    let w = world(vm);
    let i = w.reactions.borrow().defs.iter().position(|d| Some(d.ctor) == a.new_target.as_obj());
    let Some(i) = i.filter(|_| a.is_new()) else { return Err(vm.type_error("Illegal constructor")) };
    let proto = iface::proto_for(vm, &a, "HTMLElement")?;
    let waiting = w.reactions.borrow().defs[i].stack.last().copied();
    if let Some(slot) = waiting {
        let Some(n) = slot else { return Err(vm.type_error("This instance is already constructed")) };
        *w.reactions.borrow_mut().defs[i].stack.last_mut().unwrap() = None;
        let o = wrap(vm, n);
        vm.set_prototype(o.as_obj().unwrap(), Some(proto));
        return Ok(o);
    }
    mutate::full(vm)?;
    let tag = w.reactions.borrow().defs[i].tag.clone();
    let n = w.edit(|d| d.create_element(&tag));
    let o = wrap_as(vm, n, proto);
    w.reactions.borrow_mut().custom.insert(n, i);
    Ok(o)
}

// --- dataset ---

pub(crate) struct Dataset;
struct Owner(Value);

fn data_attr(name: &str) -> Option<String> {
    let mut out = String::from("data-");
    let b = name.as_bytes();
    for (i, c) in name.char_indices() {
        if c == '-' && b.get(i + 1).is_some_and(u8::is_ascii_lowercase) {
            return None;
        }
        if c.is_ascii_uppercase() {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
    }
    Some(out)
}

impl HostClass for Dataset {
    fn exotic(&self) -> bool {
        true
    }
    fn overrides(&self) -> bool {
        true
    }
    fn writable(&self) -> bool {
        true
    }
    fn get(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> R<Option<Value>> {
        let Some(name) = (!vm.is_symbol(key)).then(|| vm.key_text(key)).and_then(|k| data_attr(&k)) else { return Ok(None) };
        let n = as_node(vm, vm.host_data::<Owner>(this).unwrap().0).unwrap();
        let v = world(vm).doc(|d| d.attr(n, &name).map(str::to_owned));
        Ok(v.map(|v| vm.string(v)))
    }
    fn set(&self, vm: &mut Vm, this: ObjId, key: PropKey, value: Value) -> R<bool> {
        if vm.is_symbol(key) {
            return Ok(false);
        }
        let text = vm.key_text(key);
        let Some(name) = data_attr(&text) else { return Err(dom_err(vm, "SyntaxError", &format!("'{text}' is not a valid property name."))) };
        if !element::valid_attr_name(&name) {
            return Err(dom_err(vm, "InvalidCharacterError", &format!("'{text}' is not a valid property name.")));
        }
        let v = vm.to_text(value)?;
        let n = as_node(vm, vm.host_data::<Owner>(this).unwrap().0).unwrap();
        mutate::set_attr(vm, n, &name, Some(&v))?;
        Ok(true)
    }
    fn delete(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> R<Option<bool>> {
        let Some(name) = (!vm.is_symbol(key)).then(|| vm.key_text(key)).and_then(|k| data_attr(&k)) else { return Ok(None) };
        let n = as_node(vm, vm.host_data::<Owner>(this).unwrap().0).unwrap();
        mutate::set_attr(vm, n, &name, None)?;
        Ok(Some(true))
    }
    fn keys(&self, vm: &mut Vm, this: ObjId) -> R<Vec<PropKey>> {
        let n = as_node(vm, vm.host_data::<Owner>(this).unwrap().0).unwrap();
        let names: Vec<String> = world(vm).doc(|d| {
            let own = d.attrs(n).filter_map(|(k, _)| d.names.str(k).strip_prefix("data-").map(str::to_owned));
            own.filter(|s| !s.bytes().any(|b| b.is_ascii_uppercase())).collect()
        });
        let camel = |s: String| {
            let mut out = String::new();
            let mut it = s.chars().peekable();
            while let Some(c) = it.next() {
                match it.peek() {
                    Some(l) if c == '-' && l.is_ascii_lowercase() => {
                        out.push(l.to_ascii_uppercase());
                        it.next();
                    }
                    _ => out.push(c),
                }
            }
            out
        };
        Ok(names.into_iter().map(|s| vm.key(&camel(s))).collect())
    }
    fn trace(&self, data: &dyn Any, m: &mut Marker) {
        if let Some(o) = data.downcast_ref::<Owner>() {
            m.value(o.0);
        }
    }
}

fn dataset(vm: &mut Vm, a: Args) -> R {
    this_element(vm, &a)?;
    part(vm, a.this, "dataset", |vm| {
        let proto = iface::proto(vm, "DOMStringMap");
        let class = world(vm).classes.dataset.clone();
        Ok(vm.new_host_object(class, proto, Box::new(Owner(a.this))).into())
    })
}

// --- HTMLElement ---

/// Tekst tak, jak widać go na ekranie: bez ukrytych elementów, z końcami wierszy między blokami.
/// Elementy, które rysują się same, więc ich treść nie jest tekstem strony.
fn opaque(tag: &str) -> bool {
    matches!(tag, "img" | "input" | "textarea" | "select" | "canvas" | "video" | "audio" | "iframe" | "object" | "embed" | "progress" | "meter")
}
fn inner_text(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let w = world(vm);
    if !w.doc(|d| d.is_connected(n)) || w.host.borrow_mut().css(n, "", "display").as_deref() == Some("none") {
        let s = w.doc(|d| node::text_of(d, n));
        return Ok(vm.string(s));
    }
    let mut out = String::new();
    // Ile końców wierszy trzeba wstawić przed następnym tekstem i czy czeka odstęp.
    let (mut lines, mut space) = (0usize, false);
    // Czy tuż przed tekstem stoi obraz albo inny element w wierszu, przy którym odstęp zostaje.
    let mut solid = false;
    let mut todo: Vec<(NodeId, bool)> = w.doc(|d| std::iter::successors(d.last_child(n).filter(|_| !opaque(d.tag(n).unwrap_or_default())), |&c| d.prev(c)).map(|c| (c, true)).collect());
    let mut blocks: Vec<usize> = Vec::new();
    while let Some((c, open)) = todo.pop() {
        // The styles of what has no boxes come from the top each time, which can take long.
        vm.check_limits()?;
        if !open {
            lines = lines.max(blocks.pop().unwrap_or(0));
            continue;
        }
        let (data, tag) = w.doc(|d| (d.data(c), d.tag(c).unwrap_or_default().to_owned()));
        match data {
            NodeData::Text(_) => {
                let parent = w.doc(|d| d.parent(c)).unwrap();
                let css = |name: &str| w.host.borrow_mut().css(parent, "", name).unwrap_or_default();
                if matches!(&*css("visibility"), "hidden" | "collapse") {
                    continue;
                }
                let white = css("white-space");
                let keep = (white.starts_with("pre") || white == "break-spaces") && white != "pre-line";
                let text = w.doc(|d| d.text(c).unwrap_or_default().to_owned());
                let text = match &*css("text-transform") {
                    "uppercase" => text.to_uppercase(),
                    "lowercase" => text.to_lowercase(),
                    "capitalize" => {
                        let mut start = true;
                        let up = |c: char| if std::mem::replace(&mut start, !c.is_alphanumeric()) { c.to_uppercase().collect() } else { vec![c] };
                        text.chars().flat_map(up).collect()
                    }
                    _ => text,
                };
                for ch in text.chars() {
                    let end = ch == '\n' && white == "pre-line";
                    if !keep && ch.is_ascii_whitespace() && !end {
                        space = true;
                        continue;
                    }
                    if lines > 0 {
                        if !out.is_empty() {
                            out.extend(std::iter::repeat_n('\n', lines));
                        }
                    } else if space && !end && (solid || !out.is_empty() && !out.ends_with(['\n', '\t'])) {
                        out.push(' ');
                    }
                    (lines, space, solid) = (0, false, false);
                    out.push(ch);
                }
            }
            NodeData::Element { .. } if tag == "br" => {
                if lines > 0 && !out.is_empty() {
                    out.extend(std::iter::repeat_n('\n', lines));
                }
                (lines, space) = (0, false);
                out.push('\n');
            }
            NodeData::Element { .. } if !matches!(&*tag, "script" | "style" | "noscript" | "template" | "defs" | "clipPath" | "mask" | "marker" | "symbol" | "stop" | "title" | "desc") => {
                let display = w.host.borrow_mut().css(c, "", "display").unwrap_or_default();
                if display == "none" {
                    continue;
                }
                if display.starts_with("inline-") || display.starts_with("inline") && opaque(&tag) {
                    if space && lines == 0 && !out.is_empty() && !out.ends_with(['\n', ' ']) {
                        out.push(' ');
                    }
                    (space, solid) = (false, true);
                }
                if opaque(&tag) {
                    lines = lines.max(usize::from(!display.starts_with("inline")));
                    continue;
                }
                let gap = match &*display {
                    _ if tag == "p" => 2,
                    d if d.starts_with("inline") || d == "contents" => 0,
                    "table-cell" => {
                        if w.doc(|d| d.children(d.parent(c).unwrap()).find(|&s| d.element_name(s).is_some())) != Some(c) {
                            out.push('\t');
                        }
                        0
                    }
                    _ => 1,
                };
                lines = lines.max(gap);
                blocks.push(gap);
                todo.push((c, false));
                todo.extend(w.doc(|d| std::iter::successors(d.last_child(c), |&c| d.prev(c)).map(|c| (c, true)).collect::<Vec<_>>()));
            }
            _ => {}
        }
    }
    Ok(vm.string(out))
}

/// Tekst z argumentu z jednolitymi końcami wierszy.
fn plain_arg(vm: &mut Vm, a: &Args) -> R<String> {
    let v = a.at(vm, 0);
    Ok(if v.is_null() { String::new() } else { vm.to_text(v)? }.replace("\r\n", "\n").replace('\r', "\n"))
}
/// Fragment z tekstem, w którym końce wierszy to `<br>`.
fn rich(vm: &mut Vm, n: NodeId, s: &str) -> R<NodeId> {
    mutate::full(vm)?;
    let w = world(vm);
    let f = w.edit(|d| {
        let f = d.create_fragment();
        for (i, l) in s.split('\n').enumerate() {
            if i > 0 {
                let b = d.create_element("br");
                d.append(f, b);
            }
            if !l.is_empty() || !s.contains('\n') {
                let t = d.create_text(l);
                d.append(f, t);
            }
        }
        f
    });
    mutate::own(vm, f, w.owner(n));
    Ok(f)
}
fn set_inner_text(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = plain_arg(vm, &a)?;
    if s.contains('\n') {
        let f = rich(vm, n, &s)?;
        mutate::replace_all(vm, n, Some(f))?;
    } else {
        node::replace_text(vm, n, &s)?;
    }
    Ok(Value::UNDEFINED)
}
/// Zastępuje element tekstem i skleja go z sąsiednim tekstem.
fn set_outer_text(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = plain_arg(vm, &a)?;
    let w = world(vm);
    let Some(parent) = w.doc(|d| d.parent(n)) else { return Err(dom_err(vm, "NoModificationAllowedError", "The element has no parent.")) };
    let (before, after) = w.doc(|d| (d.prev(n), d.next(n)));
    let f = rich(vm, n, &s)?;
    mutate::replace(vm, parent, f, n)?;
    // Od końca, żeby połączony tekst został w pierwszym z węzłów.
    for right in [after, before.and_then(|b| w.doc(|d| d.next(b)))].into_iter().flatten() {
        let joined = w.doc(|d| Some((d.prev(right)?, d.text(d.prev(right)?)?.to_owned() + d.text(right)?)));
        if let Some((left, text)) = joined {
            node::set_data(vm, left, &text)?;
            mutate::remove(vm, right)?;
        }
    }
    Ok(Value::UNDEFINED)
}

fn hidden(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = world(vm).doc(|d| d.attr(n, "hidden").map(|v| v.eq_ignore_ascii_case("until-found")));
    Ok(match v {
        Some(true) => vm.string("until-found"),
        v => v.is_some().into(),
    })
}
fn set_hidden(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let until = v.as_str().is_some() && vm.to_text(v)? == "until-found";
    let on = vm.truthy(v);
    mutate::set_attr(vm, n, "hidden", on.then_some(if until { "until-found" } else { "" }))?;
    Ok(Value::UNDEFINED)
}

fn focusable(d: &Document, n: NodeId) -> bool {
    if d.control(n).is_some() {
        return !d.is_disabled(n) && d.control(n) != Some(Control::Hidden);
    }
    d.attr(n, "tabindex").is_some_and(|t| t.trim().parse::<i32>().is_ok())
        || (d.is_html(n, "a") || d.is_html(n, "area")) && d.attr(n, "href").is_some()
        || d.is_html(n, "summary")
        || d.is_html(n, "iframe")
        || d.editing_host(n) == Some(n)
}
fn tab_index(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = world(vm).doc(|d| {
        let own = d.attr(n, "tabindex").and_then(crate::reflect::integer);
        own.unwrap_or(if d.control(n).is_some() || focusable(d, n) { 0 } else { -1 })
    });
    Ok(Value::int(v as i32))
}
fn set_tab_index(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let v = vm.to_int32(v)?;
    mutate::set_attr(vm, n, "tabindex", Some(&v.to_string()))?;
    Ok(Value::UNDEFINED)
}

/// Atrybut z wartościami `true` i `false`, a bez niego domyślna.
fn yes_no(vm: &mut Vm, a: &Args, attr: &str, default: bool) -> R {
    let n = this_element(vm, a)?;
    let v = text_of(vm, n, attr).to_ascii_lowercase();
    Ok(match &*v {
        "true" | "yes" => true,
        "false" | "no" => false,
        _ => default,
    }
    .into())
}
fn set_yes_no(vm: &mut Vm, a: &Args, attr: &str, names: [&str; 2]) -> R {
    let n = this_element(vm, a)?;
    let v = a.at(vm, 0);
    let on = vm.truthy(v);
    mutate::set_attr(vm, n, attr, Some(names[on as usize]))?;
    Ok(Value::UNDEFINED)
}
fn draggable(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let default = world(vm).doc(|d| d.is_html(n, "img") || d.is_html(n, "a") && d.attr(n, "href").is_some());
    yes_no(vm, &a, "draggable", default)
}
fn set_draggable(vm: &mut Vm, a: Args) -> R {
    set_yes_no(vm, &a, "draggable", ["false", "true"])
}
fn spellcheck(vm: &mut Vm, a: Args) -> R {
    yes_no(vm, &a, "spellcheck", true)
}
fn set_spellcheck(vm: &mut Vm, a: Args) -> R {
    set_yes_no(vm, &a, "spellcheck", ["false", "true"])
}
fn translate(vm: &mut Vm, a: Args) -> R {
    yes_no(vm, &a, "translate", true)
}
fn set_translate(vm: &mut Vm, a: Args) -> R {
    set_yes_no(vm, &a, "translate", ["no", "yes"])
}
fn content_editable(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = world(vm).doc(|d| d.attr(n, "contenteditable").map(str::to_ascii_lowercase));
    Ok(vm.string(match v.as_deref() {
        Some("" | "true") => "true",
        Some("false") => "false",
        Some("plaintext-only") => "plaintext-only",
        _ => "inherit",
    }))
}
fn set_content_editable(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = arg_text(vm, &a, 0, "contentEditable")?.to_ascii_lowercase();
    match &*v {
        "inherit" => mutate::set_attr(vm, n, "contenteditable", None)?,
        "true" | "false" | "plaintext-only" => mutate::set_attr(vm, n, "contenteditable", Some(&v))?,
        _ => return Err(dom_err(vm, "SyntaxError", &format!("The value provided ('{v}') is not one of 'true', 'false', 'plaintext-only', or 'inherit'."))),
    }
    Ok(Value::UNDEFINED)
}
fn is_editable(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    Ok(world(vm).doc(|d| d.editing_host(n)).is_some().into())
}

/// Przodek, od którego liczą się `offsetTop` i `offsetLeft`.
fn parent_box(vm: &mut Vm, n: NodeId) -> Option<NodeId> {
    let w = world(vm);
    if !w.doc(|d| d.is_connected(n)) || w.doc(|d| d.is_html(n, "body")) {
        return None;
    }
    let mut h = w.host.borrow_mut();
    let position = h.position(n).map(|p| p.0);
    if !h.has_box(n) || position == Some(Position::Fixed) {
        return None;
    }
    let still = position == Some(Position::Static);
    let mut at = h.doc().flat_parent(n);
    while let Some(p) = at {
        let d = h.doc();
        if d.is_html(p, "body") || d.element_name(p).is_none() {
            break;
        }
        let cell = d.is_html(p, "td") || d.is_html(p, "th") || d.is_html(p, "table");
        if cell && still || h.position(p).is_some_and(|p| p.1) {
            break;
        }
        at = h.doc().flat_parent(p);
    }
    at.filter(|&p| h.doc().element_name(p).is_some())
}
fn offset_parent(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let p = parent_box(vm, n);
    Ok(wrap_opt(vm, p))
}
fn offset_edge(vm: &mut Vm, a: &Args, axis: usize) -> R {
    let n = this_element(vm, a)?;
    let w = world(vm);
    if !w.doc(|d| d.is_connected(n)) {
        return Ok(Value::ZERO);
    }
    let p = parent_box(vm, n);
    let mut h = w.host.borrow_mut();
    let (own, k) = h.metrics(n).map_or((0.0, 1.0), |m| (m.rect[axis] + [m.stuck.0, m.stuck.1][axis], m.scale()));
    let from = p.filter(|&p| !h.doc().is_html(p, "body")).and_then(|p| h.metrics(p)).map_or(0.0, |m| m.rect[axis] + m.border[if axis == 0 { 3 } else { 0 }]);
    Ok(Value::int(((own - from) / k).round() as i32))
}
fn offset_left(vm: &mut Vm, a: Args) -> R {
    offset_edge(vm, &a, 0)
}
fn offset_top(vm: &mut Vm, a: Args) -> R {
    offset_edge(vm, &a, 1)
}
fn offset_size(vm: &mut Vm, a: &Args, i: usize) -> R {
    let n = this_element(vm, a)?;
    let w = world(vm);
    let m = if w.doc(|d| d.is_connected(n)) { w.host.borrow_mut().metrics(n) } else { None };
    Ok(Value::int(m.map_or(0, |m| m.own().rect[i].round() as i32)))
}
fn offset_width(vm: &mut Vm, a: Args) -> R {
    offset_size(vm, &a, 2)
}
fn offset_height(vm: &mut Vm, a: Args) -> R {
    offset_size(vm, &a, 3)
}

pub(crate) const ATTRS: &[Attr] = &[
    ("style", style::inline, Some(style::set_inline)), ("dataset", dataset, None), ("innerText", inner_text, Some(set_inner_text)), ("outerText", inner_text, Some(set_outer_text)), ("hidden", hidden, Some(set_hidden)),
    ("tabIndex", tab_index, Some(set_tab_index)), ("draggable", draggable, Some(set_draggable)), ("spellcheck", spellcheck, Some(set_spellcheck)), ("translate", translate, Some(set_translate)),
    ("contentEditable", content_editable, Some(set_content_editable)), ("isContentEditable", is_editable, None), ("offsetParent", offset_parent, None), ("offsetLeft", offset_left, None),
    ("offsetTop", offset_top, None), ("offsetWidth", offset_width, None), ("offsetHeight", offset_height, None),
];

fn owner_svg(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = world(vm).doc(|d| d.ancestors(n).take_while(|&p| d.ns(p) == Some(Ns::Svg)).find(|&p| d.tag(p) == Some("svg")));
    Ok(wrap_opt(vm, s))
}
pub(crate) const FOREIGN: &[Attr] =
    &[("style", style::inline, Some(style::set_inline)), ("dataset", dataset, None), ("tabIndex", tab_index, Some(set_tab_index)), ("ownerSVGElement", owner_svg, None), ("viewportElement", owner_svg, None)];

fn click(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    click_node(vm, n)?;
    Ok(Value::UNDEFINED)
}
/// Kliknięcie wywołane przez skrypt albo klawiaturę.
pub(crate) fn click_node(vm: &mut Vm, n: NodeId) -> R<()> {
    let w = world(vm);
    if w.doc(|d| is_field(d, n) && d.is_disabled(n)) || !w.clicking.borrow_mut().insert(n) {
        return Ok(());
    }
    let (o, view) = (wrap(vm, n), vm.global().into());
    let e = events::make(vm, "PointerEvent", "click", (true, true, true), &[("view", view), ("detail", Value::int(1))]);
    let out = events::dispatch(vm, o, e);
    w.clicking.borrow_mut().remove(&n);
    out.map(drop)
}
fn focus(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let opt = a.at(vm, 0);
    let still = if opt.is_object() {
        let k = vm.key("preventScroll");
        let v = vm.get_v(opt, k)?;
        vm.truthy(v)
    } else {
        false
    };
    focus_node(vm, n, still)?;
    Ok(Value::UNDEFINED)
}
/// An element that takes the focus comes into view at once, unless `still`.
fn focus_node(vm: &mut Vm, n: NodeId, still: bool) -> R<()> {
    let w = world(vm);
    if w.doc(|d| d.is_connected(n) && focusable(d, n)) && w.host.borrow_mut().has_box(n) {
        let fresh = w.host.borrow().focus() != Some(n);
        w.host.borrow_mut().set_focus(Some(n));
        if fresh && !still {
            element::reveal(&w, n, [Fit::Needed; 2]);
        }
        events::notes(vm)?;
    }
    Ok(())
}
fn blur(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let w = world(vm);
    let mine = w.host.borrow().focus() == Some(n);
    if mine {
        w.host.borrow_mut().set_focus(None);
        events::notes(vm)?;
    }
    Ok(Value::UNDEFINED)
}
forward! {
    attach_internals "attachInternals";
    show_popover "showPopover";
    hide_popover "hidePopover";
    toggle_popover "togglePopover";
}
pub(crate) const FOCUS: &[Method] = &[("focus", 0, focus), ("blur", 0, blur)];
pub(crate) const METHODS: &[Method] = &[
    ("click", 0, click), ("focus", 0, focus), ("blur", 0, blur), ("attachInternals", 0, attach_internals), ("showPopover", 0, show_popover), ("hidePopover", 0, hide_popover), ("togglePopover", 0, toggle_popover),
];

// --- Skutki kliknięcia ---

pub(crate) enum Action {
    Nothing,
    /// Pola zaznaczone przed rozesłaniem zdarzenia i ich poprzedni stan.
    Check(NodeId, Vec<(NodeId, bool)>),
    Do(NodeId),
}

pub(crate) fn is_field(d: &Document, n: NodeId) -> bool {
    d.control(n).is_some() || d.is_html(n, "fieldset") || d.is_html(n, "optgroup") || d.is_html(n, "option")
}

fn is_link(d: &Document, n: NodeId) -> bool {
    (d.is_html(n, "a") || d.is_html(n, "area")) && d.attr(n, "href").is_some() || d.ns(n) == Some(Ns::Svg) && d.tag(n) == Some("a")
}

/// Pierwszy element na drodze kliknięcia, który na nie reaguje. Pola wyboru zmieniają się jeszcze przed nasłuchami.
pub(crate) fn before_click(vm: &mut Vm, path: &[NodeId]) -> Action {
    let w = world(vm);
    let found = w.doc(|d| {
        path.iter().copied().find(|&n| match d.control(n) {
            Some(Control::Check | Control::Radio | Control::Submit | Control::Image | Control::Reset | Control::Button) => true,
            Some(_) => d.has_picker(n),
            None => is_link(d, n) || d.is_html(n, "label") || d.is_html(n, "summary"),
        })
        // Adres może dopisać dopiero nasłuch kliknięcia.
        .or_else(|| path.iter().copied().find(|&n| d.is_html(n, "a")))
    });
    let label = path.first().copied().filter(|&n| w.host.borrow().on_label(n));
    let Some(n) = label.or(found) else { return Action::Nothing };
    let (kind, off) = w.doc(|d| (d.control(n), d.control(n).is_some() && d.is_disabled(n)));
    if off {
        return Action::Nothing;
    }
    match kind {
        Some(Control::Check) => {
            let was = w.doc(|d| d.is_checked(n));
            w.host.borrow_mut().set_checked(n, !was);
            Action::Check(n, vec![(n, was)])
        }
        Some(Control::Radio) => {
            let was: Vec<(NodeId, bool)> = w.doc(|d| group(d, n).into_iter().map(|r| (r, d.is_checked(r))).collect());
            set_checked(vm, n, true);
            Action::Check(n, was)
        }
        _ => Action::Do(n),
    }
}

fn group(d: &Document, n: NodeId) -> Vec<NodeId> {
    let mut g = d.radio_group(n);
    if !g.contains(&n) {
        g.push(n);
    }
    g
}

/// Zaznacza pole, a przy przycisku opcji odznacza resztę grupy.
fn set_checked(vm: &mut Vm, n: NodeId, on: bool) {
    let w = world(vm);
    let radio = w.doc(|d| d.control(n) == Some(Control::Radio));
    let others = if radio && on { w.doc(|d| group(d, n)) } else { vec![] };
    let mut h = w.host.borrow_mut();
    for r in others.into_iter().filter(|&r| r != n) {
        if h.doc().is_checked(r) {
            h.set_checked(r, false);
        }
    }
    h.set_checked(n, on);
}

pub(crate) fn after_click(vm: &mut Vm, action: Action, canceled: bool, trusted: bool) -> R<()> {
    let w = world(vm);
    match action {
        Action::Check(n, was) => {
            let same = was.iter().all(|&(r, on)| w.doc(|d| d.is_checked(r)) == on);
            if canceled {
                was.into_iter().for_each(|(r, on)| w.host.borrow_mut().set_checked(r, on));
            } else if !same && w.doc(|d| d.is_connected(n)) {
                changed(vm, n, "", "")?;
                let o = wrap(vm, n);
                events::fire_simple(vm, o, "change", true)?;
            }
            Ok(())
        }
        Action::Do(n) if !canceled => activate(vm, n, trusted),
        _ => Ok(()),
    }
}

/// Zdarzenie `input` po zmianie wartości pola.
pub(crate) fn changed(vm: &mut Vm, n: NodeId, kind: &str, data: &str) -> R<()> {
    let o = wrap(vm, n);
    if kind.is_empty() {
        return events::fire(vm, o, "Event", "input", (true, false, true), &[]).map(drop);
    }
    let data = if data.is_empty() { Value::NULL } else { vm.string(data) };
    let kind = vm.string(kind);
    events::fire(vm, o, "InputEvent", "input", (true, false, true), &[("inputType", kind), ("data", data)]).map(drop)
}

fn activate(vm: &mut Vm, n: NodeId, trusted: bool) -> R<()> {
    let w = world(vm);
    let (kind, form) = w.doc(|d| (d.control(n), d.control(n).and_then(|_| d.form_of(n))));
    match kind {
        // Zwykły `<button>` poza formularzem też otwiera okienka.
        Some(Control::Submit | Control::Image) if form.is_some() => return submit(vm, form.unwrap(), Some(n), true),
        Some(Control::Reset) => return form.map_or(Ok(()), |f| reset_form(vm, f)),
        Some(Control::Button) => return popover_target(vm, n),
        Some(_) => {
            w.host.borrow_mut().travel(Travel::Pick(n));
            return Ok(());
        }
        None => {}
    }
    if w.doc(|d| is_link(d, n)) {
        let href = text_of(vm, n, "href");
        let href = href.trim_start();
        if href.get(..11).is_some_and(|p| p.eq_ignore_ascii_case("javascript:")) {
            return scripts::run_url(vm, &href[11..]).map(drop);
        }
        if href.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("blob:")) {
            let arg = vm.string(href);
            let (data, kind) = (crate::call_export(vm, "blobData", &[arg])?, crate::call_export(vm, "blobType", &[arg])?);
            if let Some(data) = data.as_obj().and_then(|b| vm.bytes(b)).map(<[u8]>::to_vec) {
                let kind = vm.to_text(kind)?;
                w.host.borrow_mut().save(n, kind, data);
            }
            return Ok(());
        }
        let here = w.host.borrow_mut().follow(n);
        if let Some(u) = here {
            let (f, u) = (chunks::export(vm, "navigate")?, vm.string(u.to_string()));
            vm.call(f, Value::UNDEFINED, &[u])?;
        }
        return Ok(());
    }
    if w.doc(|d| d.is_html(n, "summary") || d.is_html(n, "details")) {
        let details = w.doc(|d| if d.is_html(n, "details") { Some(n) } else { d.parent(n).filter(|&p| d.is_html(p, "details") && d.summary(p) == Some(n)) });
        if let Some(p) = details {
            let open = w.doc(|d| d.attr(p, "open").is_some());
            mutate::set_attr(vm, p, "open", (!open).then_some(""))?;
            let o = wrap(vm, p);
            events::fire_simple(vm, o, "toggle", false)?;
        }
        return Ok(());
    }
    if let Some(c) = labeled(vm, n).filter(|_| w.doc(|d| d.is_html(n, "label"))) {
        if trusted {
            focus_node(vm, c, true)?;
        }
        return click_node(vm, c);
    }
    Ok(())
}

fn popover_target(vm: &mut Vm, n: NodeId) -> R<()> {
    if world(vm).doc(|d| d.attr(n, "popovertarget").is_none() && d.attr(n, "commandfor").is_none()) {
        return Ok(());
    }
    let f = chunks::export(vm, "invokeTarget")?;
    let o = wrap(vm, n);
    vm.call(f, Value::UNDEFINED, &[o]).map(drop)
}

/// Pole, do którego należy etykieta.
fn labeled(vm: &Vm, label: NodeId) -> Option<NodeId> {
    let field = |d: &Document, c: NodeId| d.control(c).is_some_and(|k| k != Control::Hidden) || d.is_html(c, "meter") || d.is_html(c, "progress") || d.is_html(c, "output");
    world(vm).doc(|d| match d.attr(label, "for") {
        Some(id) => d.descendants(d.root(label)).find(|&c| d.attr(c, "id") == Some(id)).filter(|&c| field(d, c)),
        None => d.descendants(label).find(|&c| field(d, c)),
    })
}

/// Wysyła formularz tak jak przycisk: ze sprawdzeniem pól i zdarzeniem `submit`.
pub(crate) fn submit(vm: &mut Vm, form: NodeId, button: Option<NodeId>, check: bool) -> R<()> {
    let w = world(vm);
    if !w.doc(|d| d.is_connected(form)) || !w.clicking.borrow_mut().insert(form) {
        return Ok(());
    }
    let out = submit_once(vm, form, button, check);
    w.clicking.borrow_mut().remove(&form);
    out
}

fn submit_once(vm: &mut Vm, form: NodeId, button: Option<NodeId>, check: bool) -> R<()> {
    let w = world(vm);
    let o = wrap(vm, form);
    let free = w.doc(|d| d.attr(form, "novalidate").is_some() || button.is_some_and(|b| d.attr(b, "formnovalidate").is_some()));
    if check && !free {
        let f = chunks::export(vm, "reportValidity")?;
        let ok = vm.call(f, Value::UNDEFINED, &[o])?;
        if !vm.truthy(ok) {
            return Ok(());
        }
    }
    let by = wrap_opt(vm, button);
    if !events::fire(vm, o, "SubmitEvent", "submit", (true, true, false), &[("submitter", by)])? || !w.doc(|d| d.is_connected(form)) {
        return Ok(());
    }
    let method = button.map(|b| text_of(vm, b, "formmethod")).filter(|m| !m.is_empty()).unwrap_or_else(|| text_of(vm, form, "method"));
    if method.eq_ignore_ascii_case("dialog") {
        let dialog = w.doc(|d| d.ancestors(form).find(|&p| d.is_html(p, "dialog")));
        if let Some(p) = dialog {
            let v = button.and_then(|b| w.doc(|d| d.attr(b, "value").map(str::to_owned)));
            let (f, args) = (chunks::export(vm, "closeDialog")?, [wrap(vm, p), v.map_or(Value::UNDEFINED, |v| vm.string(v))]);
            vm.call(f, Value::UNDEFINED, &args)?;
        }
        return Ok(());
    }
    w.host.borrow_mut().travel(Travel::Submit { form, button });
    Ok(())
}

pub(crate) fn reset_form(vm: &mut Vm, form: NodeId) -> R<()> {
    let o = wrap(vm, form);
    if events::fire(vm, o, "Event", "reset", (true, true, false), &[])? {
        world(vm).host.borrow_mut().reset(form);
    }
    Ok(())
}

// --- Pola ---

fn control(vm: &Vm, n: NodeId) -> Option<Control> {
    world(vm).doc(|d| d.control(n))
}

fn value(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = value_of(vm, n);
    Ok(vm.string(s))
}
pub(crate) fn value_of(vm: &Vm, n: NodeId) -> String {
    world(vm).doc(|d| match d.control(n) {
        Some(Control::Select) => chosen(d, n).map_or(String::new(), |o| d.value(o).into_owned()),
        // Strona nie może poznać ścieżki, więc zawsze widzi taką samą zmyśloną.
        Some(Control::File) => d.files(n).first().map_or(String::new(), |f| format!("C:\\fakepath\\{}", f.name)),
        Some(Control::Range) => d.range(n).value.to_string(),
        Some(Control::Color) if !d.value(n).starts_with('#') => "#000000".into(),
        Some(Control::Text | Control::Password) => d.value(n).replace(['\n', '\r'], ""),
        _ => d.value(n).into_owned(),
    })
}
/// Wybrana pozycja. Lista wielokrotna bez zaznaczenia nie ma żadnej.
fn chosen(d: &Document, select: NodeId) -> Option<NodeId> {
    if d.is_listbox(select) { d.options(select).find(|&o| d.is_checked(o)) } else { d.selected(select) }
}
fn set_value(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let s = if v.is_null() { String::new() } else { vm.to_text(v)? };
    match control(vm, n) {
        Some(Control::Select) => {
            let o = world(vm).doc(|d| d.options(n).find(|&o| d.value(o) == s));
            select_only(vm, n, o);
        }
        Some(Control::Text | Control::Password | Control::TextArea | Control::Range | Control::Color) => world(vm).host.borrow_mut().set_value(n, &s),
        Some(Control::File) if s.is_empty() => world(vm).host.borrow_mut().set_value(n, ""),
        Some(Control::File) => return Err(dom_err(vm, "InvalidStateError", "This input element accepts a filename, which may only be programmatically set to the empty string.")),
        _ => mutate::set_attr(vm, n, "value", Some(&s))?,
    }
    Ok(Value::UNDEFINED)
}
fn default_text(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = world(vm).doc(|d| node::text_of(d, n));
    Ok(vm.string(s))
}
fn set_default_text(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let s = vm.to_text(v)?;
    node::replace_text(vm, n, &s)?;
    Ok(Value::UNDEFINED)
}
fn text_length(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    Ok(Value::int(value_of(vm, n).encode_utf16().count() as i32))
}
fn checked(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    Ok(world(vm).doc(|d| d.is_checked(n)).into())
}
fn set_checked_attr(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let on = vm.truthy(v);
    set_checked(vm, n, on);
    Ok(Value::UNDEFINED)
}

const INPUTS: &[&str] = &[
    "hidden", "text", "search", "tel", "url", "email", "password", "date", "month", "week", "time", "datetime-local", "number", "range", "color", "checkbox", "radio", "file", "submit", "image", "reset", "button",
];
fn input_type(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let t = text_of(vm, n, "type").to_ascii_lowercase();
    Ok(vm.string(INPUTS.iter().find(|i| **i == t).copied().unwrap_or("text")))
}
fn button_type(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let t = text_of(vm, n, "type").to_ascii_lowercase();
    Ok(vm.string(if t == "button" || t == "reset" { t } else { "submit".into() }))
}
fn set_type(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = arg_text(vm, &a, 0, "type")?;
    mutate::set_attr(vm, n, "type", Some(&v))?;
    Ok(Value::UNDEFINED)
}
fn textarea_type(vm: &mut Vm, _: Args) -> R {
    Ok(vm.string("textarea"))
}
fn select_type(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let many = world(vm).doc(|d| d.attr(n, "multiple").is_some());
    Ok(vm.string(if many { "select-multiple" } else { "select-one" }))
}
fn form_owner(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let f = world(vm).doc(|d| d.form_of(n));
    Ok(wrap_opt(vm, f))
}
fn labels(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let all: Vec<NodeId> = world(vm).doc(|d| d.descendants(d.root(n)).filter(|&l| d.is_html(l, "label")).collect());
    let own = all.into_iter().filter(|&l| labeled(vm, l) == Some(n)).collect();
    Ok(lists::fixed(vm, own))
}
fn label_control(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let c = labeled(vm, n);
    Ok(wrap_opt(vm, c))
}

/// Zaznaczenie w polu tekstowym w jednostkach UTF-16. Pola innych rodzajów go nie mają.
fn range(vm: &mut Vm, a: &Args) -> R<Option<(NodeId, String, usize, usize)>> {
    let n = this_element(vm, a)?;
    let w = world(vm);
    let kind = text_of(vm, n, "type").to_ascii_lowercase();
    if !w.doc(|d| d.is_editable(n)) || matches!(&*kind, "email" | "number" | "date" | "time" | "month" | "week" | "datetime-local") {
        return Ok(None);
    }
    let s = value_of(vm, n);
    let (from, to) = w.host.borrow().selection(n);
    let units = |b: usize| s.get(..b.min(s.len())).map_or(0, |p| p.encode_utf16().count());
    let r = (units(from), units(to));
    Ok(Some((n, s, r.0, r.1)))
}
fn bytes(s: &str, units: usize) -> usize {
    let mut left = units;
    s.char_indices().find(|(_, c)| {
        let done = left == 0;
        left = left.saturating_sub(c.len_utf16());
        done
    }).map_or(s.len(), |c| c.0)
}
fn put_range(vm: &Vm, n: NodeId, s: &str, from: usize, to: usize) {
    let to = to.max(from.min(to));
    world(vm).host.borrow_mut().set_selection(n, bytes(s, from.min(to)), bytes(s, to));
}
fn selection_start(vm: &mut Vm, a: Args) -> R {
    Ok(range(vm, &a)?.map_or(Value::NULL, |r| Value::int(r.2 as i32)))
}
fn selection_end(vm: &mut Vm, a: Args) -> R {
    Ok(range(vm, &a)?.map_or(Value::NULL, |r| Value::int(r.3 as i32)))
}
fn no_range(vm: &mut Vm) -> rf_js::Throw {
    dom_err(vm, "InvalidStateError", "The input element's type does not support selection.")
}
fn set_selection_start(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let v = vm.to_int32(v)?.max(0) as usize;
    match range(vm, &a)? {
        Some((n, s, _, to)) => put_range(vm, n, &s, v, to.max(v)),
        None => return Err(no_range(vm)),
    }
    Ok(Value::UNDEFINED)
}
fn set_selection_end(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let v = vm.to_int32(v)?.max(0) as usize;
    match range(vm, &a)? {
        Some((n, s, from, _)) => put_range(vm, n, &s, from.min(v), v),
        None => return Err(no_range(vm)),
    }
    Ok(Value::UNDEFINED)
}
fn direction(vm: &mut Vm, a: Args) -> R {
    Ok(if range(vm, &a)?.is_some() { vm.string("none") } else { Value::NULL })
}
fn show_picker(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    world(vm).host.borrow_mut().travel(Travel::Pick(n));
    Ok(Value::UNDEFINED)
}
fn nothing(_: &mut Vm, _: Args) -> R {
    Ok(Value::UNDEFINED)
}
fn set_selection_range(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 2, "setSelectionRange")?;
    let (x, y) = (a.at(vm, 0), a.at(vm, 1));
    let (x, y) = (vm.to_int32(x)?.max(0) as usize, vm.to_int32(y)?.max(0) as usize);
    match range(vm, &a)? {
        Some((n, s, ..)) => put_range(vm, n, &s, x.min(y), y),
        None => return Err(no_range(vm)),
    }
    Ok(Value::UNDEFINED)
}
fn select_text(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    if world(vm).doc(|d| d.is_editable(n)) {
        let s = value_of(vm, n);
        focus_node(vm, n, true)?;
        world(vm).host.borrow_mut().set_selection(n, 0, s.len());
        let o = wrap(vm, n);
        events::fire_simple(vm, o, "select", true)?;
    }
    Ok(Value::UNDEFINED)
}
fn set_range_text(vm: &mut Vm, a: Args) -> R {
    let new = arg_text(vm, &a, 0, "setRangeText")?;
    let Some((n, s, mut from, mut to)) = range(vm, &a)? else { return Err(no_range(vm)) };
    if a.len() > 2 {
        let (x, y) = (a.at(vm, 1), a.at(vm, 2));
        (from, to) = (vm.to_int32(x)?.max(0) as usize, vm.to_int32(y)?.max(0) as usize);
    }
    let (b0, b1) = (bytes(&s, from), bytes(&s, to.max(from)));
    let out = format!("{}{new}{}", &s[..b0], &s[b1..]);
    let w = world(vm);
    w.host.borrow_mut().set_value(n, &out);
    w.host.borrow_mut().set_selection(n, b0 + new.len(), b0 + new.len());
    Ok(Value::UNDEFINED)
}

forward! {
    validity "validity";
    validation_message "validationMessage";
    will_validate "willValidate";
    check_validity "checkValidity";
    report_validity "reportValidity";
    set_custom_validity "setCustomValidity";
    value_as_number "valueAsNumber";
    set_value_as_number "setValueAsNumber";
    value_as_date "valueAsDate";
    set_value_as_date "setValueAsDate";
    step_up "stepUp";
    step_down "stepDown";
    files "inputFiles";
    data_list "dataList";
}

const VALID: &[Attr] = &[("validity", validity, None), ("validationMessage", validation_message, None), ("willValidate", will_validate, None), ("form", form_owner, None), ("labels", labels, None)];
const CHECK: &[Method] = &[("checkValidity", 0, check_validity), ("reportValidity", 0, report_validity), ("setCustomValidity", 1, set_custom_validity)];
const TEXT: &[Attr] = &[
    ("selectionStart", selection_start, Some(set_selection_start)), ("selectionEnd", selection_end, Some(set_selection_end)), ("selectionDirection", direction, Some(nothing)),
];
const TEXT_METHODS: &[Method] = &[("select", 0, select_text), ("setSelectionRange", 2, set_selection_range), ("setRangeText", 1, set_range_text)];

/// Ukryte pole elementu na wartości, które nie są atrybutami, np. `indeterminate`.
fn flag(vm: &mut Vm, a: &Args, name: &str) -> R {
    this_element(vm, a)?;
    part(vm, a.this, name, |_| Ok(Value::FALSE))
}
fn set_flag(vm: &mut Vm, a: &Args, name: &str) -> R {
    flag(vm, a, name)?;
    let v = a.at(vm, 0);
    let v = vm.truthy(v);
    let parts = vm.hidden(a.this.as_obj().unwrap(), world(vm).keys.parts).as_obj().unwrap();
    let k = vm.key(name);
    vm.put_own(parts, k, v.into());
    Ok(Value::UNDEFINED)
}
fn indeterminate(vm: &mut Vm, a: Args) -> R {
    flag(vm, &a, "indeterminate")
}
fn set_indeterminate(vm: &mut Vm, a: Args) -> R {
    set_flag(vm, &a, "indeterminate")
}

// --- select i option ---

/// Zaznacza jedną pozycję i odznacza resztę. `None` nie zostawia żadnej.
fn select_only(vm: &Vm, select: NodeId, option: Option<NodeId>) {
    let w = world(vm);
    let all: Vec<NodeId> = w.doc(|d| d.options(select).collect());
    let mut h = w.host.borrow_mut();
    for o in all {
        if h.doc().is_checked(o) != (Some(o) == option) || Some(o) == option {
            h.set_checked(o, Some(o) == option);
        }
    }
}
fn options(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    lists::kept(vm, n, "options", "HTMLOptionsCollection", || Query::Custom(|d, n| d.options(n).collect()))
}
fn selected_options(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let picked = |d: &Document, n: NodeId| if d.is_listbox(n) { d.options(n).filter(|&o| d.is_checked(o)).collect() } else { d.selected(n).into_iter().collect() };
    let list = world(vm).doc(|d| picked(d, n));
    // Zaznaczenie nie zmienia dokumentu, więc żywa lista by się nie odświeżyła.
    Ok(lists::fixed_as(vm, list, "HTMLCollection"))
}
fn selected_index(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    Ok(Value::int(world(vm).doc(|d| chosen(d, n).and_then(|c| d.options(n).position(|o| o == c))).map_or(-1, |i| i as i32)))
}
fn set_selected_index(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let i = vm.to_int32(v)?;
    let o = world(vm).doc(|d| d.options(n).nth(i.max(0) as usize)).filter(|_| i >= 0);
    select_only(vm, n, o);
    Ok(Value::UNDEFINED)
}
fn select_length(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    Ok(Value::int(world(vm).doc(|d| d.options(n).count()) as i32))
}
fn set_select_length(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let want = vm.to_int32(v)?.clamp(0, 10_000) as usize;
    let all: Vec<NodeId> = world(vm).doc(|d| d.options(n).collect());
    for &o in all.iter().skip(want) {
        mutate::remove(vm, o)?;
    }
    for _ in all.len()..want {
        let o = world(vm).edit(|d| d.create_element("option"));
        mutate::insert(vm, n, o, None)?;
    }
    Ok(Value::UNDEFINED)
}
fn select_item(vm: &mut Vm, a: Args) -> R {
    let list = options(vm, a)?;
    let k = vm.key("item");
    let f = vm.get_v(list, k)?;
    vm.call(f, list, &[a.at(vm, 0)])
}
fn select_named(vm: &mut Vm, a: Args) -> R {
    let list = options(vm, a)?;
    let k = vm.key("namedItem");
    let f = vm.get_v(list, k)?;
    vm.call(f, list, &[a.at(vm, 0)])
}
fn add_to(vm: &mut Vm, n: NodeId, a: &Args) -> R {
    let Some(o) = as_node(vm, a.at(vm, 0)) else { return Err(vm.type_error("Failed to execute 'add': parameter 1 is not of type 'HTMLOptionElement'.")) };
    let b = a.at(vm, 1);
    let before = match as_node(vm, b) {
        Some(b) => Some(b),
        None if b.is_null() || b.is_undefined() => None,
        None => {
            let i = vm.to_int32(b)?;
            world(vm).doc(|d| d.options(n).nth(i.max(0) as usize)).filter(|_| i >= 0)
        }
    };
    let parent = before.and_then(|b| world(vm).doc(|d| d.parent(b))).unwrap_or(n);
    mutate::insert(vm, parent, o, before)?;
    Ok(Value::UNDEFINED)
}
fn select_add(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    add_to(vm, n, &a)
}
fn remove_at(vm: &mut Vm, n: NodeId, a: &Args) -> R {
    let v = a.at(vm, 0);
    let i = vm.to_int32(v)?;
    if let Some(o) = world(vm).doc(|d| d.options(n).nth(i.max(0) as usize)).filter(|_| i >= 0) {
        mutate::remove(vm, o)?;
    }
    Ok(Value::UNDEFINED)
}
fn select_remove(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    if a.is_empty() {
        mutate::remove(vm, n)?;
        return Ok(Value::UNDEFINED);
    }
    remove_at(vm, n, &a)
}
/// Element `<select>`, do którego należy kolekcja `options`.
fn of_options(vm: &mut Vm, a: &Args) -> R<NodeId> {
    match lists::root(vm, a.this) {
        Some(n) => Ok(n),
        None => Err(vm.type_error("Illegal invocation")),
    }
}
fn options_index(vm: &mut Vm, a: Args) -> R {
    let n = of_options(vm, &a)?;
    let this = wrap(vm, n);
    selected_index(vm, a.with_this(this))
}
fn set_options_index(vm: &mut Vm, a: Args) -> R {
    let n = of_options(vm, &a)?;
    let this = wrap(vm, n);
    set_selected_index(vm, a.with_this(this))
}
fn options_length(vm: &mut Vm, a: Args) -> R {
    let n = of_options(vm, &a)?;
    let this = wrap(vm, n);
    select_length(vm, a.with_this(this))
}
fn set_options_length(vm: &mut Vm, a: Args) -> R {
    let n = of_options(vm, &a)?;
    let this = wrap(vm, n);
    set_select_length(vm, a.with_this(this))
}
fn options_add(vm: &mut Vm, a: Args) -> R {
    let n = of_options(vm, &a)?;
    add_to(vm, n, &a)
}
fn options_remove(vm: &mut Vm, a: Args) -> R {
    let n = of_options(vm, &a)?;
    remove_at(vm, n, &a)
}
pub(crate) const OPTIONS_ATTRS: &[Attr] = &[("selectedIndex", options_index, Some(set_options_index)), ("length", options_length, Some(set_options_length))];
pub(crate) const OPTIONS_METHODS: &[Method] = &[("add", 1, options_add), ("remove", 1, options_remove)];

fn select_of(d: &Document, option: NodeId) -> Option<NodeId> {
    d.ancestors(option).find(|&p| d.is_html(p, "select"))
}
fn option_selected(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    Ok(world(vm).doc(|d| match select_of(d, n) {
        Some(s) if !d.is_listbox(s) => d.selected(s) == Some(n),
        _ => d.is_checked(n),
    }).into())
}
fn set_option_selected(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let on = vm.truthy(v);
    let w = world(vm);
    match w.doc(|d| select_of(d, n).filter(|&s| d.attr(s, "multiple").is_none())) {
        Some(s) if on => select_only(vm, s, Some(n)),
        _ => w.host.borrow_mut().set_checked(n, on),
    }
    Ok(Value::UNDEFINED)
}
fn option_index(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    Ok(Value::int(world(vm).doc(|d| select_of(d, n).and_then(|s| d.options(s).position(|o| o == n))).unwrap_or(0) as i32))
}
fn option_text(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = world(vm).doc(|d| node::text_of(d, n).split_ascii_whitespace().collect::<Vec<_>>().join(" "));
    Ok(vm.string(s))
}
fn option_label(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = world(vm).doc(|d| d.label(n));
    Ok(vm.string(s))
}
fn set_label(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = arg_text(vm, &a, 0, "label")?;
    mutate::set_attr(vm, n, "label", Some(&v))?;
    Ok(Value::UNDEFINED)
}

// --- form ---

/// The controls listed in `form.elements`: all but images, together with `<fieldset>`, `<output>` and `<object>`.
fn listed(d: &Document, form: NodeId) -> Vec<NodeId> {
    let fits = |n: NodeId| d.control(n).is_some_and(|c| c != Control::Image) || d.is_html(n, "fieldset") || d.is_html(n, "output") || d.is_html(n, "object");
    let own = |n: NodeId| match d.attr(n, "form") {
        Some(id) => d.attr(form, "id") == Some(id),
        None => d.ancestors(n).find(|&p| d.is_html(p, "form")) == Some(form),
    };
    // Only an attribute can tie a control from outside to the form. Pages ask for a field by name with every typed
    // letter, so the whole document isn't walked for nothing.
    let outside = d.attr(form, "id").is_some() && d.uses_attr("form");
    d.descendants(if outside { d.root(form) } else { form }).filter(|&n| fits(n) && own(n)).collect()
}
fn elements(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let of = |d: &Document, n: NodeId| if d.is_html(n, "form") { listed(d, n) } else { d.descendants(n).filter(|&c| d.control(c).is_some()).collect() };
    lists::kept(vm, n, "elements", "HTMLFormControlsCollection", || Query::Custom(of))
}
/// Pole formularza pod indeksem albo nazwą, np. `form.email`.
pub(crate) fn form_named(vm: &mut Vm, form: NodeId, key: PropKey) -> Option<Value> {
    let all = world(vm).doc(|d| listed(d, form));
    match key.as_index() {
        Some(i) => all.get(i as usize).map(|&n| wrap(vm, n)),
        None => {
            let name = vm.key_text(key);
            pick_named(vm, all, &name)
        }
    }
}
pub(crate) fn controls_named(vm: &mut Vm, list: ObjId, name: &str) -> Option<Value> {
    let all = lists::nodes(vm, list);
    pick_named(vm, all, name)
}
/// Pole o podanej nazwie, a gdy jest ich kilka, ich lista.
fn pick_named(vm: &mut Vm, all: Vec<NodeId>, name: &str) -> Option<Value> {
    let mut found: Vec<NodeId> = world(vm).doc(|d| all.into_iter().filter(|&n| d.attr(n, "id") == Some(name) || d.attr(n, "name") == Some(name)).collect());
    match found.len() {
        0 => None,
        1 => found.pop().map(|n| wrap(vm, n)),
        _ => Some(lists::fixed_as(vm, found, "RadioNodeList")),
    }
}
fn radio_value(vm: &mut Vm, a: Args) -> R {
    let all = a.this.as_obj().map(|o| lists::nodes(vm, o)).unwrap_or_default();
    let s = world(vm).doc(|d| all.into_iter().find(|&n| d.control(n) == Some(Control::Radio) && d.is_checked(n)).map(|n| d.value(n).into_owned()));
    Ok(vm.string(s.unwrap_or_default()))
}
fn set_radio_value(vm: &mut Vm, a: Args) -> R {
    let all = a.this.as_obj().map(|o| lists::nodes(vm, o)).unwrap_or_default();
    let v = arg_text(vm, &a, 0, "value")?;
    if let Some(n) = world(vm).doc(|d| all.into_iter().find(|&n| d.control(n) == Some(Control::Radio) && d.value(n) == v)) {
        set_checked(vm, n, true);
    }
    Ok(Value::UNDEFINED)
}
pub(crate) const RADIO_LIST: &[Attr] = &[("value", radio_value, Some(set_radio_value))];

fn form_length(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    Ok(Value::int(world(vm).doc(|d| listed(d, n).len()) as i32))
}
fn form_action(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = text_of(vm, n, "action");
    let w = world(vm);
    let s = {
        let h = w.host.borrow();
        if v.trim().is_empty() { h.url().to_string() } else { h.base().join(&v).map_or(v, |u| u.to_string()) }
    };
    Ok(vm.string(s))
}
fn set_form_action(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = arg_text(vm, &a, 0, "action")?;
    mutate::set_attr(vm, n, "action", Some(&v))?;
    Ok(Value::UNDEFINED)
}
fn form_method(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = text_of(vm, n, "method").to_ascii_lowercase();
    Ok(vm.string(if v == "post" || v == "dialog" { v } else { "get".into() }))
}
fn set_form_method(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = arg_text(vm, &a, 0, "method")?;
    mutate::set_attr(vm, n, "method", Some(&v))?;
    Ok(Value::UNDEFINED)
}
fn form_submit(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let w = world(vm);
    if w.doc(|d| d.is_connected(n)) {
        w.host.borrow_mut().travel(Travel::Submit { form: n, button: None });
    }
    Ok(Value::UNDEFINED)
}
fn request_submit(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let b = as_node(vm, a.at(vm, 0));
    submit(vm, n, b, true)?;
    Ok(Value::UNDEFINED)
}
fn form_reset(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    reset_form(vm, n)?;
    Ok(Value::UNDEFINED)
}

// --- img ---

fn image_size(vm: &mut Vm, a: &Args, i: usize) -> R {
    let n = this_element(vm, a)?;
    let w = world(vm);
    let shown = w.doc(|d| d.is_connected(n)) && w.host.borrow_mut().has_box(n);
    let v = if shown {
        w.host.borrow_mut().metrics(n).map(|m| [m.rect[2] - m.border[1] - m.border[3] - m.padding[1] - m.padding[3], m.rect[3] - m.border[0] - m.border[2] - m.padding[0] - m.padding[2]][i])
    } else {
        let own = w.doc(|d| d.attr(n, ["width", "height"][i]).and_then(crate::reflect::integer)).map(|v| v as f32);
        own.or_else(|| w.host.borrow().image(n).map(|s| [s.0, s.1][i]))
    };
    Ok(Value::int(v.unwrap_or(0.0).round() as i32))
}
fn set_size_attr(vm: &mut Vm, a: &Args, name: &str) -> R {
    let n = this_element(vm, a)?;
    let v = a.at(vm, 0);
    let v = vm.to_int32(v)?.max(0);
    mutate::set_attr(vm, n, name, Some(&v.to_string()))?;
    Ok(Value::UNDEFINED)
}
fn image_width(vm: &mut Vm, a: Args) -> R {
    image_size(vm, &a, 0)
}
fn image_height(vm: &mut Vm, a: Args) -> R {
    image_size(vm, &a, 1)
}
fn set_width(vm: &mut Vm, a: Args) -> R {
    set_size_attr(vm, &a, "width")
}
fn set_height(vm: &mut Vm, a: Args) -> R {
    set_size_attr(vm, &a, "height")
}
/// Where the picture lies on the whole page.
fn image_place(vm: &mut Vm, a: &Args, i: usize) -> R {
    let n = this_element(vm, a)?;
    let w = world(vm);
    let mut h = w.host.borrow_mut();
    let scroll = <[f32; 2]>::from(h.scroll())[i];
    Ok(Value::num(h.rects(n).first().map_or(0.0, |r| (r[i] + scroll).round() as f64)))
}
fn image_x(vm: &mut Vm, a: Args) -> R {
    image_place(vm, &a, 0)
}
fn image_y(vm: &mut Vm, a: Args) -> R {
    image_place(vm, &a, 1)
}
fn natural(vm: &mut Vm, a: &Args, i: usize) -> R {
    let n = this_element(vm, a)?;
    let s = world(vm).host.borrow().image(n).unwrap_or_default();
    Ok(Value::int([s.0, s.1][i].round() as i32))
}
fn natural_width(vm: &mut Vm, a: Args) -> R {
    natural(vm, &a, 0)
}
fn natural_height(vm: &mut Vm, a: Args) -> R {
    natural(vm, &a, 1)
}
fn complete(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let w = world(vm);
    let none = w.doc(|d| d.attr(n, "src").unwrap_or_default().is_empty() && d.attr(n, "srcset").is_none());
    Ok((none || w.host.borrow().image(n).is_some()).into())
}
fn current_src(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let w = world(vm);
    let s = w.host.borrow().image_url(n).unwrap_or_default();
    Ok(vm.string(s))
}
forward! {
    decode "decodeImage";
}

// --- Odnośniki ---

/// Część adresu odnośnika, np. `pathname`. Nazwa jest nazwą funkcji.
macro_rules! link_parts {
    ($($get:ident $set:ident $name:literal;)*) => {
        $(fn $get(vm: &mut Vm, a: Args) -> R { link_part(vm, a, $name, false) }
        fn $set(vm: &mut Vm, a: Args) -> R { link_part(vm, a, $name, true) })*
        const LINK: &[Attr] = &[$(($name, $get, Some($set)),)* ("origin", link_origin, None), ("relList", rel_list, Some(set_rel_list)), ("text", text_attr, Some(set_text_attr))];
    };
}
fn link_part(vm: &mut Vm, a: Args, name: &str, set: bool) -> R {
    this_element(vm, &a)?;
    let f = chunks::export(vm, "hyperlink")?;
    let mut args = vec![a.this, vm.string(name)];
    if set {
        args.push(a.at(vm, 0));
    }
    vm.call(f, Value::UNDEFINED, &args)
}
fn link_origin(vm: &mut Vm, a: Args) -> R {
    link_part(vm, a, "origin", false)
}
link_parts! {
    protocol set_protocol "protocol";
    host set_host "host";
    hostname set_hostname "hostname";
    port set_port "port";
    pathname set_pathname "pathname";
    search set_search "search";
    hash set_hash "hash";
    username set_username "username";
    password set_password "password";
}
fn rel_list(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    lists::tokens(vm, n, "rel")
}
fn icon_sizes(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    lists::tokens(vm, n, "sizes")
}
fn set_icon_sizes(vm: &mut Vm, a: Args) -> R {
    set_tokens(vm, a, "sizes")
}
fn output_for(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    lists::tokens(vm, n, "for")
}
fn set_output_for(vm: &mut Vm, a: Args) -> R {
    set_tokens(vm, a, "for")
}
fn output_type(vm: &mut Vm, _: Args) -> R {
    Ok(vm.string("output"))
}
fn sandbox(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    lists::tokens(vm, n, "sandbox")
}
/// Przypisanie do listy znaczników zmienia cały atrybut.
fn set_tokens(vm: &mut Vm, a: Args, attr: &str) -> R {
    let n = this_element(vm, &a)?;
    let v = arg_text(vm, &a, 0, attr)?;
    mutate::set_attr(vm, n, attr, Some(&v))?;
    Ok(Value::UNDEFINED)
}
fn set_rel_list(vm: &mut Vm, a: Args) -> R {
    set_tokens(vm, a, "rel")
}
fn set_sandbox(vm: &mut Vm, a: Args) -> R {
    set_tokens(vm, a, "sandbox")
}
fn text_attr(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = world(vm).doc(|d| node::text_of(d, n));
    Ok(vm.string(s))
}
fn set_text_attr(vm: &mut Vm, a: Args) -> R {
    set_default_text(vm, a)
}
fn href_text(vm: &mut Vm, a: Args) -> R {
    let k = vm.key("href");
    vm.get_v(a.this, k)
}
const LINK_METHODS: &[Method] = &[("toString", 0, href_text)];

// --- Pozostałe ---

/// Skrypt wstawiony przez kod jest asynchroniczny, dopóki strona nie powie inaczej.
fn is_async(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let w = world(vm);
    let forced = !w.scripts.borrow().ordered_flag.contains(&n) && !w.scripts.borrow().parsed.contains(&n);
    Ok((forced || w.doc(|d| d.attr(n, "async").is_some())).into())
}
fn set_async(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let on = vm.truthy(v);
    world(vm).scripts.borrow_mut().ordered_flag.insert(n);
    mutate::set_attr(vm, n, "async", on.then_some(""))?;
    Ok(Value::UNDEFINED)
}
fn content(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let c = world(vm).edit(|d| d.inside(n));
    Ok(wrap(vm, c))
}
fn sheet(vm: &mut Vm, a: Args) -> R {
    this_element(vm, &a)?;
    chunks::forward(vm, a, "sheetOf")
}
fn assigned(vm: &mut Vm, a: &Args, only_elements: bool) -> R {
    let n = this_element(vm, a)?;
    let opt = a.at(vm, 0);
    let k = vm.key("flatten");
    let flat = if opt.is_object() { vm.get_v(opt, k)? } else { Value::FALSE };
    let flat = vm.truthy(flat);
    let list = world(vm).doc(|d| {
        let own = d.assigned_nodes(n);
        let mut out = if own.is_empty() && flat { d.children(n).filter(|&c| !matches!(d.data(c), NodeData::Comment(_))).collect() } else { own };
        out.retain(|&c| !only_elements || d.element_name(c).is_some());
        out
    });
    Ok(lists::array(vm, list))
}
fn assigned_nodes(vm: &mut Vm, a: Args) -> R {
    assigned(vm, &a, false)
}
fn assigned_elements(vm: &mut Vm, a: Args) -> R {
    assigned(vm, &a, true)
}
forward! {
    show "showDialog";
    show_modal "showModal";
    close "closeDialog";
    return_value "returnValue";
    set_return_value "setReturnValue";
    get_context "getContext";
    to_data_url "toDataURL";
    to_blob "toBlob";
    transfer_control "transferControlToOffscreen";
    position "progressPosition";
}

fn lie(_: &mut Vm, _: Args) -> R {
    Ok(Value::FALSE)
}

// --- Tabele ---

fn kids(d: &Document, n: NodeId, tags: &[&str]) -> Vec<NodeId> {
    d.children(n).filter(|&c| tags.iter().any(|t| d.is_html(c, t))).collect()
}
fn table_rows(d: &Document, n: NodeId) -> Vec<NodeId> {
    let of = |t: &str| kids(d, n, &[t]).into_iter().flat_map(|s| kids(d, s, &["tr"])).collect::<Vec<_>>();
    let middle = d.children(n).flat_map(|c| if d.is_html(c, "tr") { vec![c] } else if d.is_html(c, "tbody") { kids(d, c, &["tr"]) } else { vec![] });
    of("thead").into_iter().chain(middle).chain(of("tfoot")).collect()
}
fn rows(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    lists::kept(vm, n, "rows", "HTMLCollection", || Query::Custom(|d, n| if d.is_html(n, "table") { table_rows(d, n) } else { kids(d, n, &["tr"]) }))
}
fn bodies(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    lists::kept(vm, n, "tBodies", "HTMLCollection", || Query::Custom(|d, n| kids(d, n, &["tbody"])))
}
fn cells(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    lists::kept(vm, n, "cells", "HTMLCollection", || Query::Custom(|d, n| kids(d, n, &["td", "th"])))
}
/// Wstawia nowy element do listy na pozycję z argumentu; -1 oznacza koniec.
fn insert_at(vm: &mut Vm, a: &Args, parent: NodeId, list: Vec<NodeId>, tag: &str) -> R {
    let v = a.at(vm, 0);
    let i = if v.is_undefined() { -1 } else { vm.to_int32(v)? };
    if i < -1 || i > list.len() as i32 {
        return Err(dom_err(vm, "IndexSizeError", &format!("The index provided ({i}) is outside the allowed range.")));
    }
    let new = world(vm).edit(|d| d.create_element(tag));
    let before = if i < 0 { None } else { list.get(i as usize).copied() };
    let parent = before.or(list.last().copied()).and_then(|b| world(vm).doc(|d| d.parent(b))).unwrap_or(parent);
    mutate::insert(vm, parent, new, before)?;
    Ok(wrap(vm, new))
}
fn delete_at(vm: &mut Vm, a: &Args, list: Vec<NodeId>) -> R {
    let v = a.at(vm, 0);
    let i = vm.to_int32(v)?;
    if i < -1 || i >= list.len() as i32 {
        return Err(dom_err(vm, "IndexSizeError", &format!("The index provided ({i}) is outside the allowed range.")));
    }
    let gone = if i < 0 { list.last() } else { list.get(i as usize) };
    if let Some(&n) = gone {
        mutate::remove(vm, n)?;
    }
    Ok(Value::UNDEFINED)
}
fn insert_row(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let (table, list, body) = world(vm).doc(|d| {
        let t = d.is_html(n, "table");
        (t, if t { table_rows(d, n) } else { kids(d, n, &["tr"]) }, kids(d, n, &["tbody"]).last().copied())
    });
    let parent = match body {
        Some(b) if table && list.is_empty() => b,
        None if table && list.is_empty() => {
            let b = world(vm).edit(|d| d.create_element("tbody"));
            mutate::insert(vm, n, b, None)?;
            b
        }
        _ => n,
    };
    insert_at(vm, &a, parent, list, "tr")
}
fn delete_row(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let list = world(vm).doc(|d| if d.is_html(n, "table") { table_rows(d, n) } else { kids(d, n, &["tr"]) });
    delete_at(vm, &a, list)
}
fn insert_cell(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let list = world(vm).doc(|d| kids(d, n, &["td", "th"]));
    insert_at(vm, &a, n, list, "td")
}
fn delete_cell(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let list = world(vm).doc(|d| kids(d, n, &["td", "th"]));
    delete_at(vm, &a, list)
}
fn index_in(vm: &mut Vm, a: &Args, up: usize, list: fn(&Document, NodeId) -> Vec<NodeId>) -> R {
    let n = this_element(vm, a)?;
    let i = world(vm).doc(|d| {
        let mut p = d.parent(n)?;
        if up > 0 && !d.is_html(p, "table") {
            p = d.parent(p)?;
        }
        list(d, p).iter().position(|&c| c == n)
    });
    Ok(Value::int(i.map_or(-1, |i| i as i32)))
}
fn row_index(vm: &mut Vm, a: Args) -> R {
    index_in(vm, &a, 1, table_rows)
}
fn section_index(vm: &mut Vm, a: Args) -> R {
    index_in(vm, &a, 0, |d, p| kids(d, p, &["tr"]))
}
fn cell_index(vm: &mut Vm, a: Args) -> R {
    index_in(vm, &a, 0, |d, p| kids(d, p, &["td", "th"]))
}
macro_rules! sections {
    ($($get:ident $create:ident $delete:ident $tag:literal $first:literal;)*) => { $(
        fn $get(vm: &mut Vm, a: Args) -> R {
            let n = this_element(vm, &a)?;
            let s = world(vm).doc(|d| kids(d, n, &[$tag]).first().copied());
            Ok(wrap_opt(vm, s))
        }
        fn $create(vm: &mut Vm, a: Args) -> R {
            let n = this_element(vm, &a)?;
            let old = world(vm).doc(|d| kids(d, n, &[$tag]).first().copied());
            if let Some(s) = old {
                return Ok(wrap(vm, s));
            }
            let s = world(vm).edit(|d| d.create_element($tag));
            let before = world(vm).doc(|d| match $first {
                0 => d.first_child(n),
                1 => d.children(n).find(|&c| d.element_name(c).is_some() && !d.is_html(c, "caption") && !d.is_html(c, "colgroup")),
                _ => None,
            });
            mutate::insert(vm, n, s, before)?;
            Ok(wrap(vm, s))
        }
        fn $delete(vm: &mut Vm, a: Args) -> R {
            let n = this_element(vm, &a)?;
            if let Some(s) = world(vm).doc(|d| kids(d, n, &[$tag]).first().copied()) {
                mutate::remove(vm, s)?;
            }
            Ok(Value::UNDEFINED)
        }
    )* };
}
sections! {
    caption create_caption delete_caption "caption" 0;
    thead create_thead delete_thead "thead" 1;
    tfoot create_tfoot delete_tfoot "tfoot" 2;
}
fn create_tbody(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let b = world(vm).edit(|d| d.create_element("tbody"));
    let next = world(vm).doc(|d| kids(d, n, &["tbody"]).last().and_then(|&l| d.next(l)));
    mutate::insert(vm, n, b, next)?;
    Ok(wrap(vm, b))
}

fn body_handlers(vm: &mut Vm, c: ObjId, proto: ObjId) {
    events::window_handlers(vm, c, proto);
}

const HTML: Iface = Iface { parent: "HTMLElement", ctor: (0, new_element), ..BASE };

/// Elementy z własnym interfejsem.
pub(crate) const ELEMENTS: &[Iface] = &[
    Iface { name: "HTMLUnknownElement", ..HTML },
    Iface { name: "HTMLHtmlElement", tags: "html", reflect: "version", ..HTML },
    Iface { name: "HTMLHeadElement", tags: "head", ..HTML },
    Iface { name: "HTMLBodyElement", tags: "body", reflect: "text=z link=z vLink=z aLink=z bgColor=z background", setup: Some(body_handlers), ..HTML },
    Iface { name: "HTMLFrameSetElement", tags: "frameset", reflect: "cols rows", setup: Some(body_handlers), ..HTML },
    Iface { name: "HTMLTitleElement", tags: "title", attrs: &[&[("text", text_attr, Some(set_text_attr))]], ..HTML },
    Iface { name: "HTMLBaseElement", tags: "base", reflect: "href=u target", ..HTML },
    Iface { name: "HTMLMetaElement", tags: "meta", reflect: "name content httpEquiv:http-equiv media scheme", ..HTML },
    Iface {
        name: "HTMLLinkElement",
        tags: "link",
        reflect: "href=u rel media hreflang type target rev integrity referrerPolicy=e:no-referrer,no-referrer-when-downgrade,same-origin,origin,strict-origin,origin-when-cross-origin,strict-origin-when-cross-origin,unsafe-url crossOrigin=x:anonymous,use-credentials,!anonymous,*anonymous disabled=b fetchPriority:fetchpriority imageSrcset:imagesrcset imageSizes as=e:audio,document,embed,fetch,font,image,json,manifest,object,report,script,sharedworker,style,text,track,video,worker,xslt charset",
        attrs: &[&[("relList", rel_list, Some(set_rel_list)), ("sizes", icon_sizes, Some(set_icon_sizes)), ("sheet", sheet, None)]],
        ..HTML
    },
    Iface { name: "HTMLStyleElement", tags: "style", reflect: "media type", attrs: &[&[("sheet", sheet, None), ("disabled", lie, Some(nothing))]], ..HTML },
    Iface {
        name: "HTMLScriptElement",
        tags: "script",
        reflect: "src=u type charset defer=b noModule:nomodule=b event htmlFor:for integrity referrerPolicy=e:no-referrer,no-referrer-when-downgrade,same-origin,origin,strict-origin,origin-when-cross-origin,strict-origin-when-cross-origin,unsafe-url crossOrigin=x:anonymous,use-credentials,!anonymous,*anonymous fetchPriority:fetchpriority",
        attrs: &[&[("text", text_attr, Some(set_text_attr)), ("async", is_async, Some(set_async))]],
        ..HTML
    },
    Iface { name: "HTMLTemplateElement", tags: "template", reflect: "shadowRootMode:shadowrootmode", attrs: &[&[("content", content, None)]], ..HTML },
    Iface { name: "HTMLSlotElement", tags: "slot", reflect: "name", methods: &[&[("assignedNodes", 0, assigned_nodes), ("assignedElements", 0, assigned_elements), ("assign", 0, nothing)]], ..HTML },
    Iface { name: "HTMLDivElement", tags: "div", reflect: "align", ..HTML },
    Iface { name: "HTMLSpanElement", tags: "span", ..HTML },
    Iface { name: "HTMLParagraphElement", tags: "p", reflect: "align", ..HTML },
    Iface { name: "HTMLHeadingElement", tags: "h1 h2 h3 h4 h5 h6", reflect: "align", ..HTML },
    Iface { name: "HTMLHRElement", tags: "hr", reflect: "align color noShade:noshade=b size width", ..HTML },
    Iface { name: "HTMLBRElement", tags: "br", reflect: "clear", ..HTML },
    Iface { name: "HTMLPreElement", tags: "pre listing xmp", reflect: "width=i", ..HTML },
    Iface { name: "HTMLQuoteElement", tags: "blockquote q", reflect: "cite=u", ..HTML },
    Iface { name: "HTMLOListElement", tags: "ol", reflect: "reversed=b start=i:1 type compact=b", ..HTML },
    Iface { name: "HTMLUListElement", tags: "ul", reflect: "compact=b type", ..HTML },
    Iface { name: "HTMLLIElement", tags: "li", reflect: "value=i type", ..HTML },
    Iface { name: "HTMLDListElement", tags: "dl", reflect: "compact=b", ..HTML },
    Iface { name: "HTMLMenuElement", tags: "menu", reflect: "compact=b", ..HTML },
    Iface { name: "HTMLDirectoryElement", tags: "dir", reflect: "compact=b", ..HTML },
    Iface { name: "HTMLModElement", tags: "ins del", reflect: "cite=u dateTime:datetime", ..HTML },
    Iface { name: "HTMLTimeElement", tags: "time", reflect: "dateTime:datetime", ..HTML },
    Iface { name: "HTMLDataElement", tags: "data", reflect: "value", ..HTML },
    Iface { name: "HTMLFontElement", tags: "font", reflect: "color=z face size", ..HTML },
    Iface { name: "HTMLMarqueeElement", tags: "marquee", reflect: "behavior bgColor direction height width hspace=n vspace=n scrollAmount=n:6 scrollDelay=n:85 trueSpeed=b", ..HTML },
    Iface { name: "HTMLPictureElement", tags: "picture", ..HTML },
    Iface { name: "HTMLSourceElement", tags: "source", reflect: "src=u type srcset sizes media width=n height=n", ..HTML },
    Iface { name: "HTMLTrackElement", tags: "track", reflect: "kind=e:subtitles,captions,descriptions,chapters,metadata,^subtitles,!metadata src=u srclang label default=b", attrs: &[crate::media::TRACK], consts: "NONE=0 LOADING=1 LOADED=2 ERROR=3", ..HTML },
    Iface { name: "HTMLMapElement", tags: "map", reflect: "name", ..HTML },
    Iface { name: "HTMLParamElement", tags: "param", reflect: "name value type valueType:valuetype", ..HTML },
    Iface { name: "HTMLObjectElement", methods: &[GET_SVG], tags: "object", reflect: "data=u type name useMap width height align archive border=z code codeBase=u codeType declare=b hspace=n vspace=n standby", attrs: &[&[("form", form_owner, None), ("contentDocument", frames::content_document, None), ("contentWindow", frames::content_window, None)]], ..HTML },
    Iface { name: "HTMLEmbedElement", methods: &[GET_SVG], tags: "embed", reflect: "src=u type width height name align", ..HTML },
    Iface {
        name: "HTMLIFrameElement",
        methods: &[GET_SVG],
        tags: "iframe",
        reflect: "src=u srcdoc name allow allowFullscreen:allowfullscreen=b width height referrerPolicy=e:no-referrer,no-referrer-when-downgrade,same-origin,origin,strict-origin,origin-when-cross-origin,strict-origin-when-cross-origin,unsafe-url loading=e:lazy,eager,^eager,!eager align frameBorder:frameborder scrolling longDesc=u marginHeight=z marginWidth=z",
        attrs: &[&[("contentDocument", frames::content_document, None), ("contentWindow", frames::content_window, None), ("sandbox", sandbox, Some(set_sandbox))]],
        ..HTML
    },
    Iface { name: "HTMLFrameElement", tags: "frame", reflect: "src=u name scrolling frameBorder longDesc=u noResize=b marginHeight=z marginWidth=z", attrs: &[&[("contentDocument", frames::content_document, None), ("contentWindow", frames::content_window, None)]], ..HTML },
    Iface {
        name: "HTMLAnchorElement",
        tags: "a",
        reflect: "href=u target download ping rel hreflang type referrerPolicy=e:no-referrer,no-referrer-when-downgrade,same-origin,origin,strict-origin,origin-when-cross-origin,strict-origin-when-cross-origin,unsafe-url name charset coords rev shape",
        attrs: &[LINK],
        methods: &[LINK_METHODS],
        ..HTML
    },
    Iface { name: "HTMLAreaElement", tags: "area", reflect: "noHref=b type hreflang href=u alt coords shape target download ping rel referrerPolicy=e:no-referrer,no-referrer-when-downgrade,same-origin,origin,strict-origin,origin-when-cross-origin,strict-origin-when-cross-origin,unsafe-url", attrs: &[LINK], methods: &[LINK_METHODS], ..HTML },
    Iface {
        name: "HTMLImageElement",
        tags: "img",
        reflect: "src=u alt srcset sizes crossOrigin=x:anonymous,use-credentials,!anonymous,*anonymous useMap:usemap isMap:ismap=b referrerPolicy=e:no-referrer,no-referrer-when-downgrade,same-origin,origin,strict-origin,origin-when-cross-origin,strict-origin-when-cross-origin,unsafe-url decoding=e:async,sync,auto,^auto,!auto loading=e:lazy,eager,^eager,!eager fetchPriority:fetchpriority name align hspace=n vspace=n longDesc=u lowsrc=u border=z",
        attrs: &[&[
            ("width", image_width, Some(set_width)), ("height", image_height, Some(set_height)), ("naturalWidth", natural_width, None), ("naturalHeight", natural_height, None), ("complete", complete, None),
            ("currentSrc", current_src, None), ("x", image_x, None), ("y", image_y, None),
        ]],
        methods: &[&[("decode", 0, decode)]],
        ..HTML
    },
    Iface {
        name: "HTMLCanvasElement",
        tags: "canvas",
        reflect: "width=n:300 height=n:150",
        methods: &[&[("getContext", 1, get_context), ("toDataURL", 0, to_data_url), ("toBlob", 1, to_blob), ("transferControlToOffscreen", 0, transfer_control)]],
        ..HTML
    },
    Iface {
        name: "HTMLMediaElement",
        parent: "HTMLElement",
        reflect: "src=u crossOrigin=x:anonymous,use-credentials,!anonymous,*anonymous preload=e:none,metadata,auto,^metadata,!metadata,*auto loading=e:lazy,eager,^eager,!eager autoplay=b loop=b controls=b defaultMuted:muted=b",
        attrs: &[crate::media::MEDIA],
        methods: &[crate::media::MEDIA_METHODS],
        consts: "NETWORK_EMPTY=0 NETWORK_IDLE=1 NETWORK_LOADING=2 NETWORK_NO_SOURCE=3 HAVE_NOTHING=0 HAVE_METADATA=1 HAVE_CURRENT_DATA=2 HAVE_FUTURE_DATA=3 HAVE_ENOUGH_DATA=4",
        ..BASE
    },
    Iface { name: "HTMLVideoElement", parent: "HTMLMediaElement", tags: "video", reflect: "width=n height=n poster=u playsInline:playsinline=b", attrs: &[crate::media::VIDEO], methods: &[crate::media::VIDEO_METHODS], ..HTML },
    Iface { name: "HTMLAudioElement", parent: "HTMLMediaElement", tags: "audio", ..HTML },
    Iface {
        name: "HTMLFormElement",
        tags: "form",
        reflect: "acceptCharset:accept-charset autocomplete=e:on,off,^on,!on enctype=e:application/x-www-form-urlencoded,multipart/form-data,text/plain,!application/x-www-form-urlencoded,^application/x-www-form-urlencoded encoding:enctype=e:application/x-www-form-urlencoded,multipart/form-data,text/plain,!application/x-www-form-urlencoded,^application/x-www-form-urlencoded name noValidate:novalidate=b target rel",
        attrs: &[&[("elements", elements, None), ("length", form_length, None), ("action", form_action, Some(set_form_action)), ("method", form_method, Some(set_form_method)), ("relList", rel_list, Some(set_rel_list))]],
        methods: &[&[("submit", 0, form_submit), ("requestSubmit", 0, request_submit), ("reset", 0, form_reset), ("checkValidity", 0, check_validity), ("reportValidity", 0, report_validity)]],
        setup: Some(form_setup),
        ..HTML
    },
    Iface { name: "HTMLLabelElement", tags: "label", reflect: "htmlFor:for", attrs: &[&[("control", label_control, None), ("form", form_owner, None)]], ..HTML },
    Iface {
        name: "HTMLInputElement",
        tags: "input",
        reflect: "accept alt autocomplete defaultChecked:checked=b defaultValue:value dirName:dirname disabled=b formAction=U formEnctype=e:application/x-www-form-urlencoded,multipart/form-data,text/plain,!application/x-www-form-urlencoded formMethod=e:get,post,dialog,!get \
formNoValidate:formnovalidate=b formTarget:formtarget height=n width=n max maxLength=m:-1 min minLength=m:-1 multiple=b name pattern placeholder readOnly:readonly=b required=b \
size=p:20 src=u switch=b step align useMap:usemap capture",
        attrs: &[
            &[
                ("type", input_type, Some(set_type)), ("value", value, Some(set_value)), ("checked", checked, Some(set_checked_attr)), ("indeterminate", indeterminate, Some(set_indeterminate)), ("files", files, Some(nothing)),
                ("list", data_list, None), ("valueAsNumber", value_as_number, Some(set_value_as_number)), ("valueAsDate", value_as_date, Some(set_value_as_date)),
            ],
            VALID,
            TEXT,
        ],
        methods: &[CHECK, TEXT_METHODS, &[("stepUp", 0, step_up), ("stepDown", 0, step_down), ("showPicker", 0, show_picker)]],
        ..HTML
    },
    Iface {
        name: "HTMLTextAreaElement",
        tags: "textarea",
        reflect: "autocomplete cols=f:20 dirName:dirname disabled=b maxLength=m:-1 minLength=m:-1 name placeholder readOnly:readonly=b required=b rows=f:2 wrap",
        attrs: &[&[("type", textarea_type, None), ("value", value, Some(set_value)), ("defaultValue", default_text, Some(set_default_text)), ("textLength", text_length, None)], VALID, TEXT],
        methods: &[CHECK, TEXT_METHODS],
        ..HTML
    },
    Iface {
        name: "HTMLSelectElement",
        tags: "select",
        reflect: "autocomplete disabled=b multiple=b name required=b size=n",
        attrs: &[
            &[
                ("type", select_type, None), ("options", options, None), ("selectedOptions", selected_options, None), ("selectedIndex", selected_index, Some(set_selected_index)), ("value", value, Some(set_value)),
                ("length", select_length, Some(set_select_length)),
            ],
            VALID,
        ],
        methods: &[CHECK, &[("item", 1, select_item), ("namedItem", 1, select_named), ("add", 1, select_add), ("remove", 0, select_remove), ("showPicker", 0, show_picker)]],
        ..HTML
    },
    Iface {
        name: "HTMLOptionElement",
        tags: "option",
        reflect: "disabled=b defaultSelected:selected=b",
        attrs: &[&[
            ("selected", option_selected, Some(set_option_selected)), ("index", option_index, None), ("text", option_text, Some(set_text_attr)), ("label", option_label, Some(set_label)), ("value", value, Some(set_value)),
            ("form", form_owner, None),
        ]],
        ..HTML
    },
    Iface { name: "HTMLOptGroupElement", tags: "optgroup", reflect: "disabled=b label", ..HTML },
    Iface { name: "HTMLDataListElement", tags: "datalist", attrs: &[&[("options", options, None)]], ..HTML },
    Iface {
        name: "HTMLButtonElement",
        tags: "button",
        reflect: "disabled=b formAction=U formEnctype=e:application/x-www-form-urlencoded,multipart/form-data,text/plain,!application/x-www-form-urlencoded formMethod=e:get,post,dialog,!get formNoValidate:formnovalidate=b formTarget:formtarget name value popoverTargetAction:popovertargetaction",
        attrs: &[&[("type", button_type, Some(set_type))], VALID],
        methods: &[CHECK],
        ..HTML
    },
    Iface { name: "HTMLFieldSetElement", tags: "fieldset", reflect: "disabled=b name", attrs: &[&[("elements", elements, None), ("type", fieldset_type, None)], VALID], methods: &[CHECK], ..HTML },
    Iface { name: "HTMLLegendElement", tags: "legend", reflect: "align", attrs: &[&[("form", form_owner, None)]], ..HTML },
    Iface { name: "HTMLOutputElement", tags: "output", reflect: "name", attrs: &[&[("htmlFor", output_for, Some(set_output_for)), ("type", output_type, None), ("value", text_attr, Some(set_text_attr)), ("defaultValue", text_attr, Some(set_text_attr))], VALID], methods: &[CHECK], ..HTML },
    Iface { name: "HTMLProgressElement", tags: "progress", attrs: &[&[("position", position, None), ("labels", labels, None)]], setup: Some(numeric), ..HTML },
    Iface { name: "HTMLMeterElement", tags: "meter", attrs: &[&[("labels", labels, None)]], setup: Some(numeric), ..HTML },
    Iface { name: "HTMLDetailsElement", tags: "details", reflect: "open=b name", ..HTML },
    Iface {
        name: "HTMLDialogElement",
        tags: "dialog",
        reflect: "open=b closedBy:closedby",
        attrs: &[&[("returnValue", return_value, Some(set_return_value))]],
        methods: &[&[("show", 0, show), ("showModal", 0, show_modal), ("close", 0, close), ("requestClose", 0, close)]],
        ..HTML
    },
    Iface {
        name: "HTMLTableElement",
        tags: "table",
        reflect: "align bgColor=z border cellPadding=z cellSpacing=z frame rules summary width",
        attrs: &[&[("caption", caption, None), ("tHead", thead, None), ("tFoot", tfoot, None), ("rows", rows, None), ("tBodies", bodies, None)]],
        methods: &[&[
            ("createCaption", 0, create_caption), ("deleteCaption", 0, delete_caption), ("createTHead", 0, create_thead), ("deleteTHead", 0, delete_thead), ("createTFoot", 0, create_tfoot),
            ("deleteTFoot", 0, delete_tfoot), ("createTBody", 0, create_tbody), ("insertRow", 0, insert_row), ("deleteRow", 1, delete_row),
        ]],
        ..HTML
    },
    Iface { name: "HTMLTableSectionElement", tags: "thead tbody tfoot", reflect: "align ch:char chOff:charoff vAlign", attrs: &[&[("rows", rows, None)]], methods: &[&[("insertRow", 0, insert_row), ("deleteRow", 1, delete_row)]], ..HTML },
    Iface {
        name: "HTMLTableRowElement",
        tags: "tr",
        reflect: "align ch:char chOff:charoff bgColor=z vAlign",
        attrs: &[&[("rowIndex", row_index, None), ("sectionRowIndex", section_index, None), ("cells", cells, None)]],
        methods: &[&[("insertCell", 0, insert_cell), ("deleteCell", 1, delete_cell)]],
        ..HTML
    },
    Iface {
        name: "HTMLTableCellElement",
        tags: "td th",
        reflect: "colSpan=c:1,1,1000 rowSpan=c:1,0,65534 headers scope=e:row,col,rowgroup,colgroup abbr align axis ch:char chOff:charoff bgColor=z height noWrap:nowrap=b vAlign:valign width",
        attrs: &[&[("cellIndex", cell_index, None)]],
        ..HTML
    },
    Iface { name: "HTMLTableColElement", tags: "col colgroup", reflect: "span=c:1,1,1000 align ch:char chOff:charoff vAlign width", ..HTML },
    Iface { name: "HTMLTableCaptionElement", tags: "caption", reflect: "align", ..HTML },
];

fn fieldset_type(vm: &mut Vm, _: Args) -> R {
    Ok(vm.string("fieldset"))
}

/// Liczby ułamkowe `<progress>` i `<meter>` z zakresem domyślnym 0–1.
fn numeric(vm: &mut Vm, _: ObjId, proto: ObjId) {
    for (name, default) in [("value", 0), ("max", 1), ("min", 0), ("low", 0), ("high", 1), ("optimum", 0)] {
        let data = [vm.string(name), Value::int(default)];
        vm.add_accessor_with(proto, name, number_attr, Some(set_number_attr), &data);
    }
}
fn number_attr(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let (name, default) = (vm.captured(a.callee, 0), vm.captured(a.callee, 1));
    let name = vm.to_text(name)?;
    let v = text_of(vm, n, &name).trim().parse::<f64>().ok().filter(|v| v.is_finite() && (*v > 0.0 || name != "max"));
    Ok(v.map_or(default, Value::num))
}
fn set_number_attr(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let name = vm.captured(a.callee, 0);
    let name = vm.to_text(name)?;
    let v = a.at(vm, 0);
    let f = vm.to_number(v)?;
    if !f.is_finite() {
        return Err(vm.type_error("The provided double value is non-finite."));
    }
    let s = vm.to_text(Value::num(f))?;
    mutate::set_attr(vm, n, &name, Some(&s))?;
    Ok(Value::UNDEFINED)
}

/// Pola formularza są iterowalne wprost z niego.
fn form_setup(vm: &mut Vm, _: ObjId, proto: ObjId) {
    let f = vm.native_fn("values", 0, |vm, a| {
        let list = elements(vm, a)?;
        let f = vm.array_values_fn();
        vm.call(f, list, &[])
    });
    let key = world(vm).keys.iterator;
    vm.add_value(proto, key, f.into(), false);
}
