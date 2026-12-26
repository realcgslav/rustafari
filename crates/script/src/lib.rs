//! Skrypty na stronie: łączy silnik JavaScript z dokumentem, zdarzeniami, układem i siecią.
//!
//! Środowisko ([`Runtime`]) powstaje przy pierwszym skrypcie strony i znika razem z nią. Skrypt działa w tym samym
//! wątku co układ, bo czyta i zmienia ten sam dokument; przed zawieszeniem chroni limit czasu jednego zadania.
//! Wszystko, czego nie policzy sam dokument, daje strona przez [`Host`].

mod canvas;
mod chunks;
mod document;
mod element;
mod events;
mod flow;
mod frames;
mod host;
mod html;
mod iface;
mod lists;
mod media;
mod locks;
mod messages;
mod motion;
mod mse;
mod mutate;
mod net;
mod node;
mod reflect;
mod scripts;
mod serialize;
mod shelf;
mod storage;
mod style;
mod svg;
mod tables;
mod timers;
mod url;
mod window;
mod windows;
mod worker;
mod world;
mod zip;

pub use canvas::size as canvas_size;
pub use flow::{Flow, Wire};
pub use frames::{is_host, own_source};
pub use host::{Change, Fetch, Film, Fit, Frame, Host, Metrics, Note, Order, Play, Reply, Shared, Socket, Travel, find_frame, trustworthy};
pub use rf_dom::NodeId;
pub use rf_js::{hurry, leaving};
pub use scripts::preload;
pub use timers::beat;
pub use tables::{keep_tables, table_changes, tables_changed, write_tables};
pub use shelf::{forget_sites, forget_tab, keep_sites, place_of, site_changes, site_clearer, sites_changed, write_site};
pub use windows::{enter as enter_window, enter_frame, frame_gone, is_opener, moved as window_moved, name_of as window_name, named as named_window};
pub use worker::Net;

use rf_js::{Args, Handle, Throw, Value, Vm};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use world::{R, World, world, wrap};

/// The longest a single job of a script may work. Then it is stopped. It can be this long because the window scrolls meanwhile and
/// the tab can be left (see `leaving`). With 10 s some pages, such as Cloudflare's check, never came to their end.
const LIMIT: Duration = Duration::from_secs(30);

/// How long this thread has worked. Where the system isn't asked, the time that passes counts.
fn worked() -> Option<Duration> {
    #[cfg(unix)]
    return rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime).try_into().ok();
    #[cfg(not(unix))]
    None
}

/// Po tylu przerwaniach strona działa dalej bez skryptów.
const STRIKES: u32 = 3;
const MEMORY: usize = 512 << 20;

static PAUSE: OnceLock<fn() -> bool> = OnceLock::new();

/// `f` is called again and again while scripts run, also between two of them and while a layout builds its boxes.
pub fn on_pause(f: fn() -> bool) {
    let _ = PAUSE.set(f);
}

/// Gives the host the word outside of scripts.
pub fn pause() {
    if let Some(f) = PAUSE.get() {
        f();
    }
}

static SHOW: OnceLock<fn()> = OnceLock::new();

/// `f` shows the page as it is, before its scripts begin something that may take long.
pub fn on_show(f: fn()) {
    let _ = SHOW.set(f);
}

pub fn show() {
    if let Some(f) = SHOW.get() {
        f();
    }
}

/// What a script stops for until the reader answers: `alert`, `confirm`, or `prompt` with the text that is there at first.
#[derive(Clone, PartialEq, Debug)]
pub enum Question {
    Tell,
    Sure,
    Text(String),
    /// Whether to leave a page that has something unsaved. The browser asks, not a script.
    Leave,
}

type Ask = fn(&str, &Question) -> Option<String>;
static ASK: OnceLock<Ask> = OnceLock::new();

/// `f` shows the text of a script with its question, and comes back with the answer. `None` means a refusal.
pub fn on_ask(f: Ask) {
    let _ = ASK.set(f);
}

/// Where the reader is while a script runs.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Reader {
    /// In front of the page.
    Here,
    /// The page is in a hidden tab, or its window is covered.
    Elsewhere,
    /// About to close the page or to leave it, so its script should wait for nothing more.
    Leaving,
}

type Where = fn() -> Option<Reader>;
static READER: OnceLock<Where> = OnceLock::new();

/// `f` says where the reader is now, or `None` when only the last [`Agent::show`] can tell.
pub fn on_reader(f: Where) {
    let _ = READER.set(f);
}

static RELEASED: OnceLock<fn()> = OnceLock::new();

/// `f` is called when a worker with a large heap has ended, so that the allocator can give the memory back.
pub fn on_release(f: fn()) {
    let _ = RELEASED.set(f);
}

/// Pola zdarzenia z wejścia. Wartości idą wprost do zdarzenia.
#[derive(Clone, Debug)]
pub enum Field {
    Num(f64),
    Bool(bool),
    Text(String),
    Node(Option<NodeId>),
    Window,
}

fn values<'a>(vm: &mut Vm, fields: &[(&'a str, Field)]) -> Vec<(&'a str, Value)> {
    let value = |vm: &mut Vm, f: &Field| match f {
        Field::Num(n) => Value::num(*n),
        Field::Bool(b) => (*b).into(),
        Field::Text(s) => vm.string(&**s),
        Field::Node(n) => world::wrap_opt(vm, *n),
        Field::Window => vm.global().into(),
    };
    fields.iter().map(|(k, f)| (*k, value(vm, f))).collect()
}

/// What is dragged or lies on the clipboard.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Load {
    /// Texts with their types, such as `text/plain`.
    pub texts: Vec<(String, String)>,
    pub files: Vec<Parcel>,
}

/// A file from the disk, or one that is only in memory.
#[derive(Clone, PartialEq, Debug)]
pub enum Parcel {
    Disk(rf_dom::Picked),
    Made { name: String, kind: String, data: std::sync::Arc<[u8]> },
}

impl Load {
    pub fn text(&self, kind: &str) -> Option<&str> {
        self.texts.iter().find(|t| t.0 == kind).map(|t| &*t.1)
    }

    pub fn plain(text: &str) -> Load {
        Load { texts: vec![("text/plain".into(), text.into())], files: vec![] }
    }

    pub fn is_empty(&self) -> bool {
        self.texts.is_empty() && self.files.is_empty()
    }
}

/// What a page may do with a load during an event: change it, read it, or only see what kinds of things are there.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Access {
    Write,
    Read,
    Peek,
}

/// A `DataTransfer` for one event.
fn transfer(vm: &mut Vm, access: Access, load: &Load, allowed: &str, effect: &str) -> R {
    let mut texts = Vec::new();
    for (kind, text) in &load.texts {
        texts.extend([vm.string(&**kind), if access == Access::Peek { vm.string("") } else { vm.string(&**text) }]);
    }
    let texts = vm.array(texts).into();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64);
    let mut files = Vec::new();
    for f in &load.files {
        let (from, name, kind, size, time) = match f {
            Parcel::Disk(f) if access == Access::Peek => (Value::int(0), "", f.kind, 0.0, 0.0),
            Parcel::Disk(f) => {
                world(vm).files.borrow_mut().insert(f.id, f.clone());
                (Value::num(f.id as f64), &*f.name, f.kind, f.size as f64, f.modified as f64)
            }
            Parcel::Made { kind, .. } if access == Access::Peek => (Value::int(0), "", &**kind, 0.0, 0.0),
            Parcel::Made { name, kind, data } => (vm.uint8_array(data.to_vec()).into(), &**name, &**kind, data.len() as f64, now),
        };
        files.extend([from, vm.string(name), vm.string(kind), Value::num(size), Value::num(time)]);
    }
    let files = vm.array(files).into();
    let args = [Value::int(access as i32), texts, files, vm.string(allowed), vm.string(effect)];
    call_export(vm, "transfer", &args)
}

/// Closes a transfer after its event: `effectAllowed`, `dropEffect` and the texts in it.
fn told(vm: &mut Vm, transfer: Value) -> R<(String, String, Load)> {
    let out = call_export(vm, "closeTransfer", &[transfer])?;
    let mut all = vm.iterate(out)?.into_iter();
    let mut next = |vm: &mut Vm| all.next().map(|v| vm.to_text(v)).transpose();
    let (allowed, effect) = (next(vm)?.unwrap_or_default(), next(vm)?.unwrap_or_default());
    let mut load = Load::default();
    while let (Some(kind), Some(text)) = (next(vm)?, next(vm)?) {
        load.texts.push((kind, text));
    }
    Ok((allowed, effect, load))
}

/// Silnik JavaScript karty. Strona i jej ramki mają w nim osobne realmy.
pub struct Agent {
    vm: RefCell<Vm>,
    /// Okna, które mają już obiekt: ramka i pochodzenie stron, które ten obiekt widzą.
    windows: RefCell<HashMap<(u64, Rc<str>), Handle>>,
    worlds: RefCell<Vec<Weak<World>>>,
    /// Czy realm, z którym powstaje silnik, jest jeszcze wolny.
    first: Cell<bool>,
    outer: Rc<Cell<bool>>,
    ports: RefCell<messages::PortMap>,
    hub: Arc<messages::Hub>,
    /// Realmy stron, które odeszły w trakcie zadania. Zwalnia je jego koniec.
    left: RefCell<Vec<rf_js::RealmId>>,
    console: bool,
    /// The longest pause for the garbage collector so far.
    pause: Cell<Duration>,
    /// Nobody can see the page, and its timers rest: they run together, once a second.
    hidden: Cell<bool>,
    slow: Cell<bool>,
    /// Pages of frames whose elements hear of their `load` right now, and whether the next one has to be kept from them.
    loads: RefCell<Vec<((u64, usize), bool)>>,
    /// The request that a script stops for.
    line: RefCell<Option<net::Line>>,
    /// How long the present task has been waiting for such requests.
    waited: Cell<Duration>,
    /// What the pages of the tab have used of the patience for those that nobody looks at.
    share: Cell<net::Share>,
    /// They used all of it, and this is when they last asked for more.
    barred: Cell<Option<Instant>>,
    /// A synchronous request got no answer only because nobody looked at the page.
    starved: Cell<bool>,
    /// The page is being told that it goes away, and must not hold the reader with a request.
    parting: Cell<bool>,
}

impl Agent {
    /// `console` włącza wypisywanie komunikatów na standardowe wyjście błędów.
    pub fn new(console: bool) -> Rc<Agent> {
        let a = Agent::beside(Arc::default(), console);
        a.vm.borrow_mut().set_pause(PAUSE.get().copied());
        a
    }

    /// An engine that shares channels and `blob:` addresses with others.
    fn beside(hub: Arc<messages::Hub>, console: bool) -> Rc<Agent> {
        let mut vm = Vm::new();
        vm.set_memory_limit(MEMORY);
        vm.set_clone_error(messages::clone_error);
        scripts::setup(&mut vm);
        Rc::new(Agent { vm: RefCell::new(vm), windows: RefCell::default(), worlds: RefCell::default(), first: Cell::new(true), outer: Rc::default(), ports: RefCell::default(), hub, left: RefCell::default(), console, pause: Cell::default(), hidden: Cell::default(), slow: Cell::default(), loads: RefCell::default(), line: RefCell::default(), waited: Cell::default(), share: Cell::default(), barred: Cell::default(), starved: Cell::default(), parting: Cell::default() })
    }

    /// Tells the pages of a tab whether the reader can see them. The timers of a hidden one rest, unless it plays a sound.
    pub fn show(&self, visible: bool, sound: bool) {
        self.slow.set(!visible && !sound);
        if self.hidden.replace(!visible) == visible {
            self.each().for_each(|w| w.timers.borrow_mut().shown());
        }
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden.get()
    }

    /// Whether a synchronous request got no answer only because nobody looked at the page.
    pub fn starved(&self) -> bool {
        self.starved.get()
    }

    /// Where the reader is, for all the pages of the tab: a frame of any origin is seen just like the page around it.
    fn reader(&self) -> Reader {
        match READER.get().and_then(|f| f()) {
            _ if self.parting.get() => Reader::Leaving,
            Some(r) => r,
            None if self.hidden.get() => Reader::Elsewhere,
            None => Reader::Here,
        }
    }

    /// Zakłada środowisko strony. Strona dostaje je przez [`Host::set_runtime`].
    pub fn attach(self: &Rc<Self>, page: Shared) {
        self.vm.borrow_mut().scope(|vm| frames::attach(vm, self, page));
    }

    /// Ramka pokazuje odtąd inną stronę.
    pub fn switched(self: &Rc<Self>, f: &Rc<dyn Frame>) {
        self.vm.borrow_mut().scope(|vm| frames::switched(vm, self, f));
    }

    /// Ramki już nie ma: jej okna znikają, gdy przestaną ich używać skrypty.
    pub fn removed(&self, frame: u64) {
        self.windows.borrow_mut().retain(|k, _| k.0 != frame);
    }

    /// For tests: a step of the garbage collector at every opportunity, so that a value nobody holds is really gone.
    pub fn set_gc_stress(&self, on: bool) {
        self.vm.borrow_mut().set_gc_stress(on);
    }

    /// Czy właśnie działa jakiś skrypt.
    pub fn is_busy(&self) -> bool {
        self.vm.try_borrow_mut().is_err()
    }

    /// Bajty zajęte przez stertę skryptów wszystkich stron karty.
    pub fn heap_bytes(&self) -> usize {
        self.vm.try_borrow().map_or(0, |vm| vm.stats().bytes)
    }

    fn each(&self) -> impl Iterator<Item = Rc<World>> + use<> {
        self.worlds.borrow().iter().filter_map(Weak::upgrade).collect::<Vec<_>>().into_iter()
    }
}

/// Środowisko skryptów jednej strony. Kopie wskazują na to samo.
///
/// Na czas zadania strona musi leżeć w swoim [`Shared`], a razem z nią wszystkie strony, w których jest zagnieżdżona.
#[derive(Clone)]
pub struct Runtime {
    agent: Weak<Agent>,
    world: Weak<World>,
}

/// Wywołuje kod strony tak, jak robi to pętla zdarzeń: błąd trafia do konsoli, a po powrocie biegną mikrozadania.
pub(crate) fn enter(vm: &mut Vm, f: impl FnOnce(&mut Vm) -> R<()>) -> R<()> {
    let w = world(vm);
    let outer = w.outer.replace(false);
    let out = vm.scope(f);
    w.outer.set(outer);
    if let Err(t) = out {
        events::report(vm, t)?;
    }
    if outer { checkpoint(vm) } else { Ok(()) }
}

/// Mikrozadania i błędy, które po nich zostały.
pub(crate) fn checkpoint(vm: &mut Vm) -> R<()> {
    let w = world(vm);
    let outer = w.outer.replace(false);
    let out = vm.run_microtasks();
    w.outer.set(outer);
    out?;
    for e in vm.take_errors() {
        let v = e.get(vm);
        events::report(vm, Throw::new(v))?;
    }
    Ok(())
}

impl Runtime {
    fn of(agent: &Rc<Agent>, world: &Rc<World>) -> Runtime {
        Runtime { agent: Rc::downgrade(agent), world: Rc::downgrade(world) }
    }
    fn world(&self) -> Option<Rc<World>> {
        self.world.upgrade()
    }

    /// Wykonuje jedno zadanie na stronie. `None`, gdy skrypt przerwano, skrypty są wyłączone albo właśnie działa inny.
    fn task<T>(&self, f: impl FnOnce(&mut Vm) -> R<T>) -> Option<T> {
        let (agent, w) = (self.agent.upgrade()?, self.world()?);
        if w.dead.get() {
            return None;
        }
        let vm = &mut *agent.vm.try_borrow_mut().ok()?;
        let start = Instant::now();
        // A worker can count as long as it likes: nobody waits for it.
        vm.set_limit(w.worker.get().is_none().then_some(LIMIT), worked);
        w.outer.set(true);
        agent.waited.take();
        w.version.update(|v| v.wrapping_add(1));
        let out = vm.in_realm(w.realm, |vm| {
            vm.scope(|vm| {
                let r = f(vm)?;
                events::notes(vm)?;
                checkpoint(vm)?;
                events::rejections(vm)?;
                Ok(r)
            })
        });
        w.outer.set(false);
        vm.set_limit(None, worked);
        if start.elapsed().as_millis() > 0 {
            rf_net::trace(Some(start), || "task".into());
        }
        agent.left.take().into_iter().for_each(|r| vm.release_realm(r));
        // Póki strona leży na swoim miejscu, bo odśmiecanie pyta dokument, które węzły jeszcze żyją.
        if out.is_ok() {
            vm.collect_if_due();
        }
        let pause = vm.longest_pause();
        if pause > agent.pause.replace(pause) {
            rf_net::trace(None, || format!("collector stopped scripts for {pause:?}"));
        }
        match out {
            Ok(r) => Some(r),
            Err(t) => {
                let t: Throw = t;
                w.strikes.set(w.strikes.get() + 1);
                w.dead.set(w.strikes.get() >= STRIKES);
                if w.dead.get() {
                    // Other pages must not wait for it.
                    w.locks.take();
                }
                let info = vm.in_realm(w.realm, |vm| vm.describe(t));
                w.print("error", &format!("{} after {} s or {} MB{}{}", info.message, LIMIT.as_secs(), MEMORY >> 20, if w.dead.get() { ", scripts are off" } else { "" }, info.stack));
                None
            }
        }
    }

    /// Czy właśnie działa jakiś skrypt karty, więc nowe zadanie musi poczekać.
    pub fn is_busy(&self) -> bool {
        self.agent.upgrade().is_none_or(|a| a.is_busy())
    }

    /// Czy skrypty strony wyłączono, bo zbyt często się zawieszały.
    pub fn is_dead(&self) -> bool {
        self.world().is_none_or(|w| w.dead.get())
    }

    /// Zaczyna stronę od źródła HTML albo XHTML (`xml`). Dokument w `page` powinien być pusty.
    pub fn open(&self, html: &str, xml: bool) {
        self.task(|vm| scripts::open(vm, html, xml));
    }

    /// Posuwa stronę naprzód: parsowanie, skrypty, zegary. Kończy po upływie `budget` i mówi, za ile trzeba wrócić.
    /// `queued`: since when an answer has been waiting to be delivered. A timer set for a later moment waits behind it, because
    /// a page may count on hearing about things in the order in which they happened.
    pub fn work(&self, budget: Duration, queued: impl Fn() -> Option<Instant>) -> Option<Duration> {
        let end = Instant::now() + budget;
        let w = self.world()?;
        loop {
            if let Some(i) = w.mail() {
                let done = messages::sort(&w, i.take());
                done.into_iter().for_each(|(id, r)| w.timers.borrow_mut().reply(id, r));
            }
            let more = self.task(|vm| Ok(scripts::step(vm)? || timers::run_one(vm, queued())?));
            if w.dead.get() {
                // Po wyłączeniu skryptów reszta strony ma się jeszcze doczytać.
                scripts::finish_quietly(&w);
                return None;
            }
            pause();
            // Strona mogła w tym czasie usunąć samą siebie razem z ramką.
            if more == Some(false) || w.detached() {
                return self.wait();
            }
            if Instant::now() >= end {
                return Some(Duration::ZERO);
            }
        }
    }

    /// Za ile strona będzie miała coś do zrobienia. `None`, gdy czeka tylko na zdarzenia z zewnątrz.
    pub fn wait(&self) -> Option<Duration> {
        let w = self.world().filter(|w| !w.dead.get())?;
        if w.mail().is_some_and(|i| !i.is_empty()) {
            return Some(Duration::ZERO);
        }
        w.timers.borrow().wait(&w)
    }

    /// Grows with every task of the page and with every change of its document.
    pub fn version(&self) -> u32 {
        self.world().map_or(0, |w| w.version.get())
    }

    /// Whether the page has workers that are still running.
    pub fn has_workers(&self) -> bool {
        self.world().is_some_and(|w| w.workers.borrow().values().any(worker::Outside::runs) || w.waiting.borrow().values().any(|x| matches!(x, net::Waiting::Work(_))))
    }

    /// Whether the page is still being read. One that a script opened and hasn't closed only waits for that script.
    pub fn is_parsing(&self) -> bool {
        self.world().is_some_and(|w| w.scripts.borrow().is_parsing() && !w.scripts.borrow().opened)
    }

    /// Whether the page has fired its `load`. A document opened by a script and never closed keeps nobody waiting.
    pub fn is_loaded(&self) -> bool {
        self.world().is_none_or(|w| w.ready.get() == "complete" || w.scripts.borrow().opened)
    }

    /// Czy trzeba zawołać [`Runtime::frame`] przed najbliższym malowaniem.
    pub fn wants_frame(&self) -> bool {
        self.world().is_some_and(|w| !w.dead.get() && (w.timers.borrow().wants_frame() || w.pictures.get() || w.look.get() || w.resized.get() || w.moving.get()))
    }

    /// Czy skrypt używa Web Animations, więc po każdej klatce ruchu trzeba uzgodnić jego obiekty.
    pub fn follows(&self) -> bool {
        self.world().is_some_and(|w| w.exports.borrow().contains_key("motionTick"))
    }

    /// Układ albo przewinięcie się zmieniły, więc obserwatory mają co sprawdzić.
    pub fn moved(&self) {
        if let Some(w) = self.world() {
            w.look.set(w.watching.get());
        }
    }

    pub fn resized(&self) {
        if let Some(w) = self.world() {
            w.resized.set(true);
        }
        self.moved();
    }

    /// Czas strony w milisekundach, ten sam co `performance.now()`.
    pub fn clock(&self) -> f64 {
        self.world().map_or(0.0, |w| w.now())
    }

    /// Klatka z chwili `now`: zmiana rozmiaru okna, zdarzenia ruchu, `requestAnimationFrame` i obserwatory.
    pub fn frame(&self, now: f64) {
        self.task(|vm| {
            let w = world(vm);
            if w.resized.take() {
                let g = vm.global().into();
                events::fire_simple(vm, g, "resize", false)?;
                if w.exports.borrow().contains_key("mediaTick") {
                    call_export(vm, "mediaTick", &[])?;
                }
            }
            let moves = w.exports.borrow().contains_key("motionTick");
            if moves {
                enter(vm, |vm| call_export(vm, "motionTick", &[]).map(drop))?;
            }
            if moves && w.moving.take() {
                call_export(vm, "motionEvents", &[])?;
            }
            events::notes(vm)?;
            if w.pictures.take() {
                call_export(vm, "mediaFrames", &[Value::num(now)])?;
            }
            timers::run_frames(vm, now)?;
            if w.watching.get() && w.exports.borrow().contains_key("layoutTick") {
                w.look.set(false);
                call_export(vm, "layoutTick", &[])?;
            }
            Ok(())
        });
    }

    /// Oddaje odpowiedź na żądanie z [`Host::fetch`].
    pub fn deliver(&self, id: u64, reply: Reply) {
        self.task(|vm| net::deliver(vm, id, reply));
    }

    /// Czy ktokolwiek może czekać na zdarzenie tego typu.
    pub fn wants(&self, kind: &str) -> bool {
        let (Some(agent), Some(w)) = (self.agent.upgrade(), self.world()) else { return false };
        let Ok(mut vm) = agent.vm.try_borrow_mut() else { return false };
        !w.dead.get() && vm.in_realm(w.realm, |vm| events::wanted(vm, kind))
    }

    /// Rozsyła zdarzenie od użytkownika do węzła, a bez węzła do okna. Zwraca `false`, gdy skrypt je zatrzymał.
    /// `flags`: bąbelkowanie, możliwość zatrzymania i wychodzenie z cienia.
    pub fn dispatch(&self, target: Option<NodeId>, iface: &str, kind: &str, flags: (bool, bool, bool), fields: &[(&str, Field)]) -> bool {
        self.task(|vm| {
            let target = target.map_or(vm.global().into(), |n| wrap(vm, n));
            let list = values(vm, fields);
            let e = events::make(vm, iface, kind, flags, &list);
            events::dispatch(vm, target, e)
        })
        .unwrap_or(true)
    }

    /// Wykonuje domyślne działanie, które może wywołać kolejne zdarzenia, np. wysłanie formularza klawiszem Enter.
    pub fn submit(&self, form: NodeId, button: Option<NodeId>) {
        self.task(|vm| match button {
            Some(b) => html::click_node(vm, b),
            None => html::submit(vm, form, None, true),
        });
    }

    /// Kliknięcie wywołane klawiaturą.
    pub fn click(&self, n: NodeId) {
        self.task(|vm| html::click_node(vm, n));
    }

    /// Użytkownik zmienił pole: `input` z rodzajem zmiany.
    pub fn typed(&self, n: NodeId, kind: &str, data: &str) {
        self.task(|vm| html::changed(vm, n, kind, data));
    }

    /// A key or a paste in an element with `contenteditable`. The kinds are those of `inputType`, `move` and `selectAll`.
    pub fn edit(&self, kind: &str, data: &str, extend: bool, far: bool) {
        self.task(|vm| {
            let args = [vm.string(kind), vm.string(data), extend.into(), far.into()];
            let f = chunks::export(vm, "edit")?;
            vm.call(f, Value::UNDEFINED, &args).map(drop)
        });
    }

    /// `copy`, `cut` or `paste` of `load`: whether the page stopped it, and what it has put there.
    pub fn carry(&self, kind: &str, load: &Load) -> Option<(bool, Load)> {
        self.task(|vm| {
            let t = transfer(vm, if kind == "paste" { Access::Read } else { Access::Write }, load, "uninitialized", "none")?;
            let kind = vm.string(kind);
            let stopped = call_export(vm, "carry", &[kind, t])?;
            Ok((vm.truthy(stopped), told(vm, t)?.2))
        })
    }

    /// Text dropped at a place in an element where one writes. With `moves` what is selected goes away first.
    pub fn put(&self, (n, at): (NodeId, usize), text: &str, moves: bool) {
        self.task(|vm| {
            let args = [wrap(vm, n), Value::int(at as i32), vm.string(text), moves.into()];
            call_export(vm, "drop", &args)
        });
    }

    /// An event of dragging: whether the page let it go on, `effectAllowed`, `dropEffect` and the texts it has put there.
    pub fn drag(&self, target: Option<NodeId>, kind: &str, fields: &[(&str, Field)], access: Access, load: &Load, (allowed, effect): (&str, &str)) -> Option<(bool, String, String, Load)> {
        self.task(|vm| {
            let target = target.map_or(vm.global().into(), |n| wrap(vm, n));
            let t = transfer(vm, access, load, allowed, effect)?;
            let mut list = values(vm, fields);
            list.push(("dataTransfer", t));
            let e = events::make(vm, "DragEvent", kind, (true, !matches!(kind, "dragleave" | "dragend"), true), &list);
            let go = events::dispatch(vm, target, e)?;
            let (allowed, effect, load) = told(vm, t)?;
            Ok((go, allowed, effect, load))
        })
    }

    /// What is under a `blob:` address of the page: its type and its bytes.
    pub fn blob(&self, url: &rf_net::Url) -> Option<(String, Vec<u8>)> {
        let r = self.task(|vm| Ok(net::blob(vm, url)))??;
        Some((r.header("content-type").unwrap_or_default().to_owned(), r.body.to_vec()))
    }

    /// Przesyła zmiany, które strona zrobiła sama (fokus, przewinięcie, obrazy).
    pub fn flush(&self) {
        self.task(|_| Ok(()));
    }

    /// Cofnięcie lub przejście naprzód w historii, którą strona zbudowała przez `pushState`.
    pub fn step(&self, by: i32) -> bool {
        if !self.world().is_some_and(|w| w.exports.borrow().contains_key("historyStep")) {
            return false;
        }
        self.task(|vm| {
            let v = call_export(vm, "historyStep", &[Value::int(by)])?;
            Ok(vm.truthy(v))
        })
        .unwrap_or(false)
    }

    /// Strona zaraz zniknie.
    pub fn close(&self) {
        self.parting(|| {
            self.task(|vm| {
                let g: Value = vm.global().into();
                events::fire(vm, g, "PageTransitionEvent", "pagehide", (false, false, false), &[])?;
                events::fire_simple(vm, g, "unload", false).map(drop)
            })
        });
    }
    /// Asks the page whether the reader may leave it: `false` when it objects.
    pub fn may_leave(&self) -> bool {
        self.parting(|| self.dispatch(None, "BeforeUnloadEvent", "beforeunload", (false, true, false), &[]))
    }
    fn parting<T>(&self, f: impl FnOnce() -> T) -> T {
        let set = |v| self.agent.upgrade().iter().for_each(|a| a.parting.set(v));
        set(true);
        let out = f();
        set(false);
        out
    }

    /// Strony nie ma już w ramce, więc jej środowisko znika, gdy przestaną go używać inne strony.
    pub fn leave(&self) {
        if let (Some(agent), Some(w)) = (self.agent.upgrade(), self.world()) {
            w.dead.set(true);
            w.timers.take();
            w.workers.take();
            w.shared.take();
            messages::leave(&agent, &w);
            w.locks.take();
            match agent.vm.try_borrow_mut() {
                Ok(mut vm) => vm.release_realm(w.realm),
                Err(_) => agent.left.borrow_mut().push(w.realm),
            }
        }
    }

    /// Frees nodes that neither the document nor a script can see. To be called only when the layout is up to date and
    /// nothing is being parsed. Tells whether anything is gone.
    pub fn tidy(&self) -> bool {
        let (Some(agent), Some(w)) = (self.agent.upgrade(), self.world()) else { return false };
        let Ok(mut vm) = agent.vm.try_borrow_mut() else { return false };
        // A parser holds on to the nodes it is inside of.
        if w.scripts.borrow().is_parsing() {
            return false;
        }
        let used = w.doc(|d| d.slots_used());
        let swept = w.swept.get().min(used);
        w.swept.set(swept);
        if used < swept * 3 / 2 + 2000 {
            return false;
        }
        // Only a finished collection tells which nodes scripts still use. It takes steps between frames, so the nodes go
        // away during one of the next calls.
        let done = vm.collections();
        if w.asked.get().is_none_or(|asked| asked == done) {
            w.asked.set(Some(done));
            vm.collect_step();
            if vm.collections() == done {
                return false;
            }
        }
        w.asked.set(None);
        let pins = w.pins();
        let gone = w.edit(|d| d.sweep(pins.into_iter()));
        if gone > 0 {
            w.forget();
        }
        w.swept.set(used - gone);
        gone > 0
    }

    /// Uruchamia kod i zwraca wynik jako tekst. Dla testów i narzędzi.
    pub fn eval(&self, src: &str) -> Result<String, String> {
        let mut out = Err("przerwano".to_owned());
        self.task(|vm| {
            let w = world(vm);
            let outer = w.outer.replace(false);
            let r = vm.eval(src, "test");
            w.outer.set(outer);
            out = match r.and_then(|v| vm.to_text(v)) {
                Ok(s) => Ok(s),
                Err(t) if t.is_termination() => return Err(t),
                Err(t) => Err(vm.describe(t).stack),
            };
            Ok(())
        });
        out
    }

    /// Komunikaty konsoli od ostatniego pytania.
    pub fn take_log(&self) -> Vec<String> {
        self.world().map(|w| w.log.take()).unwrap_or_default()
    }
}

/// Wywołuje funkcję z plików JS.
pub(crate) fn call_export(vm: &mut Vm, name: &str, args: &[Value]) -> R {
    let f = chunks::export(vm, name)?;
    vm.call(f, Value::UNDEFINED, args)
}

/// Zanim skrypt zapyta o style albo układ, strona dostaje reguły dopisane do arkuszy w tym zadaniu.
pub(crate) fn save_sheets(vm: &mut Vm) -> R<()> {
    if world(vm).unsaved.take() {
        call_export(vm, "saveSheets", &[])?;
    }
    Ok(())
}

/// Funkcja natywna, która nic nie robi.
pub(crate) fn nothing(_: &mut Vm, _: Args) -> R {
    Ok(Value::UNDEFINED)
}
