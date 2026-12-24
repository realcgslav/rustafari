//! Listy węzłów i klas: `NodeList`, `HTMLCollection` i `DOMTokenList`.

use crate::{
    iface::{self, Attr, Method},
    mutate,
    world::{R, World, as_node, dom_err, part, world, wrap, wrap_all},
};
use rf_dom::{Document, NodeId, Ns};
use rf_js::{Args, HostClass, Marker, ObjId, PropKey, Value, Vm};
use std::any::Any;

/// Skąd biorą się elementy listy. Żywe listy liczymy od nowa dopiero, gdy dokument się zmienił.
pub(crate) enum Query {
    Fixed,
    ChildNodes,
    Children,
    /// Nazwa małymi literami dla elementów HTML i dokładna dla pozostałych.
    Tag(String, String),
    /// Przestrzeń nazw (`None` to dowolna) i nazwa.
    TagNs(Option<String>, String),
    Class(Vec<String>),
    Name(String),
    /// Potomkowie spełniający warunek.
    Where(fn(&Document, NodeId, NodeId) -> bool),
    /// Dowolna funkcja, np. wiersze tabeli w kolejności sekcji.
    Custom(fn(&Document, NodeId) -> Vec<NodeId>),
}

struct List {
    query: Query,
    root: Value,
    fixed: Vec<Value>,
    nodes: Vec<NodeId>,
    version: u64,
}

pub(crate) struct Items {
    pub named: bool,
}

fn compute(d: &Document, root: NodeId, q: &Query) -> Vec<NodeId> {
    let element = |&n: &NodeId| d.element_name(n).is_some();
    match q {
        Query::Fixed => vec![],
        Query::ChildNodes => d.children(root).collect(),
        Query::Children => d.children(root).filter(element).collect(),
        Query::Tag(lower, exact) => {
            let all = exact == "*";
            let (l, e) = (d.names.get(lower), d.names.get(exact));
            d.descendants(root).filter(|&n| d.element_name(n).is_some_and(|name| all || Some(name) == if d.ns(n) == Some(Ns::Html) { l } else { e })).collect()
        }
        Query::TagNs(ns, name) => {
            let fits = |&n: &NodeId| {
                let Some((_, local)) = d.split_name(n) else { return false };
                (name == "*" || local == name) && ns.as_ref().is_none_or(|ns| d.ns_uri(n).unwrap_or_default() == ns)
            };
            d.descendants(root).filter(fits).collect()
        }
        Query::Class(list) if list.is_empty() => vec![],
        Query::Class(list) => {
            let quirks = d.quirks == rf_dom::Quirks::Full;
            let has = |v: &str, c: &str| v.split_ascii_whitespace().any(|x| x == c || quirks && x.eq_ignore_ascii_case(c));
            d.descendants(root).filter(|&n| d.attr_named(n, rf_dom::Name::CLASS).is_some_and(|v| list.iter().all(|c| has(v, c)))).collect()
        }
        Query::Name(name) => d.descendants(root).filter(|&n| d.ns(n) == Some(Ns::Html) && d.attr(n, "name") == Some(name)).collect(),
        Query::Where(f) => d.descendants(root).filter(|&n| f(d, root, n)).collect(),
        Query::Custom(f) => f(d, root),
    }
}

/// Odświeża żywą listę i zwraca liczbę elementów.
fn refresh(vm: &mut Vm, o: ObjId) -> usize {
    let w = world(vm);
    let Some(l) = vm.host_data::<List>(o) else { return 0 };
    if matches!(l.query, Query::Fixed) {
        return l.fixed.len();
    }
    let version = w.doc(|d| d.version);
    if l.version != version {
        // Węzeł mógł przejść do innej strony razem ze swoim obiektem.
        let Some(root) = as_node(vm, l.root) else { return 0 };
        let nodes = w.doc(|d| compute(d, root, &l.query));
        let l = vm.host_data_mut::<List>(o).unwrap();
        (l.nodes, l.version) = (nodes, version);
    }
    vm.host_data::<List>(o).unwrap().nodes.len()
}

fn at(vm: &mut Vm, o: ObjId, i: usize) -> Option<Value> {
    if i >= refresh(vm, o) {
        return None;
    }
    let l = vm.host_data::<List>(o)?;
    if let Some(&v) = l.fixed.get(i) {
        return Some(v);
    }
    let n = l.nodes[i];
    Some(wrap(vm, n))
}

/// Element listy o podanym `id` albo `name`.
fn named(vm: &mut Vm, o: ObjId, name: &str) -> Option<NodeId> {
    refresh(vm, o);
    let w = world(vm);
    let l = vm.host_data::<List>(o)?;
    w.doc(|d| l.nodes.iter().copied().find(|&n| d.attr(n, "id") == Some(name) || d.ns(n) == Some(Ns::Html) && d.attr(n, "name") == Some(name))).filter(|_| !name.is_empty())
}

impl HostClass for Items {
    fn exotic(&self) -> bool {
        true
    }
    fn names_enumerable(&self) -> bool {
        false
    }
    fn get(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> R<Option<Value>> {
        if let Some(i) = key.as_index() {
            return Ok(at(vm, this, i as usize));
        }
        if !self.named || vm.is_symbol(key) || key == world(vm).keys.length {
            return Ok(None);
        }
        let name = vm.key_text(key);
        if is_a(vm, this, "HTMLFormControlsCollection") {
            return Ok(crate::html::controls_named(vm, this, &name));
        }
        Ok(named(vm, this, &name).map(|n| wrap(vm, n)))
    }
    fn set(&self, _: &mut Vm, _: ObjId, key: PropKey, _: Value) -> R<bool> {
        Ok(key.as_index().is_some())
    }
    fn delete(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> R<Option<bool>> {
        Ok(self.get(vm, this, key)?.map(|_| false))
    }
    fn keys(&self, vm: &mut Vm, this: ObjId) -> R<Vec<PropKey>> {
        let n = refresh(vm, this);
        let mut out: Vec<PropKey> = (0..n as u32).map(PropKey::index).collect();
        if self.named {
            let w = world(vm);
            let nodes = vm.host_data::<List>(this).unwrap().nodes.clone();
            let mut names: Vec<String> = Vec::new();
            w.doc(|d| {
                for n in nodes {
                    for a in [d.attr(n, "id"), d.attr(n, "name").filter(|_| d.ns(n) == Some(Ns::Html))].into_iter().flatten() {
                        if !a.is_empty() && !names.iter().any(|x| x == a) {
                            names.push(a.to_owned());
                        }
                    }
                }
            });
            out.extend(names.iter().map(|n| vm.key(n)).filter(|k| k.as_index().is_none()));
        }
        Ok(out)
    }
    fn trace(&self, data: &dyn Any, m: &mut Marker) {
        if let Some(l) = data.downcast_ref::<List>() {
            m.value(l.root);
            l.fixed.iter().for_each(|&v| m.value(v));
        }
    }
}

/// Żywa lista zakorzeniona w węźle.
pub(crate) fn live(vm: &mut Vm, root: NodeId, iface: &str, query: Query) -> Value {
    let proto = iface::proto(vm, iface);
    let w = world(vm);
    let class = if matches!(iface, "NodeList" | "RadioNodeList") { w.classes.nodes.clone() } else { w.classes.items.clone() };
    let root = wrap(vm, root);
    vm.new_host_object(class, proto, Box::new(List { query, root, fixed: vec![], nodes: vec![], version: u64::MAX })).into()
}

/// Żywa lista, która dla danego węzła jest zawsze tym samym obiektem.
pub(crate) fn kept(vm: &mut Vm, root: NodeId, name: &str, iface: &str, query: impl FnOnce() -> Query) -> R {
    let owner = wrap(vm, root);
    part(vm, owner, name, |vm| Ok(live(vm, root, iface, query())))
}

/// Niezmienna lista, np. wynik `querySelectorAll`.
pub(crate) fn fixed(vm: &mut Vm, nodes: Vec<NodeId>) -> Value {
    fixed_as(vm, nodes, "NodeList")
}

pub(crate) fn fixed_as(vm: &mut Vm, nodes: Vec<NodeId>, iface: &str) -> Value {
    let proto = iface::proto(vm, iface);
    let fixed = nodes.into_iter().map(|n| wrap(vm, n)).collect();
    let class = world(vm).classes.nodes.clone();
    vm.new_host_object(class, proto, Box::new(List { query: Query::Fixed, root: Value::NULL, fixed, nodes: vec![], version: 0 })).into()
}

/// Węzły listy, bez tworzenia ich obiektów.
pub(crate) fn nodes(vm: &mut Vm, o: ObjId) -> Vec<NodeId> {
    refresh(vm, o);
    let Some(l) = vm.host_data::<List>(o) else { return vec![] };
    if l.fixed.is_empty() { l.nodes.clone() } else { l.fixed.iter().filter_map(|&v| as_node(vm, v)).collect() }
}

fn this_list(vm: &mut Vm, a: &Args) -> R<ObjId> {
    a.this.as_obj().or_else(|| a.this.as_ghost()).filter(|&o| vm.host_data::<List>(o).is_some()).ok_or_else(|| vm.type_error("Illegal invocation"))
}

fn length(vm: &mut Vm, a: Args) -> R {
    let o = this_list(vm, &a)?;
    Ok(Value::int(refresh(vm, o) as i32))
}

pub(crate) fn item(vm: &mut Vm, a: Args) -> R {
    let o = this_list(vm, &a)?;
    vm.need_args(&a, 1, "item")?;
    let i = a.at(vm, 0);
    let i = vm.to_int32(i)? as u32;
    Ok(at(vm, o, i as usize).unwrap_or(Value::NULL))
}

pub(crate) fn named_item(vm: &mut Vm, a: Args) -> R {
    let o = this_list(vm, &a)?;
    let name = crate::world::arg_text(vm, &a, 0, "namedItem")?;
    if is_a(vm, o, "HTMLFormControlsCollection") {
        return Ok(crate::html::controls_named(vm, o, &name).unwrap_or(Value::NULL));
    }
    let n = named(vm, o, &name);
    Ok(crate::world::wrap_opt(vm, n))
}

pub(crate) const LENGTH: &[Attr] = &[("length", length, None)];

// --- DOMTokenList ---

/// Lista słów atrybutu, np. `class`. Element, nazwa atrybutu.
struct Words {
    el: Value,
    attr: &'static str,
}

pub(crate) struct Tokens;

fn split(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in s.split(['\t', '\n', '\x0C', '\r', ' ']).filter(|t| !t.is_empty()) {
        if !out.iter().any(|o| o == t) {
            out.push(t.to_owned());
        }
    }
    out
}

fn words(vm: &mut Vm, o: Value) -> R<(NodeId, &'static str)> {
    match vm.host_data::<Words>(o).map(|w| (w.el, w.attr)) {
        Some((el, attr)) => Ok((as_node(vm, el).unwrap(), attr)),
        None => Err(vm.type_error("Illegal invocation")),
    }
}

fn read(w: &World, n: NodeId, attr: &str) -> Vec<String> {
    w.doc(|d| d.attr(n, attr).map(split)).unwrap_or_default()
}

impl HostClass for Tokens {
    fn exotic(&self) -> bool {
        true
    }
    fn get(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> R<Option<Value>> {
        let Some(i) = key.as_index() else { return Ok(None) };
        let (n, attr) = words(vm, this.into())?;
        let t = read(&world(vm), n, attr).into_iter().nth(i as usize);
        Ok(t.map(|t| vm.string(t)))
    }
    fn keys(&self, vm: &mut Vm, this: ObjId) -> R<Vec<PropKey>> {
        let (n, attr) = words(vm, this.into())?;
        Ok((0..read(&world(vm), n, attr).len() as u32).map(PropKey::index).collect())
    }
    fn trace(&self, data: &dyn Any, m: &mut Marker) {
        if let Some(w) = data.downcast_ref::<Words>() {
            m.value(w.el);
        }
    }
}

pub(crate) fn tokens(vm: &mut Vm, n: NodeId, attr: &'static str) -> R {
    let el = wrap(vm, n);
    part(vm, el, &format!("{attr}List"), |vm| {
        let proto = iface::proto(vm, "DOMTokenList");
        let class = world(vm).classes.tokens.clone();
        Ok(vm.new_host_object(class, proto, Box::new(Words { el, attr })).into())
    })
}

/// Sprawdza argumenty będące klasami.
fn given(vm: &mut Vm, a: &Args, max: usize) -> R<Vec<String>> {
    let mut out = Vec::new();
    for v in a.rest(vm, 0).into_iter().take(max) {
        out.push(vm.to_text(v)?);
    }
    if out.iter().any(String::is_empty) {
        return Err(dom_err(vm, "SyntaxError", "The token provided must not be empty."));
    }
    if let Some(t) = out.iter().find(|t| t.contains([' ', '\t', '\n', '\r', '\x0C'])) {
        let msg = format!("The token provided ('{t}') contains HTML space characters, which are not valid in tokens.");
        return Err(dom_err(vm, "InvalidCharacterError", &msg));
    }
    Ok(out)
}

fn store(vm: &mut Vm, n: NodeId, attr: &str, list: &[String]) -> R<()> {
    let w = world(vm);
    if list.is_empty() && w.doc(|d| d.attr(n, attr).is_none()) {
        return Ok(());
    }
    mutate::set_attr(vm, n, attr, Some(&list.join(" ")))
}

fn add(vm: &mut Vm, a: Args) -> R {
    let (n, attr) = words(vm, a.this)?;
    let new = given(vm, &a, usize::MAX)?;
    let mut list = read(&world(vm), n, attr);
    for t in new {
        if !list.contains(&t) {
            list.push(t);
        }
    }
    store(vm, n, attr, &list)?;
    Ok(Value::UNDEFINED)
}

fn remove(vm: &mut Vm, a: Args) -> R {
    let (n, attr) = words(vm, a.this)?;
    let gone = given(vm, &a, usize::MAX)?;
    let mut list = read(&world(vm), n, attr);
    list.retain(|t| !gone.contains(t));
    store(vm, n, attr, &list)?;
    Ok(Value::UNDEFINED)
}

fn contains(vm: &mut Vm, a: Args) -> R {
    let (n, attr) = words(vm, a.this)?;
    let t = crate::world::arg_text(vm, &a, 0, "contains")?;
    Ok(world(vm).doc(|d| d.attr(n, attr).is_some_and(|v| v.split_ascii_whitespace().any(|x| x == t))).into())
}

fn toggle(vm: &mut Vm, a: Args) -> R {
    let (n, attr) = words(vm, a.this)?;
    vm.need_args(&a, 1, "toggle' on 'DOMTokenList")?;
    let t = given(vm, &a, 1)?.remove(0);
    let force = a.at(vm, 1);
    let mut list = read(&world(vm), n, attr);
    let has = list.contains(&t);
    let want = if force.is_undefined() { !has } else { vm.truthy(force) };
    if want != has {
        if want { list.push(t) } else { list.retain(|x| *x != t) }
        store(vm, n, attr, &list)?;
    }
    Ok(want.into())
}

fn replace(vm: &mut Vm, a: Args) -> R {
    let (n, attr) = words(vm, a.this)?;
    vm.need_args(&a, 2, "replace' on 'DOMTokenList")?;
    let mut two = given(vm, &a, 2)?;
    let (new, old) = (two.pop().unwrap(), two.pop().unwrap());
    let mut list = read(&world(vm), n, attr);
    let Some(i) = list.iter().position(|t| *t == old) else { return Ok(false.into()) };
    let other = list.iter().position(|t| *t == new).filter(|&j| j != i);
    match other {
        Some(j) => {
            list[i.min(j)] = new;
            list.remove(i.max(j));
        }
        None => list[i] = new,
    }
    store(vm, n, attr, &list)?;
    Ok(true.into())
}

fn token_item(vm: &mut Vm, a: Args) -> R {
    let (n, attr) = words(vm, a.this)?;
    vm.need_args(&a, 1, "item")?;
    let i = a.at(vm, 0);
    let i = vm.to_int32(i)? as u32 as usize;
    let t = read(&world(vm), n, attr).into_iter().nth(i);
    Ok(crate::world::opt_text(vm, t))
}

fn supports(vm: &mut Vm, a: Args) -> R {
    let (_, attr) = words(vm, a.this)?;
    if attr != "rel" && attr != "sandbox" {
        return Err(vm.type_error("Failed to execute 'supports' on 'DOMTokenList': DOMTokenList has no supported tokens."));
    }
    let t = crate::world::arg_text(vm, &a, 0, "supports")?;
    let known: &[&str] = match attr {
        "rel" => &["stylesheet", "alternate", "icon", "noopener", "noreferrer"],
        _ => &["allow-scripts", "allow-same-origin", "allow-forms", "allow-popups", "allow-top-navigation", "allow-top-navigation-by-user-activation"],
    };
    Ok(known.contains(&&*t.to_ascii_lowercase()).into())
}

fn token_length(vm: &mut Vm, a: Args) -> R {
    let (n, attr) = words(vm, a.this)?;
    Ok(Value::int(read(&world(vm), n, attr).len() as i32))
}

fn value(vm: &mut Vm, a: Args) -> R {
    let (n, attr) = words(vm, a.this)?;
    let v = world(vm).doc(|d| d.attr(n, attr).unwrap_or_default().to_owned());
    Ok(vm.string(v))
}

fn set_value(vm: &mut Vm, a: Args) -> R {
    let (n, attr) = words(vm, a.this)?;
    let v = a.at(vm, 0);
    let v = vm.to_text(v)?;
    mutate::set_attr(vm, n, attr, Some(&v))?;
    Ok(Value::UNDEFINED)
}

pub(crate) const TOKEN_ATTRS: &[Attr] = &[("length", token_length, None), ("value", value, Some(set_value))];
pub(crate) const TOKENS: &[Method] =
    &[("item", 1, token_item), ("contains", 1, contains), ("add", 0, add), ("remove", 0, remove), ("toggle", 1, toggle), ("replace", 2, replace), ("supports", 1, supports), ("toString", 0, value)];

/// Tablica zamiast listy dla API, które zwraca `sequence<Node>`.
pub(crate) fn array(vm: &mut Vm, nodes: Vec<NodeId>) -> Value {
    wrap_all(vm, nodes).into()
}

fn is_a(vm: &mut Vm, o: ObjId, name: &str) -> bool {
    let p = iface::proto(vm, name);
    vm.prototype(o) == Some(p)
}

/// Węzeł, w którym zakorzeniona jest żywa lista.
pub(crate) fn root(vm: &Vm, v: Value) -> Option<NodeId> {
    vm.host_data::<List>(v).and_then(|l| as_node(vm, l.root))
}
