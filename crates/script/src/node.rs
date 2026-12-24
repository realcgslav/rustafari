//! `Node`, `CharacterData`, `Text` oraz wspólne metody rodziców i dzieci.

use crate::{
    element, frames,
    iface::{self, Attr, Method},
    lists::{self, Query},
    mutate,
    world::{R, World, arg_node, arg_opt, arg_taken, arg_text, as_node, dom_err, opt_text, this_node, world, wrap, wrap_opt},
};
use rf_css::{State, selector::Selector};
use rf_dom::{Document, NodeData, NodeId, Ns};
use rf_js::{Args, Value, Vm};
use std::rc::Rc;

fn node_type(vm: &mut Vm, a: Args) -> R {
    if element::is_attr(vm, a.this) {
        return Ok(Value::int(2));
    }
    let n = this_node(vm, &a)?;
    let w = world(vm);
    Ok(Value::int(w.doc(|d| match d.data(n) {
        NodeData::Element { .. } => 1,
        NodeData::Text(_) if w.xml.borrow().contains(&n) => 4,
        NodeData::Text(_) => 3,
        NodeData::Pi(_) => 7,
        NodeData::Comment(_) => 8,
        NodeData::Document => 9,
        NodeData::Doctype(_) => 10,
        NodeData::Fragment => 11,
    })))
}

/// Nazwa elementu tak, jak widzi ją skrypt: elementy HTML w dokumencie HTML mają ją wielkimi literami.
pub(crate) fn tag_name(w: &World, n: NodeId) -> String {
    let xml = !w.xml.borrow().is_empty() && w.xml.borrow().contains(&w.owner(n));
    w.doc(|d| {
        let t = d.tag(n).unwrap_or_default();
        if d.ns(n) == Some(Ns::Html) && !xml { t.to_ascii_uppercase() } else { t.to_owned() }
    })
}

/// Części doctype: nazwa, identyfikator publiczny i systemowy.
pub(crate) fn doctype(s: &str) -> (String, String, String) {
    let (name, rest) = s.split_once(' ').unwrap_or((s, ""));
    let mut parts = rest.split('"').skip(1).step_by(2);
    (name.to_owned(), parts.next().unwrap_or_default().to_owned(), parts.next().unwrap_or_default().to_owned())
}

fn node_name(vm: &mut Vm, a: Args) -> R {
    if element::is_attr(vm, a.this) {
        let k = vm.key("name");
        return vm.get_v(a.this, k);
    }
    let n = this_node(vm, &a)?;
    let w = world(vm);
    let name = w.doc(|d| match d.data(n) {
        NodeData::Element { .. } => None,
        NodeData::Text(_) if w.xml.borrow().contains(&n) => Some("#cdata-section".to_owned()),
        NodeData::Text(_) => Some("#text".into()),
        NodeData::Comment(_) => Some("#comment".into()),
        NodeData::Document => Some("#document".into()),
        NodeData::Fragment => Some("#document-fragment".into()),
        NodeData::Doctype(_) => Some(doctype(d.text(n).unwrap_or_default()).0),
        NodeData::Pi(_) => Some(d.text(n).unwrap_or_default().split(' ').next().unwrap_or_default().to_owned()),
    });
    let name = name.unwrap_or_else(|| tag_name(&w, n));
    Ok(vm.string(name))
}

fn base_uri(vm: &mut Vm, _: Args) -> R {
    let u = world(vm).host.borrow().base().to_string();
    Ok(vm.string(u))
}

fn is_connected(vm: &mut Vm, a: Args) -> R {
    if element::is_attr(vm, a.this) {
        return Ok(false.into());
    }
    let n = this_node(vm, &a)?;
    Ok(world(vm).doc(|d| {
        let mut r = d.root(n);
        while let Some(h) = d.host(r) {
            r = d.root(h);
        }
        d.data(r) == NodeData::Document
    }).into())
}

fn owner_document(vm: &mut Vm, a: Args) -> R {
    if element::is_attr(vm, a.this) {
        return Ok(wrap(vm, NodeId::ROOT));
    }
    let n = this_node(vm, &a)?;
    let w = world(vm);
    if w.doc(|d| d.data(n) == NodeData::Document) {
        return Ok(Value::NULL);
    }
    let o = w.owner(n);
    Ok(wrap(vm, o))
}

/// Gettery, które prowadzą do innego węzła.
macro_rules! walk {
    ($($name:ident => |$d:ident, $n:ident| $v:expr;)*) => { $(fn $name(vm: &mut Vm, a: Args) -> R {
        if element::is_attr(vm, a.this) { return Ok(Value::NULL); }
        let $n = this_node(vm, &a)?;
        let to = world(vm).doc(|$d| $v);
        Ok(wrap_opt(vm, to))
    })* };
}

fn is_element(d: &Document, n: NodeId) -> bool {
    d.element_name(n).is_some()
}

walk! {
    parent_node => |d, n| d.parent(n);
    parent_element => |d, n| d.parent(n).filter(|&p| is_element(d, p));
    first_child => |d, n| d.first_child(n);
    last_child => |d, n| d.last_child(n);
    prev_sibling => |d, n| d.prev(n);
    next_sibling => |d, n| d.next(n);
    first_element => |d, n| d.children(n).find(|&c| is_element(d, c));
    last_element => |d, n| std::iter::successors(d.last_child(n), |&c| d.prev(c)).find(|&c| is_element(d, c));
    prev_element => |d, n| std::iter::successors(d.prev(n), |&c| d.prev(c)).find(|&c| is_element(d, c));
    next_element => |d, n| std::iter::successors(d.next(n), |&c| d.next(c)).find(|&c| is_element(d, c));
}

fn child_nodes(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let w = world(vm);
    let o = a.this.as_obj().unwrap();
    let old = vm.hidden(o, w.keys.nodes);
    if !old.is_undefined() {
        return Ok(old);
    }
    let l = lists::live(vm, n, "NodeList", Query::ChildNodes);
    vm.set_hidden(o, w.keys.nodes, l);
    Ok(l)
}

fn children(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    lists::kept(vm, n, "children", "HTMLCollection", || Query::Children)
}

fn child_count(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    Ok(Value::int(world(vm).doc(|d| d.children(n).filter(|&c| is_element(d, c)).count()) as i32))
}

fn is_data(d: &Document, n: NodeId) -> bool {
    matches!(d.data(n), NodeData::Text(_) | NodeData::Comment(_) | NodeData::Pi(_))
}

/// Tekst węzła. Instrukcja przetwarzania nosi przed nim swój cel.
fn data_of(d: &Document, n: NodeId) -> &str {
    let t = d.text(n).unwrap_or_default();
    if let NodeData::Pi(_) = d.data(n) { t.split_once(' ').map_or("", |s| s.1) } else { t }
}

/// Podmienia całą treść węzła.
pub(crate) fn set_data(vm: &mut Vm, n: NodeId, s: &str) -> R<()> {
    if world(vm).live.get() {
        let old = units(&world(vm), n).len();
        mutate::shift(vm, "data", &[n], &[0, old, s.encode_utf16().count()])?;
    }
    write_data(vm, n, s)
}

fn write_data(vm: &mut Vm, n: NodeId, s: &str) -> R<()> {
    let target = world(vm).doc(|d| matches!(d.data(n), NodeData::Pi(_)).then(|| d.text(n).unwrap_or_default().split(' ').next().unwrap_or_default().to_owned()));
    match target {
        Some(t) => mutate::set_text(vm, n, &format!("{t} {s}")),
        None => mutate::set_text(vm, n, s),
    }
}

fn node_value(vm: &mut Vm, a: Args) -> R {
    if element::is_attr(vm, a.this) {
        return element::attr_value(vm, a);
    }
    let n = this_node(vm, &a)?;
    let v = world(vm).doc(|d| is_data(d, n).then(|| data_of(d, n).to_owned()));
    Ok(opt_text(vm, v))
}

fn set_node_value(vm: &mut Vm, a: Args) -> R {
    if element::is_attr(vm, a.this) {
        return element::set_attr_value(vm, a);
    }
    let n = this_node(vm, &a)?;
    let s = arg_opt(vm, &a, 0)?.unwrap_or_default();
    if world(vm).doc(|d| is_data(d, n)) {
        set_data(vm, n, &s)?;
    }
    Ok(Value::UNDEFINED)
}

/// Tekst potomków bez komentarzy.
pub(crate) fn text_of(d: &Document, n: NodeId) -> String {
    let mut out = String::new();
    for c in d.descendants(n) {
        if let NodeData::Text(_) = d.data(c) {
            out += d.text(c).unwrap_or_default();
        }
    }
    out
}

fn text_content(vm: &mut Vm, a: Args) -> R {
    if element::is_attr(vm, a.this) {
        return element::attr_value(vm, a);
    }
    let n = this_node(vm, &a)?;
    let v = world(vm).doc(|d| match d.data(n) {
        NodeData::Document | NodeData::Doctype(_) => None,
        NodeData::Element { .. } | NodeData::Fragment => Some(text_of(d, n)),
        _ => Some(data_of(d, n).to_owned()),
    });
    Ok(opt_text(vm, v))
}

fn set_text_content(vm: &mut Vm, a: Args) -> R {
    if element::is_attr(vm, a.this) {
        return element::set_attr_value(vm, a);
    }
    let n = this_node(vm, &a)?;
    let s = arg_opt(vm, &a, 0)?.unwrap_or_default();
    let w = world(vm);
    if w.doc(|d| is_data(d, n)) {
        set_data(vm, n, &s)?;
    } else if w.doc(|d| matches!(d.data(n), NodeData::Element { .. } | NodeData::Fragment)) {
        replace_text(vm, n, &s)?;
    }
    Ok(Value::UNDEFINED)
}

/// Zamienia dzieci na jeden węzeł tekstowy albo na nic.
pub(crate) fn replace_text(vm: &mut Vm, n: NodeId, s: &str) -> R<()> {
    let w = world(vm);
    mutate::full(vm)?;
    let new = (!s.is_empty()).then(|| {
        let t = w.edit(|d| d.create_text(s));
        mutate::own(vm, t, w.owner(n));
        t
    });
    mutate::replace_all(vm, n, new)
}

pub(crate) const ATTRS: &[Attr] = &[
    ("nodeType", node_type, None), ("nodeName", node_name, None), ("baseURI", base_uri, None), ("isConnected", is_connected, None), ("ownerDocument", owner_document, None),
    ("parentNode", parent_node, None), ("parentElement", parent_element, None), ("childNodes", child_nodes, None), ("firstChild", first_child, None), ("lastChild", last_child, None),
    ("previousSibling", prev_sibling, None), ("nextSibling", next_sibling, None), ("nodeValue", node_value, Some(set_node_value)), ("textContent", text_content, Some(set_text_content)),
];

// --- Metody Node ---

fn root_node(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let opts = a.at(vm, 0);
    let k = vm.key("composed");
    let composed = if opts.is_object() { vm.get_v(opts, k)? } else { Value::FALSE };
    let composed = vm.truthy(composed);
    let r = world(vm).doc(|d| {
        let mut r = d.root(n);
        while let (true, Some(h)) = (composed, d.host(r)) {
            r = d.root(h);
        }
        r
    });
    Ok(wrap(vm, r))
}

fn has_children(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    Ok(world(vm).doc(|d| d.first_child(n).is_some()).into())
}

fn normalize(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let w = world(vm);
    let texts: Vec<NodeId> = w.doc(|d| d.descendants(n).filter(|&c| matches!(d.data(c), NodeData::Text(_))).collect());
    let mut kept: Option<NodeId> = None;
    for t in texts {
        let (s, before) = w.doc(|d| (d.text(t).unwrap_or_default().to_owned(), d.prev(t)));
        if s.is_empty() {
            mutate::remove(vm, t)?;
        } else if kept.is_some() && before == kept {
            let k = kept.unwrap();
            let old = w.doc(|d| d.text(k).unwrap_or_default().to_owned());
            mutate::set_text(vm, k, &(old.clone() + &s))?;
            mutate::shift(vm, "merge", &[t, k], &[old.encode_utf16().count()])?;
            mutate::remove(vm, t)?;
        } else {
            kept = Some(t);
        }
    }
    Ok(Value::UNDEFINED)
}

/// Kopia węzła dla dokumentu `owner`.
pub(crate) fn copy(vm: &mut Vm, n: NodeId, deep: bool, owner: NodeId) -> R<NodeId> {
    let w = world(vm);
    mutate::full(vm)?;
    let c = w.edit(|d| if deep { d.clone_deep(n) } else { d.clone_shallow(n) });
    mutate::own(vm, c, owner);
    wrap(vm, c);
    if !w.xml.borrow().is_empty() && w.xml.borrow().contains(&n) {
        w.xml.borrow_mut().insert(c);
    }
    mutate::upgrade_tree(vm, c)?;
    Ok(c)
}

fn clone_node(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let w = world(vm);
    if w.doc(|d| d.host(n).is_some()) {
        return Err(dom_err(vm, "NotSupportedError", "ShadowRoot nodes are not clonable."));
    }
    let deep = a.at(vm, 0);
    let deep = vm.truthy(deep);
    let owner = w.owner(n);
    let c = copy(vm, n, deep, owner)?;
    Ok(wrap(vm, c))
}

/// Porównuje drzewa węzeł po węźle, bez rekurencji: kolejność i liczby dzieci wyznaczają kształt.
fn equal(d: &Document, a: NodeId, b: NodeId) -> bool {
    let same = |a: NodeId, b: NodeId| {
        d.children(a).count() == d.children(b).count()
            && match (d.data(a), d.data(b)) {
                (NodeData::Element { attr_count: x, .. }, NodeData::Element { attr_count: y, .. }) => {
                    d.tag(a) == d.tag(b) && d.ns_uri(a) == d.ns_uri(b) && x == y && d.attrs(a).all(|(k, v)| d.attr_named(b, k) == Some(v))
                }
                (NodeData::Document, NodeData::Document) | (NodeData::Fragment, NodeData::Fragment) => true,
                (NodeData::Text(_), NodeData::Text(_)) | (NodeData::Comment(_), NodeData::Comment(_)) | (NodeData::Pi(_), NodeData::Pi(_)) | (NodeData::Doctype(_), NodeData::Doctype(_)) => d.text(a) == d.text(b),
                _ => false,
            }
    };
    same(a, b) && d.descendants(a).zip(d.descendants(b)).all(|(x, y)| same(x, y))
}

fn is_equal(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    vm.need_args(&a, 1, "isEqualNode' on 'Node")?;
    let o = as_node(vm, a.at(vm, 0));
    Ok(o.is_some_and(|o| world(vm).doc(|d| equal(d, n, o))).into())
}

fn is_same(vm: &mut Vm, a: Args) -> R {
    vm.need_args(&a, 1, "isSameNode' on 'Node")?;
    Ok((a.this == a.at(vm, 0)).into())
}

/// Czy `a` jest przed `b` w kolejności dokumentu. Oba leżą w tym samym drzewie i żaden nie zawiera drugiego.
pub(crate) fn precedes(d: &Document, a: NodeId, b: NodeId) -> bool {
    let chain = |n: NodeId| {
        let mut v: Vec<NodeId> = std::iter::successors(Some(n), |&n| d.parent(n)).collect();
        v.reverse();
        v
    };
    let (x, y) = (chain(a), chain(b));
    let i = x.iter().zip(&y).take_while(|(p, q)| p == q).count();
    match (x.get(i), y.get(i)) {
        (Some(&p), Some(&q)) => {
            // Idziemy w obie strony naraz, więc koszt zależy od odległości rodzeństwa.
            let (mut fwd, mut back) = (d.next(p), d.prev(p));
            loop {
                if fwd == Some(q) {
                    return true;
                }
                if back == Some(q) {
                    return false;
                }
                if fwd.is_none() && back.is_none() {
                    return true;
                }
                (fwd, back) = (fwd.and_then(|n| d.next(n)), back.and_then(|n| d.prev(n)));
            }
        }
        (None, _) => true,
        _ => false,
    }
}

fn compare(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let other = a.at(vm, 0);
    if as_node(vm, other).is_none() && frames::is_node(vm, other) {
        return Ok(Value::int(1 | 32 | 4));
    }
    let o = arg_node(vm, &a, 0, "compareDocumentPosition")?;
    Ok(Value::int(world(vm).doc(|d| {
        if n == o {
            0
        } else if d.root(n) != d.root(o) {
            1 | 32 | if n.index() < o.index() { 4 } else { 2 }
        } else if d.contains(o, n) {
            8 | 2
        } else if d.contains(n, o) {
            16 | 4
        } else if precedes(d, n, o) {
            4
        } else {
            2
        }
    })))
}

fn contains(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    vm.need_args(&a, 1, "contains' on 'Node")?;
    let v = a.at(vm, 0);
    match as_node(vm, v) {
        Some(o) => Ok(world(vm).doc(|d| d.contains(n, o)).into()),
        None if v.is_null() || v.is_undefined() || element::is_attr(vm, v) || frames::is_node(vm, v) => Ok(false.into()),
        None => Err(vm.type_error("Failed to execute 'contains' on 'Node': parameter 1 is not of type 'Node'.")),
    }
}

/// Element, od którego szukamy deklaracji przestrzeni nazw.
fn ns_start(d: &Document, n: NodeId) -> Option<NodeId> {
    match d.data(n) {
        NodeData::Element { .. } => Some(n),
        NodeData::Document => d.children(n).find(|&c| is_element(d, c)),
        NodeData::Doctype(_) | NodeData::Fragment => None,
        _ => d.parent(n).filter(|&p| is_element(d, p)),
    }
}

fn find_ns(d: &Document, n: NodeId, prefix: Option<&str>) -> Option<String> {
    let mut at = ns_start(d, n);
    match prefix {
        Some("xml") => return at.map(|_| "http://www.w3.org/XML/1998/namespace".into()),
        Some("xmlns") => return at.map(|_| "http://www.w3.org/2000/xmlns/".into()),
        _ => {}
    }
    while let Some(e) = at {
        let own = d.split_name(e).and_then(|s| s.0);
        if let Some(uri) = d.ns_uri(e).filter(|_| own == prefix) {
            return Some(uri.to_owned());
        }
        for (k, v) in d.attrs(e) {
            let (ns, p, l) = d.attr_parts(e, k);
            if ns == Some("http://www.w3.org/2000/xmlns/") && (p == Some("xmlns") && Some(l) == prefix || p.is_none() && l == "xmlns" && prefix.is_none()) {
                return (!v.is_empty()).then(|| v.to_owned());
            }
        }
        at = d.parent(e).filter(|&p| is_element(d, p));
    }
    None
}

fn lookup_ns(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let p = arg_opt(vm, &a, 0)?.filter(|p| !p.is_empty());
    let r = world(vm).doc(|d| find_ns(d, n, p.as_deref()));
    Ok(opt_text(vm, r))
}

fn is_default_ns(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let want = arg_opt(vm, &a, 0)?.filter(|p| !p.is_empty());
    Ok((world(vm).doc(|d| find_ns(d, n, None)) == want).into())
}

fn lookup_prefix(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let Some(uri) = arg_opt(vm, &a, 0)?.filter(|p| !p.is_empty()) else { return Ok(Value::NULL) };
    let r = world(vm).doc(|d| {
        let mut at = ns_start(d, n);
        while let Some(e) = at {
            if d.ns_uri(e) == Some(&uri)
                && let Some(p) = d.split_name(e).and_then(|s| s.0)
            {
                return Some(p.to_owned());
            }
            let found = d.attrs(e).find(|&(k, v)| v == uri && d.attr_parts(e, k).1 == Some("xmlns")).map(|(k, _)| d.attr_parts(e, k).2.to_owned());
            if found.is_some() {
                return found;
            }
            at = d.parent(e).filter(|&p| is_element(d, p));
        }
        None
    });
    Ok(opt_text(vm, r))
}

fn append_child(vm: &mut Vm, a: Args) -> R {
    let p = this_node(vm, &a)?;
    let n = arg_taken(vm, &a, 0, "appendChild' on 'Node")?;
    mutate::insert(vm, p, n, None)?;
    Ok(a.at(vm, 0))
}

fn insert_before(vm: &mut Vm, a: Args) -> R {
    let p = this_node(vm, &a)?;
    vm.need_args(&a, 2, "insertBefore' on 'Node")?;
    let n = arg_taken(vm, &a, 0, "insertBefore' on 'Node")?;
    let b = a.at(vm, 1);
    let b = if b.is_null() || b.is_undefined() { None } else { Some(arg_node(vm, &a, 1, "insertBefore' on 'Node")?) };
    mutate::insert(vm, p, n, b)?;
    Ok(a.at(vm, 0))
}

fn replace_child(vm: &mut Vm, a: Args) -> R {
    let p = this_node(vm, &a)?;
    let n = arg_taken(vm, &a, 0, "replaceChild' on 'Node")?;
    let old = arg_node(vm, &a, 1, "replaceChild' on 'Node")?;
    mutate::replace(vm, p, n, old)?;
    Ok(a.at(vm, 1))
}

fn remove_child(vm: &mut Vm, a: Args) -> R {
    let p = this_node(vm, &a)?;
    let n = arg_node(vm, &a, 0, "removeChild' on 'Node")?;
    if world(vm).doc(|d| d.parent(n)) != Some(p) {
        return Err(dom_err(vm, "NotFoundError", "Failed to execute 'removeChild' on 'Node': The node to be removed is not a child of this node."));
    }
    mutate::remove(vm, n)?;
    Ok(a.at(vm, 0))
}

pub(crate) const METHODS: &[Method] = &[
    ("getRootNode", 0, root_node), ("hasChildNodes", 0, has_children), ("normalize", 0, normalize), ("cloneNode", 0, clone_node), ("isEqualNode", 1, is_equal), ("isSameNode", 1, is_same),
    ("compareDocumentPosition", 1, compare), ("contains", 1, contains), ("lookupPrefix", 1, lookup_prefix), ("lookupNamespaceURI", 1, lookup_ns), ("isDefaultNamespace", 1, is_default_ns),
    ("insertBefore", 2, insert_before), ("appendChild", 1, append_child), ("replaceChild", 2, replace_child), ("removeChild", 1, remove_child),
];

// --- ChildNode i NonDocumentTypeChildNode ---

pub(crate) const SIBLINGS: &[Attr] = &[("previousElementSibling", prev_element, None), ("nextElementSibling", next_element, None)];

/// Pierwsze rodzeństwo w podanym kierunku, którego nie ma wśród argumentów.
fn viable(vm: &mut Vm, a: &Args, n: NodeId, forward: bool) -> Option<NodeId> {
    let given: Vec<NodeId> = a.rest(vm, 0).into_iter().filter_map(|v| as_node(vm, v)).collect();
    world(vm).doc(|d| {
        let step = |&n: &NodeId| if forward { d.next(n) } else { d.prev(n) };
        std::iter::successors(step(&n), step).find(|s| !given.contains(s))
    })
}

fn before(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let w = world(vm);
    let Some(p) = w.doc(|d| d.parent(n)) else { return Ok(Value::UNDEFINED) };
    let prev = viable(vm, &a, n, false);
    if let Some(new) = mutate::gather(vm, &a, w.owner(p))? {
        let at = w.doc(|d| prev.map_or(d.first_child(p), |v| d.next(v)));
        mutate::insert(vm, p, new, at)?;
    }
    Ok(Value::UNDEFINED)
}

fn after(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let w = world(vm);
    let Some(p) = w.doc(|d| d.parent(n)) else { return Ok(Value::UNDEFINED) };
    let next = viable(vm, &a, n, true);
    if let Some(new) = mutate::gather(vm, &a, w.owner(p))? {
        mutate::insert(vm, p, new, next)?;
    }
    Ok(Value::UNDEFINED)
}

fn replace_with(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let w = world(vm);
    let Some(p) = w.doc(|d| d.parent(n)) else { return Ok(Value::UNDEFINED) };
    let next = viable(vm, &a, n, true);
    match mutate::gather(vm, &a, w.owner(p))? {
        Some(new) if w.doc(|d| d.parent(n)) == Some(p) => mutate::replace(vm, p, new, n)?,
        Some(new) => mutate::insert(vm, p, new, next)?,
        None => mutate::remove(vm, n)?,
    }
    Ok(Value::UNDEFINED)
}

fn remove(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    mutate::remove(vm, n)?;
    Ok(Value::UNDEFINED)
}

pub(crate) const CHILD: &[Method] = &[("before", 0, before), ("after", 0, after), ("replaceWith", 0, replace_with), ("remove", 0, remove)];

// --- ParentNode ---

pub(crate) const PARENT_ATTRS: &[Attr] = &[("children", children, None), ("firstElementChild", first_element, None), ("lastElementChild", last_element, None), ("childElementCount", child_count, None)];

fn append(vm: &mut Vm, a: Args) -> R {
    let p = this_node(vm, &a)?;
    let o = world(vm).owner(p);
    if let Some(new) = mutate::gather(vm, &a, o)? {
        mutate::insert(vm, p, new, None)?;
    }
    Ok(Value::UNDEFINED)
}

fn prepend(vm: &mut Vm, a: Args) -> R {
    let p = this_node(vm, &a)?;
    let w = world(vm);
    if let Some(new) = mutate::gather(vm, &a, w.owner(p))? {
        let first = w.doc(|d| d.first_child(p));
        mutate::insert(vm, p, new, first)?;
    }
    Ok(Value::UNDEFINED)
}

fn replace_children(vm: &mut Vm, a: Args) -> R {
    let p = this_node(vm, &a)?;
    let o = world(vm).owner(p);
    let new = mutate::gather(vm, &a, o)?;
    if let Some(n) = new {
        mutate::check_only(vm, p, n)?;
    }
    mutate::replace_all(vm, p, new)?;
    Ok(Value::UNDEFINED)
}

/// Rozłożone selektory. Skrypty pytają w kółko o te same, więc zostają w pamięci podręcznej.
pub(crate) fn selectors(vm: &mut Vm, s: &str) -> R<Rc<Vec<Selector>>> {
    let w = world(vm);
    if let Some(l) = w.selectors.borrow().get(s) {
        return Ok(l.clone());
    }
    let Some(l) = rf_css::selector::parse_list(s, None).filter(|l| !l.is_empty()) else {
        return Err(dom_err(vm, "SyntaxError", &format!("'{s}' is not a valid selector.")));
    };
    let l = Rc::new(l);
    let mut all = w.selectors.borrow_mut();
    if all.len() >= 512 {
        all.clear();
    }
    all.insert(s.into(), l.clone());
    Ok(l)
}

pub(crate) fn matches(d: &Document, list: &[Selector], n: NodeId, state: &State) -> bool {
    list.iter().any(|s| s.pseudo.is_none() && s.matches(d, n, state))
}

fn query(vm: &mut Vm, a: &Args, what: &str, all: bool) -> R<Vec<NodeId>> {
    let n = this_node(vm, a)?;
    let s = arg_text(vm, a, 0, what)?;
    let w = world(vm);
    // Samo `#id` nie wymaga chodzenia po drzewie.
    if let Some(id) = s.strip_prefix('#').filter(|id| id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') && !id.starts_with(|c: char| c.is_ascii_digit() || c == '-') && !id.is_empty())
        && n == NodeId::ROOT
        && !all
    {
        return Ok(w.edit(|d| d.by_id(id)).into_iter().collect());
    }
    let list = selectors(vm, &s)?;
    let state = State { scope: Some(n), ..w.host.borrow().state() };
    Ok(w.doc(|d| {
        let found = d.descendants(n).filter(|&c| is_element(d, c) && matches(d, &list, c, &state));
        if all { found.collect() } else { found.take(1).collect() }
    }))
}

fn query_one(vm: &mut Vm, a: Args) -> R {
    let n = query(vm, &a, "querySelector", false)?.first().copied();
    Ok(wrap_opt(vm, n))
}

fn query_all(vm: &mut Vm, a: Args) -> R {
    let l = query(vm, &a, "querySelectorAll", true)?;
    Ok(lists::fixed(vm, l))
}

pub(crate) const PARENT: &[Method] =
    &[("append", 0, append), ("prepend", 0, prepend), ("replaceChildren", 0, replace_children), ("querySelector", 1, query_one), ("querySelectorAll", 1, query_all), ("moveBefore", 2, insert_before)];

fn by_id(vm: &mut Vm, a: Args) -> R {
    let root = this_node(vm, &a)?;
    let id = arg_text(vm, &a, 0, "getElementById")?;
    let w = world(vm);
    let n = if id.is_empty() {
        None
    } else if root == NodeId::ROOT {
        w.edit(|d| d.by_id(&id))
    } else {
        w.doc(|d| d.descendants(root).find(|&n| d.attr_named(n, rf_dom::Name::ID) == Some(&id)))
    };
    Ok(wrap_opt(vm, n))
}

pub(crate) const BY_ID: &[Method] = &[("getElementById", 1, by_id)];

// --- CharacterData ---

fn units(w: &World, n: NodeId) -> Vec<u16> {
    w.doc(|d| data_of(d, n).encode_utf16().collect())
}

fn data(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let s = world(vm).doc(|d| data_of(d, n).to_owned());
    Ok(vm.string(s))
}

fn set_data_attr(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let v = a.at(vm, 0);
    let s = if v.is_null() { String::new() } else { vm.to_text(v)? };
    set_data(vm, n, &s)?;
    Ok(Value::UNDEFINED)
}

fn data_length(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    Ok(Value::int(world(vm).doc(|d| {
        let s = data_of(d, n);
        if s.is_ascii() { s.len() } else { s.encode_utf16().count() }
    }) as i32))
}

/// Wycinek tekstu `[od, od + ile)` w jednostkach UTF-16, przycięty do końca.
fn part_of(vm: &mut Vm, a: &Args, n: NodeId, count: Option<usize>, what: &str) -> R<(Vec<u16>, usize, usize)> {
    vm.need_args(a, count.map_or(1, |c| c + 1), what)?;
    let u = units(&world(vm), n);
    let from = a.at(vm, 0);
    let from = vm.to_int32(from)? as u32 as usize;
    if from > u.len() {
        return Err(dom_err(vm, "IndexSizeError", &format!("The offset {from} is greater than the node's length ({}).", u.len())));
    }
    let len = match count {
        Some(i) => {
            let v = a.at(vm, i);
            vm.to_int32(v)? as u32 as usize
        }
        None => usize::MAX,
    };
    let to = from.saturating_add(len).min(u.len());
    Ok((u, from, to))
}

fn substring(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let (u, from, to) = part_of(vm, &a, n, Some(1), "substringData")?;
    Ok(vm.string(String::from_utf16_lossy(&u[from..to])))
}

/// Podmienia wycinek tekstu.
fn splice(vm: &mut Vm, n: NodeId, u: &[u16], from: usize, to: usize, new: &str) -> R<()> {
    let s: Vec<u16> = u[..from].iter().copied().chain(new.encode_utf16()).chain(u[to..].iter().copied()).collect();
    if world(vm).live.get() {
        mutate::shift(vm, "data", &[n], &[from, to - from, new.encode_utf16().count()])?;
    }
    write_data(vm, n, &String::from_utf16_lossy(&s))
}

fn append_data(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let s = arg_text(vm, &a, 0, "appendData")?;
    let old = world(vm).doc(|d| data_of(d, n).to_owned());
    write_data(vm, n, &(old + &s))?;
    Ok(Value::UNDEFINED)
}

fn insert_data(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let s = arg_text(vm, &a, 1, "insertData")?;
    let (u, from, _) = part_of(vm, &a, n, None, "insertData")?;
    splice(vm, n, &u, from, from, &s)?;
    Ok(Value::UNDEFINED)
}

fn delete_data(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let (u, from, to) = part_of(vm, &a, n, Some(1), "deleteData")?;
    splice(vm, n, &u, from, to, "")?;
    Ok(Value::UNDEFINED)
}

fn replace_data(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let s = arg_text(vm, &a, 2, "replaceData")?;
    let (u, from, to) = part_of(vm, &a, n, Some(1), "replaceData")?;
    splice(vm, n, &u, from, to, &s)?;
    Ok(Value::UNDEFINED)
}

pub(crate) const DATA_ATTRS: &[Attr] = &[("data", data, Some(set_data_attr)), ("length", data_length, None)];
pub(crate) const DATA_METHODS: &[Method] = &[("substringData", 2, substring), ("appendData", 1, append_data), ("insertData", 2, insert_data), ("deleteData", 2, delete_data), ("replaceData", 3, replace_data)];

fn split_text(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let (u, from, _) = part_of(vm, &a, n, None, "splitText")?;
    let w = world(vm);
    let tail = String::from_utf16_lossy(&u[from..]);
    let new = w.edit(|d| d.create_text(&tail));
    mutate::own(vm, new, w.owner(n));
    let out = wrap(vm, new);
    if let Some(p) = w.doc(|d| d.parent(n)) {
        let next = w.doc(|d| d.next(n));
        mutate::insert(vm, p, new, next)?;
        mutate::shift(vm, "split", &[n, new], &[from])?;
    }
    splice(vm, n, &u, from, u.len(), "")?;
    Ok(out)
}

fn whole_text(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let s = world(vm).doc(|d| {
        let text = |n: &NodeId| matches!(d.data(*n), NodeData::Text(_));
        let first = std::iter::successors(Some(n), |&n| d.prev(n).filter(text)).last().unwrap();
        std::iter::successors(Some(first), |&n| d.next(n).filter(text)).map(|n| d.text(n).unwrap_or_default()).collect::<String>()
    });
    Ok(vm.string(s))
}

pub(crate) fn assigned_slot(vm: &mut Vm, a: Args) -> R {
    let n = this_node(vm, &a)?;
    let w = world(vm);
    let s = w.doc(|d| d.assigned_slot(n)).filter(|&s| !w.closed.borrow().contains(&w.doc(|d| d.root(s))));
    Ok(wrap_opt(vm, s))
}

pub(crate) const TEXT_ATTRS: &[Attr] = &[("wholeText", whole_text, None), ("assignedSlot", assigned_slot, None)];
pub(crate) const TEXT_METHODS: &[Method] = &[("splitText", 1, split_text)];

fn text_part(vm: &mut Vm, a: Args, f: impl Fn(&str) -> String) -> R {
    let n = this_node(vm, &a)?;
    let s = world(vm).doc(|d| f(d.text(n).unwrap_or_default()));
    Ok(vm.string(s))
}
fn pi_target(vm: &mut Vm, a: Args) -> R {
    text_part(vm, a, |s| s.split(' ').next().unwrap_or_default().to_owned())
}
fn doctype_name(vm: &mut Vm, a: Args) -> R {
    text_part(vm, a, |s| doctype(s).0)
}
fn public_id(vm: &mut Vm, a: Args) -> R {
    text_part(vm, a, |s| doctype(s).1)
}
fn system_id(vm: &mut Vm, a: Args) -> R {
    text_part(vm, a, |s| doctype(s).2)
}
pub(crate) const PI_ATTRS: &[Attr] = &[("target", pi_target, None)];
pub(crate) const DOCTYPE_ATTRS: &[Attr] = &[("name", doctype_name, None), ("publicId", public_id, None), ("systemId", system_id, None)];

// --- Konstruktory ---

fn build(vm: &mut Vm, a: &Args, iface: &str, f: impl FnOnce(&mut Document, &str) -> NodeId) -> R {
    if !a.is_new() {
        return Err(vm.type_error(&format!("Failed to construct '{iface}': Please use the 'new' operator.")));
    }
    let v = a.at(vm, 0);
    let s = if v.is_undefined() { String::new() } else { vm.to_text(v)? };
    mutate::full(vm)?;
    let proto = iface::proto_for(vm, a, iface)?;
    let n = world(vm).edit(|d| f(d, &s));
    Ok(crate::world::wrap_as(vm, n, proto))
}
pub(crate) fn new_text(vm: &mut Vm, a: Args) -> R {
    build(vm, &a, "Text", |d, s| d.create_text(s))
}
pub(crate) fn new_comment(vm: &mut Vm, a: Args) -> R {
    build(vm, &a, "Comment", |d, s| d.create_comment(s))
}
pub(crate) fn new_fragment(vm: &mut Vm, a: Args) -> R {
    build(vm, &a, "DocumentFragment", |d, _| d.create_fragment())
}
