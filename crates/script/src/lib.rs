//! Skrypty na stronie: łączy silnik JavaScript z dokumentem, zdarzeniami, układem i siecią.
//!
//! Środowisko ([`Runtime`]) powstaje przy pierwszym skrypcie strony i znika razem z nią. Skrypt działa w tym samym
//! wątku co układ, bo czyta i zmienia ten sam dokument; przed zawieszeniem chroni limit czasu jednego zadania.
//! Wszystko, czego nie policzy sam dokument, daje strona przez [`Host`].

mod chunks;
mod document;
mod element;
mod events;
mod host;
mod html;
mod iface;
mod lists;
mod motion;
mod mutate;
mod net;
mod node;
mod reflect;
mod scripts;
mod serialize;
mod storage;
mod style;
mod timers;
mod url;
mod window;
mod world;

pub use host::{Change, Fetch, Host, Metrics, Note, Reply, Travel};
pub use rf_dom::NodeId;
pub use scripts::preload;
pub use storage::forget_tab;

use rf_js::{Args, Throw, Value, Vm};
use std::{
    any::Any,
    rc::Rc,
    time::{Duration, Instant},
};
use world::{R, World, world, wrap};

/// Tyle może trwać jedno zadanie skryptu. Potem przerywamy je, żeby karta odpowiadała.
const LIMIT: Duration = Duration::from_secs(5);
/// Po tylu przerwaniach strona działa dalej bez skryptów.
const STRIKES: u32 = 3;
const MEMORY: usize = 512 << 20;

/// Pola zdarzenia z wejścia. Wartości idą wprost do zdarzenia.
#[derive(Clone, Debug)]
pub enum Field {
    Num(f64),
    Bool(bool),
    Text(String),
    Node(Option<NodeId>),
    Window,
}

/// Środowisko skryptów jednej strony.
pub struct Runtime {
    vm: Vm,
    world: Rc<World>,
    dead: bool,
    /// Ile miejsc w dokumencie było po ostatnim sprzątaniu.
    swept: usize,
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
    /// `console` włącza wypisywanie komunikatów na standardowe wyjście błędów.
    pub fn new(host: Box<dyn Host>, console: bool) -> Runtime {
        let mut vm = Vm::new();
        vm.set_memory_limit(MEMORY);
        let world = Rc::new(World::new(&mut vm, host, console));
        vm.set_host(world.clone());
        vm.scope(window::setup);
        scripts::setup(&mut vm);
        Runtime { vm, world, dead: false, swept: 0 }
    }

    /// Wykonuje jedno zadanie na stronie. `None`, gdy skrypt przerwano albo skrypty są wyłączone.
    fn task<T>(&mut self, page: &mut dyn Any, f: impl FnOnce(&mut Vm) -> R<T>) -> Option<T> {
        if self.dead {
            return None;
        }
        self.world.host.borrow_mut().swap(page);
        self.vm.set_deadline(Some(Instant::now() + LIMIT));
        self.world.outer.set(true);
        let out = self.vm.scope(|vm| {
            let r = f(vm)?;
            events::notes(vm)?;
            checkpoint(vm)?;
            events::rejections(vm)?;
            Ok(r)
        });
        self.world.outer.set(false);
        self.vm.set_deadline(None);
        // Póki strona jest podstawiona, bo odśmiecanie pyta dokument, które węzły jeszcze żyją.
        if out.is_ok() {
            self.vm.collect_if_due();
        }
        self.world.host.borrow_mut().swap(page);
        match out {
            Ok(r) => Some(r),
            Err(t) => {
                let t: Throw = t;
                self.world.strikes.set(self.world.strikes.get() + 1);
                self.dead = self.world.strikes.get() >= STRIKES;
                let info = self.vm.describe(t);
                self.world.print("error", &format!("{}: przerwano skrypt po {} s lub {} MB{}", info.message, LIMIT.as_secs(), MEMORY >> 20, if self.dead { ", skrypty wyłączone" } else { "" }));
                None
            }
        }
    }

    /// Czy skrypty strony wyłączono, bo zbyt często się zawieszały.
    pub fn is_dead(&self) -> bool {
        self.dead
    }

    /// Zaczyna stronę od źródła HTML albo XHTML (`xml`). Dokument w `page` powinien być pusty.
    pub fn open(&mut self, page: &mut dyn Any, html: &str, xml: bool) {
        self.task(page, |vm| scripts::open(vm, html, xml));
    }

    /// Posuwa stronę naprzód: parsowanie, skrypty, zegary. Kończy po upływie `budget` i mówi, za ile trzeba wrócić.
    pub fn work(&mut self, page: &mut dyn Any, budget: Duration) -> Option<Duration> {
        let end = Instant::now() + budget;
        loop {
            let more = self.task(page, |vm| Ok(scripts::step(vm)? || timers::run_one(vm)?));
            if self.dead {
                self.task_dead(page);
                return None;
            }
            if more == Some(false) {
                return self.world.timers.borrow().wait(self.world.now());
            }
            if Instant::now() >= end {
                return Some(Duration::ZERO);
            }
        }
    }

    /// Po wyłączeniu skryptów reszta strony ma się jeszcze doczytać.
    fn task_dead(&mut self, page: &mut dyn Any) {
        self.world.host.borrow_mut().swap(page);
        scripts::finish_quietly(&self.world);
        self.world.host.borrow_mut().swap(page);
    }

    /// Czy strona jeszcze się parsuje.
    pub fn is_parsing(&self) -> bool {
        self.world.scripts.borrow().is_parsing()
    }

    /// Czy strona zgłosiła już `load`.
    pub fn is_loaded(&self) -> bool {
        self.world.ready.get() == "complete"
    }

    /// Czy trzeba zawołać [`Runtime::frame`] przed najbliższym malowaniem.
    pub fn wants_frame(&self) -> bool {
        !self.dead && (self.world.timers.borrow().wants_frame() || self.world.look.get() || self.world.resized.get() || self.world.moving.get())
    }

    /// Czy skrypt używa Web Animations, więc po każdej klatce ruchu trzeba uzgodnić jego obiekty.
    pub fn follows(&self) -> bool {
        self.world.exports.borrow().contains_key("motionTick")
    }

    /// Układ albo przewinięcie się zmieniły, więc obserwatory mają co sprawdzić.
    pub fn moved(&mut self) {
        self.world.look.set(self.world.watching.get());
    }

    pub fn resized(&mut self) {
        self.world.resized.set(true);
        self.moved();
    }

    /// Czas strony w milisekundach, ten sam co `performance.now()`.
    pub fn clock(&self) -> f64 {
        self.world.now()
    }

    /// Klatka z chwili `now`: zmiana rozmiaru okna, zdarzenia ruchu, `requestAnimationFrame` i obserwatory.
    pub fn frame(&mut self, page: &mut dyn Any, now: f64) {
        self.task(page, |vm| {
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
            timers::run_frames(vm, now)?;
            if w.watching.get() && w.exports.borrow().contains_key("layoutTick") {
                w.look.set(false);
                call_export(vm, "layoutTick", &[])?;
            }
            Ok(())
        });
    }

    /// Oddaje odpowiedź na żądanie z [`Host::fetch`].
    pub fn deliver(&mut self, page: &mut dyn Any, id: u64, reply: Reply) {
        self.task(page, |vm| net::deliver(vm, id, reply));
    }

    /// Czy ktokolwiek może czekać na zdarzenie tego typu.
    pub fn wants(&mut self, page: &mut dyn Any, kind: &str) -> bool {
        self.world.host.borrow_mut().swap(page);
        let out = !self.dead && events::wanted(&mut self.vm, kind);
        self.world.host.borrow_mut().swap(page);
        out
    }

    /// Rozsyła zdarzenie od użytkownika do węzła, a bez węzła do okna. Zwraca `false`, gdy skrypt je zatrzymał.
    /// `flags`: bąbelkowanie, możliwość zatrzymania i wychodzenie z cienia.
    pub fn dispatch(&mut self, page: &mut dyn Any, target: Option<NodeId>, iface: &str, kind: &str, flags: (bool, bool, bool), fields: &[(&str, Field)]) -> bool {
        self.task(page, |vm| {
            let target = target.map_or(vm.global().into(), |n| wrap(vm, n));
            let mut list = Vec::new();
            for (k, f) in fields {
                let v = match f {
                    Field::Num(n) => Value::num(*n),
                    Field::Bool(b) => (*b).into(),
                    Field::Text(s) => vm.string(&**s),
                    Field::Node(n) => world::wrap_opt(vm, *n),
                    Field::Window => vm.global().into(),
                };
                list.push((*k, v));
            }
            let e = events::make(vm, iface, kind, flags, &list);
            events::dispatch(vm, target, e)
        })
        .unwrap_or(true)
    }

    /// Wykonuje domyślne działanie, które może wywołać kolejne zdarzenia, np. wysłanie formularza klawiszem Enter.
    pub fn submit(&mut self, page: &mut dyn Any, form: NodeId, button: Option<NodeId>) {
        self.task(page, |vm| match button {
            Some(b) => html::click_node(vm, b),
            None => html::submit(vm, form, None, true),
        });
    }

    /// Kliknięcie wywołane klawiaturą.
    pub fn click(&mut self, page: &mut dyn Any, n: NodeId) {
        self.task(page, |vm| html::click_node(vm, n));
    }

    /// Użytkownik zmienił pole: `input` z rodzajem zmiany.
    pub fn typed(&mut self, page: &mut dyn Any, n: NodeId, kind: &str, data: &str) {
        self.task(page, |vm| html::changed(vm, n, kind, data));
    }

    /// Przesyła zmiany, które strona zrobiła sama (fokus, przewinięcie, obrazy).
    pub fn flush(&mut self, page: &mut dyn Any) {
        self.task(page, |_| Ok(()));
    }

    /// Cofnięcie lub przejście naprzód w historii, którą strona zbudowała przez `pushState`.
    pub fn step(&mut self, page: &mut dyn Any, by: i32) -> bool {
        if !self.world.exports.borrow().contains_key("historyStep") {
            return false;
        }
        self.task(page, |vm| {
            let v = call_export(vm, "historyStep", &[Value::int(by)])?;
            Ok(vm.truthy(v))
        })
        .unwrap_or(false)
    }

    /// Strona zaraz zniknie.
    pub fn close(&mut self, page: &mut dyn Any) {
        self.task(page, |vm| {
            let g: Value = vm.global().into();
            events::fire(vm, g, "PageTransitionEvent", "pagehide", (false, false, false), &[])?;
            events::fire_simple(vm, g, "unload", false).map(drop)
        });
    }

    /// Zwalnia węzły, których nie widzi ani dokument, ani skrypt. Wołamy tylko, gdy układ jest aktualny i nie trwa parsowanie.
    /// Zwraca, czy cokolwiek zniknęło.
    pub fn tidy(&mut self, page: &mut dyn Any) -> bool {
        if self.is_parsing() {
            return false;
        }
        let used = self.swap_in(page, |w| w.doc(|d| d.slots_used()));
        self.swept = self.swept.min(used);
        if used < self.swept * 3 / 2 + 2000 {
            return false;
        }
        self.world.host.borrow_mut().swap(page);
        self.vm.collect_garbage();
        self.world.host.borrow_mut().swap(page);
        let gone = self.swap_in(page, |w| {
            let pins = w.pins();
            let gone = w.edit(|d| d.sweep(pins.into_iter()));
            if gone > 0 {
                w.forget();
            }
            gone
        });
        self.swept = used - gone;
        gone > 0
    }

    fn swap_in<T>(&self, page: &mut dyn Any, f: impl FnOnce(&World) -> T) -> T {
        self.world.host.borrow_mut().swap(page);
        let out = f(&self.world);
        self.world.host.borrow_mut().swap(page);
        out
    }

    /// Uruchamia kod i zwraca wynik jako tekst. Dla testów i narzędzi.
    pub fn eval(&mut self, page: &mut dyn Any, src: &str) -> Result<String, String> {
        let mut out = Err("przerwano".to_owned());
        self.task(page, |vm| {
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
    pub fn take_log(&mut self) -> Vec<String> {
        self.world.log.take()
    }

    /// Bajty zajęte przez stertę skryptów.
    pub fn heap_bytes(&self) -> usize {
        self.vm.stats().bytes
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
