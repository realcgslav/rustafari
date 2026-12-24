//! Własny silnik JavaScript Rustafari.
//!
//! Lekser i parser ECMAScript, kompilacja do bajtkodu, interpreter rejestrowy,
//! sterta z odśmiecaniem, obiekty wbudowane i silnik wyrażeń regularnych. Bez
//! zależności i bez `unsafe`.
//!
//! # Podstawy
//!
//! ```
//! use rf_js::Vm;
//! let mut vm = Vm::new();
//! let v = vm.eval("[1, 2, 3].map(x => x * 2).join('-')", "przyklad.js").unwrap();
//! assert_eq!(vm.to_text(v).unwrap(), "2-4-6");
//! vm.run_microtasks().unwrap();
//! ```
//!
//! # Wartości i ich życie
//!
//! [`Value`] i [`ObjId`] to numery miejsc na stercie: są `Copy` i nic nie
//! pożyczają. Same nie chronią obiektu przed odśmieceniem. Zasady:
//!
//! - W funkcji natywnej argumenty i wszystko, co zwrócił silnik, żyje do jej powrotu.
//! - Poza nią wartości żyją do końca najbliższego [`Vm::scope`]. Każde zadanie
//!   pętli zdarzeń warto owinąć w `scope`, inaczej dziennik wartości rośnie.
//! - Na dłużej: [`Vm::handle`] daje uchwyt, który trzyma wartość do swojego
//!   `Drop`, a [`Vm::weak_handle`] nie trzyma, tylko mówi, czy obiekt jeszcze żyje.
//! - Uchwyt w danych obiektu JS może zamknąć cykl i dać wyciek. Wartości należące
//!   do obiektu (np. nasłuchy węzła) trzymaj w jego ukrytych polach:
//!   [`Vm::private_key`], [`Vm::set_hidden`], [`Vm::hidden`]. Te widzi odśmiecacz.
//!
//! # Funkcje i obiekty gospodarza
//!
//! ```
//! use rf_js::Vm;
//! let mut vm = Vm::new();
//! let global = vm.global();
//! vm.define_fn(global, "suma", 2, |vm, a| {
//!     let (x, y) = (a.at(vm, 0), a.at(vm, 1));
//!     Ok((vm.to_number(x)? + vm.to_number(y)?).into())
//! });
//! let v = vm.eval("suma(2, 3)", "t.js").unwrap();
//! assert_eq!(v.as_num(), Some(5.0));
//! ```
//!
//! [`Vm::define_accessor`] dodaje getter i setter, [`Vm::define_class`] konstruktor
//! z prototypem. Obiekt z danymi Rusta tworzy [`Vm::new_host_object`]; jego
//! [`HostClass`] obsługuje dostęp przez nazwę i indeks (`NodeList`, `dataset`).
//!
//! # Wykonanie
//!
//! - [`Vm::eval`] uruchamia skrypt, [`Vm::call`] funkcję, [`Vm::run_microtasks`]
//!   opróżnia kolejkę mikrozadań (po każdym zadaniu i wywołaniu zwrotnym).
//! - [`Vm::set_deadline`] i [`Vm::interrupter`] przerywają skrypt, także w
//!   nieskończonej pętli. Przerwanie to [`Throw`], dla którego
//!   [`Throw::is_termination`] daje `true`; strona nie może go złapać.
//! - [`Vm::describe`] zamienia wyjątek na komunikat, miejsce i stos.
//! - [`Vm::take_rejections`] oddaje obietnice odrzucone bez obsługi, a
//!   [`Vm::take_errors`] błędy z zadań bez obietnicy.
//! - Moduły opisuje [`Vm::compile_module`], osobne ramki [`Vm::new_realm`].

mod ast;
mod atoms;
mod bigint;
mod builtins;
mod code;
mod compiler;
mod coroutine;
mod heap;
mod host;
mod interp;
mod lexer;
mod modules;
mod number;
mod object;
mod ops;
mod parser;
mod props;
mod regexp;
mod sprint;
mod string;
mod tz;
mod unicode;
mod value;

pub use builtins::clone::Packed;
pub use code::ErrKind;
pub use heap::{HeapStats, Marker};
pub use host::INTERNAL;
pub use interp::{Args, Vm};
pub use modules::{ImportRequest, ModuleId};
pub use object::{Embedder, HostClass, JsResult, NativeFn, Throw};
pub use string::{JsStr, View};
pub use value::{ObjId, PropKey, StrId, Value};

use heap::{C, E, NONE, W, WC, WEC};
use interp::{GenOut, HandleSlab};
use object::{Closure, HostData, HostFn, Kind, Native, Obj, PState};
use parser::{Ctx, Options, stack_addr};
use props::Desc;
use std::any::Any;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// Trzyma wartość przy życiu do swojego `Drop`.
pub struct Handle {
    slab: Rc<RefCell<HandleSlab>>,
    i: u32,
}
/// Wskazuje wartość, ale nie chroni jej przed odśmieceniem.
pub struct WeakHandle(Handle);

impl Handle {
    fn new(slab: &Rc<RefCell<HandleSlab>>, v: Value) -> Handle {
        let mut s = slab.borrow_mut();
        let i = match s.free.pop() {
            Some(i) => {
                s.vals[i as usize] = (v, true);
                i
            }
            None => {
                s.vals.push((v, true));
                s.vals.len() as u32 - 1
            }
        };
        Handle { slab: slab.clone(), i }
    }
    pub fn get(&self, _vm: &Vm) -> Value {
        self.slab.borrow().vals[self.i as usize].0
    }
    /// Obiekt pod uchwytem, o ile to obiekt.
    pub fn obj(&self, vm: &Vm) -> Option<ObjId> {
        self.get(vm).as_obj()
    }
}
impl Clone for Handle {
    fn clone(&self) -> Handle {
        let v = self.slab.borrow().vals[self.i as usize].0;
        Handle::new(&self.slab, v)
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        let mut s = self.slab.borrow_mut();
        s.vals[self.i as usize] = (Value::UNDEFINED, false);
        s.free.push(self.i);
    }
}
impl WeakHandle {
    /// Obiekt albo `None`, gdy został już odśmiecony.
    pub fn get(&self, vm: &Vm) -> Option<ObjId> {
        self.0.get(vm).as_obj()
    }
}

/// Czytelny opis wyjątku.
#[derive(Debug, Clone, Default)]
pub struct ErrorInfo {
    /// Np. `TypeError: x is not a function`.
    pub message: String,
    pub file: String,
    /// Wiersz i kolumna od 1; zero, gdy nieznane.
    pub line: u32,
    pub column: u32,
    /// Pełny stos w formacie Chrome; pusty dla wartości, które nie są błędami.
    pub stack: String,
}

/// Numer realmu, czyli osobnego zestawu obiektów globalnych (np. ramka `iframe`).
/// Wartość domyślna to pierwszy realm.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct RealmId(usize);

impl Throw {
    /// Wyjątek z dowolnej wartości.
    pub fn new(v: Value) -> Throw {
        Throw(v)
    }
    /// Skrypt przerwano (limit czasu, pamięci albo [`Vm::interrupter`]).
    pub fn is_termination(&self) -> bool {
        self.0.is_empty()
    }
    /// Rzucona wartość; undefined przy przerwaniu.
    pub fn value(&self) -> Value {
        self.0.or_undefined()
    }
}

impl Default for Vm {
    fn default() -> Vm {
        Vm::new()
    }
}

/// Domyślny budżet stosu Rusta. Główny wątek Windows ma tylko 1 MB.
const STACK_BUDGET: usize = if cfg!(windows) { 600 << 10 } else { 1 << 20 };

impl Vm {
    /// Nowy silnik z jednym realmem.
    pub fn new() -> Vm {
        let slab = || Rc::new(RefCell::new(HandleSlab { vals: Vec::new(), free: Vec::new() }));
        let seed = Instant::now();
        let mut vm = Vm {
            heap: heap::Heap::new(),
            stack: Vec::new(),
            stack_end: 0,
            regex_room: Default::default(),
            bare_protos: (0, 0, NONE),
            iter_places: [const { std::cell::Cell::new(((0, NONE), 0)) }; 2],
            top: 0,
            frames: Vec::new(),
            cur: Vm::empty_frame(),
            last_dst: 0,
            realm: 0,
            caller: 0,
            refuse_clone: None,
            realms: Vec::new(),
            jobs: VecDeque::new(),
            modules: Vec::new(),
            loader: None,
            import_meta: None,
            stack_limit: 0,
            stack_budget: STACK_BUDGET,
            entered: 0,
            deadline: None,
            interrupt: Arc::new(AtomicBool::new(false)),
            handles: slab(),
            weak: slab(),
            rejections: Vec::new(),
            errors: Vec::new(),
            join_stack: Vec::new(),
            symbols: Default::default(),
            rng: 0,
            tz: None,
            locale: "en-US".into(),
            gen_out: GenOut::Done,
            kept: Vec::new(),
            pinned: Vec::new(),
            clean_protos: 0,
            gc_stress: false,
            gc_gap: 0,
            can_block: false,
        };
        // Ziarno z losowego skrótu biblioteki standardowej i zegara.
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(seed.elapsed().as_nanos());
        vm.rng = h.finish() | 1;
        vm.new_realm();
        vm
    }
    /// Dodaje realm z własnymi obiektami wbudowanymi.
    pub fn new_realm(&mut self) -> RealmId {
        let mark = self.heap.temp.len();
        let global = self.heap.new_obj(ObjId::NONE, Kind::Ordinary);
        let r = builtins::create_realm(self, global);
        self.heap.temp.truncate(mark);
        RealmId(r)
    }
    /// Nowy realm, którego obiektem globalnym staje się `window`. To, co było pod tym numerem, przenosi się pod
    /// nowy razem ze swoim realmem, więc wszystkie dotychczasowe odwołania widzą odtąd nową stronę, jak `WindowProxy`.
    pub fn renew_realm(&mut self, window: ObjId) -> RealmId {
        self.vacate(window);
        let mark = self.heap.temp.len();
        let r = builtins::create_realm(self, window);
        self.heap.temp.truncate(mark);
        RealmId(r)
    }
    /// Przenosi zawartość obiektu pod nowy numer, a pod starym zostawia pusty obiekt.
    fn vacate(&mut self, o: ObjId) {
        let new = self.heap.new_obj(ObjId::NONE, Kind::Ordinary);
        // Odtąd trzyma go już realm, a wpis na dzienniku zatrzymałby starą stronę na zawsze.
        self.heap.temp.pop();
        self.heap.swap_objects(o, new);
        for r in self.realms.iter_mut().filter(|r| r.global == o) {
            r.global = new;
        }
    }
    /// Podstawia pod numer `window` obiekt gospodarza bez prototypu, np. okno strony z innej witryny.
    pub fn replace_window(&mut self, window: ObjId, class: Rc<dyn HostClass>, data: Box<dyn Any>) {
        self.vacate(window);
        self.heap.objs[window.0].kind = Kind::Host(Box::new(HostData { class, data, realm: self.realm as u16 }));
        self.heap.make_dict(window);
    }
    /// Odtąd realm żyje tylko tak długo, jak długo ktoś trzyma coś z niego.
    pub fn release_realm(&mut self, r: RealmId) {
        self.realms[r.0].pinned = false;
    }
    pub fn current_realm(&self) -> RealmId {
        RealmId(self.realm)
    }
    /// Realm kodu, który wywołał działającą teraz funkcję natywną.
    pub fn caller_realm(&self) -> RealmId {
        RealmId(self.caller)
    }
    /// Realm najbliższego wywołującego, który nie działa w bieżącym realmie. Bez takiego: bieżący.
    pub fn outer_realm(&self) -> RealmId {
        let own = self.realm;
        let other = self.frames.iter().skip(1).chain([&self.cur]).rev().map(|f| f.realm as usize).find(|&r| r != own);
        RealmId(other.unwrap_or(own))
    }
    /// Realm węzła albo innego obiektu gospodarza.
    pub fn realm_of(&self, v: Value) -> Option<RealmId> {
        self.home_realm(v.as_obj()?).map(RealmId)
    }
    /// Realm, w którym powstała funkcja.
    pub fn realm_of_function(&mut self, v: Value) -> Option<RealmId> {
        self.function_realm(v.as_obj()?).ok().map(RealmId)
    }
    pub fn realms_alive(&self) -> usize {
        self.realms.iter().filter(|r| !r.is_dead()).count()
    }
    /// Wykonuje `f` w podanym realmie.
    pub fn in_realm<T>(&mut self, r: RealmId, f: impl FnOnce(&mut Vm) -> T) -> T {
        let old = std::mem::replace(&mut self.realm, r.0);
        let out = f(self);
        self.realm = old;
        out
    }
    /// Obiekt globalny bieżącego realmu.
    pub fn global(&self) -> ObjId {
        self.realms[self.realm].global
    }

    // ----- życie wartości -----

    /// Wartości zwrócone przez silnik w trakcie `f` żyją do jego końca.
    pub fn scope<T>(&mut self, f: impl FnOnce(&mut Vm) -> T) -> T {
        let mark = self.heap.temp.len();
        let r = f(self);
        self.heap.temp.truncate(mark);
        r
    }
    pub fn handle(&self, v: impl Into<Value>) -> Handle {
        Handle::new(&self.handles, v.into())
    }
    pub fn weak_handle(&self, o: ObjId) -> WeakHandle {
        WeakHandle(Handle::new(&self.weak, Value::obj(o)))
    }

    // ----- uruchamianie -----

    /// Wejście z kodu gospodarza: ustala limit stosu względem bieżącego miejsca.
    pub(crate) fn enter_host<T>(&mut self, f: impl FnOnce(&mut Vm) -> JsResult<T>) -> JsResult<T> {
        if self.entered == 0 {
            self.stack_limit = stack_addr().saturating_sub(self.stack_budget);
            self.heap.fuel = 0;
        }
        self.entered += 1;
        let r = f(self);
        self.entered -= 1;
        r
    }
    /// Uruchamia skrypt w bieżącym realmie i zwraca jego wartość końcową.
    /// `name` (adres) trafia do komunikatów i stosów.
    pub fn eval(&mut self, src: &str, name: &str) -> JsResult {
        let s = self.compile(src, name)?;
        self.run(&s)
    }
    /// Sprawdza składnię skryptu i przygotowuje go do uruchomienia. Ciała funkcji
    /// kompilują się dopiero przy pierwszym wywołaniu.
    pub fn compile(&mut self, src: &str, name: &str) -> JsResult<Handle> {
        self.enter_host(|vm| {
            let opt = Options {
                module: false,
                eval: false,
                ctx: Ctx::default(),
                private_names: &[],
                stack_limit: vm.stack_limit,
            };
            let (t, _) = vm.compile_source(src.as_bytes().into(), name, opt, None)?;
            let f = vm.program_closure(t, heap::NONE, ObjId::NONE);
            Ok(vm.handle(f))
        })
    }
    /// Uruchamia skrypt z [`Vm::compile`].
    pub fn run(&mut self, script: &Handle) -> JsResult {
        let (f, this) = (script.get(self), Value::obj(self.global()));
        self.call_function(f, this, &[])
    }
    /// Wywołuje funkcję z kodu gospodarza (np. nasłuch zdarzenia).
    pub fn call_function(&mut self, f: Value, this: Value, args: &[Value]) -> JsResult {
        self.enter_host(|vm| vm.call(f, this, args))
    }
    /// Skrypt działający po tej chwili zostanie przerwany.
    pub fn set_deadline(&mut self, at: Option<Instant>) {
        self.deadline = at;
        self.heap.fuel = 0;
    }
    /// Flaga, którą można ustawić z innego wątku, żeby przerwać skrypt.
    /// Gospodarz sam ją potem gasi.
    pub fn interrupter(&self) -> Arc<AtomicBool> {
        self.interrupt.clone()
    }
    /// Limit pamięci sterty w bajtach (domyślnie 1 GB). Po przekroczeniu skrypt
    /// jest przerywany.
    pub fn set_memory_limit(&mut self, bytes: usize) {
        self.heap.limit = bytes;
    }
    /// Ile stosu Rusta mogą zająć zagnieżdżone wywołania (domyślnie ok. 1 MB).
    pub fn set_stack_budget(&mut self, bytes: usize) {
        self.stack_budget = bytes;
    }
    pub fn stats(&self) -> HeapStats {
        self.heap.stats()
    }
    /// Odśmiecanie przy każdej okazji; tylko do testów silnika.
    #[doc(hidden)]
    pub fn set_gc_stress(&mut self, on: bool) {
        self.gc_stress = on;
    }
    /// Pozwala na `Atomics.wait` (w wątku okna jest zabronione).
    pub fn set_can_block(&mut self, on: bool) {
        self.can_block = on;
    }
    /// Ustawia strefę czasową z danych w formacie TZif. Bez tego silnik czyta
    /// strefę systemu przy pierwszym użyciu. `false`, gdy dane są niepoprawne.
    pub fn set_time_zone(&mut self, name: &str, tzif: &[u8]) -> bool {
        let z = tz::Zone::parse(name, tzif);
        let ok = z.is_some();
        self.tz = z.map(Rc::new).or(self.tz.take());
        ok
    }
    /// Język domyślny dla `Intl` i metod `toLocale*String`, np. `pl-PL`.
    pub fn set_locale(&mut self, tag: &str) {
        self.locale = tag.into();
    }
    /// Obsługa `import()`.
    pub fn set_import_handler(&mut self, f: impl Fn(&mut Vm, ImportRequest) + 'static) {
        self.loader = Some(Rc::new(f));
    }
    /// Uzupełnianie `import.meta`: obiekt i nazwa modułu.
    pub fn set_import_meta_handler(&mut self, f: impl Fn(&mut Vm, ObjId, &str) + 'static) {
        self.import_meta = Some(Rc::new(f));
    }
    /// Dopisuje mikrozadanie (`queueMicrotask`).
    pub fn queue_microtask(&mut self, f: Value, args: &[Value]) {
        self.jobs.push_back(interp::Job::Call { func: f, args: args.to_vec() });
    }
    pub fn has_microtasks(&self) -> bool {
        !self.jobs.is_empty()
    }

    // ----- błędy -----

    pub(crate) fn report_error(&mut self, v: Value) {
        self.errors.push(self.handle(v));
    }
    /// Wyjątki z zadań, których nikt nie mógł złapać.
    pub fn take_errors(&mut self) -> Vec<Handle> {
        std::mem::take(&mut self.errors)
    }
    /// Obietnice odrzucone bez obsługi: obietnica i powód. Wywołuj po mikrozadaniach.
    pub fn take_rejections(&mut self) -> Vec<(Handle, Handle)> {
        let list = std::mem::take(&mut self.rejections);
        list.into_iter()
            .filter_map(|p| {
                let v = match self.promise_data(p) {
                    Some(d) if !d.handled => d.value,
                    _ => return None,
                };
                Some((self.handle(p), self.handle(v)))
            })
            .collect()
    }
    /// Stan obietnicy: `None`, gdy czeka, `Ok` lub `Err` z wartością po rozstrzygnięciu.
    pub fn promise_result(&mut self, p: ObjId) -> Option<Result<Value, Value>> {
        let d = self.promise_data(p)?;
        match d.state {
            PState::Pending => None,
            PState::Fulfilled => Some(Ok(d.value)),
            PState::Rejected => Some(Err(d.value)),
        }
    }
    /// Komunikat, miejsce i stos wyjątku. Nie uruchamia kodu strony.
    pub fn describe(&mut self, e: Throw) -> ErrorInfo {
        if e.is_termination() {
            return ErrorInfo { message: "Script terminated".into(), ..ErrorInfo::default() };
        }
        let mut info = ErrorInfo { message: self.error_text(e.0), ..ErrorInfo::default() };
        if let Some(o) = e.0.as_obj()
            && let Kind::Error(t) = &self.heap.objs[o.0].kind
        {
            if let Some(f) = t.first() {
                (info.line, info.column) = f.script.line_col(f.pos);
                info.file = f.script.name.clone();
            }
            info.stack = self.stack_text(o);
        } else if let Some(s) = e.0.as_obj().and_then(|o| self.own(o, atoms::stack)).and_then(|p| p.v.as_str()) {
            // `DOMException` nie jest wbudowanym błędem, ale też wie, skąd się wziął.
            info.stack = self.text(s);
        }
        info
    }

    // ----- obiekty -----

    /// Pusty obiekt `{}`.
    pub fn object(&mut self) -> ObjId {
        self.new_object()
    }
    /// Pusty obiekt o podanym prototypie.
    pub fn object_with_proto(&mut self, proto: Option<ObjId>) -> ObjId {
        self.heap.new_obj(proto.unwrap_or(ObjId::NONE), Kind::Ordinary)
    }
    pub fn array(&mut self, items: Vec<Value>) -> ObjId {
        self.new_array(items)
    }
    /// Elementy obiektu iterowalnego (tablicy, `Set` itd.).
    pub fn iterate(&mut self, v: Value) -> JsResult<Vec<Value>> {
        self.collect_iter(v)
    }
    pub fn is_function(&self, v: Value) -> bool {
        self.is_callable(v)
    }
    /// Zmienia prototyp obiektu (np. przy budowie hierarchii DOM).
    pub fn set_prototype(&mut self, o: ObjId, proto: Option<ObjId>) {
        self.heap.set_proto(o, proto.unwrap_or(ObjId::NONE));
    }
    pub fn prototype(&self, o: ObjId) -> Option<ObjId> {
        self.heap.proto_of(o).some()
    }
    /// Prototyp dla obiektu tworzonego konstruktorem gospodarza: uwzględnia klasy
    /// pochodne (`class X extends HTMLElement`).
    pub fn proto_for(&mut self, a: &Args, default: ObjId) -> JsResult<ObjId> {
        match a.new_target.as_obj() {
            Some(f) => Ok(self.get(f, atoms::prototype)?.as_obj().unwrap_or(default)),
            None => Ok(default),
        }
    }
    /// Funkcja gospodarza; domknięcie może przechwytywać dane Rusta.
    pub fn function(&mut self, name: &str, len: u8, f: impl Fn(&mut Vm, Args) -> JsResult + 'static) -> ObjId {
        self.host_fn(name, len, 0, false, Rc::new(f))
    }
    fn host_fn(&mut self, name: &str, len: u8, prefix: u8, ctor: bool, f: Rc<object::HostCall>) -> ObjId {
        let name = self.heap.key(name);
        // Pole `f` w `Native` jest tu nieużywane.
        let n = Native { f: builtins::nothing, name, len, ctor, prefix, realm: self.realm as u16, host: false };
        let proto = self.intr(builtins::I::FunctionProto);
        let o = self.heap.new_obj(proto, Kind::HostFn(Box::new(HostFn { f, n })));
        self.heap.objs[o.0].flags |= Obj::LAZY;
        o
    }
    /// Dodaje metodę do obiektu (zwykle prototypu lub obiektu globalnego).
    pub fn define_fn(&mut self, o: ObjId, name: &str, len: u8, f: impl Fn(&mut Vm, Args) -> JsResult + 'static) -> ObjId {
        let v = self.function(name, len, f);
        // Metody interfejsów WebIDL są wyliczalne.
        self.define_value(o, name, Value::obj(v), true);
        v
    }
    /// Dodaje właściwość z getterem i opcjonalnym setterem.
    pub fn define_accessor(
        &mut self,
        o: ObjId,
        name: &str,
        get: impl Fn(&mut Vm, Args) -> JsResult + 'static,
        set: Option<NativeFn>,
    ) {
        let g = self.host_fn(name, 0, 1, false, Rc::new(get));
        let s = set.map(|s| Value::obj(self.host_fn(name, 1, 2, false, Rc::new(s))));
        let key = self.heap.key(name);
        let d = Desc { get: Some(Value::obj(g)), set: s, flags: E | C, mask: E | C, ..Desc::default() };
        let _ = self.define(o, key, &d);
    }
    /// Definiuje zwykłą właściwość; `enumerable` decyduje o widoczności w `for-in`.
    pub fn define_value(&mut self, o: ObjId, name: &str, v: Value, enumerable: bool) {
        let key = self.heap.key(name);
        let _ = self.define(o, key, &Desc::data(v, if enumerable { WEC } else { WC }));
    }
    /// Stała, np. `Node.ELEMENT_NODE`.
    pub fn define_const(&mut self, o: ObjId, name: &str, v: Value) {
        let key = self.heap.key(name);
        let _ = self.define(o, key, &Desc::data(v, E));
    }
    /// Tworzy konstruktor z prototypem i zapisuje go w obiekcie globalnym.
    /// Zwraca konstruktor i prototyp. `Args::is_new` mówi, czy użyto `new`.
    pub fn define_class(
        &mut self,
        name: &str,
        len: u8,
        parent: Option<(ObjId, ObjId)>,
        f: impl Fn(&mut Vm, Args) -> JsResult + 'static,
    ) -> (ObjId, ObjId) {
        let object_proto = self.intr(builtins::I::ObjectProto);
        let ctor = self.host_fn(name, len, 0, true, Rc::new(f));
        let proto = self.heap.new_obj(parent.map_or(object_proto, |p| p.1), Kind::Ordinary);
        if let Some((c, _)) = parent {
            self.heap.set_proto(ctor, c);
        }
        self.materialize(ctor);
        self.heap.add_prop(ctor, atoms::prototype, Value::obj(proto), 0);
        self.heap.add_prop(proto, atoms::constructor, Value::obj(ctor), WC);
        let tag = self.string(name);
        self.heap.add_prop(proto, atoms::sym_to_string_tag, tag, C);
        let g = self.global();
        self.define_value(g, name, Value::obj(ctor), false);
        (ctor, proto)
    }
    /// Obiekt z danymi Rusta i zachowaniem klasy `class`.
    pub fn new_host_object(&mut self, class: Rc<dyn HostClass>, proto: ObjId, data: Box<dyn Any>) -> ObjId {
        let exotic = class.exotic();
        let o = self.heap.new_obj(proto, Kind::Host(Box::new(HostData { class, data, realm: self.realm as u16 })));
        if exotic {
            // Własna klasa pól, żeby pamięci podręczne nie pomyliły go ze zwykłym.
            self.heap.make_dict(o);
        }
        o
    }
    /// Dane obiektu gospodarza, o ile są typu `T`.
    pub fn host_data<T: 'static>(&self, v: impl Into<Value>) -> Option<&T> {
        match &self.heap.objs[v.into().as_obj()?.0].kind {
            Kind::Host(h) => h.data.downcast_ref(),
            _ => None,
        }
    }
    pub fn host_data_mut<T: 'static>(&mut self, v: impl Into<Value>) -> Option<&mut T> {
        match &mut self.heap.objs[v.into().as_obj()?.0].kind {
            Kind::Host(h) => h.data.downcast_mut(),
            _ => None,
        }
    }
    /// Klucz ukrytych pól: niewidoczny dla kodu strony.
    pub fn private_key(&mut self, name: &str) -> PropKey {
        // Realmy jednego silnika mają wspólne klucze, bo ich obiekty się spotykają.
        if let Some(k) = self.pinned.iter().find(|p| *p.0 == *name) {
            return k.1;
        }
        let desc = self.heap.str_from(name);
        let v = self.heap.new_symbol(Some(desc), true, false);
        // Klucz trzyma gospodarz, więc symbol musi żyć zawsze.
        let key = PropKey(v.as_sym().unwrap_or(0));
        self.pinned.push((name.into(), key, self.handle(v)));
        key
    }
    /// Zapisuje wartość w ukrytym polu obiektu.
    pub fn set_hidden(&mut self, o: ObjId, key: PropKey, v: Value) {
        match self.heap.find(self.heap.objs[o.0].shape, key) {
            Some((slot, _)) => self.heap.objs[o.0].slots[slot as usize] = v,
            None => self.heap.add_prop(o, key, v, W),
        }
    }
    pub fn hidden(&self, o: ObjId, key: PropKey) -> Value {
        match self.heap.find(self.heap.objs[o.0].shape, key) {
            Some((slot, _)) => self.heap.objs[o.0].slots[slot as usize],
            None => Value::UNDEFINED,
        }
    }
    /// Klucz symbolu `Symbol.iterator`, potrzebny obiektom iterowalnym gospodarza.
    pub fn iterator_symbol() -> PropKey {
        atoms::sym_iterator
    }
    /// Funkcja `Array.prototype.values`: iterator obiektów z `length` i indeksami.
    pub fn array_values_fn(&self) -> Value {
        Value::obj(self.intr(builtins::I::ArrayValues))
    }

    /// Bezpośrednie `eval` w funkcji strony.
    pub(crate) fn direct_eval(&mut self, src: Value, site: &code::EvalSite, strict: bool) -> JsResult {
        let Some(s) = src.as_str() else { return Ok(src) };
        let bytes: Rc<[u8]> = self.heap.flat(s).to_wtf8().into();
        let mut names = Vec::new();
        let mut scope = site.scope.as_ref();
        while let Some(i) = scope {
            names.extend(i.vars.iter().map(|v| v.name));
            scope = i.parent.as_ref();
        }
        let ctx = Ctx { strict, ..site.ctx };
        let opt =
            Options { module: false, eval: true, ctx, private_names: &names, stack_limit: self.stack_limit };
        let outer = compiler::Outer { scope: site.scope.clone(), ctx, eval: true };
        let (t, _) = self.compile_source(bytes, "eval", opt, Some(outer))?;
        let home = match self.cur.func.some().map(|f| &self.heap.objs[f.0].kind) {
            Some(Kind::Function(Closure { home, .. })) => *home,
            _ => ObjId::NONE,
        };
        let f = self.program_closure(t, self.cur.env, home);
        let this = self.stack[self.cur.base - 1].or_undefined();
        self.call(Value::obj(f), this, &[])
    }
    /// `eval` wywołany pośrednio działa w zakresie globalnym.
    pub(crate) fn indirect_eval(&mut self, src: Value) -> JsResult {
        let Some(s) = src.as_str() else { return Ok(src) };
        let bytes: Rc<[u8]> = self.heap.flat(s).to_wtf8().into();
        let ctx = Ctx::default();
        let opt = Options { module: false, eval: true, ctx, private_names: &[], stack_limit: self.stack_limit };
        let outer = compiler::Outer { scope: None, ctx, eval: true };
        let (t, _) = self.compile_source(bytes, "eval", opt, Some(outer))?;
        let f = self.program_closure(t, heap::NONE, ObjId::NONE);
        let this = Value::obj(self.global());
        self.call(Value::obj(f), this, &[])
    }
}
