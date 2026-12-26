//! Zmiany drzewa. Każda przechodzi tędy, więc obserwatory, własne elementy, skrypty i układ widzą to samo.

use crate::{
    chunks, events, frames,
    host::{Change, Note},
    lists, media, scripts,
    world::{R, as_node, dom_err, top, world, wrap, wrap_opt},
};
use rf_dom::{Document, FastMap, NodeData, NodeId, Ns};
use rf_js::{Args, ObjId, Value, Vm};
use std::{collections::{HashMap, HashSet, VecDeque}, rc::Rc};

// --- MutationObserver ---

/// Rejestracja obserwatora na węźle.
#[derive(Clone)]
pub(crate) struct Watch {
    pub observer: ObjId,
    pub node: NodeId,
    child: bool,
    attrs: bool,
    text: bool,
    subtree: bool,
    old_attr: bool,
    old_text: bool,
    filter: Option<Rc<[String]>>,
}

#[derive(Default)]
pub(crate) struct Observers {
    pub list: Vec<Watch>,
    /// Poddrzewa usunięte w tym zadaniu. Kto obserwował ich dawnych przodków, widzi je jeszcze do oddania zapisów.
    gone: FastMap<NodeId, Vec<Watch>>,
    /// Funkcja zwrotna i zebrane zapisy każdego obserwatora.
    pending: Vec<(ObjId, Value, Vec<Value>)>,
    queued: bool,
}

impl Observers {
    pub fn values(&self) -> Vec<Value> {
        let own = self.pending.iter().flat_map(|p| [Value::obj(p.0), p.1].into_iter().chain(p.2.iter().copied()));
        self.list.iter().map(|w| Value::obj(w.observer)).chain(own).collect()
    }
}

/// `$.observe(obserwator, funkcja, węzeł, flagi, filtr)`.
pub(crate) fn observe(vm: &mut Vm, a: Args) -> R {
    let target = a.at(vm, 2);
    if as_node(vm, target).is_none() && frames::is_node(vm, target) {
        return frames::at_node(vm, target, |vm| observe(vm, a));
    }
    let (Some(observer), Some(node)) = (a.at(vm, 0).as_obj(), as_node(vm, a.at(vm, 2))) else { return Ok(Value::UNDEFINED) };
    let (callback, flags, filter) = (a.at(vm, 1), a.at(vm, 3).as_int().unwrap_or(0), a.at(vm, 4));
    let filter = if filter.is_undefined() {
        None
    } else {
        let items = vm.iterate(filter)?;
        Some(items.into_iter().map(|v| vm.to_text(v)).collect::<R<Vec<_>>>()?.into())
    };
    let on = |i: i32| flags & 1 << i != 0;
    let w = world(vm);
    let mut o = w.observers.borrow_mut();
    o.list.retain(|x| x.observer != observer || x.node != node);
    o.gone.values_mut().for_each(|l| l.retain(|x| x.observer != observer || x.node != node));
    o.list.push(Watch { observer, node, child: on(0), attrs: on(1), text: on(2), subtree: on(3), old_attr: on(4), old_text: on(5), filter });
    if !o.pending.iter().any(|p| p.0 == observer) {
        o.pending.push((observer, callback, Vec::new()));
    }
    Ok(Value::UNDEFINED)
}

pub(crate) fn unobserve(vm: &mut Vm, a: Args) -> R {
    let observer = a.at(vm, 0).as_obj();
    // Obserwator może patrzeć też na strony w ramkach.
    for w in frames::all(vm) {
        let mut o = w.observers.borrow_mut();
        o.list.retain(|x| Some(x.observer) != observer);
        o.gone.values_mut().for_each(|l| l.retain(|x| Some(x.observer) != observer));
        o.pending.retain(|p| Some(p.0) != observer);
    }
    Ok(Value::UNDEFINED)
}

pub(crate) fn take_records(vm: &mut Vm, a: Args) -> R {
    let observer = a.at(vm, 0).as_obj();
    let take = |w: &crate::world::World| w.observers.borrow_mut().pending.iter_mut().find(|p| Some(p.0) == observer).map(|p| std::mem::take(&mut p.2));
    let list: Vec<Value> = frames::all(vm).filter_map(|w| take(&w)).flatten().collect();
    Ok(vm.array(list).into())
}

/// Szczegóły zapisu zależne od rodzaju zmiany.
enum What<'a> {
    Child { added: &'a [NodeId], removed: &'a [NodeId], prev: Option<NodeId>, next: Option<NodeId> },
    Attr { name: &'a str, ns: Option<&'a str>, old: Option<&'a str> },
    Text { old: &'a str },
}

/// Przesuwa żywe zakresy i iteratory. Znaczenie argumentów opisuje `moves` w range.js.
pub(crate) fn shift(vm: &mut Vm, kind: &str, nodes: &[NodeId], numbers: &[usize]) -> R<()> {
    if !world(vm).live.get() {
        return Ok(());
    }
    let f = chunks::export(vm, "moved")?;
    let mut args = vec![vm.string(kind)];
    args.extend(nodes.iter().map(|&n| wrap(vm, n)));
    args.extend(numbers.iter().map(|&i| Value::int(i as i32)));
    vm.call(f, Value::UNDEFINED, &args).map(drop)
}

/// Które to dziecko swojego rodzica.
fn index(vm: &Vm, n: NodeId) -> usize {
    world(vm).doc(|d| std::iter::successors(d.prev(n), |&p| d.prev(p)).count())
}

/// Attributes of a `MutationRecord`, in the order in which [`record`] writes them. Their getters are in core.js.
pub(crate) const RECORD: [&str; 9] = ["type", "target", "addedNodes", "removedNodes", "previousSibling", "nextSibling", "attributeName", "attributeNamespace", "oldValue"];

fn record(vm: &mut Vm, target: NodeId, what: What) -> R<()> {
    let w = world(vm);
    if w.observers.borrow().list.is_empty() {
        return Ok(());
    }
    // Obserwator i to, czy chce starej wartości.
    let mut interested: Vec<(ObjId, bool)> = Vec::new();
    w.doc(|d| {
        let o = w.observers.borrow();
        let gone = std::iter::successors(Some(target), |&n| d.parent(n)).filter(|_| !o.gone.is_empty()).filter_map(|n| o.gone.get(&n)).flatten();
        for (x, transient) in o.list.iter().map(|x| (x, false)).chain(gone.map(|x| (x, true))) {
            let kind = match &what {
                What::Child { .. } => x.child,
                What::Attr { name, .. } => x.attrs && x.filter.as_ref().is_none_or(|f| f.iter().any(|n| n == name)),
                What::Text { .. } => x.text,
            };
            if !kind || !(transient || x.node == target || x.subtree && d.contains(x.node, target)) {
                continue;
            }
            let old = matches!(what, What::Attr { .. }) && x.old_attr || matches!(what, What::Text { .. }) && x.old_text;
            match interested.iter_mut().find(|i| i.0 == x.observer) {
                Some(i) => i.1 |= old,
                None => interested.push((x.observer, old)),
            }
        }
    });
    if interested.is_empty() {
        return Ok(());
    }
    let class = chunks::export(vm, "MutationRecord")?.as_obj().unwrap();
    let proto = vm.get(class, w.keys.prototype)?.as_obj();
    // Kolejność utworzenia obserwatorów, a nie kolejność ich rejestracji.
    interested.sort_by_key(|i| w.observers.borrow().pending.iter().position(|p| p.0 == i.0));
    for (observer, with_old) in interested {
        let o = vm.object_with_proto(proto);
        let (mut kind, mut added, mut removed, mut prev, mut next, mut name, mut space, mut old) = ("childList", &[][..], &[][..], None, None, Value::NULL, Value::NULL, Value::NULL);
        match &what {
            What::Child { added: a, removed: r, prev: p, next: n } => (added, removed, prev, next) = (a, r, *p, *n),
            What::Attr { name: n, ns, old: v } => {
                kind = "attributes";
                name = vm.string(*n);
                space = crate::world::opt_text(vm, ns.map(str::to_owned));
                if let Some(v) = v.filter(|_| with_old) {
                    old = vm.string(v);
                }
            }
            What::Text { old: v } => {
                kind = "characterData";
                if with_old {
                    old = vm.string(*v);
                }
            }
        }
        let (added, removed) = (lists::fixed(vm, added.to_vec()), lists::fixed(vm, removed.to_vec()));
        let fields = [vm.string(kind), wrap(vm, target), added, removed, wrap_opt(vm, prev), wrap_opt(vm, next), name, space, old];
        for (k, v) in w.keys.record.into_iter().zip(fields) {
            vm.set_hidden(o, k, v);
        }
        let mut obs = w.observers.borrow_mut();
        if let Some(p) = obs.pending.iter_mut().find(|p| p.0 == observer) {
            p.2.push(o.into());
        }
        drop(obs);
        notice(vm);
    }
    Ok(())
}

/// Zamawia mikrozadanie z zapisami.
fn notice(vm: &mut Vm) {
    if !std::mem::replace(&mut world(vm).observers.borrow_mut().queued, true) {
        let f = vm.native_fn("", 0, deliver);
        vm.queue_microtask(f.into(), &[]);
    }
}

/// Węzeł zaraz zniknie z `parent`: obserwujący całe poddrzewo mają go widzieć do końca zadania.
fn outlive(vm: &mut Vm, n: NodeId, parent: NodeId) {
    let w = world(vm);
    let mut o = w.observers.borrow_mut();
    if !o.list.iter().any(|x| x.subtree) {
        return;
    }
    let mut watch: Vec<Watch> = w.doc(|d| {
        let up = std::iter::successors(Some(parent), |&n| d.parent(n));
        let gone = up.filter_map(|n| o.gone.get(&n)).flatten();
        o.list.iter().filter(|x| x.subtree && (x.node == parent || d.contains(x.node, parent))).chain(gone).cloned().collect()
    });
    if !watch.is_empty() {
        o.gone.entry(n).or_default().append(&mut watch);
        drop(o);
        notice(vm);
    }
}

/// Mikrozadanie, które oddaje zapisy obserwatorom.
fn deliver(vm: &mut Vm, _: Args) -> R {
    let w = world(vm);
    {
        let mut o = w.observers.borrow_mut();
        o.queued = false;
        o.gone.clear();
    }
    let ready: Vec<(ObjId, Value, Vec<Value>)> = w.observers.borrow_mut().pending.iter_mut().filter(|p| !p.2.is_empty()).map(|p| (p.0, p.1, std::mem::take(&mut p.2))).collect();
    for (observer, callback, records) in ready {
        let list = vm.array(records);
        if let Err(e) = vm.call(callback, observer.into(), &[list.into(), observer.into()]) {
            events::report(vm, e)?;
        }
    }
    Ok(Value::UNDEFINED)
}

// --- Własne elementy ---

pub(crate) struct Def {
    pub name: String,
    pub tag: String,
    pub ctor: ObjId,
    pub proto: ObjId,
    connected: Value,
    disconnected: Value,
    adopted: Value,
    changed: Value,
    observed: HashSet<String>,
    /// Elementy, które właśnie są ulepszane. Konstruktor `HTMLElement` bierze ostatni.
    pub stack: Vec<Option<NodeId>>,
}

enum Reaction {
    Upgrade(usize),
    Connected,
    Disconnected,
    Adopted(NodeId, NodeId),
    Changed(String, Option<String>, Option<String>),
}

#[derive(Default)]
pub(crate) struct Reactions {
    pub defs: Vec<Def>,
    pub by_name: HashMap<String, usize>,
    /// Elementy, których konstruktor już zadziałał.
    pub custom: FastMap<NodeId, usize>,
    /// Elementy, których konstruktor rzucił wyjątek.
    failed: HashSet<NodeId>,
    queue: VecDeque<(NodeId, Reaction)>,
}

impl Reactions {
    pub fn values(&self) -> Vec<Value> {
        self.defs.iter().flat_map(|d| [d.ctor.into(), d.proto.into(), d.connected, d.disconnected, d.adopted, d.changed]).collect()
    }
    pub fn forget(&mut self, live: impl Fn(&NodeId) -> bool) {
        self.custom.retain(|n, _| live(n));
        self.failed.retain(live);
    }
    pub fn nodes(&self) -> Vec<NodeId> {
        self.queue.iter().map(|q| q.0).chain(self.defs.iter().flat_map(|d| d.stack.iter().flatten().copied())).collect()
    }
}

/// `$.define(nazwa, konstruktor, prototyp, funkcje, atrybuty, znacznik)`.
pub(crate) fn define(vm: &mut Vm, a: Args) -> R {
    let name = {
        let v = a.at(vm, 0);
        vm.to_text(v)?
    };
    let (Some(ctor), Some(proto)) = (a.at(vm, 1).as_obj(), a.at(vm, 2).as_obj()) else { return Ok(Value::UNDEFINED) };
    let (calls, names, tag) = (a.at(vm, 3), a.at(vm, 4), a.at(vm, 5));
    let calls = vm.iterate(calls)?;
    let observed = vm.iterate(names)?.into_iter().map(|v| vm.to_text(v)).collect::<R<HashSet<_>>>()?;
    let tag = vm.to_text(tag)?;
    let w = world(vm);
    let i = w.reactions.borrow().defs.len();
    {
        let mut r = w.reactions.borrow_mut();
        r.defs.push(Def { name: name.clone(), tag: tag.clone(), ctor, proto, connected: calls[0], disconnected: calls[1], adopted: calls[2], changed: calls[3], observed, stack: Vec::new() });
        r.by_name.insert(name.clone(), i);
    }
    let builtin = tag != name;
    let found: Vec<NodeId> = w.doc(|d| {
        let own = |&n: &NodeId| d.is_html(n, &tag) && (!builtin || d.attr(n, "is") == Some(&name));
        d.all_descendants(NodeId::ROOT).filter(own).collect()
    });
    w.reactions.borrow_mut().queue.extend(found.into_iter().map(|n| (n, Reaction::Upgrade(i))));
    flush(vm)?;
    Ok(Value::UNDEFINED)
}

/// Definicja, której podlega element.
pub(crate) fn definition(vm: &Vm, n: NodeId) -> Option<usize> {
    let w = world(vm);
    let r = w.reactions.borrow();
    if r.defs.is_empty() {
        return None;
    }
    w.doc(|d| {
        if d.ns(n) != Some(Ns::Html) {
            return None;
        }
        let tag = d.tag(n)?;
        r.by_name.get(tag).or_else(|| r.by_name.get(d.attr(n, "is")?).filter(|&&i| r.defs[i].tag == tag)).copied()
    })
}

/// `$.upgrade(korzeń)`.
pub(crate) fn upgrade_all(vm: &mut Vm, a: Args) -> R {
    let n = crate::world::arg_node(vm, &a, 0, "upgrade' on 'CustomElementRegistry")?;
    upgrade_tree(vm, n).map(|_| Value::UNDEFINED)
}

/// Zgłasza ulepszenie elementów poddrzewa, które czekają na swoją definicję.
pub(crate) fn upgrade_tree(vm: &mut Vm, root: NodeId) -> R<()> {
    let w = world(vm);
    if w.reactions.borrow().defs.is_empty() {
        return Ok(());
    }
    let nodes: Vec<NodeId> = w.doc(|d| std::iter::once(root).chain(d.all_descendants(root)).filter(|&n| d.element_name(n).is_some()).collect());
    for n in nodes {
        if let Some(i) = definition(vm, n) {
            let mut r = w.reactions.borrow_mut();
            if !r.custom.contains_key(&n) && !r.failed.contains(&n) {
                r.queue.push_back((n, Reaction::Upgrade(i)));
            }
        }
    }
    flush(vm)
}

/// Wykonuje odłożone reakcje własnych elementów. Wołamy na końcu każdej zmiany drzewa.
pub(crate) fn flush(vm: &mut Vm) -> R<()> {
    let w = world(vm);
    if w.reactions.borrow().queue.is_empty() {
        return Ok(());
    }
    let list = std::mem::take(&mut w.reactions.borrow_mut().queue);
    for (n, reaction) in list {
        let done = match reaction {
            Reaction::Upgrade(i) => upgrade(vm, n, i),
            r => {
                let Some(&i) = w.reactions.borrow().custom.get(&n) else { continue };
                let (f, args) = {
                    let rs = w.reactions.borrow();
                    let d = &rs.defs[i];
                    match r {
                        Reaction::Connected => (d.connected, vec![]),
                        Reaction::Disconnected => (d.disconnected, vec![]),
                        Reaction::Adopted(from, to) => (d.adopted, vec![Err(from), Err(to)]),
                        Reaction::Changed(name, old, new) => (d.changed, vec![Ok(Some(name)), Ok(old), Ok(new), Ok(None)]),
                        Reaction::Upgrade(_) => unreachable!(),
                    }
                };
                if f.is_undefined() {
                    continue;
                }
                let args: Vec<Value> = args.into_iter().map(|a| match a {
                    Ok(s) => crate::world::opt_text(vm, s),
                    Err(n) => wrap(vm, n),
                }).collect();
                let this = wrap(vm, n);
                vm.call(f, this, &args).map(drop)
            }
        };
        if let Err(e) = done {
            events::report(vm, e)?;
        }
    }
    Ok(())
}

fn upgrade(vm: &mut Vm, n: NodeId, i: usize) -> R<()> {
    let w = world(vm);
    {
        let r = w.reactions.borrow();
        if r.custom.contains_key(&n) || r.failed.contains(&n) {
            return Ok(());
        }
    }
    let (ctor, proto) = {
        let mut r = w.reactions.borrow_mut();
        r.defs[i].stack.push(Some(n));
        (r.defs[i].ctor, r.defs[i].proto)
    };
    let me = wrap(vm, n);
    let out = vm.construct(ctor, &[], ctor);
    w.reactions.borrow_mut().defs[i].stack.pop();
    match out {
        Ok(o) if Value::obj(o) == me => {}
        Ok(_) => {
            w.reactions.borrow_mut().failed.insert(n);
            return Err(vm.type_error("The custom element constructor did not produce the element being upgraded."));
        }
        Err(e) => {
            w.reactions.borrow_mut().failed.insert(n);
            return Err(e);
        }
    }
    vm.set_prototype(me.as_obj().unwrap(), Some(proto));
    w.reactions.borrow_mut().custom.insert(n, i);
    let attrs: Vec<(String, String)> = w.doc(|d| d.attrs(n).map(|(k, v)| (d.names.str(k).to_owned(), v.to_owned())).collect());
    for (k, v) in attrs {
        react_attr(vm, n, &k, None, Some(&v));
    }
    if w.doc(|d| d.is_connected(n)) {
        w.reactions.borrow_mut().queue.push_back((n, Reaction::Connected));
    }
    flush(vm)
}

fn react_attr(vm: &Vm, n: NodeId, name: &str, old: Option<&str>, new: Option<&str>) {
    let w = world(vm);
    let mut r = w.reactions.borrow_mut();
    let Some(&i) = r.custom.get(&n) else { return };
    if r.defs[i].observed.contains(name) {
        r.queue.push_back((n, Reaction::Changed(name.to_owned(), old.map(str::to_owned), new.map(str::to_owned))));
    }
}

/// Elementy poddrzewa, które obchodzą nas po dołączeniu lub odłączeniu.
fn notable(d: &Document, n: NodeId) -> bool {
    d.is_html(n, "script") || d.is_html(n, "style") || d.is_html(n, "link") || d.is_html(n, "base") || d.is_html(n, "title") || colours(d, n) || d.ns(n) == Some(Ns::Svg) && d.tag(n) == Some("script")
}

/// Whether this is `<meta name="color-scheme">`.
fn colours(d: &Document, n: NodeId) -> bool {
    d.is_html(n, "meta") && d.attr(n, "name").is_some_and(|v| v.eq_ignore_ascii_case("color-scheme"))
}

/// Whether an element says something about the whole page: its styles, title, base address or refreshing.
pub(crate) fn told_by(d: &Document, n: NodeId) -> bool {
    ["style", "link", "title", "base", "meta"].iter().any(|t| d.is_html(n, t))
}

// --- Wstawianie i usuwanie ---

type Bad = (&'static str, &'static str);

/// Sprawdza wstawienie `node` do `parent` przed `before`. `replaced` to dziecko, które zaraz zniknie.
fn check(d: &Document, parent: NodeId, node: NodeId, before: Option<NodeId>, replaced: Option<NodeId>) -> Result<(), Bad> {
    let hierarchy = |m| Err(("HierarchyRequestError", m));
    if !matches!(d.data(parent), NodeData::Document | NodeData::Fragment | NodeData::Element { .. }) {
        return hierarchy("This node type does not support this method.");
    }
    // Only what has something inside can hold the parent. The way to the top is long in a deep tree.
    let holds = d.first_child(node).is_some() || d.shadow(node).is_some() || d.contents(node).is_some();
    if node == parent || holds && std::iter::successors(Some(parent), |&n| d.parent(n).or_else(|| d.host(n)).or_else(|| d.template_of(n))).any(|n| n == node) {
        return hierarchy("The new child element contains the parent.");
    }
    if before.or(replaced).is_some_and(|b| d.parent(b) != Some(parent)) {
        return Err(("NotFoundError", "The node before which the new node is to be inserted is not a child of this node."));
    }
    let data = d.data(node);
    if data == NodeData::Document || data == NodeData::Fragment && d.host(node).is_some() {
        return hierarchy("Nodes of this type may not be inserted inside this node.");
    }
    let document = d.data(parent) == NodeData::Document;
    if document && matches!(data, NodeData::Text(_)) || !document && matches!(data, NodeData::Doctype(_)) {
        return hierarchy("Nodes of this type may not be inserted inside this node.");
    }
    if document {
        let is_element = |n: NodeId| d.element_name(n).is_some();
        let is_doctype = |n: NodeId| matches!(d.data(n), NodeData::Doctype(_));
        let others = || d.children(parent).filter(|&c| Some(c) != replaced);
        // Miejsce, od którego zaczynają się następne dzieci.
        let at = before.or_else(|| replaced.and_then(|r| d.next(r)));
        let after = || std::iter::successors(at, |&n| d.next(n)).filter(|&n| Some(n) != replaced);
        let elements = if data == NodeData::Fragment { d.children(node).filter(|&c| is_element(c)).count() } else { is_element(node) as usize };
        if elements > 1 || data == NodeData::Fragment && d.children(node).any(|c| matches!(d.data(c), NodeData::Text(_))) {
            return hierarchy("Only one element on document allowed.");
        }
        if elements == 1 && (others().any(is_element) || after().any(is_doctype)) {
            return hierarchy("Only one element on document allowed.");
        }
        if is_doctype(node) {
            let before_at = d.children(parent).take_while(|&c| Some(c) != at).filter(|&c| Some(c) != replaced);
            if others().any(is_doctype) || before_at.into_iter().any(is_element) {
                return hierarchy("Only one doctype on document allowed.");
            }
        }
    }
    Ok(())
}

pub(crate) fn full(vm: &mut Vm) -> R<()> {
    if world(vm).doc(Document::is_full) { Err(vm.range_error("The document is too large.")) } else { Ok(()) }
}

pub(crate) fn insert(vm: &mut Vm, parent: NodeId, node: NodeId, before: Option<NodeId>) -> R<()> {
    let w = world(vm);
    if let Err((name, msg)) = w.doc(|d| check(d, parent, node, before, None)) {
        return Err(dom_err(vm, name, msg));
    }
    let before = if before == Some(node) { w.doc(|d| d.next(node)) } else { before };
    put(vm, parent, node, before, &[])
}

/// Samo sprawdzenie, czy `node` może zostać jedynym dzieckiem.
pub(crate) fn check_only(vm: &mut Vm, parent: NodeId, node: NodeId) -> R<()> {
    match world(vm).doc(|d| check(d, parent, node, None, d.first_child(parent))) {
        Err((name, msg)) => Err(dom_err(vm, name, msg)),
        Ok(()) => Ok(()),
    }
}

/// Zamienia dziecko na inny węzeł jednym zapisem dla obserwatorów.
pub(crate) fn replace(vm: &mut Vm, parent: NodeId, node: NodeId, old: NodeId) -> R<()> {
    let w = world(vm);
    if let Err((name, msg)) = w.doc(|d| check(d, parent, node, None, Some(old))) {
        return Err(dom_err(vm, name, msg));
    }
    let next = w.doc(|d| d.next(old));
    let before = if next == Some(node) { w.doc(|d| d.next(node)) } else { next };
    if node == old {
        return put(vm, parent, node, before, &[]);
    }
    if w.doc(|d| d.parent(node).is_some()) {
        take(vm, node, true)?;
    }
    take(vm, old, false)?;
    put(vm, parent, node, before, &[old])
}

/// Zamienia wszystkie dzieci na `node`.
pub(crate) fn replace_all(vm: &mut Vm, parent: NodeId, node: Option<NodeId>) -> R<()> {
    let w = world(vm);
    let old: Vec<NodeId> = w.doc(|d| d.children(parent).collect());
    for &n in &old {
        take(vm, n, false)?;
    }
    match node {
        Some(n) => put(vm, parent, n, None, &old),
        None => {
            if !old.is_empty() {
                record(vm, parent, What::Child { added: &[], removed: &old, prev: None, next: None })?;
            }
            flush(vm)
        }
    }
}

/// Wstawia bez sprawdzania. `removed` to dzieci usunięte w tym samym kroku.
fn put(vm: &mut Vm, parent: NodeId, node: NodeId, before: Option<NodeId>, removed: &[NodeId]) -> R<()> {
    let w = world(vm);
    let fragment = w.doc(|d| d.data(node) == NodeData::Fragment);
    let list: Vec<NodeId> = if fragment { w.doc(|d| d.children(node).collect()) } else { vec![node] };
    if list.is_empty() {
        if !removed.is_empty() {
            record(vm, parent, What::Child { added: &[], removed, prev: None, next: before })?;
        }
        return flush(vm);
    }
    if fragment {
        record(vm, node, What::Child { added: &[], removed: &list, prev: None, next: None })?;
    } else if w.doc(|d| d.parent(node).is_some()) {
        take(vm, node, true)?;
    }
    let (from, to) = if w.owners.borrow().is_empty() { (NodeId::ROOT, NodeId::ROOT) } else { (w.owner(node), w.owner(parent)) };
    let prev = w.doc(|d| before.map_or(d.last_child(parent), |b| d.prev(b)));
    w.edit(|d| list.iter().for_each(|&n| d.insert_before(parent, n, before)));
    if w.live.get() {
        let at = index(vm, list[0]);
        shift(vm, "insert", &[parent], &[at, list.len()])?;
    }
    if from != to {
        let mut owners = w.owners.borrow_mut();
        owners.retain(|n, _| !list.contains(n));
        if fragment {
            owners.insert(node, to);
        }
        drop(owners);
        for &n in &list {
            adopted(vm, n, from, to);
        }
    }
    record(vm, parent, What::Child { added: &list, removed, prev, next: before })?;
    let connected = w.doc(|d| d.is_connected(parent));
    if connected {
        list.iter().for_each(|&n| w.changed(Change::Child { parent, node: n }));
    }
    if connected {
        joined(vm, &list)?;
    }
    if w.doc(|d| d.is_html(parent, "style")) {
        w.changed(Change::Sheets);
    }
    if w.doc(|d| d.is_html(parent, "script") && d.is_connected(parent)) {
        scripts::prepare(vm, parent)?;
    }
    flush(vm)
}

fn adopted(vm: &Vm, n: NodeId, from: NodeId, to: NodeId) {
    let w = world(vm);
    let nodes: Vec<NodeId> = w.doc(|d| std::iter::once(n).chain(d.all_descendants(n)).collect());
    let mut r = w.reactions.borrow_mut();
    for n in nodes {
        if r.custom.contains_key(&n) {
            r.queue.push_back((n, Reaction::Adopted(from, to)));
        }
    }
}

/// Skutki dołączenia węzłów do dokumentu strony.
fn joined(vm: &mut Vm, list: &[NodeId]) -> R<()> {
    let w = world(vm);
    let custom = !w.reactions.borrow().defs.is_empty();
    let mut special = Vec::new();
    let mut hosts = Vec::new();
    let mut films = Vec::new();
    let mut elements = Vec::new();
    w.doc(|d| {
        for &root in list {
            for n in std::iter::once(root).chain(d.all_descendants(root)) {
                if d.element_name(n).is_none() {
                    continue;
                }
                if notable(d, n) {
                    special.push(n);
                }
                if frames::is_host(d, n) {
                    hosts.push(n);
                }
                films.extend(media::film_of(d, n));
                if custom {
                    elements.push(n);
                }
            }
        }
    });
    for n in elements {
        let known = w.reactions.borrow().custom.contains_key(&n);
        if known {
            w.reactions.borrow_mut().queue.push_back((n, Reaction::Connected));
        } else if let Some(i) = definition(vm, n) {
            w.reactions.borrow_mut().queue.push_back((n, Reaction::Upgrade(i)));
        }
    }
    flush(vm)?;
    if special.iter().any(|&n| w.doc(|d| d.tag(n) != Some("script"))) {
        w.changed(Change::Sheets);
    }
    for n in special {
        if w.doc(|d| d.tag(n) == Some("script") && d.is_connected(n)) {
            scripts::prepare(vm, n)?;
        }
    }
    films.into_iter().for_each(|n| media::found(&w, n));
    for n in hosts {
        // Zdarzenie poprzedniej ramki mogło wyjąć następną.
        if w.doc(|d| d.is_connected(n)) {
            frames::embed(vm, n, None)?;
        }
    }
    Ok(())
}

/// Węzły, które do dokumentu dodał parser: zapisy dla obserwatorów i własne elementy.
pub(crate) fn parsed(vm: &mut Vm, nodes: Vec<NodeId>) -> R<()> {
    let w = world(vm);
    let watched = !w.observers.borrow().list.is_empty();
    let custom = !w.reactions.borrow().defs.is_empty();
    let hosts: Vec<NodeId> = w.doc(|d| nodes.iter().copied().filter(|&n| frames::is_host(d, n) && d.is_connected(n)).collect());
    for n in hosts {
        frames::embed(vm, n, None)?;
    }
    let films: Vec<NodeId> = w.doc(|d| nodes.iter().filter_map(|&n| media::film_of(d, n)).filter(|&n| d.is_connected(n)).collect());
    films.into_iter().for_each(|n| media::found(&w, n));
    if !watched && !custom {
        return Ok(());
    }
    for n in nodes {
        let Some(parent) = w.doc(|d| d.parent(n).filter(|&p| d.is_connected(p))) else { continue };
        if watched {
            let (prev, next) = w.doc(|d| (d.prev(n), d.next(n)));
            record(vm, parent, What::Child { added: &[n], removed: &[], prev, next })?;
        }
        if custom && let Some(i) = definition(vm, n) {
            w.reactions.borrow_mut().queue.push_back((n, Reaction::Upgrade(i)));
        }
    }
    flush(vm)
}

pub(crate) fn remove(vm: &mut Vm, n: NodeId) -> R<()> {
    take(vm, n, true)?;
    flush(vm)
}

fn take(vm: &mut Vm, n: NodeId, tell: bool) -> R<()> {
    let w = world(vm);
    let Some((parent, prev, next, connected)) = w.doc(|d| Some((d.parent(n)?, d.prev(n), d.next(n), d.is_connected(n)))) else { return Ok(()) };
    if !w.owners.borrow().is_empty() || w.doc(|d| top(d, n) != NodeId::ROOT) {
        let o = w.owner(n);
        if o != NodeId::ROOT {
            w.owners.borrow_mut().insert(n, o);
        }
    }
    if w.live.get() {
        let at = index(vm, n);
        shift(vm, "remove", &[n, parent], &[at])?;
    }
    outlive(vm, n, parent);
    w.edit(|d| d.detach(n));
    if tell {
        record(vm, parent, What::Child { added: &[], removed: &[n], prev, next })?;
    }
    if !connected {
        return Ok(());
    }
    w.changed(Change::Child { parent, node: n });
    let sheets = w.doc(|d| std::iter::once(n).chain(d.all_descendants(n)).any(|n| notable(d, n) && d.tag(n) != Some("script")));
    if sheets || w.doc(|d| d.is_html(parent, "style")) {
        w.changed(Change::Sheets);
    }
    if w.framed.get() {
        let hosts: Vec<NodeId> = w.doc(|d| std::iter::once(n).chain(d.all_descendants(n)).filter(|&n| frames::is_host(d, n)).collect());
        hosts.into_iter().for_each(|n| w.host.borrow_mut().unembed(n));
    }
    if w.films.get() {
        media::left(&w, n);
    }
    let gone = |f: Option<NodeId>| f.is_some_and(|f| !w.doc(|d| d.is_connected(f)));
    let focus = w.host.borrow().focus();
    if gone(focus) {
        w.host.borrow_mut().set_focus(None);
        // Usunięcie elementu nie zgłasza utraty fokusu, tak jak w Chrome.
        let rest = w.host.borrow_mut().notes();
        w.later.borrow_mut().extend(rest.into_iter().filter(|n| !matches!(n, Note::Focus { .. })));
    }
    if !w.reactions.borrow().custom.is_empty() {
        let nodes: Vec<NodeId> = w.doc(|d| std::iter::once(n).chain(d.all_descendants(n)).collect());
        let mut r = w.reactions.borrow_mut();
        for n in nodes {
            if r.custom.contains_key(&n) {
                r.queue.push_back((n, Reaction::Disconnected));
            }
        }
    }
    Ok(())
}

// --- Atrybuty i tekst ---

/// Ustawia albo usuwa (`None`) atrybut.
pub(crate) fn set_attr(vm: &mut Vm, n: NodeId, name: &str, value: Option<&str>) -> R<()> {
    set_attr_full(vm, n, None, name, None, value)
}

pub(crate) fn set_attr_full(vm: &mut Vm, n: NodeId, ns: Option<&str>, name: &str, prefix: Option<usize>, value: Option<&str>) -> R<()> {
    let w = world(vm);
    let old = w.doc(|d| d.attr(n, name).map(str::to_owned));
    if value.is_none() && old.is_none() {
        return Ok(());
    }
    if value.is_some() {
        full(vm)?;
    }
    // Przestrzeń i nazwa lokalna atrybutu, póki jest na miejscu.
    let watched = !w.observers.borrow().list.is_empty();
    let split = || w.doc(|d| d.attrs(n).find(|a| d.names.str(a.0) == name).map(|(k, _)| d.attr_parts(n, k)).map(|(ns, _, local)| (ns.map(str::to_owned), local.to_owned())));
    let parts = if watched { split() } else { None };
    w.edit(|d| match value {
        Some(v) if ns.is_some() => d.set_attr_ns(n, ns, name, prefix, v),
        Some(v) => d.set_attr(n, name, v),
        None => d.remove_attr(n, name),
    });
    if watched {
        let (ns, local) = parts.or_else(split).unwrap_or((None, name.to_owned()));
        record(vm, n, What::Attr { name: &local, ns: ns.as_deref(), old: old.as_deref() })?;
    }
    react_attr(vm, n, name, old.as_deref(), value);
    if let Some(kind) = name.strip_prefix("on") {
        events::attr_changed(vm, n, kind);
    }
    let same = old.as_deref() == value;
    let (page, tag) = w.doc(|d| (!same && d.is_connected(n), if d.ns(n) == Some(Ns::Html) { d.tag(n).unwrap_or_default().to_owned() } else { String::new() }));
    if page {
        w.changed(Change::Attr { node: n, name, old: old.as_deref() });
    }
    match (&*tag, name) {
        ("link", "href" | "rel" | "media" | "disabled" | "type") | ("style", "media" | "type") | ("base", "href") if page => w.changed(Change::Sheets),
        ("meta", "name" | "content") if page && (name == "name" || w.doc(|d| colours(d, n))) => w.changed(Change::Sheets),
        ("script", "src") if value.is_some() && w.doc(|d| d.is_connected(n)) => scripts::prepare(vm, n)?,
        ("iframe" | "frame", "src" | "srcdoc" | "name" | "sandbox" | "loading" | "scrolling") | ("object", "data" | "type" | "name") | ("embed", "src" | "type" | "name") if w.doc(|d| d.is_connected(n)) => frames::embed(vm, n, Some(name))?,
        ("canvas", "width" | "height") => crate::canvas::resized(vm, n),
        ("video" | "audio", "src") if value.is_some() => media::ask(&w, n, crate::Play::Load),
        ("source", "src") if value.is_some() => w.doc(|d| media::film_of(d, n)).into_iter().for_each(|n| media::found(&w, n)),
        ("img", "src" | "srcset" | "sizes" | "crossorigin") => scripts::image_changed(vm, n),
        _ => {}
    }
    flush(vm)
}

pub(crate) fn set_text(vm: &mut Vm, n: NodeId, s: &str) -> R<()> {
    let w = world(vm);
    full(vm)?;
    let old = w.doc(|d| d.text(n).unwrap_or_default().to_owned());
    w.edit(|d| d.set_text(n, s));
    record(vm, n, What::Text { old: &old })?;
    let (page, parent) = w.doc(|d| (d.is_connected(n), d.parent(n)));
    if page && old != s {
        w.changed(Change::Text(n));
        if parent.is_some_and(|p| w.doc(|d| d.is_html(p, "style") || d.is_html(p, "title"))) {
            w.changed(Change::Sheets);
        }
    }
    Ok(())
}

/// Zamienia argumenty `append(...nodes)` na jeden węzeł: napisy stają się tekstem, a kilka węzłów fragmentem.
pub(crate) fn gather(vm: &mut Vm, a: &Args, owner: NodeId) -> R<Option<NodeId>> {
    let w = world(vm);
    let mut nodes = Vec::new();
    for v in a.rest(vm, 0) {
        nodes.push(match frames::take_in(vm, v)? {
            Some(n) => n,
            None => {
                let s = vm.to_text(v)?;
                let n = w.edit(|d| d.create_text(&s));
                own(vm, n, owner);
                n
            }
        });
    }
    if nodes.len() <= 1 {
        return Ok(nodes.pop());
    }
    let f = w.edit(Document::create_fragment);
    own(vm, f, owner);
    // Obiekt fragmentu trzyma go przy życiu do końca operacji.
    wrap(vm, f);
    for n in nodes {
        insert(vm, f, n, None)?;
    }
    Ok(Some(f))
}

/// Przypisuje świeży węzeł do dokumentu innego niż dokument strony.
pub(crate) fn own(vm: &Vm, n: NodeId, document: NodeId) {
    if document != NodeId::ROOT {
        world(vm).owners.borrow_mut().insert(n, document);
    }
}
