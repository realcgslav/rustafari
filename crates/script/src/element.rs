//! `Element`, atrybuty, cienie i wymiary.

use crate::{
    chunks,
    host::Fit,
    iface::{self, Attr, Method},
    lists::{self, Query},
    mutate, node, serialize,
    world::{R, World, arg_opt, arg_taken, arg_text, as_node, dom_err, opt_text, part, this_element, this_node, world, wrap, wrap_opt},
};
use rf_css::State;
use rf_dom::{Document, NodeData, NodeId, Ns};
use rf_html::Parser;
use rf_js::{Args, HostClass, Marker, ObjId, PropKey, Value, Vm};
use std::any::Any;

// --- Obiekty Attr ---

/// Atrybut jako obiekt. Dopóki należy do elementu, wartość czyta z niego.
struct AttrData {
    el: Value,
    name: String,
    ns: Option<String>,
    prefix: Option<String>,
    local: String,
    value: String,
}

/// Zachowanie `NamedNodeMap` oraz pojedynczych obiektów `Attr`.
pub(crate) struct AttrMap;
struct AttrClass;

struct MapData(Value);

impl HostClass for AttrClass {
    fn trace(&self, data: &dyn Any, m: &mut Marker) {
        if let Some(a) = data.downcast_ref::<AttrData>() {
            m.value(a.el);
        }
    }
}

pub(crate) fn is_attr(vm: &Vm, v: Value) -> bool {
    vm.host_data::<AttrData>(v).is_some()
}

/// Obiekt atrybutu elementu, zawsze ten sam dla tej samej nazwy.
fn attr_object(vm: &mut Vm, n: NodeId, name: &str) -> R {
    let el = wrap(vm, n);
    part(vm, el, &format!("@{name}"), |vm| {
        let (ns, prefix, local) = world(vm).doc(|d| {
            let k = d.names.get(name);
            let (ns, p, l) = k.map_or((None, None, name), |k| d.attr_parts(n, k));
            (ns.map(str::to_owned), p.map(str::to_owned), l.to_owned())
        });
        Ok(new_attr(vm, AttrData { el, name: name.to_owned(), ns, prefix, local, value: String::new() }))
    })
}

fn new_attr(vm: &mut Vm, a: AttrData) -> Value {
    let proto = iface::proto(vm, "Attr");
    vm.new_host_object(std::rc::Rc::new(AttrClass), proto, Box::new(a)).into()
}

/// `document.createAttribute`.
pub(crate) fn create_attr(vm: &mut Vm, name: &str, ns: Option<String>, prefix: Option<usize>) -> Value {
    let (p, l) = match prefix {
        Some(p) => (Some(name[..p].to_owned()), name[p + 1..].to_owned()),
        None => (None, name.to_owned()),
    };
    new_attr(vm, AttrData { el: Value::NULL, name: name.to_owned(), ns, prefix: p, local: l, value: String::new() })
}

fn this_attr<'a>(vm: &'a mut Vm, v: Value) -> R<&'a mut AttrData> {
    if !is_attr(vm, v) {
        return Err(vm.type_error("Illegal invocation"));
    }
    Ok(vm.host_data_mut(v).unwrap())
}

pub(crate) fn attr_value(vm: &mut Vm, a: Args) -> R {
    let d = this_attr(vm, a.this)?;
    let (el, name, own) = (d.el, d.name.clone(), d.value.clone());
    let v = as_node(vm, el).and_then(|n| world(vm).doc(|d| d.attr(n, &name).map(str::to_owned)));
    Ok(vm.string(v.unwrap_or(own)))
}

pub(crate) fn set_attr_value(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let v = if v.is_null() { String::new() } else { vm.to_text(v)? };
    let d = this_attr(vm, a.this)?;
    let (el, name) = (d.el, d.name.clone());
    match as_node(vm, el) {
        Some(n) => mutate::set_attr(vm, n, &name, Some(&v))?,
        None => this_attr(vm, a.this)?.value = v,
    }
    Ok(Value::UNDEFINED)
}

fn attr_name(vm: &mut Vm, a: Args) -> R {
    let s = this_attr(vm, a.this)?.name.clone();
    Ok(vm.string(s))
}
fn attr_local(vm: &mut Vm, a: Args) -> R {
    let s = this_attr(vm, a.this)?.local.clone();
    Ok(vm.string(s))
}
fn attr_ns(vm: &mut Vm, a: Args) -> R {
    let s = this_attr(vm, a.this)?.ns.clone();
    Ok(opt_text(vm, s))
}
fn attr_prefix(vm: &mut Vm, a: Args) -> R {
    let s = this_attr(vm, a.this)?.prefix.clone();
    Ok(opt_text(vm, s))
}
fn attr_owner(vm: &mut Vm, a: Args) -> R {
    Ok(this_attr(vm, a.this)?.el)
}
fn attr_specified(_: &mut Vm, _: Args) -> R {
    Ok(true.into())
}

pub(crate) const ATTR_ATTRS: &[Attr] = &[
    ("name", attr_name, None), ("localName", attr_local, None), ("namespaceURI", attr_ns, None), ("prefix", attr_prefix, None), ("ownerElement", attr_owner, None),
    ("specified", attr_specified, None), ("value", attr_value, Some(set_attr_value)),
];

/// Odłącza obiekt atrybutu od elementu, z którego atrybut znika.
fn release(vm: &mut Vm, n: NodeId, name: &str) {
    let el = wrap(vm, n).as_obj().unwrap();
    let Some(parts) = vm.hidden(el, world(vm).keys.parts).as_obj() else { return };
    let k = vm.key(&format!("@{name}"));
    if vm.owns(parts, k)
        && let Ok(o) = vm.get(parts, k)
        && !o.is_undefined()
    {
        let v = world(vm).doc(|d| d.attr(n, name).unwrap_or_default().to_owned());
        if let Some(a) = vm.host_data_mut::<AttrData>(o) {
            (a.el, a.value) = (Value::NULL, v);
        }
        let _ = vm.delete(parts, k);
    }
}

// --- NamedNodeMap ---

fn names(d: &Document, n: NodeId) -> Vec<String> {
    d.attrs(n).map(|(k, _)| d.names.str(k).to_owned()).collect()
}

fn map_node(vm: &mut Vm, v: Value) -> R<NodeId> {
    match vm.host_data::<MapData>(v).map(|m| m.0) {
        Some(el) => Ok(as_node(vm, el).unwrap()),
        None => Err(vm.type_error("Illegal invocation")),
    }
}

impl HostClass for AttrMap {
    fn exotic(&self) -> bool {
        true
    }
    fn names_enumerable(&self) -> bool {
        false
    }
    fn get(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> R<Option<Value>> {
        let n = map_node(vm, this.into())?;
        let w = world(vm);
        let name = match key.as_index() {
            Some(i) => w.doc(|d| d.attrs(n).nth(i as usize).map(|(k, _)| d.names.str(k).to_owned())),
            None if vm.is_symbol(key) || key == w.keys.length => None,
            None => {
                let s = vm.key_text(key);
                w.doc(|d| d.attr(n, &s).map(|_| s.clone()))
            }
        };
        name.map(|s| attr_object(vm, n, &s)).transpose()
    }
    fn keys(&self, vm: &mut Vm, this: ObjId) -> R<Vec<PropKey>> {
        let n = map_node(vm, this.into())?;
        let list = world(vm).doc(|d| names(d, n));
        let mut out: Vec<PropKey> = (0..list.len() as u32).map(PropKey::index).collect();
        out.extend(list.iter().map(|s| vm.key(s)));
        Ok(out)
    }
    fn trace(&self, data: &dyn Any, m: &mut Marker) {
        if let Some(d) = data.downcast_ref::<MapData>() {
            m.value(d.0);
        }
    }
}

fn attributes(vm: &mut Vm, a: Args) -> R {
    this_element(vm, &a)?;
    part(vm, a.this, "attributes", |vm| {
        let proto = iface::proto(vm, "NamedNodeMap");
        let class = world(vm).classes.attrs.clone();
        Ok(vm.new_host_object(class, proto, Box::new(MapData(a.this))).into())
    })
}

fn map_length(vm: &mut Vm, a: Args) -> R {
    let n = map_node(vm, a.this)?;
    Ok(Value::int(world(vm).doc(|d| d.attrs(n).count()) as i32))
}

fn map_item(vm: &mut Vm, a: Args) -> R {
    let n = map_node(vm, a.this)?;
    let i = a.at(vm, 0);
    let i = vm.to_int32(i)? as u32 as usize;
    match world(vm).doc(|d| names(d, n)).get(i) {
        Some(s) => attr_object(vm, n, s),
        None => Ok(Value::NULL),
    }
}

fn map_get(vm: &mut Vm, a: Args) -> R {
    let n = map_node(vm, a.this)?;
    let name = arg_text(vm, &a, 0, "getNamedItem")?;
    let name = folded(vm, n, name);
    if world(vm).doc(|d| d.attr(n, &name).is_some()) { attr_object(vm, n, &name) } else { Ok(Value::NULL) }
}

fn map_set(vm: &mut Vm, a: Args) -> R {
    let n = map_node(vm, a.this)?;
    put_attr(vm, n, a.at(vm, 0))
}

fn map_remove(vm: &mut Vm, a: Args) -> R {
    let n = map_node(vm, a.this)?;
    let name = arg_text(vm, &a, 0, "removeNamedItem")?;
    let name = folded(vm, n, name);
    if world(vm).doc(|d| d.attr(n, &name).is_none()) {
        return Err(dom_err(vm, "NotFoundError", &format!("No item with name '{name}' was found.")));
    }
    let o = attr_object(vm, n, &name)?;
    drop_attr(vm, n, &name)?;
    Ok(o)
}

fn map_get_ns(vm: &mut Vm, a: Args) -> R {
    let n = map_node(vm, a.this)?;
    match find_ns(vm, n, &a)? {
        Some(s) => attr_object(vm, n, &s),
        None => Ok(Value::NULL),
    }
}

pub(crate) const MAP_ATTRS: &[Attr] = &[("length", map_length, None)];
pub(crate) const MAP_METHODS: &[Method] =
    &[("item", 1, map_item), ("getNamedItem", 1, map_get), ("getNamedItemNS", 2, map_get_ns), ("setNamedItem", 1, map_set), ("setNamedItemNS", 1, map_set), ("removeNamedItem", 1, map_remove)];

// --- Atrybuty elementu ---

/// Nazwa atrybutu tak, jak ją zapisuje dokument: dla elementów HTML małymi literami.
fn folded(vm: &Vm, n: NodeId, name: String) -> String {
    let w = world(vm);
    let html = w.doc(|d| d.ns(n) == Some(Ns::Html)) && (w.xml.borrow().is_empty() || !w.xml.borrow().contains(&w.owner(n)));
    if html && name.bytes().any(|b| b.is_ascii_uppercase()) { name.to_ascii_lowercase() } else { name }
}

pub(crate) fn valid_attr_name(s: &str) -> bool {
    !s.is_empty() && !s.contains(['\0', '\t', '\n', '\x0C', '\r', ' ', '/', '>', '='])
}

pub(crate) fn valid_element_name(s: &str) -> bool {
    let Some(first) = s.chars().next() else { return false };
    if first.is_ascii_alphabetic() {
        return !s.contains(['\0', '\t', '\n', '\x0C', '\r', ' ', '/', '>']);
    }
    (first == ':' || first == '_' || !first.is_ascii()) && s.chars().skip(1).all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | ':' | '_') || !c.is_ascii())
}

fn bad_name(vm: &mut Vm, name: &str) -> rf_js::Throw {
    dom_err(vm, "InvalidCharacterError", &format!("'{name}' is not a valid name."))
}

/// Sprawdza przestrzeń nazw i nazwę kwalifikowaną. Zwraca przestrzeń i długość przedrostka.
pub(crate) fn qualified(vm: &mut Vm, ns: Option<String>, name: &str, element: bool) -> R<(Option<String>, Option<usize>)> {
    let ns = ns.filter(|n| !n.is_empty());
    let prefix = name.find(':');
    let local = prefix.map_or(name, |p| &name[p + 1..]);
    let ok = |s: &str| if element { valid_element_name(s) } else { valid_attr_name(s) };
    if !ok(local) || prefix.is_some_and(|p| p == 0 || name[..p].contains(['\0', '\t', '\n', '\x0C', '\r', ' ', '/', '>'])) {
        return Err(bad_name(vm, name));
    }
    let p = prefix.map(|p| &name[..p]);
    let xmlns = ns.as_deref() == Some("http://www.w3.org/2000/xmlns/");
    let wrong = p.is_some() && ns.is_none()
        || p == Some("xml") && ns.as_deref() != Some("http://www.w3.org/XML/1998/namespace")
        || (p == Some("xmlns") || name == "xmlns") != xmlns;
    if wrong {
        return Err(dom_err(vm, "NamespaceError", &format!("The namespace URI provided ('{}') is not valid for the qualified name provided ('{name}').", ns.unwrap_or_default())));
    }
    Ok((ns, prefix))
}

fn has_attributes(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    Ok(world(vm).doc(|d| d.attrs(n).next().is_some()).into())
}

fn attribute_names(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let list = world(vm).doc(|d| names(d, n)).into_iter().map(|s| vm.string(s)).collect();
    Ok(vm.array(list).into())
}

fn get_attribute(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let name = arg_text(vm, &a, 0, "getAttribute' on 'Element")?;
    let name = folded(vm, n, name);
    let v = world(vm).doc(|d| d.attr(n, &name).map(str::to_owned));
    Ok(opt_text(vm, v))
}

fn has_attribute(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let name = arg_text(vm, &a, 0, "hasAttribute' on 'Element")?;
    let name = folded(vm, n, name);
    Ok(world(vm).doc(|d| d.attr(n, &name).is_some()).into())
}

fn set_attribute(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    vm.need_args(&a, 2, "setAttribute' on 'Element")?;
    let name = arg_text(vm, &a, 0, "setAttribute' on 'Element")?;
    let v = arg_text(vm, &a, 1, "setAttribute' on 'Element")?;
    if !valid_attr_name(&name) {
        return Err(bad_name(vm, &name));
    }
    let name = folded(vm, n, name);
    mutate::set_attr(vm, n, &name, Some(&v))?;
    Ok(Value::UNDEFINED)
}

fn drop_attr(vm: &mut Vm, n: NodeId, name: &str) -> R<()> {
    if world(vm).doc(|d| d.attr(n, name).is_none()) {
        return Ok(());
    }
    release(vm, n, name);
    mutate::set_attr(vm, n, name, None)
}

fn remove_attribute(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let name = arg_text(vm, &a, 0, "removeAttribute' on 'Element")?;
    let name = folded(vm, n, name);
    drop_attr(vm, n, &name)?;
    Ok(Value::UNDEFINED)
}

fn toggle_attribute(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let name = arg_text(vm, &a, 0, "toggleAttribute' on 'Element")?;
    if !valid_attr_name(&name) {
        return Err(bad_name(vm, &name));
    }
    let name = folded(vm, n, name);
    let has = world(vm).doc(|d| d.attr(n, &name).is_some());
    let force = a.at(vm, 1);
    let want = if force.is_undefined() { !has } else { vm.truthy(force) };
    match (has, want) {
        (false, true) => mutate::set_attr(vm, n, &name, Some(""))?,
        (true, false) => drop_attr(vm, n, &name)?,
        _ => {}
    }
    Ok(want.into())
}

/// Pełna nazwa atrybutu o podanej przestrzeni i nazwie lokalnej (argumenty 0 i 1).
fn find_ns(vm: &mut Vm, n: NodeId, a: &Args) -> R<Option<String>> {
    let ns = arg_opt(vm, a, 0)?.filter(|n| !n.is_empty());
    let local = arg_text(vm, a, 1, "getAttributeNS' on 'Element")?;
    Ok(world(vm).doc(|d| d.attrs(n).find(|&(k, _)| { let p = d.attr_parts(n, k); p.0 == ns.as_deref() && p.2 == local }).map(|(k, _)| d.names.str(k).to_owned())))
}

fn get_attribute_ns(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = find_ns(vm, n, &a)?.and_then(|s| world(vm).doc(|d| d.attr(n, &s).map(str::to_owned)));
    Ok(opt_text(vm, v))
}

fn has_attribute_ns(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    Ok(find_ns(vm, n, &a)?.is_some().into())
}

fn set_attribute_ns(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    vm.need_args(&a, 3, "setAttributeNS' on 'Element")?;
    let ns = arg_opt(vm, &a, 0)?;
    let name = arg_text(vm, &a, 1, "setAttributeNS")?;
    let v = arg_text(vm, &a, 2, "setAttributeNS")?;
    let (ns, prefix) = qualified(vm, ns, &name, false)?;
    let name = find_ns(vm, n, &a).ok().flatten().unwrap_or(name);
    mutate::set_attr_full(vm, n, ns.as_deref(), &name, prefix, Some(&v))?;
    Ok(Value::UNDEFINED)
}

fn remove_attribute_ns(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    if let Some(name) = find_ns(vm, n, &a)? {
        drop_attr(vm, n, &name)?;
    }
    Ok(Value::UNDEFINED)
}

fn get_attribute_node(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let name = arg_text(vm, &a, 0, "getAttributeNode")?;
    let name = folded(vm, n, name);
    if world(vm).doc(|d| d.attr(n, &name).is_some()) { attr_object(vm, n, &name) } else { Ok(Value::NULL) }
}

fn get_attribute_node_ns(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    match find_ns(vm, n, &a)? {
        Some(s) => attr_object(vm, n, &s),
        None => Ok(Value::NULL),
    }
}

/// Przypina obiekt `Attr` do elementu i zwraca ten, który zastąpił.
fn put_attr(vm: &mut Vm, n: NodeId, v: Value) -> R {
    let me = wrap(vm, n);
    let Some(a) = vm.host_data::<AttrData>(v) else { return Err(vm.type_error("parameter 1 is not of type 'Attr'.")) };
    let (el, name, ns, prefix, value) = (a.el, a.name.clone(), a.ns.clone(), a.prefix.as_ref().map(String::len), a.value.clone());
    if el == me {
        return Ok(v);
    }
    if !el.is_null() {
        return Err(dom_err(vm, "InUseAttributeError", "The node provided is an attribute node that is already an attribute of another Element."));
    }
    let old = if world(vm).doc(|d| d.attr(n, &name).is_some()) { attr_object(vm, n, &name)? } else { Value::NULL };
    release(vm, n, &name);
    mutate::set_attr_full(vm, n, ns.as_deref(), &name, prefix, Some(&value))?;
    if let Some(a) = vm.host_data_mut::<AttrData>(v) {
        a.el = me;
    }
    part(vm, me, &format!("@{name}"), |_| Ok(v))?;
    Ok(old)
}

fn set_attribute_node(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    put_attr(vm, n, a.at(vm, 0))
}

fn remove_attribute_node(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let me = wrap(vm, n);
    match vm.host_data::<AttrData>(v).filter(|d| d.el == me).map(|d| d.name.clone()) {
        Some(name) => drop_attr(vm, n, &name)?,
        None => return Err(dom_err(vm, "NotFoundError", "The node provided is owned by another element.")),
    }
    Ok(v)
}

// --- Nazwy, klasy, listy ---

fn namespace(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = world(vm).doc(|d| d.ns_uri(n).map(str::to_owned));
    Ok(opt_text(vm, s))
}
fn prefix(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = world(vm).doc(|d| d.split_name(n).and_then(|s| s.0).map(str::to_owned));
    Ok(opt_text(vm, s))
}
fn local_name(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = world(vm).doc(|d| d.split_name(n).map_or("", |s| s.1).to_owned());
    Ok(vm.string(s))
}
fn tag_name(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = node::tag_name(&world(vm), n);
    Ok(vm.string(s))
}
fn class_list(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    lists::tokens(vm, n, "class")
}
fn part_list(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    lists::tokens(vm, n, "part")
}
/// Przypisanie do `classList` zmienia cały atrybut.
fn set_class_list(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = arg_text(vm, &a, 0, "classList")?;
    mutate::set_attr(vm, n, "class", Some(&v))?;
    Ok(Value::UNDEFINED)
}

pub(crate) fn by_tag(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let name = arg_text(vm, &a, 0, "getElementsByTagName")?;
    lists::kept(vm, n, &format!("<{name}>"), "HTMLCollection", || Query::Tag(name.to_ascii_lowercase(), name.clone()))
}
pub(crate) fn by_tag_ns(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let ns = arg_opt(vm, &a, 0)?.unwrap_or_default();
    let name = arg_text(vm, &a, 1, "getElementsByTagNameNS")?;
    Ok(lists::live(vm, n, "HTMLCollection", Query::TagNs((ns != "*").then_some(ns), name)))
}
pub(crate) fn by_class(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let name = arg_text(vm, &a, 0, "getElementsByClassName")?;
    lists::kept(vm, n, &format!(".{name}"), "HTMLCollection", || Query::Class(name.split_ascii_whitespace().map(str::to_owned).collect()))
}

fn state(vm: &Vm, n: NodeId) -> State {
    State { scope: Some(n), ..world(vm).host.borrow().state() }
}

fn matches(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = arg_text(vm, &a, 0, "matches' on 'Element")?;
    let list = node::selectors(vm, &s)?;
    let st = state(vm, n);
    Ok(world(vm).doc(|d| node::matches(d, &list, n, &st)).into())
}

fn closest(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = arg_text(vm, &a, 0, "closest' on 'Element")?;
    let list = node::selectors(vm, &s)?;
    let st = state(vm, n);
    let r = world(vm).doc(|d| std::iter::successors(Some(n), |&n| d.parent(n)).find(|&n| d.element_name(n).is_some() && node::matches(d, &list, n, &st)));
    Ok(wrap_opt(vm, r))
}

// --- innerHTML ---

/// Parsuje HTML w kontekście elementu. Wynik to fragment bez obiektu JS, a skrypty w nim już nie ruszą.
pub(crate) fn parse(vm: &mut Vm, context: NodeId, src: &str, owner: NodeId, scripts: bool) -> R<NodeId> {
    mutate::full(vm)?;
    let w = world(vm);
    let (ns, tag) = w.doc(|d| match d.host(context).unwrap_or(context) {
        c if d.element_name(c).is_some() => (d.ns(c).unwrap_or(Ns::Html), d.split_name(c).map_or("body", |s| s.1).to_owned()),
        _ => (Ns::Html, "body".to_owned()),
    });
    let mut found = Vec::new();
    let f = w.edit(|slot| {
        let mut p = Parser::fragment(std::mem::take(slot), src, ns, &tag, owner == NodeId::ROOT);
        while let Some(s) = p.run() {
            found.push(s);
        }
        let mut d = std::mem::take(&mut p.doc);
        let f = d.create_fragment();
        while let Some(c) = d.first_child(p.root) {
            d.append(f, c);
        }
        *slot = d;
        f
    });
    mutate::own(vm, f, owner);
    if !scripts {
        w.scripts.borrow_mut().started.extend(found);
    }
    Ok(f)
}

/// Czy tekst bez znaczników da ten sam wynik, co parser.
fn plain(d: &Document, n: NodeId, s: &str) -> bool {
    !s.contains(['<', '&', '\r', '\0']) && d.ns(n) == Some(Ns::Html) && !matches!(d.tag(n), Some("html" | "head" | "colgroup" | "frameset" | "select" | "template" | "pre" | "textarea" | "listing" | "table" | "tbody" | "tr"))
}

pub(crate) fn set_inner(vm: &mut Vm, n: NodeId, s: &str) -> R<()> {
    let w = world(vm);
    if w.doc(|d| plain(d, n, s)) {
        return node::replace_text(vm, n, s);
    }
    let owner = w.owner(n);
    let f = parse(vm, n, s, owner, false)?;
    let target = w.edit(|d| d.inside(n));
    mutate::replace_all(vm, target, Some(f))
}

fn inner_html(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let s = world(vm).doc(|d| serialize::children(d, n));
    Ok(vm.string(s))
}

fn set_inner_html(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let v = a.at(vm, 0);
    let s = if v.is_null() { String::new() } else { vm.to_text(v)? };
    set_inner(vm, n, &s)?;
    Ok(Value::UNDEFINED)
}

fn set_html(vm: &mut Vm, a: Args) -> R {
    set_inner_html(vm, a)
}

pub(crate) const INNER: &[Attr] = &[("innerHTML", inner_html, Some(set_inner_html))];

fn outer_html(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let s = world(vm).doc(|d| serialize::outer(d, n));
    Ok(vm.string(s))
}

fn set_outer_html(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let s = if v.is_null() { String::new() } else { vm.to_text(v)? };
    let w = world(vm);
    let Some(p) = w.doc(|d| d.parent(n)) else { return Ok(Value::UNDEFINED) };
    if w.doc(|d| d.data(p) == NodeData::Document) {
        return Err(dom_err(vm, "NoModificationAllowedError", "This element's parent is of type '#document', which is not an element node."));
    }
    let owner = w.owner(n);
    let f = parse(vm, p, &s, owner, false)?;
    if w.doc(|d| d.first_child(f).is_some()) { mutate::replace(vm, p, f, n)? } else { mutate::remove(vm, n)? }
    Ok(Value::UNDEFINED)
}

/// Wstawia węzeł w miejsce opisane słowem. `None`, gdy element nie ma rodzica.
fn adjacent(vm: &mut Vm, n: NodeId, place: &str, make: impl FnOnce(&mut Vm, NodeId) -> R<NodeId>) -> R<Option<NodeId>> {
    let w = world(vm);
    let (parent, before) = match &*place.to_ascii_lowercase() {
        "beforebegin" => (w.doc(|d| d.parent(n)), Some(n)),
        "afterbegin" => (Some(n), w.doc(|d| d.first_child(n))),
        "beforeend" => (Some(n), None),
        "afterend" => (w.doc(|d| d.parent(n)), w.doc(|d| d.next(n))),
        _ => return Err(dom_err(vm, "SyntaxError", &format!("The value provided ('{place}') is not one of 'beforeBegin', 'afterBegin', 'beforeEnd', or 'afterEnd'."))),
    };
    let Some(p) = parent else { return Ok(None) };
    let new = make(vm, p)?;
    mutate::insert(vm, p, new, before)?;
    Ok(Some(new))
}

fn adjacent_html(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let place = arg_text(vm, &a, 0, "insertAdjacentHTML' on 'Element")?;
    let s = arg_text(vm, &a, 1, "insertAdjacentHTML' on 'Element")?;
    let w = world(vm);
    let outside = matches!(&*place.to_ascii_lowercase(), "beforebegin" | "afterend");
    if outside && w.doc(|d| d.parent(n).is_none_or(|p| d.data(p) == NodeData::Document)) {
        return Err(dom_err(vm, "NoModificationAllowedError", "The element has no parent."));
    }
    let owner = w.owner(n);
    adjacent(vm, n, &place, |vm, p| parse(vm, p, &s, owner, false))?;
    Ok(Value::UNDEFINED)
}

fn adjacent_text(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let place = arg_text(vm, &a, 0, "insertAdjacentText' on 'Element")?;
    let s = arg_text(vm, &a, 1, "insertAdjacentText' on 'Element")?;
    adjacent(vm, n, &place, |vm, p| {
        let w = world(vm);
        let t = w.edit(|d| d.create_text(&s));
        mutate::own(vm, t, w.owner(p));
        Ok(t)
    })?;
    Ok(Value::UNDEFINED)
}

fn adjacent_element(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let place = arg_text(vm, &a, 0, "insertAdjacentElement' on 'Element")?;
    let new = arg_taken(vm, &a, 1, "insertAdjacentElement' on 'Element")?;
    let r = adjacent(vm, n, &place, |_, _| Ok(new))?;
    Ok(wrap_opt(vm, r))
}

// --- Cień ---

const HOSTS: &[&str] = &["article", "aside", "blockquote", "body", "div", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header", "main", "nav", "p", "section", "span"];

fn attach_shadow(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    vm.need_args(&a, 1, "attachShadow' on 'Element")?;
    let init = a.at(vm, 0);
    let k = vm.key("mode");
    let mode = if init.is_object() { vm.get_v(init, k)? } else { Value::UNDEFINED };
    let mode = vm.to_text(mode)?;
    if mode != "open" && mode != "closed" {
        return Err(vm.type_error(&format!("Failed to execute 'attachShadow' on 'Element': Failed to read the 'mode' property from 'ShadowRootInit': The provided value '{mode}' is not a valid enum value of type ShadowRootMode.")));
    }
    let w = world(vm);
    let allowed = w.doc(|d| d.ns(n) == Some(Ns::Html) && d.tag(n).is_some_and(|t| t.contains('-') || HOSTS.contains(&t)));
    if !allowed || w.doc(|d| d.shadow(n).is_some()) {
        let msg = if allowed { "Shadow root cannot be created on a host which already hosts a shadow tree." } else { "This element does not support attachShadow" };
        return Err(dom_err(vm, "NotSupportedError", msg));
    }
    let s = w.edit(|d| d.attach_shadow(n));
    if mode == "closed" {
        w.closed.borrow_mut().insert(s);
    }
    if w.doc(|d| d.is_connected(n)) {
        w.changed(crate::host::Change::Child { parent: n, node: s });
    }
    Ok(wrap(vm, s))
}

fn shadow_root(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let w = world(vm);
    let s = w.doc(|d| d.shadow(n)).filter(|s| !w.closed.borrow().contains(s));
    Ok(wrap_opt(vm, s))
}

fn host(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let h = world(vm).doc(|d| d.host(n));
    Ok(wrap_opt(vm, h))
}
fn mode(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let closed = world(vm).closed.borrow().contains(&n);
    Ok(vm.string(if closed { "closed" } else { "open" }))
}
fn no(_: &mut Vm, _: Args) -> R {
    Ok(false.into())
}
fn named_slots(vm: &mut Vm, _: Args) -> R {
    Ok(vm.string("named"))
}
pub(crate) const SHADOW_ATTRS: &[Attr] = &[("host", host, None), ("mode", mode, None), ("delegatesFocus", no, None), ("clonable", no, None), ("serializable", no, None), ("slotAssignment", named_slots, None)];

// --- Wymiary ---

/// Prostokąt jako `DOMRect`.
pub(crate) fn rect(vm: &mut Vm, r: [f32; 4]) -> R {
    let c = chunks::export(vm, "DOMRect")?.as_obj().unwrap();
    let args = r.map(|v| Value::num(v as f64));
    Ok(vm.construct(c, &args, c)?.into())
}

fn rects_of(vm: &mut Vm, n: NodeId) -> R<Vec<[f32; 4]>> {
    crate::save_sheets(vm)?;
    let w = world(vm);
    if !w.doc(|d| d.is_connected(n)) {
        return Ok(vec![]);
    }
    Ok(w.host.borrow_mut().rects(n))
}

pub(crate) fn bounds(list: &[[f32; 4]]) -> [f32; 4] {
    // Puste prostokąty nie poszerzają obrysu, chyba że innych nie ma.
    let solid: Vec<&[f32; 4]> = list.iter().filter(|r| r[2] != 0.0 || r[3] != 0.0).collect();
    let Some((first, rest)) = solid.split_first() else { return list.first().copied().unwrap_or_default() };
    let (mut x0, mut y0, mut x1, mut y1) = (first[0], first[1], first[0] + first[2], first[1] + first[3]);
    for r in rest {
        (x0, y0) = (x0.min(r[0]), y0.min(r[1]));
        (x1, y1) = (x1.max(r[0] + r[2]), y1.max(r[1] + r[3]));
    }
    [x0, y0, x1 - x0, y1 - y0]
}

fn bounding_rect(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let r = bounds(&rects_of(vm, n)?);
    rect(vm, r)
}

fn client_rects(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let mut out = Vec::new();
    for r in rects_of(vm, n)? {
        out.push(rect(vm, r)?);
    }
    let list = vm.array(out);
    let make = chunks::export(vm, "rectList")?;
    vm.call(make, Value::UNDEFINED, &[list.into()])
}

/// Element, którego przewijanie oznacza przewijanie okna.
fn is_viewport(d: &Document, n: NodeId) -> bool {
    let root = d.children(NodeId::ROOT).find(|&c| d.element_name(c).is_some());
    if d.quirks == rf_dom::Quirks::Full { d.is_html(n, "body") && d.parent(n) == root } else { Some(n) == root }
}

fn metrics(vm: &mut Vm, a: &Args) -> R<(crate::host::Metrics, bool)> {
    let n = this_element(vm, a)?;
    crate::save_sheets(vm)?;
    let w = world(vm);
    let (on, view) = w.doc(|d| (d.is_connected(n), is_viewport(d, n)));
    let m = if on { w.host.borrow_mut().metrics(n) } else { None };
    Ok((m.unwrap_or_default().own(), view))
}

fn int(v: f32) -> Value {
    Value::int(v.round() as i32)
}

fn current_zoom(vm: &mut Vm, a: Args) -> R {
    Ok(Value::num(metrics(vm, &a)?.0.scale() as f64))
}
fn client_top(vm: &mut Vm, a: Args) -> R {
    let (m, _) = metrics(vm, &a)?;
    Ok(int(if m.inline { 0.0 } else { m.border[0] }))
}
fn client_left(vm: &mut Vm, a: Args) -> R {
    let (m, _) = metrics(vm, &a)?;
    Ok(int(if m.inline { 0.0 } else { m.border[3] }))
}
fn client_width(vm: &mut Vm, a: Args) -> R {
    let (m, view) = metrics(vm, &a)?;
    if view {
        return Ok(int(world(vm).host.borrow().viewport().0));
    }
    Ok(int(if m.inline { 0.0 } else { m.rect[2] - m.border[1] - m.border[3] }))
}
fn client_height(vm: &mut Vm, a: Args) -> R {
    let (m, view) = metrics(vm, &a)?;
    if view {
        return Ok(int(world(vm).host.borrow().viewport().1));
    }
    Ok(int(if m.inline { 0.0 } else { m.rect[3] - m.border[0] - m.border[2] }))
}
fn scroll_width(vm: &mut Vm, a: Args) -> R {
    let (m, view) = metrics(vm, &a)?;
    if view {
        return Ok(int(world(vm).host.borrow_mut().extent().0));
    }
    Ok(int(if m.inline { 0.0 } else { m.content.0.max(m.rect[2] - m.border[1] - m.border[3]) }))
}
fn scroll_height(vm: &mut Vm, a: Args) -> R {
    let (m, view) = metrics(vm, &a)?;
    if view {
        return Ok(int(world(vm).host.borrow_mut().extent().1));
    }
    Ok(int(if m.inline { 0.0 } else { m.content.1.max(m.rect[3] - m.border[0] - m.border[2]) }))
}

fn offset(vm: &mut Vm, a: &Args) -> R<(f32, f32)> {
    let (m, view) = metrics(vm, a)?;
    Ok(if view { world(vm).host.borrow().scroll() } else { m.scroll })
}
fn scroll_left(vm: &mut Vm, a: Args) -> R {
    Ok(Value::num(offset(vm, &a)?.0 as f64))
}
fn scroll_top(vm: &mut Vm, a: Args) -> R {
    Ok(Value::num(offset(vm, &a)?.1 as f64))
}

fn go(vm: &mut Vm, a: &Args, to: impl FnOnce((f32, f32)) -> (f32, f32)) -> R {
    let n = this_element(vm, a)?;
    let w = world(vm);
    let view = w.doc(|d| is_viewport(d, n));
    let from = if view { w.host.borrow().scroll() } else { offset(vm, a)? };
    let to = to(from);
    let k = if view { 1.0 } else { metrics(vm, a)?.0.scale() };
    let to = (to.0 * k, to.1 * k);
    // Powrót na początek strony, która na nim stoi, nie wymaga układu. Robią to routery przy każdym przejściu.
    if w.doc(|d| d.is_connected(n)) && !(view && from == (0.0, 0.0) && to.0 <= 0.0 && to.1 <= 0.0) {
        w.host.borrow_mut().scroll_to((!view).then_some(n), to);
    }
    Ok(Value::UNDEFINED)
}
fn number(vm: &mut Vm, v: Value) -> R<f32> {
    let f = vm.to_number(v)? as f32;
    Ok(if f.is_finite() { f } else { 0.0 })
}
fn set_scroll_left(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let v = number(vm, v)?;
    go(vm, &a, |f| (v, f.1))
}
fn set_scroll_top(vm: &mut Vm, a: Args) -> R {
    let v = a.at(vm, 0);
    let v = number(vm, v)?;
    go(vm, &a, |f| (f.0, v))
}

/// Cel przewijania z `(x, y)` albo z `{left, top}`. Brak oznacza, że oś się nie zmienia.
pub(crate) fn target(vm: &mut Vm, a: &Args) -> R<[Option<f32>; 2]> {
    let first = a.at(vm, 0);
    if a.len() >= 2 {
        let second = a.at(vm, 1);
        return Ok([Some(number(vm, first)?), Some(number(vm, second)?)]);
    }
    let mut out = [None, None];
    if first.is_object() {
        for (i, name) in ["left", "top"].into_iter().enumerate() {
            let k = vm.key(name);
            let v = vm.get_v(first, k)?;
            if !v.is_undefined() {
                out[i] = Some(number(vm, v)?);
            }
        }
    }
    Ok(out)
}
fn scroll_to(vm: &mut Vm, a: Args) -> R {
    let t = target(vm, &a)?;
    go(vm, &a, |f| (t[0].unwrap_or(f.0), t[1].unwrap_or(f.1)))
}
fn scroll_by(vm: &mut Vm, a: Args) -> R {
    let t = target(vm, &a)?;
    go(vm, &a, |f| (f.0 + t[0].unwrap_or(0.0), f.1 + t[1].unwrap_or(0.0)))
}

fn scroll_into_view(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let w = world(vm);
    if !w.doc(|d| d.is_connected(n)) {
        return Ok(Value::UNDEFINED);
    }
    let opt = a.at(vm, 0);
    let mut fit = [Fit::Near(0.0), if opt.is_undefined() || opt.is_object() || vm.truthy(opt) { Fit::Start } else { Fit::End }];
    if opt.is_object() {
        for (i, name) in ["inline", "block"].into_iter().enumerate() {
            let k = vm.key(name);
            let v = vm.get_v(opt, k)?;
            if !v.is_undefined() {
                fit[i] = match &*vm.to_text(v)? {
                    "start" => Fit::Start,
                    "center" => Fit::Center,
                    "end" => Fit::End,
                    "nearest" => Fit::Near(0.0),
                    other => return Err(vm.type_error(&format!("Failed to execute 'scrollIntoView' on 'Element': The provided value '{other}' is not a valid enum value of type ScrollLogicalPosition."))),
                };
            }
        }
    }
    reveal(&w, n, fit);
    Ok(Value::UNDEFINED)
}
fn scroll_if_needed(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let v = a.at(vm, 0);
    let fit = if v.is_undefined() || vm.truthy(v) { Fit::Needed } else { Fit::Near(0.0) };
    reveal(&world(vm), n, [fit; 2]);
    Ok(Value::UNDEFINED)
}
/// A hidden element has no place to show itself.
fn reveal(w: &World, n: NodeId, fit: [Fit; 2]) {
    let mut h = w.host.borrow_mut();
    if h.doc().is_connected(n) && !h.rects(n).is_empty() {
        h.reveal(n, fit);
    }
}

fn check_visibility(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let w = world(vm);
    Ok((w.doc(|d| d.is_connected(n)) && w.host.borrow_mut().has_box(n)).into())
}

pub(crate) const BOX: &[Attr] = &[
    ("currentCSSZoom", current_zoom, None), ("clientTop", client_top, None), ("clientLeft", client_left, None), ("clientWidth", client_width, None), ("clientHeight", client_height, None), ("scrollWidth", scroll_width, None),
    ("scrollHeight", scroll_height, None), ("scrollLeft", scroll_left, Some(set_scroll_left)), ("scrollTop", scroll_top, Some(set_scroll_top)),
];
pub(crate) const BOX_METHODS: &[Method] = &[
    ("getBoundingClientRect", 0, bounding_rect), ("getClientRects", 0, client_rects), ("scrollIntoView", 0, scroll_into_view), ("scrollIntoViewIfNeeded", 0, scroll_if_needed), ("scroll", 0, scroll_to),
    ("scrollTo", 0, scroll_to), ("scrollBy", 0, scroll_by), ("checkVisibility", 0, check_visibility),
];

fn bbox(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let mut r = bounds(&rects_of(vm, n)?);
    (r[0], r[1]) = (0.0, 0.0);
    rect(vm, r)
}
fn text_length(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    Ok(Value::num(bounds(&rects_of(vm, n)?)[2] as f64))
}
fn matrix(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let r = bounds(&rects_of(vm, n)?);
    let make = chunks::export(vm, "svgMatrix")?;
    vm.call(make, Value::UNDEFINED, &[Value::num(r[0] as f64), Value::num(r[1] as f64)])
}
pub(crate) const SVG_BOX: &[Method] = &[("getBBox", 0, bbox), ("getCTM", 0, matrix), ("getScreenCTM", 0, matrix), ("getComputedTextLength", 0, text_length)];

// --- Reszta ---

fn nothing(_: &mut Vm, _: Args) -> R {
    Ok(Value::UNDEFINED)
}
fn refused(vm: &mut Vm, _: Args) -> R {
    let p = vm.new_promise();
    let e = vm.type_error("Fullscreen is not supported");
    vm.reject_promise(p, e.value());
    Ok(p.into())
}
fn get_html(vm: &mut Vm, a: Args) -> R {
    inner_html(vm, a)
}

pub(crate) const ATTRS: &[Attr] = &[
    ("namespaceURI", namespace, None), ("prefix", prefix, None), ("localName", local_name, None), ("tagName", tag_name, None), ("classList", class_list, Some(set_class_list)), ("part", part_list, None),
    ("attributes", attributes, None), ("shadowRoot", shadow_root, None), ("assignedSlot", node::assigned_slot, None), ("outerHTML", outer_html, Some(set_outer_html)),
];
pub(crate) const METHODS: &[Method] = &[
    ("hasAttributes", 0, has_attributes), ("getAttributeNames", 0, attribute_names), ("getAttribute", 1, get_attribute), ("getAttributeNS", 2, get_attribute_ns), ("setAttribute", 2, set_attribute),
    ("setAttributeNS", 3, set_attribute_ns), ("removeAttribute", 1, remove_attribute), ("removeAttributeNS", 2, remove_attribute_ns), ("toggleAttribute", 1, toggle_attribute), ("hasAttribute", 1, has_attribute),
    ("hasAttributeNS", 2, has_attribute_ns), ("getAttributeNode", 1, get_attribute_node), ("getAttributeNodeNS", 2, get_attribute_node_ns), ("setAttributeNode", 1, set_attribute_node),
    ("setAttributeNodeNS", 1, set_attribute_node), ("removeAttributeNode", 1, remove_attribute_node), ("attachShadow", 1, attach_shadow), ("closest", 1, closest), ("matches", 1, matches),
    ("webkitMatchesSelector", 1, matches), ("getElementsByTagName", 1, by_tag), ("getElementsByTagNameNS", 2, by_tag_ns), ("getElementsByClassName", 1, by_class), ("insertAdjacentElement", 2, adjacent_element),
    ("insertAdjacentText", 2, adjacent_text), ("insertAdjacentHTML", 2, adjacent_html), ("setHTMLUnsafe", 1, set_html), ("getHTML", 0, get_html), ("setPointerCapture", 1, nothing),
    ("releasePointerCapture", 1, nothing), ("hasPointerCapture", 1, no), ("requestPointerLock", 0, nothing), ("requestFullscreen", 0, refused), ("animate", 1, crate::motion::animate), ("getAnimations", 0, crate::motion::get_all),
];
