//! Stan strony widziany przez funkcje natywne: dokument, obiekty węzłów, interfejsy i wspólne klucze.

use crate::{
    Agent,
    host::{Change, Note, Shared},
    iface,
    locks::Holder,
    messages::{self, Inbox},
    mutate::{Observers, Reactions},
    scripts::Scripts,
    timers::Timers,
    worker::{Inside, Outside},
};
use rf_dom::{Document, FastMap, NodeData, NodeId, Ns};
use rf_js::{Args, Embedder, HostClass, JsResult, Marker, ObjId, PropKey, RealmId, Throw, Value, Vm};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, HashSet},
    rc::{Rc, Weak},
    sync::{Arc, mpsc::Sender},
    time::Instant,
};

pub(crate) type R<T = Value> = JsResult<T>;
/// Something for the background thread of a page.
pub(crate) type Job = Box<dyn FnOnce() + Send>;

/// Rodzaje obiektów `Kind::Foreign`, które oznaczają węzeł DOM. `NAMED` ma też dostęp przez nazwę lub indeks.
const NODE: u32 = 1;
const NAMED: u32 = 2;

/// Formularz jest zwykłym obiektem gospodarza, bo nazwy jego pól przesłaniają nawet metody.
pub(crate) struct Form;

impl HostClass for Form {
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
    fn get(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> R<Option<Value>> {
        let Some(n) = as_node(vm, this.into()).filter(|_| !vm.is_symbol(key)) else { return Ok(None) };
        Ok(crate::html::form_named(vm, n, key))
    }
}

/// Klucze używane przy każdym zadaniu. Szukamy ich raz.
pub(crate) struct Keys {
    pub listeners: PropKey,
    pub nodes: PropKey,
    pub style: PropKey,
    /// The timer that ends the scrolling of an object.
    pub scrolled: PropKey,
    pub parts: PropKey,
    /// Where an event goes from an object that is not a node.
    pub outside: PropKey,
    pub iterator: PropKey,
    pub length: PropKey,
    pub handle_event: PropKey,
    pub prototype: PropKey,
    /// Fields of a `MutationRecord`, see [`crate::mutate::RECORD`].
    pub record: [PropKey; 9],
}

/// Zachowania obiektów gospodarza. Wspólne dla wszystkich obiektów rodzaju.
pub(crate) struct Classes {
    pub listeners: Rc<crate::events::Listeners>,
    pub event: Rc<crate::events::Event>,
    pub nodes: Rc<crate::lists::Items>,
    pub items: Rc<crate::lists::Items>,
    pub tokens: Rc<crate::lists::Tokens>,
    pub attrs: Rc<crate::element::AttrMap>,
    pub dataset: Rc<crate::html::Dataset>,
    pub style: Rc<crate::style::Decls>,
    pub form: Rc<Form>,
    pub canvas: Rc<crate::canvas::Class>,
}

impl Default for Classes {
    fn default() -> Classes {
        Classes {
            listeners: Rc::new(crate::events::Listeners),
            event: Rc::new(crate::events::Event),
            nodes: Rc::new(crate::lists::Items { named: false }),
            items: Rc::new(crate::lists::Items { named: true }),
            tokens: Rc::new(crate::lists::Tokens),
            attrs: Rc::new(crate::element::AttrMap),
            dataset: Rc::new(crate::html::Dataset),
            style: Rc::new(crate::style::Decls),
            form: Rc::new(Form),
            canvas: Rc::new(crate::canvas::Class),
        }
    }
}

pub struct World {
    pub(crate) host: Shared,
    pub(crate) agent: Weak<Agent>,
    pub(crate) realm: RealmId,
    /// Skrypty wyłączono albo strony nie ma już na ekranie.
    pub(crate) dead: Cell<bool>,
    /// Ile miejsc w dokumencie było po ostatnim sprzątaniu.
    pub(crate) swept: Cell<usize>,
    /// How many collections had finished when we began to wait for the next one, to free nodes.
    pub(crate) asked: Cell<Option<u32>>,
    /// Czy strona ma lub miała ramki, więc zmiany drzewa mogą ich dotyczyć.
    pub(crate) framed: Cell<bool>,
    /// Whether there has been any film, or an element on the whole screen.
    pub(crate) films: Cell<bool>,
    /// A film has a new picture that `requestVideoFrameCallback` waits for.
    pub(crate) pictures: Cell<bool>,
    /// Open objects `BroadcastChannel` by their numbers.
    pub(crate) channels: RefCell<Vec<(u32, ObjId)>>,
    /// Locks held here or waited for, since the first one.
    pub(crate) locks: RefCell<Option<Holder>>,
    /// Mail from other threads, once something can send it.
    inbox: OnceCell<Arc<Inbox>>,
    /// The thread for long calculations, once there has been one.
    pub(crate) bench: OnceCell<Sender<Job>>,
    /// What only a worker has.
    pub(crate) worker: OnceCell<Inside>,
    /// Workers started here, by the numbers of their ports.
    pub(crate) workers: RefCell<HashMap<u32, Outside>>,
    /// Shared workers that run at least as long as this page.
    pub(crate) shared: RefCell<Vec<Arc<Outside>>>,
    /// Addresses of scripts from other servers that the page may not read. Their errors say nothing.
    pub(crate) muted: RefCell<HashSet<String>>,
    /// Obiekt JS każdego węzła, który go ma. Numer węzła jest indeksem.
    wrappers: RefCell<Vec<ObjId>>,
    /// Konstruktory i prototypy już utworzonych interfejsów, w kolejności `iface::table`.
    pub(crate) ifaces: RefCell<Vec<Option<(ObjId, ObjId)>>>,
    /// Interfejs dla nazwy znacznika.
    tags: RefCell<FastMap<(Ns, rf_dom::Name), usize>>,
    /// Klasy i funkcje z plików JS oraz obiekty, których strona nie może podmienić.
    /// Selektory, o które skrypty już pytały.
    pub(crate) selectors: RefCell<HashMap<Box<str>, Rc<Vec<rf_css::selector::Selector>>>>,
    pub(crate) exports: RefCell<HashMap<String, Value>>,
    pub(crate) keys: Keys,
    pub(crate) scripts: RefCell<Scripts>,
    pub(crate) tables: RefCell<crate::tables::Tables>,
    pub(crate) timers: RefCell<Timers>,
    pub(crate) observers: RefCell<Observers>,
    pub(crate) reactions: RefCell<Reactions>,
    pub(crate) classes: Classes,
    /// Czy zdarzenie rozsyła przeglądarka, a nie skrypt.
    pub(crate) outer: Rc<Cell<bool>>,
    /// Typy zdarzeń, na które ktokolwiek czeka. Bez nich zdarzenia myszy nic nie kosztują.
    pub(crate) awaited: RefCell<HashSet<PropKey>>,
    pub(crate) event: Cell<Value>,
    pub(crate) start: Instant,
    pub(crate) wall: f64,
    /// Otwarte cienie: `closed` nie są widoczne przez `shadowRoot`.
    pub(crate) closed: RefCell<HashSet<NodeId>>,
    /// Dokumenty z `createHTMLDocument` i węzły, które do nich należą, choć nie mają rodzica.
    pub(crate) owners: RefCell<FastMap<NodeId, NodeId>>,
    pub(crate) xml: RefCell<HashSet<NodeId>>,
    pub(crate) ready: Cell<&'static str>,
    pub(crate) console: bool,
    /// Komunikaty dla testów i konsoli.
    pub(crate) log: RefCell<Vec<String>>,
    /// Czy trwa zgłaszanie błędu, żeby błąd w `onerror` nie zapętlił się.
    pub(crate) reporting: Cell<bool>,
    /// Zastępcze wartości cech tylko do odczytu, np. `document.title` bez elementu.
    pub(crate) next_id: Cell<u64>,
    /// Ile skryptów przerwano za długie działanie.
    pub(crate) strikes: Cell<u32>,
    /// Żądania w drodze.
    pub(crate) waiting: RefCell<HashMap<u64, crate::net::Waiting>>,
    /// Pliki, które skrypt już widział i może czytać, według numeru.
    pub(crate) files: RefCell<HashMap<u64, rf_dom::Picked>>,
    /// Elementy w trakcie klikania i formularze w trakcie wysyłania, żeby się nie zapętliły.
    pub(crate) clicking: RefCell<HashSet<NodeId>>,
    /// Czy jest co obserwować i czy od ostatniego razu układ się zmienił.
    pub(crate) watching: Cell<bool>,
    pub(crate) look: Cell<bool>,
    /// Zdarzenia Web Animations czekają na klatkę.
    pub(crate) moving: Cell<bool>,
    /// Arkusze zmienione przez CSSOM czekają na złożenie.
    pub(crate) unsaved: Cell<bool>,
    /// Grows with every change of the document and every task. As long as it's the same, so is what was found in the document.
    pub(crate) version: Cell<u32>,
    pub(crate) resized: Cell<bool>,
    /// Właściwości okna, które już powstały.
    pub(crate) made: RefCell<HashSet<PropKey>>,
    /// Czy strona ma zakresy lub iteratory, które trzeba przesuwać po zmianach drzewa.
    pub(crate) live: Cell<bool>,
    /// Zdarzenia strony, które poczekają na koniec zadania.
    pub(crate) later: RefCell<Vec<Note>>,
    /// When the page reached each `Stage`, in its own time. 0 for those still ahead.
    pub(crate) stages: Cell<[f64; 7]>,
}

/// Moments in the life of a page which `performance` tells about, in the order `window.js` reads them.
#[derive(Clone, Copy)]
pub(crate) enum Stage {
    Interactive,
    ContentStart,
    ContentEnd,
    Complete,
    LoadStart,
    LoadEnd,
    Painted,
}

impl Drop for World {
    /// Other tabs must not go on writing to a page that left with its whole engine.
    fn drop(&mut self) {
        if let Some(i) = self.inbox.get() {
            crate::messages::close_box(i);
        }
    }
}

impl World {
    pub(crate) fn new(vm: &mut Vm, host: Shared, agent: &Rc<Agent>, realm: RealmId) -> World {
        let keys = Keys {
            listeners: vm.private_key("listeners"),
            nodes: vm.private_key("nodes"),
            style: vm.private_key("style"),
            scrolled: vm.private_key("scrolled"),
            parts: vm.private_key("parts"),
            outside: vm.private_key("outside"),
            iterator: vm.well_known("iterator"),
            length: vm.key("length"),
            handle_event: vm.key("handleEvent"),
            prototype: vm.key("prototype"),
            record: crate::mutate::RECORD.map(|n| crate::window::attribute(vm, n)),
        };
        World {
            host,
            agent: Rc::downgrade(agent),
            realm,
            dead: Cell::new(false),
            swept: Cell::new(0),
            asked: Cell::new(None),
            framed: Cell::new(false),
            films: Cell::new(false),
            pictures: Cell::new(false),
            channels: RefCell::default(),
            locks: RefCell::default(),
            inbox: OnceCell::new(),
            worker: OnceCell::new(),
            workers: RefCell::default(),
            shared: RefCell::default(),
            muted: RefCell::default(),
            wrappers: RefCell::default(),
            ifaces: RefCell::default(),
            tags: RefCell::default(),
            selectors: RefCell::default(),
            live: Cell::default(),
            exports: RefCell::default(),
            keys,
            scripts: RefCell::default(),
            tables: RefCell::default(),
            timers: RefCell::default(),
            observers: RefCell::default(),
            reactions: RefCell::default(),
            classes: Classes::default(),
            outer: agent.outer.clone(),
            awaited: RefCell::default(),
            event: Cell::new(Value::UNDEFINED),
            start: Instant::now(),
            wall: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0),
            closed: RefCell::default(),
            owners: RefCell::default(),
            xml: RefCell::default(),
            ready: Cell::new("loading"),
            console: agent.console,
            log: RefCell::default(),
            reporting: Cell::new(false),
            next_id: Cell::new(0),
            strikes: Cell::new(0),
            waiting: RefCell::default(),
            bench: OnceCell::new(),
            files: RefCell::default(),
            clicking: RefCell::default(),
            watching: Cell::new(false),
            look: Cell::new(false),
            moving: Cell::new(false),
            unsaved: Cell::new(false),
            version: Cell::new(0),
            resized: Cell::new(false),
            made: RefCell::default(),
            later: RefCell::default(),
            stages: Cell::default(),
        }
    }

    /// Where other threads leave mail for this page.
    pub(crate) fn inbox(&self) -> Arc<Inbox> {
        self.inbox.get_or_init(|| Inbox::new(self.host.borrow().waker())).clone()
    }
    /// A worker brings an inbox of its own.
    pub(crate) fn receive_in(&self, i: Arc<Inbox>) {
        _ = self.inbox.set(i);
    }
    /// The inbox, when anybody has asked for it.
    pub(crate) fn mail(&self) -> Option<&Arc<Inbox>> {
        self.inbox.get()
    }

    /// Czy strona nadal jest na ekranie.
    pub(crate) fn active(&self) -> bool {
        !self.detached()
    }
    pub(crate) fn detached(&self) -> bool {
        self.host.try_borrow().is_ok_and(|h| h.frame().is_none())
    }

    pub(crate) fn doc<T>(&self, f: impl FnOnce(&Document) -> T) -> T {
        f(self.host.borrow().doc())
    }

    pub(crate) fn edit<T>(&self, f: impl FnOnce(&mut Document) -> T) -> T {
        self.version.update(|v| v.wrapping_add(1));
        f(self.host.borrow_mut().doc_mut())
    }

    pub(crate) fn changed(&self, c: Change) {
        self.host.borrow_mut().changed(c);
    }

    /// Milisekundy od początku strony. Rozdzielczość 0,1 ms utrudnia ataki oparte na pomiarze czasu.
    pub(crate) fn now(&self) -> f64 {
        (self.start.elapsed().as_secs_f64() * 10_000.0).floor() / 10.0
    }

    pub(crate) fn reach(&self, s: Stage) {
        let mut all = self.stages.get();
        all[s as usize] = self.now().max(0.1);
        self.stages.set(all);
    }

    pub(crate) fn new_id(&self) -> u64 {
        self.next_id.set(self.next_id.get() + 1);
        self.next_id.get()
    }

    /// Remembers whether errors of the script at this address are kept from the page.
    pub(crate) fn mute(&self, address: String, on: bool) {
        let mut all = self.muted.borrow_mut();
        if on { all.insert(address) } else { all.remove(&address) };
    }
    pub(crate) fn is_muted(&self, address: &str) -> bool {
        self.muted.borrow().contains(address)
    }

    /// Komunikat konsoli.
    pub(crate) fn print(&self, level: &str, text: &str) {
        if self.console {
            eprintln!("[{level}] {text}");
        }
        let mut log = self.log.borrow_mut();
        // Strona, która pisze bez końca, nie może zająć całej pamięci.
        if log.len() < 1000 {
            log.push(format!("[{level}] {text}"));
        }
    }

    /// Istniejący obiekt węzła.
    pub(crate) fn wrapper(&self, n: NodeId) -> Option<ObjId> {
        self.wrappers.borrow().get(n.index()).copied().and_then(ObjId::some)
    }

    /// Odbiera węzłowi obiekt, który przechodzi na inną stronę.
    pub(crate) fn unlink(&self, n: NodeId) -> Option<ObjId> {
        let mut w = self.wrappers.borrow_mut();
        std::mem::replace(w.get_mut(n.index())?, ObjId::NONE).some()
    }
    pub(crate) fn link(&self, n: NodeId, o: ObjId) {
        let mut w = self.wrappers.borrow_mut();
        if w.len() <= n.index() {
            w.resize(n.index() + 1, ObjId::NONE);
        }
        w[n.index()] = o;
    }

    /// Dokument, do którego należy węzeł.
    pub(crate) fn owner(&self, n: NodeId) -> NodeId {
        self.doc(|d| self.owner_in(d, n))
    }

    pub(crate) fn owner_in(&self, d: &Document, n: NodeId) -> NodeId {
        let mut root = top(d, n);
        if let NodeData::Document = d.data(root) {
            return root;
        }
        let owners = self.owners.borrow();
        if owners.is_empty() {
            return NodeId::ROOT;
        }
        loop {
            match owners.get(&root) {
                Some(&o) if o != root => root = o,
                _ => return if let NodeData::Document = d.data(root) { root } else { NodeId::ROOT },
            }
        }
    }

    /// Węzły, których nie wolno zwolnić, choć nie ma ich w dokumencie.
    pub(crate) fn pins(&self) -> Vec<NodeId> {
        let wrapped = self.wrappers.borrow();
        let mut out: Vec<NodeId> = wrapped.iter().enumerate().filter(|w| !w.1.is_none()).filter_map(|(i, _)| NodeId::from_raw(i as u32 + 1)).collect();
        out.extend(self.scripts.borrow().nodes());
        out.extend(self.reactions.borrow().nodes());
        out
    }

    /// Zapomina o zwolnionych węzłach, zanim ich numery dostaną nowe.
    pub(crate) fn forget(&self) {
        let live = &self.doc(Document::alive);
        self.closed.borrow_mut().retain(live);
        self.owners.borrow_mut().retain(|n, o| live(n) && live(o));
        self.xml.borrow_mut().retain(live);
        let mut s = self.scripts.borrow_mut();
        s.started.retain(live);
        s.parsed.retain(live);
        s.ordered_flag.retain(live);
        self.reactions.borrow_mut().forget(live);
        self.observers.borrow_mut().list.retain(|o| live(&o.node));
    }
}

/// The parent in the whole composed tree: a shadow leads to its host, and the content of a template to the template.
fn above(d: &Document, n: NodeId) -> Option<NodeId> {
    d.parent(n).or_else(|| d.host(n)).or_else(|| d.template_of(n))
}

/// The root of the whole composed tree.
pub(crate) fn top(d: &Document, n: NodeId) -> NodeId {
    std::iter::successors(Some(n), |&n| above(d, n)).last().unwrap()
}

impl Embedder for World {
    fn trace(&self, m: &mut Marker) {
        for (c, p) in self.ifaces.borrow().iter().flatten() {
            m.obj(*c);
            m.obj(*p);
        }
        self.exports.borrow().values().for_each(|&v| m.value(v));
        self.timers.borrow().values().into_iter().for_each(|v| m.value(v));
        self.waiting.borrow().values().filter_map(|x| x.value()).for_each(|v| m.value(v));
        self.observers.borrow().values().into_iter().for_each(|v| m.value(v));
        self.reactions.borrow().values().into_iter().for_each(|v| m.value(v));
        m.value(self.event.get());
        self.channels.borrow().iter().for_each(|c| m.obj(c.1));
        self.locks.borrow().iter().for_each(|h| h.trace(|o| m.obj(o)));
        if let Some(agent) = self.agent.upgrade() {
            agent.ports.borrow().values().filter(|p| std::ptr::eq(p.world.as_ptr(), self) && messages::expects(&agent, p)).for_each(|p| m.obj(p.object));
        }
        // The other `keys` live anyway: as names of the engine or as pinned symbols.
        self.awaited.borrow().iter().chain(self.made.borrow().iter()).chain([&self.keys.handle_event]).for_each(|&k| m.key(k));

        // Objects of the nodes of one tree live together: from each of them a script can get to the others.
        let wrappers = self.wrappers.borrow();
        let Ok(host) = self.host.try_borrow() else {
            return wrappers.iter().for_each(|&o| m.obj(o));
        };
        let d = host.doc();
        let nodes = || wrappers.iter().enumerate().filter(|w| !w.1.is_none()).filter_map(|(i, &o)| Some((NodeId::from_raw(i as u32 + 1)?, o)));
        // The top of the tree of every node met on the way, so that a path is walked once and not for each of its nodes.
        let mut tops: Vec<Option<NodeId>> = Vec::new();
        let mut path = Vec::new();
        let mut top = |n: NodeId| {
            let mut at = n;
            let found = loop {
                let i = at.raw() as usize;
                if i >= tops.len() {
                    tops.resize(i + 1, None);
                }
                if let Some(t) = tops[i] {
                    break t;
                }
                path.push(i);
                match above(d, at) {
                    Some(p) => at = p,
                    None => break at,
                }
            };
            path.drain(..).for_each(|i| tops[i] = Some(found));
            found
        };
        let mut live: HashSet<NodeId> = HashSet::from([NodeId::ROOT]);
        let mut rest = Vec::new();
        for (n, o) in nodes() {
            match top(n) {
                NodeId::ROOT => m.obj(o),
                t if m.is_live(o.into()) => drop(live.insert(t)),
                t => rest.push((t, o)),
            }
        }
        rest.into_iter().filter(|(t, _)| live.contains(t)).for_each(|(_, o)| m.obj(o));
    }

    fn missing(&self, vm: &mut Vm, o: ObjId, key: PropKey) -> Option<Value> {
        let (NAMED, id) = vm.foreign(o.into())? else { return None };
        if vm.is_symbol(key) {
            return None;
        }
        let n = NodeId::from_raw(id)?;
        let found = match key.as_index() {
            Some(i) if n != NodeId::ROOT => self.doc(|d| d.options(n).nth(i as usize)),
            Some(_) => None,
            None if n == NodeId::ROOT => crate::document::named(self, &vm.key_text(key)),
            None => None,
        };
        found.map(|n| wrap(vm, n))
    }

    fn swept(&self, live: &dyn Fn(ObjId) -> bool) {
        let mut w = self.wrappers.borrow_mut();
        w.iter_mut().filter(|o| !o.is_none() && !live(**o)).for_each(|o| *o = ObjId::NONE);
        while w.last() == Some(&ObjId::NONE) {
            w.pop();
        }
        let Some(agent) = self.agent.upgrade() else { return };
        let gone: Vec<messages::Port> = agent.ports.borrow_mut().extract_if(|_, p| std::ptr::eq(p.world.as_ptr(), self) && !live(p.object)).map(|p| p.1).collect();
        drop(gone);
        self.workers.borrow_mut().retain(|n, _| agent.ports.borrow().contains_key(n));
    }
}

pub(crate) fn world(vm: &Vm) -> Rc<World> {
    vm.host()
}

/// Obiekt JS węzła. Ten sam węzeł to zawsze ten sam obiekt.
pub(crate) fn wrap(vm: &mut Vm, n: NodeId) -> Value {
    let w = world(vm);
    if let Some(o) = w.wrapper(n) {
        return o.into();
    }
    let i = w.interface_of(n);
    let (_, proto) = iface::get(vm, i);
    wrap_as(vm, n, proto)
}

pub(crate) fn wrap_as(vm: &mut Vm, n: NodeId, proto: ObjId) -> Value {
    let w = world(vm);
    let (form, named) = w.doc(|d| (d.is_html(n, "form"), n == NodeId::ROOT || d.is_html(n, "select")));
    let o = if form { vm.new_host_object(w.classes.form.clone(), proto, Box::new(n)) } else { vm.new_foreign(proto, if named { NAMED } else { NODE }, n.raw()) };
    w.link(n, o);
    o.into()
}

pub(crate) fn wrap_opt(vm: &mut Vm, n: Option<NodeId>) -> Value {
    n.map_or(Value::NULL, |n| wrap(vm, n))
}

pub(crate) fn wrap_all(vm: &mut Vm, nodes: impl IntoIterator<Item = NodeId>) -> ObjId {
    let items = nodes.into_iter().map(|n| wrap(vm, n)).collect();
    vm.array(items)
}

impl World {
    fn interface_of(&self, n: NodeId) -> usize {
        let key = self.doc(|d| match d.data(n) {
            NodeData::Element { ns, name, .. } => Ok((ns, name)),
            NodeData::Document => Err(if n == NodeId::ROOT || !self.xml.borrow().contains(&n) { "HTMLDocument" } else { "XMLDocument" }),
            NodeData::Doctype(_) => Err("DocumentType"),
            NodeData::Text(_) => Err(if self.xml.borrow().contains(&n) { "CDATASection" } else { "Text" }),
            NodeData::Comment(_) => Err("Comment"),
            NodeData::Pi(_) => Err("ProcessingInstruction"),
            NodeData::Fragment => Err(if d.host(n).is_some() { "ShadowRoot" } else { "DocumentFragment" }),
        });
        match key {
            Err(name) => iface::index(name),
            Ok(key) => *self.tags.borrow_mut().entry(key).or_insert_with(|| self.doc(|d| iface::for_tag(key.0, d.split_name(n).map_or("", |s| s.1)))),
        }
    }
}

pub(crate) fn as_node(vm: &Vm, v: Value) -> Option<NodeId> {
    match vm.foreign(v) {
        Some((NODE | NAMED, id)) => NodeId::from_raw(id),
        _ => vm.host_data::<NodeId>(v).copied(),
    }
}

fn wrong(vm: &mut Vm) -> Throw {
    vm.type_error("Illegal invocation")
}

/// Węzeł, na którym wywołano metodę.
pub(crate) fn this_node(vm: &mut Vm, a: &Args) -> R<NodeId> {
    match as_node(vm, a.this) {
        Some(n) => Ok(n),
        None => Err(wrong(vm)),
    }
}

/// Jak `this_node`, ale tylko dla elementów.
pub(crate) fn this_element(vm: &mut Vm, a: &Args) -> R<NodeId> {
    let n = this_node(vm, a)?;
    if world(vm).doc(|d| d.element_name(n).is_some()) { Ok(n) } else { Err(wrong(vm)) }
}

/// Argument, który musi być węzłem.
pub(crate) fn arg_node(vm: &mut Vm, a: &Args, i: usize, what: &str) -> R<NodeId> {
    let v = a.at(vm, i);
    match as_node(vm, v) {
        Some(n) => Ok(n),
        None => Err(vm.type_error(&format!("Failed to execute '{what}': parameter {} is not of type 'Node'.", i + 1))),
    }
}

/// Węzeł, który zaraz trafi do dokumentu bieżącej strony, także z innej strony.
pub(crate) fn arg_taken(vm: &mut Vm, a: &Args, i: usize, what: &str) -> R<NodeId> {
    let v = a.at(vm, i);
    match crate::frames::take_in(vm, v)? {
        Some(n) => Ok(n),
        None => arg_node(vm, a, i, what),
    }
}

/// Argument tekstowy. Brakujący jest błędem.
pub(crate) fn arg_text(vm: &mut Vm, a: &Args, i: usize, what: &str) -> R<String> {
    vm.need_args(a, i + 1, what)?;
    let v = a.at(vm, i);
    vm.to_text(v)
}

/// Argument tekstowy, w którym `null` oznacza brak.
pub(crate) fn arg_opt(vm: &mut Vm, a: &Args, i: usize) -> R<Option<String>> {
    let v = a.at(vm, i);
    if v.is_null() || v.is_undefined() { Ok(None) } else { vm.to_text(v).map(Some) }
}

/// Wyjątek `DOMException` o podanej nazwie.
pub(crate) fn dom_err(vm: &mut Vm, name: &str, msg: &str) -> Throw {
    let args = [vm.string(msg), vm.string(name)];
    match crate::chunks::export(vm, "DOMException").and_then(|c| vm.construct(c.as_obj().unwrap(), &args, c.as_obj().unwrap())) {
        Ok(o) => Throw::new(o.into()),
        Err(t) => t,
    }
}

/// Obiekt związany z innym, np. `classList` elementu. Powstaje przy pierwszym użyciu i zostaje ten sam.
pub(crate) fn part(vm: &mut Vm, owner: Value, name: &str, make: impl FnOnce(&mut Vm) -> R) -> R {
    let o = owner.as_obj().unwrap();
    let key = world(vm).keys.parts;
    let mut parts = vm.hidden(o, key);
    if parts.is_undefined() {
        parts = vm.object_with_proto(None).into();
        vm.set_hidden(o, key, parts);
    }
    let parts = parts.as_obj().unwrap();
    let k = vm.key(name);
    if vm.owns(parts, k) {
        return vm.get(parts, k);
    }
    let v = make(vm)?;
    vm.put_own(parts, k, v);
    Ok(v)
}

pub(crate) fn opt_text(vm: &mut Vm, s: Option<String>) -> Value {
    s.map_or(Value::NULL, |s| vm.string(s))
}
