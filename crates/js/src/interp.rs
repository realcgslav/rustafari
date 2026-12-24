//! Maszyna wirtualna: ramki, wywołania i pętla interpretera.
//!
//! Wywołanie funkcji JS z kodu JS nie zagnieżdża wywołań Rusta: rejestry nowej
//! ramki zaczynają się tam, gdzie wołający położył argumenty. Rekurencja Rusta
//! powstaje tylko przez funkcje natywne i ma limit adresu stosu.

use crate::ast::FnKind;
use crate::atoms;
use crate::builtins::I;
use crate::code::*;
use crate::compiler::{self, VAL_THROW};
use crate::heap::{C, E, FxMap, Heap, Marker, NONE, W, WC, WEC};
use crate::modules::Module;
use crate::object::*;
use crate::parser::stack_addr;
use crate::props::Desc;
use crate::value::{ObjId, PropKey, StrId, Value};
use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Argumenty wywołania funkcji natywnej. Same wartości leżą na stosie maszyny.
#[derive(Clone, Copy)]
pub struct Args {
    pub callee: ObjId,
    pub this: Value,
    /// Funkcja, na której użyto `new`, albo undefined przy zwykłym wywołaniu.
    pub new_target: Value,
    base: usize,
    argc: usize,
}

impl Args {
    /// Te same argumenty dla innego obiektu.
    pub fn with_this(self, this: Value) -> Args {
        Args { this, ..self }
    }

    /// Argument o numerze `i` albo undefined.
    #[inline]
    pub fn at(&self, vm: &Vm, i: usize) -> Value {
        if i < self.argc { vm.stack[self.base + i] } else { Value::UNDEFINED }
    }
    pub fn len(&self) -> usize {
        self.argc
    }
    pub fn is_empty(&self) -> bool {
        self.argc == 0
    }
    /// Kopia argumentów od `from`.
    pub fn rest(&self, vm: &Vm, from: usize) -> Vec<Value> {
        (from..self.argc).map(|i| self.at(vm, i)).collect()
    }
    pub fn is_new(&self) -> bool {
        !self.new_target.is_undefined()
    }
}

/// Wynik ramki wraca do Rusta, a nie do kodu JS.
pub(crate) const F_ENTRY: u8 = 1;
const F_CTOR: u8 = 2;

#[derive(Clone)]
pub(crate) struct Frame {
    pub code: Rc<Code>,
    pub func: ObjId,
    pub base: usize,
    pub pc: u32,
    pub env: u32,
    pub envs: u16,
    pub dst: R,
    pub flags: u8,
    pub realm: u16,
    /// Obiekt generatora albo wstrzymanej funkcji asynchronicznej.
    pub gen_obj: ObjId,
    pub new_target: Value,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum GenOut {
    Yield,
    /// Gotowy wynik iteratora wewnętrznego z `yield*`.
    Raw,
    Done,
}

pub(crate) struct LexVar {
    pub value: Value,
    pub is_const: bool,
}

pub(crate) struct Realm {
    pub global: ObjId,
    pub lex: FxMap<PropKey, u32>,
    pub lex_vals: Vec<LexVar>,
    pub intr: Vec<ObjId>,
    pub object_shape: u32,
    pub array_shape: u32,
    pub function_shape: u32,
    /// Klasa obiektów `{value, done}`.
    pub result_shape: u32,
    /// Klasa nowych wyrażeń regularnych i pierwotne pola ich prototypu: gdy się
    /// zgadzają, można pominąć wywołania, które mogłaby podmienić strona.
    pub regexp_shape: u32,
    pub regexp_slots: Vec<Value>,
    /// Ten sam gospodarz raz jako dane, a raz jako uczestnik odśmiecania.
    pub data: Option<Rc<dyn std::any::Any>>,
    pub host: Option<Rc<dyn crate::object::Embedder>>,
    /// Czy realm żyje, nawet gdy nikt go nie wskazuje. Realm zamkniętej ramki żyje, póki ktoś trzyma coś z niego.
    pub pinned: bool,
}

impl Realm {
    /// Miejsce po realmie, którego już nikt nie używa.
    fn dead() -> Realm {
        Realm {
            global: ObjId::NONE,
            lex: Default::default(),
            lex_vals: Vec::new(),
            intr: Vec::new(),
            object_shape: NONE,
            array_shape: NONE,
            function_shape: NONE,
            result_shape: NONE,
            regexp_shape: NONE,
            regexp_slots: Vec::new(),
            data: None,
            host: None,
            pinned: false,
        }
    }
    pub fn is_dead(&self) -> bool {
        self.global.is_none()
    }
    fn trace(&self, m: &mut Marker, h: &Heap) {
        m.obj(self.global);
        self.intr.iter().for_each(|&o| m.obj(o));
        self.lex.keys().for_each(|&k| m.key(k));
        self.lex_vals.iter().for_each(|v| m.value(v.value));
        m.values(&self.regexp_slots);
        for s in [self.object_shape, self.array_shape, self.function_shape, self.result_shape, self.regexp_shape] {
            m.shape(s, h);
        }
    }
}

pub(crate) enum Job {
    Reaction { reaction: Reaction, ok: bool, value: Value },
    Thenable { promise: ObjId, thenable: Value, then: Value },
    Call { func: Value, args: Vec<Value> },
}

pub(crate) struct HandleSlab {
    pub vals: Vec<(Value, bool)>,
    pub free: Vec<u32>,
}

/// Silnik JavaScript: sterta, realmy i stan wykonania. Zobacz opis w [`crate`].
pub struct Vm {
    pub(crate) heap: Heap,
    pub(crate) stack: Vec<Value>,
    /// Pierwsze wolne miejsce stosu dla wywołań z Rusta.
    pub(crate) top: usize,
    pub(crate) frames: Vec<Frame>,
    pub(crate) cur: Frame,
    /// Rejestr wołającego na wynik ostatnio zdjętej ramki.
    pub(crate) last_dst: R,
    pub(crate) realm: usize,
    /// Realm kodu, który wywołał bieżącą funkcję natywną.
    pub(crate) caller: usize,
    /// Wyjątek gospodarza dla wartości, których nie da się skopiować.
    pub(crate) refuse_clone: Option<fn(&mut Vm) -> Throw>,
    pub(crate) realms: Vec<Realm>,
    pub(crate) jobs: VecDeque<Job>,
    pub(crate) modules: Vec<Module>,
    pub(crate) loader: Option<Rc<crate::modules::LoaderFn>>,
    pub(crate) import_meta: Option<Rc<crate::modules::MetaFn>>,
    pub(crate) stack_limit: usize,
    pub(crate) stack_budget: usize,
    pub(crate) entered: u32,
    pub(crate) deadline: Option<Instant>,
    pub(crate) interrupt: Arc<AtomicBool>,
    pub(crate) handles: Rc<std::cell::RefCell<HandleSlab>>,
    pub(crate) weak: Rc<std::cell::RefCell<HandleSlab>>,
    pub(crate) rejections: Vec<ObjId>,
    pub(crate) errors: Vec<crate::Handle>,
    /// Tablice, które właśnie zamieniamy na napis.
    pub(crate) join_stack: Vec<ObjId>,
    pub(crate) symbols: FxMap<StrId, u32>,
    pub(crate) rng: u64,
    pub(crate) tz: Option<Rc<crate::tz::Zone>>,
    pub(crate) locale: String,
    /// Co oddał ostatnio wznowiony generator.
    pub(crate) gen_out: GenOut,
    /// Odczytane przez `WeakRef.deref()`: żyją do końca zadania.
    pub(crate) kept: Vec<Value>,
    /// Symbole kluczy ukrytych pól gospodarza.
    pub(crate) pinned: Vec<(Box<str>, PropKey, crate::Handle)>,
    /// `proto_epoch`, przy którym prototypy tablic nie miały indeksów.
    pub(crate) clean_protos: u32,
    pub(crate) gc_stress: bool,
    pub(crate) gc_gap: u32,
    pub(crate) can_block: bool,
}

const FUEL: i32 = 5_000;
const MAX_FRAMES: usize = 9_000;
const MAX_STACK: usize = 1 << 20;
/// Znacznik w `Ic::shape`: zmienna leksykalna skryptu.
const LEX: u32 = NONE - 1;

macro_rules! arith {
    ($vm:ident, $base:ident, $dst:expr, $a:expr, $b:expr, $int:ident, $f:tt, $op:expr) => {{
        let (a, b) = ($vm.stack[$base + $a as usize], $vm.stack[$base + $b as usize]);
        let v = if let (Some(x), Some(y)) = (a.as_int(), b.as_int()) {
            match x.$int(y) {
                Some(r) => Value::int(r),
                None => Value::num(x as f64 $f y as f64),
            }
        } else if let (Some(x), Some(y)) = (a.as_num(), b.as_num()) {
            Value::num(x $f y)
        } else {
            $op($vm, a, b)?
        };
        $vm.stack[$base + $dst as usize] = v;
    }};
}
macro_rules! bitop {
    ($vm:ident, $base:ident, $dst:expr, $a:expr, $b:expr, $f:expr, $slow:expr) => {{
        let (a, b) = ($vm.stack[$base + $a as usize], $vm.stack[$base + $b as usize]);
        let v = if let (Some(x), Some(y)) = (a.as_int(), b.as_int()) {
            $f(x, y)
        } else {
            $vm.bit_op(a, b, $slow)?
        };
        $vm.stack[$base + $dst as usize] = v;
    }};
}

impl Vm {
    pub(crate) fn empty_frame() -> Frame {
        Frame {
            code: Rc::new(Code::default()),
            func: ObjId::NONE,
            base: 2,
            pc: 0,
            env: NONE,
            envs: 0,
            dst: 0,
            flags: F_ENTRY,
            realm: 0,
            gen_obj: ObjId::NONE,
            new_target: Value::UNDEFINED,
        }
    }

    // ----- wywołania -----

    /// Wywołuje funkcję. Wynik jest bezpieczny do końca bieżącej funkcji natywnej.
    pub fn call(&mut self, f: Value, this: Value, args: &[Value]) -> JsResult {
        let at = self.push_call(f, this, args)?;
        self.invoke(at, args.len(), Value::UNDEFINED)
    }
    /// Operator `new` z podanym `new.target`.
    pub fn construct(&mut self, f: ObjId, args: &[Value], new_target: ObjId) -> JsResult<ObjId> {
        let at = self.push_call(Value::obj(f), Value::EMPTY, args)?;
        let v = self.invoke(at, args.len(), Value::obj(new_target))?;
        v.as_obj().ok_or_else(|| self.type_error("Constructor did not return an object"))
    }
    fn push_call(&mut self, f: Value, this: Value, args: &[Value]) -> JsResult<usize> {
        let at = self.top;
        self.reserve(at + 2 + args.len())?;
        self.stack[at] = f;
        self.stack[at + 1] = this;
        self.stack[at + 2..at + 2 + args.len()].copy_from_slice(args);
        Ok(at)
    }
    pub(crate) fn reserve(&mut self, n: usize) -> JsResult<()> {
        if n > self.stack.len() {
            if n > MAX_STACK {
                return Err(self.range_error("Maximum call stack size exceeded"));
            }
            self.stack.resize((n * 2).clamp(1024, MAX_STACK), Value::UNDEFINED);
        }
        Ok(())
    }
    pub(crate) fn guard(&mut self) -> JsResult<()> {
        if stack_addr() < self.stack_limit {
            return Err(self.range_error("Maximum call stack size exceeded"));
        }
        Ok(())
    }
    /// Wywołuje to, co leży na stosie od `at`: funkcja, `this`, argumenty.
    pub(crate) fn invoke(&mut self, at: usize, argc: usize, nt: Value) -> JsResult {
        self.guard()?;
        let (top, realm) = (self.top, self.realm);
        let r = self.enter(at, argc, nt, 0, F_ENTRY).and_then(|v| match v {
            Some(v) => Ok(v),
            None => self.interpret(),
        });
        self.top = top;
        self.realm = realm;
        let (Ok(v) | Err(Throw(v))) = r;
        self.heap.temp.push(v);
        r
    }

    /// Rozpoczyna wywołanie. `None`: weszliśmy w nową ramkę JS. `Some`: funkcja
    /// natywna już się wykonała.
    fn enter(&mut self, at: usize, mut argc: usize, nt: Value, dst: R, flags: u8) -> JsResult<Option<Value>> {
        let ctor = !nt.is_undefined();
        for _ in 0..1000 {
            let f = self.stack[at];
            let Some(fo) = f.as_obj() else { return Err(self.not_callable(f, ctor)) };
            match &self.heap.objs[fo.0].kind {
                Kind::Function(c) => {
                    let (tpl, env, fields, realm) = (c.tpl.clone(), c.env, c.fields, c.realm);
                    if ctor && !is_ctor_kind(&tpl) {
                        return Err(self.not_callable(f, true));
                    }
                    if !ctor && tpl.is_class {
                        let name = self.key_text(tpl.name);
                        // Błąd pochodzi z realmu klasy, a nie wywołującego.
                        let old = std::mem::replace(&mut self.realm, realm as usize);
                        let e = self.type_error(&format!("Class constructor {name} cannot be invoked without 'new'"));
                        self.realm = old;
                        return Err(e);
                    }
                    let code = self.code_of(&tpl)?;
                    let base = at + 2;
                    if self.frames.len() >= MAX_FRAMES {
                        return Err(self.range_error("Maximum call stack size exceeded"));
                    }
                    self.reserve(base + (code.nregs as usize).max(argc) + 1)?;
                    if ctor {
                        if code.derived {
                            self.stack[at + 1] = Value::EMPTY;
                        } else {
                            let proto = self.proto_from_ctor(nt, I::ObjectProto)?;
                            let o = self.heap.new_obj(proto, Kind::Ordinary);
                            self.stack[at + 1] = Value::obj(o);
                            if !fields.is_none() {
                                let top = std::mem::replace(&mut self.top, base + argc);
                                let r = self.call(Value::obj(fields), Value::obj(o), &[]);
                                self.top = top;
                                r?;
                            }
                        }
                    } else if !code.strict && !self.stack[at + 1].is_object() {
                        self.stack[at + 1] = self.sloppy_this(self.stack[at + 1], realm);
                    }
                    self.push_frame(code, fo, base, argc, env, nt, dst, flags | if ctor { F_CTOR } else { 0 }, realm);
                    return Ok(None);
                }
                Kind::Native(n) => {
                    let n = *n;
                    if ctor && !n.ctor {
                        return Err(self.not_callable(f, true));
                    }
                    let realm = self.native_realm(&n, at);
                    return self.call_native(n.f, realm, fo, at, argc, nt).map(Some);
                }
                Kind::NativeWith(n) => {
                    let n = n.n;
                    if ctor && !n.ctor {
                        return Err(self.not_callable(f, true));
                    }
                    let realm = self.native_realm(&n, at);
                    return self.call_native(n.f, realm, fo, at, argc, nt).map(Some);
                }
                Kind::HostFn(h) => {
                    let (g, n) = (h.f.clone(), h.n);
                    if ctor && !n.ctor {
                        return Err(self.not_callable(f, true));
                    }
                    return self.call_native(|vm, a| g(vm, a), n.realm, fo, at, argc, nt).map(Some);
                }
                Kind::Bound(b) => {
                    let (target, this, extra) = (b.target, b.this, b.args.clone());
                    let k = extra.len();
                    self.reserve(at + 2 + argc + k)?;
                    self.stack.copy_within(at + 2..at + 2 + argc, at + 2 + k);
                    self.stack[at + 2..at + 2 + k].copy_from_slice(&extra);
                    argc += k;
                    self.stack[at] = Value::obj(target);
                    self.stack[at + 1] = this;
                    if ctor && nt == f {
                        // `new.target` funkcji związanej to jej cel.
                        return self.enter(at, argc, Value::obj(target), dst, flags);
                    }
                }
                Kind::Proxy(p) => {
                    if !(if ctor { p.ctor } else { p.callable }) {
                        return Err(self.not_callable(f, ctor));
                    }
                    let args = self.stack[at + 2..at + 2 + argc].to_vec();
                    let this = self.stack[at + 1];
                    let top = std::mem::replace(&mut self.top, at + 2 + argc);
                    let r = self.proxy_call(fo, this, args, nt);
                    self.top = top;
                    return r.map(Some);
                }
                _ => return Err(self.not_callable(f, ctor)),
            }
        }
        Err(self.range_error("Maximum call stack size exceeded"))
    }
    /// Realm, w którym ma działać funkcja natywna. Metoda węzła z innej ramki potrzebuje dokumentu tej ramki.
    #[inline]
    fn native_realm(&self, n: &Native, at: usize) -> u16 {
        if !n.host || self.realms.len() == 1 {
            return n.realm;
        }
        self.stack[at + 1].as_obj().and_then(|o| self.home_realm(o)).map_or(n.realm, |r| r as u16)
    }
    /// Realm obiektu gospodarza.
    pub(crate) fn home_realm(&self, o: ObjId) -> Option<usize> {
        match &self.heap.objs[o.0].kind {
            Kind::Foreign(tag, _) => Some((tag >> 8) as usize),
            Kind::Host(h) => Some(h.realm as usize),
            _ => None,
        }
    }
    fn call_native(
        &mut self,
        f: impl Fn(&mut Vm, Args) -> JsResult,
        realm: u16,
        callee: ObjId,
        at: usize,
        argc: usize,
        new_target: Value,
    ) -> JsResult {
        self.guard()?;
        let (top, old_realm, mark) = (self.top, self.realm, self.heap.temp.len());
        self.top = at + 2 + argc;
        self.realm = realm as usize;
        let caller = std::mem::replace(&mut self.caller, old_realm);
        let this = self.stack[at + 1];
        let r = f(self, Args { callee, this, new_target, base: at + 2, argc });
        self.caller = caller;
        self.top = top;
        self.realm = old_realm;
        self.heap.temp.truncate(mark);
        let (Ok(v) | Err(Throw(v))) = r;
        self.heap.temp.push(v);
        r
    }
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn push_frame(
        &mut self,
        code: Rc<Code>,
        func: ObjId,
        base: usize,
        argc: usize,
        env: u32,
        new_target: Value,
        dst: R,
        flags: u8,
        realm: u16,
    ) {
        let (np, nregs) = (code.nparams as usize, code.nregs as usize);
        // Obiekt `arguments` i reszta parametrów powstają, zanim zmienne lokalne
        // zajmą miejsce nadmiarowych argumentów.
        let mut extra = [None, None];
        if code.args_reg.is_some() || code.rest_reg.is_some() {
            if let Some(r) = code.args_reg {
                extra[0] = Some((r, self.make_arguments(func, base, argc, code.strict, realm)));
            }
            if let Some(r) = code.rest_reg {
                let items = if argc > np { self.stack[base + np..base + argc].to_vec() } else { Vec::new() };
                extra[1] = Some((r, Value::obj(self.new_array_in(items, realm as usize))));
            }
        }
        self.stack[base + argc.min(np)..base + nregs].fill(Value::UNDEFINED);
        for (r, v) in extra.into_iter().flatten() {
            self.stack[base + r as usize] = v;
        }
        self.top = base + nregs;
        self.realm = realm as usize;
        let f = Frame { code, func, base, pc: 0, env, envs: 0, dst, flags, realm, gen_obj: ObjId::NONE, new_target };
        self.frames.push(std::mem::replace(&mut self.cur, f));
    }
    fn make_arguments(&mut self, func: ObjId, base: usize, argc: usize, strict: bool, realm: u16) -> Value {
        let elems = self.stack[base..base + argc].to_vec();
        let sloppy = !strict
            && matches!(&self.heap.objs[func.0].kind, Kind::Function(c) if c.tpl.func.simple);
        let data = ArgsData { elems, env: NONE, slots: Vec::new(), attrs: Vec::new() };
        let r = &self.realms[realm as usize];
        let (proto, values) = (r.intr[I::ObjectProto as usize], r.intr[I::ArrayValues as usize]);
        let thrower = r.intr[I::ThrowTypeError as usize];
        let o = self.heap.new_obj(proto, Kind::Arguments(Box::new(data)));
        self.heap.add_prop(o, atoms::length, Value::int(argc as i32), WC);
        self.heap.add_prop(o, atoms::sym_iterator, Value::obj(values), WC);
        if sloppy {
            self.heap.add_prop(o, atoms::callee, Value::obj(func), WC);
        } else {
            let t = Value::obj(thrower);
            let a = self.heap.new_obj(ObjId::NONE, Kind::Accessor(t, t));
            self.heap.add_prop(o, atoms::callee, Value::accessor(a), ACC_ONLY);
        }
        Value::obj(o)
    }
    fn sloppy_this(&mut self, this: Value, realm: u16) -> Value {
        if this.is_nullish() {
            return Value::obj(self.realms[realm as usize].global);
        }
        let old = std::mem::replace(&mut self.realm, realm as usize);
        let v = self.to_object(this).map_or(this, Value::obj);
        self.realm = old;
        v
    }
    pub(crate) fn code_of(&mut self, t: &Rc<Template>) -> JsResult<Rc<Code>> {
        if let Some(c) = &*t.code.borrow() {
            c.used.set(self.heap.gc_count);
            return Ok(c.clone());
        }
        let code = compiler::compile_function(&mut self.heap, t, self.stack_limit)
            .map_err(|e| self.compile_error(&t.script, e))?;
        code.used.set(self.heap.gc_count);
        self.heap.charge(code.bytes());
        *t.code.borrow_mut() = Some(code.clone());
        Ok(code)
    }

    // ----- pętla główna -----

    /// Wykonuje bieżącą ramkę, aż wróci ta, od której zaczęło się wejście z Rusta.
    pub(crate) fn interpret(&mut self) -> JsResult {
        self.run_from(None)
    }
    /// Jak `run`, ale zaczyna od rzucenia wyjątku w miejscu wstrzymania.
    pub(crate) fn run_from(&mut self, mut pending: Option<Throw>) -> JsResult {
        let mark = self.heap.temp.len();
        loop {
            let e = match pending.take() {
                Some(e) => e,
                None => match self.exec(mark) {
                    Ok(v) => return Ok(v),
                    Err(e) => e,
                },
            };
            // Szukamy obsługi wyjątku w kolejnych ramkach.
            loop {
                let pc = self.cur.pc.wrapping_sub(1);
                let found = if e.0.is_empty() {
                    None
                } else {
                    self.cur.code.handlers.iter().find(|h| h.start <= pc && pc < h.end).copied()
                };
                if let Some(h) = found {
                    while self.cur.envs > h.envs {
                        self.cur.env = self.heap.envs[self.cur.env].parent;
                        self.cur.envs -= 1;
                    }
                    self.stack[self.cur.base + h.reg as usize] = e.0;
                    self.cur.pc = h.target;
                    break;
                }
                let async_result = if e.0.is_empty() { self.abandon_gen() } else { self.frame_threw(e) };
                let entry = self.pop_frame();
                match async_result {
                    // Funkcja asynchroniczna nie rzuca, tylko odrzuca obietnicę.
                    Some(v) if entry => return Ok(v),
                    Some(v) => {
                        let dst = self.last_dst;
                        self.stack[self.cur.base + dst as usize] = v;
                        break;
                    }
                    None if entry => return Err(e),
                    None => {}
                }
            }
        }
    }
    /// Zdejmuje ramkę; `true`, gdy wynik należy do wołającego z Rusta.
    pub(crate) fn pop_frame(&mut self) -> bool {
        let f = match self.frames.pop() {
            Some(f) => std::mem::replace(&mut self.cur, f),
            None => std::mem::replace(&mut self.cur, Self::empty_frame()),
        };
        self.last_dst = f.dst;
        self.realm = self.cur.realm as usize;
        self.top = self.cur.base + self.cur.code.nregs as usize;
        f.flags & F_ENTRY != 0
    }
    /// Odstęp między odśmiecaniami próbnymi: gęsto na początku, potem coraz rzadziej,
    /// żeby długie testy też się kończyły.
    fn stress_gap(&mut self) -> i32 {
        self.gc_gap += 1;
        5 + (self.gc_gap / 100) as i32
    }
    /// Punkt bezpieczny: odśmiecanie, limit czasu i przerwanie z zewnątrz.
    #[cold]
    pub(crate) fn safepoint(&mut self) -> JsResult<()> {
        self.heap.fuel = if self.gc_stress { self.stress_gap() } else { FUEL };
        let h = &self.heap;
        if h.debt > h.threshold || self.gc_stress {
            self.collect_garbage();
        }
        let late = self.deadline.is_some_and(|d| Instant::now() >= d);
        if late || self.interrupt.load(Ordering::Relaxed) || self.heap.live_bytes + self.heap.debt > self.heap.limit {
            return Err(Throw(Value::EMPTY));
        }
        Ok(())
    }
    /// Wywoływane w pętlach funkcji natywnych, żeby dało się je przerwać.
    #[inline]
    pub(crate) fn tick(&mut self) -> JsResult<()> {
        self.heap.fuel -= 1;
        if self.heap.fuel < 0 { self.safepoint() } else { Ok(()) }
    }
    /// Odśmiecanie między zadaniami. Krótkie zadanie bez pętli i wywołań nie trafia na żaden punkt bezpieczny,
    /// więc strona złożona z samych takich zadań nigdy nie oddałaby pamięci.
    pub fn collect_if_due(&mut self) {
        if self.heap.debt > self.heap.threshold {
            self.collect_garbage();
        }
    }
    /// Odśmiecanie na żądanie, np. gdy karta trafia w tło.
    pub fn collect_garbage(&mut self) {
        let Vm {
            heap, stack, top, frames, cur, realm, realms, jobs, modules, handles, weak, rejections, symbols, kept, ..
        } = self;
        let roots = |m: &mut Marker, h: &Heap| {
            let top = frames.iter().map(|f| f.base + f.code.nregs as usize).max().unwrap_or(0).max(*top);
            m.values(&stack[..top.min(stack.len())]);
            for f in frames.iter().chain([&*cur]) {
                f.code.trace(m, h);
                m.obj(f.func);
                m.obj(f.gen_obj);
                m.env(f.env, h);
                m.value(f.new_target);
            }
            for f in frames.iter().chain([&*cur]) {
                m.realm(f.realm as usize);
            }
            m.realm(*realm);
            realms.iter().enumerate().filter(|r| r.1.pinned).for_each(|r| m.realm(r.0));
            for j in jobs.iter() {
                match j {
                    Job::Reaction { reaction, value, .. } => {
                        reaction.trace(m);
                        m.value(*value);
                    }
                    Job::Thenable { promise, thenable, then } => {
                        m.obj(*promise);
                        m.value(*thenable);
                        m.value(*then);
                    }
                    Job::Call { func, args } => {
                        m.value(*func);
                        m.values(args);
                    }
                }
            }
            handles.borrow().vals.iter().for_each(|v| m.value(v.0));
            rejections.iter().for_each(|&o| m.obj(o));
            m.values(kept);
            for (s, &y) in symbols.iter() {
                m.str(s.0);
                m.str(y);
            }
        };
        let mut done = vec![false; realms.len()];
        let registries = heap.collect(roots, |m, h| {
            let mut more = false;
            for (i, r) in realms.iter().enumerate().filter(|r| !r.1.is_dead()) {
                if !m.realms.get(i).is_some_and(|&on| on) {
                    continue;
                }
                if !std::mem::replace(&mut done[i], true) {
                    r.trace(m, h);
                    modules.iter().filter(|x| x.realm == i).for_each(|x| x.trace(m, h));
                    more = true;
                }
                more |= r.host.as_ref().is_some_and(|x| x.trace(m));
            }
            more
        });
        for v in weak.borrow_mut().vals.iter_mut() {
            if !heap.is_marked(v.0) {
                *v = (Value::UNDEFINED, v.1);
            }
        }
        for (i, r) in realms.iter_mut().enumerate().filter(|r| !r.1.is_dead()) {
            if done[i] {
                r.host.iter().for_each(|h| h.swept(&|o| heap.is_marked(o.into())));
            } else {
                modules.iter_mut().filter(|x| x.realm == i).for_each(|x| x.kill());
                *r = Realm::dead();
            }
        }
        for r in registries {
            if let Kind::Registry(d) = &mut self.heap.objs[r.0].kind
                && !d.queued
            {
                d.queued = true;
                let f = self.intr(I::RegistryCleanup);
                self.jobs.push_back(Job::Call { func: Value::obj(f), args: vec![Value::obj(r)] });
            }
        }
        if self.stack.len() > 1 << 14 && self.stack.len() > self.top * 8 {
            self.stack.truncate(self.top.max(1024) * 2);
            self.stack.shrink_to_fit();
        }
    }

    fn exec(&mut self, mark: usize) -> JsResult {
        'frame: loop {
            let code = self.cur.code.clone();
            let ops = &code.ops[..];
            let base = self.cur.base;
            let mut pc = self.cur.pc as usize;
            macro_rules! r {
                ($i:expr) => {
                    self.stack[base + $i as usize]
                };
            }
            macro_rules! jump_if {
                ($cond:expr, $to:expr) => {
                    if $cond {
                        pc = $to as usize;
                    }
                };
            }
            // Wejście do funkcji: nowa ramka albo gotowy wynik funkcji natywnej.
            macro_rules! call {
                ($at:expr, $argc:expr, $nt:expr, $dst:expr) => {{
                    self.heap.temp.truncate(mark);
                    self.heap.fuel -= 1;
                    if self.heap.fuel < 0 {
                        self.safepoint()?;
                    }
                    match self.enter($at, $argc, $nt, $dst, 0)? {
                        Some(v) => r!($dst) = v,
                        None => continue 'frame,
                    }
                }};
            }
            // Odczyt właściwości z pamięcią miejsca; getter dostaje zwykłą ramkę.
            macro_rules! get_prop {
                ($dst:expr, $v:expr, $ic:expr) => {{
                    let x = self.ic_hit($v, $ic);
                    if x.is_empty() {
                        r!($dst) = self.get_prop_ic($v, $ic)?;
                    } else if let Some(a) = x.as_accessor() {
                        match self.heap.objs[a.0].kind {
                            Kind::Accessor(g, _) if !g.is_undefined() => {
                                let at = self.push_call(g, $v, &[])?;
                                call!(at, 0, Value::UNDEFINED, $dst);
                            }
                            _ => r!($dst) = Value::UNDEFINED,
                        }
                    } else {
                        r!($dst) = x;
                    }
                }};
            }
            loop {
                let op = ops[pc];
                pc += 1;
                self.cur.pc = pc as u32;
                match op {
                    Op::LoadInt { dst, v } => r!(dst) = Value::int(v),
                    Op::LoadConst { dst, k } => r!(dst) = code.consts[k as usize],
                    Op::Load { dst, v } => r!(dst) = lit(v),
                    Op::Move { dst, src } => r!(dst) = r!(src),
                    Op::LoadThis { dst } => {
                        let v = self.stack[base - 1];
                        if v.is_empty() {
                            return Err(self.this_error());
                        }
                        r!(dst) = v;
                    }
                    Op::LoadCallee { dst } => r!(dst) = Value::obj(self.cur.func),
                    Op::LoadNewTarget { dst } => r!(dst) = self.cur.new_target,
                    Op::CheckInit { src } => {
                        if r!(src).is_empty() {
                            return Err(self.tdz_error());
                        }
                    }
                    Op::LoadEnv { dst, depth, slot } => {
                        let v = self.heap.envs[self.env_at(depth)].vars[slot as usize];
                        if v.is_empty() {
                            return Err(self.tdz_error());
                        }
                        r!(dst) = v;
                    }
                    Op::StoreEnv { src, depth, slot } => {
                        let e = self.env_at(depth);
                        self.heap.envs[e].vars[slot as usize] = r!(src);
                    }
                    Op::StoreEnvChecked { src, depth, slot } => {
                        let e = self.env_at(depth);
                        let v = &mut self.heap.envs[e].vars[slot as usize];
                        if v.is_empty() {
                            return Err(self.tdz_error());
                        }
                        *v = r!(src);
                    }
                    Op::LoadImport { dst, depth, slot } => {
                        let mut v = self.heap.envs[self.env_at(depth)].vars[slot as usize];
                        if let Some(c) = v.as_accessor()
                            && let Kind::ImportCell { env, slot } = self.heap.objs[c.0].kind
                        {
                            v = self.heap.envs[env].vars[slot as usize];
                        }
                        if v.is_empty() {
                            return Err(self.tdz_error());
                        }
                        r!(dst) = v;
                    }
                    Op::PushEnv { n, undef } => {
                        let mut vars = vec![Value::EMPTY; n as usize].into_boxed_slice();
                        vars[..undef as usize].fill(Value::UNDEFINED);
                        self.cur.env = self.heap.new_env(self.cur.env, vars);
                        self.cur.envs += 1;
                    }
                    Op::PopEnv { n } => {
                        for _ in 0..n {
                            self.cur.env = self.heap.envs[self.cur.env].parent;
                        }
                        self.cur.envs -= n;
                    }
                    Op::CopyEnv => {
                        let e = &self.heap.envs[self.cur.env];
                        let (parent, vars) = (e.parent, e.vars.clone());
                        self.cur.env = self.heap.new_env(parent, vars);
                    }
                    Op::PushWith { obj } => {
                        let o = self.to_object(r!(obj))?;
                        self.cur.env = self.heap.new_env(self.cur.env, Box::new([Value::obj(o)]));
                        self.cur.envs += 1;
                    }
                    Op::PushVarObj => {
                        let o = self.heap.new_obj(ObjId::NONE, Kind::VarObj);
                        self.cur.env = self.heap.new_env(self.cur.env, Box::new([Value::obj(o)]));
                        self.cur.envs += 1;
                    }
                    Op::WithHas { dst, depth, k } => {
                        let key = self.const_key(&code, k as u32);
                        let v = self.heap.envs[self.env_at(depth)].vars[0];
                        r!(dst) = if self.with_has(v, key)? { v } else { Value::UNDEFINED };
                    }
                    Op::WithCheck { obj, k } => {
                        let key = self.const_key(&code, k as u32);
                        if let Some(o) = r!(obj).as_obj()
                            && !matches!(self.heap.objs[o.0].kind, Kind::VarObj)
                            && !self.has_property(o, key)?
                            && code.strict
                        {
                            return Err(self.not_defined(key));
                        }
                    }
                    Op::HideVarObj { r } => {
                        if let Some(o) = r!(r).as_obj()
                            && matches!(self.heap.objs[o.0].kind, Kind::VarObj)
                        {
                            r!(r) = Value::UNDEFINED;
                        }
                    }
                    Op::LoadGlobal { dst, ic } => {
                        let ic = &code.ics[ic as usize];
                        r!(dst) = self.load_global(ic, false)?;
                    }
                    Op::LoadGlobalTypeof { dst, ic } => {
                        let ic = &code.ics[ic as usize];
                        r!(dst) = self.load_global(ic, true)?;
                    }
                    Op::StoreGlobal { src, ic } => self.store_global(&code.ics[ic as usize], r!(src), code.strict)?,
                    Op::LoadGlobalK { typeof_, dst, k } => {
                        let ic = Cell::new(Ic::new(self.const_key(&code, k)));
                        r!(dst) = self.load_global(&ic, typeof_)?;
                    }
                    Op::StoreGlobalK { src, k } => {
                        let ic = Cell::new(Ic::new(self.const_key(&code, k)));
                        self.store_global(&ic, r!(src), code.strict)?;
                    }
                    Op::HasGlobal { dst, k } => {
                        let key = self.const_key(&code, k);
                        let realm = &self.realms[self.realm];
                        let has = realm.lex.contains_key(&key) || {
                            let g = realm.global;
                            self.has_property(g, key)?
                        };
                        r!(dst) = Value::bool(has);
                    }
                    Op::StoreGlobalStrict { src, had, ic } => {
                        let ic = &code.ics[ic as usize];
                        if r!(had) == Value::FALSE {
                            return Err(self.not_defined(ic.get().key));
                        }
                        self.store_global(ic, r!(src), true)?;
                    }
                    Op::InitGlobalLex { src, k } => {
                        let key = self.const_key(&code, k);
                        let v = r!(src);
                        let realm = &mut self.realms[self.realm];
                        if let Some(&i) = realm.lex.get(&key) {
                            realm.lex_vals[i as usize].value = v;
                        }
                    }
                    Op::DeclGlobals => self.declare_globals(&code)?,
                    Op::DefGlobalFn { src, k } => {
                        let key = self.const_key(&code, k);
                        self.define_global_fn(key, r!(src))?;
                    }
                    Op::DeclEvalVar { k } => {
                        let key = self.const_key(&code, k);
                        self.declare_eval_var(key);
                    }
                    Op::DeleteName { dst, k } => {
                        let key = self.const_key(&code, k);
                        let realm = &self.realms[self.realm];
                        let ok = !realm.lex.contains_key(&key) && {
                            let g = realm.global;
                            self.delete(g, key)?
                        };
                        r!(dst) = Value::bool(ok);
                    }
                    Op::ThrowConst => return Err(self.type_error("Assignment to constant variable.")),
                    Op::ThrowError { kind, k } => {
                        let v = code.consts[k as usize];
                        let msg = match v.as_str() {
                            Some(s) => format!("Identifier '{}' has already been declared", self.heap.peek(s).to_utf8()),
                            None => "Invalid left-hand side in assignment".into(),
                        };
                        return Err(self.error(kind, &msg));
                    }

                    Op::GetProp { dst, obj, ic } => {
                        let v = r!(obj);
                        get_prop!(dst, v, &code.ics[ic as usize]);
                    }
                    Op::GetLength { dst, obj, ic } => {
                        let v = r!(obj);
                        if let Some(o) = v.as_obj() {
                            if let Kind::Array(a) = &self.heap.objs[o.0].kind {
                                r!(dst) = Value::int(a.len() as i32);
                                continue;
                            }
                        } else if let Some(s) = v.as_str() {
                            r!(dst) = Value::int(self.heap.str_len(s) as i32);
                            continue;
                        }
                        get_prop!(dst, v, &code.ics[ic as usize]);
                    }
                    Op::SetProp { obj, val, ic } => {
                        let (t, v) = (r!(obj), r!(val));
                        let ic = &code.ics[ic as usize];
                        if let Some(o) = t.as_obj() {
                            let c = ic.get();
                            let ob = &mut self.heap.objs[o.0];
                            if ob.shape == c.shape {
                                if c.next == NONE {
                                    ob.slots[c.slot as usize] = v;
                                    continue;
                                }
                                if c.epoch == self.heap.proto_epoch && ob.flags & (Obj::IS_PROTO | Obj::LAZY) == 0 {
                                    ob.slots.push(v);
                                    ob.shape = c.next;
                                    self.heap.charge(8);
                                    continue;
                                }
                            }
                        }
                        self.set_prop_ic(t, v, ic, code.strict)?;
                    }
                    Op::GetElem { dst, obj, key } => {
                        let (o, k) = (r!(obj), r!(key));
                        if let (Some(o), Some(i)) = (o.as_obj(), k.as_int()) {
                            match &self.heap.objs[o.0].kind {
                                Kind::Array(a) => {
                                    if let Some(&v) = a.get(i as usize)
                                        && !v.is_empty()
                                    {
                                        r!(dst) = v;
                                        continue;
                                    }
                                }
                                Kind::Typed(t) => {
                                    if let Some(v) = self.typed_fast(t, i) {
                                        r!(dst) = v;
                                        continue;
                                    }
                                }
                                _ => {}
                            }
                        }
                        r!(dst) = self.get_elem(o, k)?;
                    }
                    Op::SetElem { obj, key, val } => {
                        let (t, k, v) = (r!(obj), r!(key), r!(val));
                        if let (Some(o), Some(i)) = (t.as_obj(), k.as_int())
                            && i >= 0
                        {
                            let ob = &mut self.heap.objs[o.0];
                            let (shape, flags) = (ob.shape, ob.flags);
                            if let Kind::Array(a) = &mut ob.kind {
                                let n = a.len();
                                if let Some(x) = a.get_mut(i as usize)
                                    && !x.is_empty()
                                {
                                    *x = v;
                                    continue;
                                }
                                if i as usize == n
                                    && flags & (Obj::EXTENSIBLE | Obj::LEN_RO) == Obj::EXTENSIBLE
                                    && shape == self.realms[self.realm].array_shape
                                    && self.clean_protos == self.heap.proto_epoch
                                {
                                    self.array_push(o, v);
                                    continue;
                                }
                            } else if self.typed_put(o, i as usize, v) {
                                continue;
                            }
                        }
                        self.set_elem(t, k, v, code.strict)?;
                    }
                    Op::GetSuper { dst, this, key } => {
                        let t = r!(this);
                        let home = self.home_proto()?;
                        let key = self.to_key(r!(key))?;
                        r!(dst) = match home {
                            Some(p) => self.get_from(p, key, t)?,
                            None => return Err(self.nullish_error(Value::NULL, key, "read")),
                        };
                    }
                    Op::SetSuper { this, key, val } => {
                        let (t, v) = (r!(this), r!(val));
                        let home = self.home_proto()?;
                        let key = self.to_key(r!(key))?;
                        let ok = match home {
                            Some(p) => self.set_on(p, key, v, t)?,
                            None => return Err(self.nullish_error(Value::NULL, key, "set")),
                        };
                        if !ok && code.strict {
                            return Err(self.readonly_error(t, key));
                        }
                    }
                    Op::GetPrivate { dst, obj, key } => r!(dst) = self.get_private(r!(obj), r!(key))?,
                    Op::SetPrivate { obj, key, val } => self.set_private(r!(obj), r!(key), r!(val))?,
                    Op::HasPrivate { dst, obj, key } => {
                        let Some(o) = r!(obj).as_obj() else {
                            return Err(self.type_error("Cannot use 'in' operator to search for a private field in a non-object"));
                        };
                        let key = PropKey(r!(key).as_sym().unwrap_or(0));
                        let shape = self.heap.objs[o.0].shape;
                        r!(dst) = Value::bool(self.heap.find(shape, key).is_some());
                    }
                    Op::DefPrivate { kind, obj, key, val } => self.def_private(kind, r!(obj), r!(key), r!(val))?,
                    Op::NewPrivate { dst, k } => {
                        let desc = code.consts[k as usize].as_str();
                        r!(dst) = self.heap.new_symbol(desc, true, false);
                    }
                    Op::Delete { dst, obj, key } => {
                        let o = r!(obj);
                        if o.is_nullish() {
                            return Err(self.type_error("Cannot convert undefined or null to object"));
                        }
                        let key = self.to_key(r!(key))?;
                        let o = self.to_object(o)?;
                        let ok = self.delete(o, key)?;
                        if !ok && code.strict {
                            let k = self.key_text(key);
                            let t = self.brief(Value::obj(o));
                            return Err(self.type_error(&format!("Cannot delete property '{k}' of {t}")));
                        }
                        r!(dst) = Value::bool(ok);
                    }
                    Op::DeleteSuper => {
                        return Err(self.error(ErrKind::Reference, "Unsupported reference to 'super'"));
                    }
                    Op::ToKey { dst, src } => {
                        let v = r!(src);
                        if !(v.is_int() || v.is_string() || v.is_symbol()) {
                            let k = self.to_key(v)?;
                            r!(dst) = self.heap.key_value(k);
                        } else {
                            r!(dst) = v;
                        }
                    }

                    Op::Add { dst, a, b } => arith!(self, base, dst, a, b, checked_add, +, Vm::add_slow),
                    Op::Sub { dst, a, b } => {
                        arith!(self, base, dst, a, b, checked_sub, -, |vm: &mut Vm, a, b| vm.arith_slow(crate::ops::Bin::Sub, a, b))
                    }
                    Op::Mul { dst, a, b } => {
                        let (x, y) = (r!(a), r!(b));
                        r!(dst) = if let (Some(p), Some(q)) = (x.as_int(), y.as_int()) {
                            match p.checked_mul(q) {
                                // Zero ze znakiem i przepełnienie liczymy zmiennoprzecinkowo.
                                Some(r) if r != 0 => Value::int(r),
                                _ => Value::num(p as f64 * q as f64),
                            }
                        } else if let (Some(p), Some(q)) = (x.as_num(), y.as_num()) {
                            Value::num(p * q)
                        } else {
                            self.arith_slow(crate::ops::Bin::Mul, x, y)?
                        };
                    }
                    Op::AddI { dst, a, i } => {
                        let x = r!(a);
                        r!(dst) = match x.as_int().and_then(|x| x.checked_add(i as i32)) {
                            Some(r) => Value::int(r),
                            None => match x.as_num() {
                                Some(f) => Value::num(f + i as f64),
                                None => self.add_slow(x, Value::int(i as i32))?,
                            },
                        };
                    }
                    Op::SubI { dst, a, i } => {
                        let x = r!(a);
                        r!(dst) = match x.as_int().and_then(|x| x.checked_sub(i as i32)) {
                            Some(r) => Value::int(r),
                            None => match x.as_num() {
                                Some(f) => Value::num(f - i as f64),
                                None => self.arith_slow(crate::ops::Bin::Sub, x, Value::int(i as i32))?,
                            },
                        };
                    }
                    Op::Div { dst, a, b } => {
                        let (x, y) = (r!(a), r!(b));
                        r!(dst) = match (x.as_num(), y.as_num()) {
                            (Some(p), Some(q)) => Value::num(p / q),
                            _ => self.arith_slow(crate::ops::Bin::Div, x, y)?,
                        };
                    }
                    Op::Mod { dst, a, b } => {
                        let (x, y) = (r!(a), r!(b));
                        r!(dst) = match (x.as_int(), y.as_int()) {
                            (Some(p), Some(q)) if p >= 0 && q > 0 => Value::int(p % q),
                            _ => self.arith_slow(crate::ops::Bin::Mod, x, y)?,
                        };
                    }
                    Op::Exp { dst, a, b } => r!(dst) = self.arith_slow(crate::ops::Bin::Exp, r!(a), r!(b))?,
                    Op::BitAnd { dst, a, b } => bitop!(self, base, dst, a, b, |x, y| Value::int(x & y), crate::ops::Bit::And),
                    Op::BitOr { dst, a, b } => bitop!(self, base, dst, a, b, |x, y| Value::int(x | y), crate::ops::Bit::Or),
                    Op::BitXor { dst, a, b } => bitop!(self, base, dst, a, b, |x, y| Value::int(x ^ y), crate::ops::Bit::Xor),
                    Op::Shl { dst, a, b } => {
                        bitop!(self, base, dst, a, b, |x: i32, y: i32| Value::int(x.wrapping_shl(y as u32)), crate::ops::Bit::Shl)
                    }
                    Op::Sar { dst, a, b } => {
                        bitop!(self, base, dst, a, b, |x: i32, y: i32| Value::int(x.wrapping_shr(y as u32)), crate::ops::Bit::Sar)
                    }
                    Op::Shr { dst, a, b } => {
                        bitop!(
                            self, base, dst, a, b,
                            |x: i32, y: i32| Value::num((x as u32).wrapping_shr(y as u32) as f64),
                            crate::ops::Bit::Shr
                        )
                    }
                    Op::Cmp { op, dst, a, b } => r!(dst) = Value::bool(self.compare(op, r!(a), r!(b))?),
                    Op::CmpJump { op, when, a, b } => {
                        // Następna instrukcja to skok, który wykonujemy od razu.
                        if self.compare(op, r!(a), r!(b))? == when {
                            if let Op::Jump { to } = ops[pc] {
                                pc = to as usize;
                            }
                        } else {
                            pc += 1;
                        }
                    }
                    Op::InstanceOf { dst, a, b } => r!(dst) = Value::bool(self.instance_of(r!(a), r!(b))?),
                    Op::In { dst, a, b } => {
                        let Some(o) = r!(b).as_obj() else {
                            let (k, t) = (self.brief(r!(a)), self.brief(r!(b)));
                            return Err(self.type_error(&format!("Cannot use 'in' operator to search for '{k}' in {t}")));
                        };
                        let key = self.to_key(r!(a))?;
                        r!(dst) = Value::bool(self.has_property(o, key)?);
                    }
                    Op::Neg { dst, src } => {
                        let v = r!(src);
                        r!(dst) = match v.as_num() {
                            Some(f) => Value::num(-f),
                            None => self.negate(v)?,
                        };
                    }
                    Op::ToNumber { dst, src } => {
                        let v = r!(src);
                        r!(dst) = if v.is_number() { v } else { Value::num(self.to_number(v)?) };
                    }
                    Op::ToNumeric { dst, src } => {
                        let v = r!(src);
                        r!(dst) = if v.is_number() { v } else { self.to_numeric(v)? };
                    }
                    Op::Inc { dst, src } => {
                        let v = r!(src);
                        r!(dst) = match v.as_int().and_then(|i| i.checked_add(1)) {
                            Some(i) => Value::int(i),
                            None => self.step(v, 1)?,
                        };
                    }
                    Op::Dec { dst, src } => {
                        let v = r!(src);
                        r!(dst) = match v.as_int().and_then(|i| i.checked_sub(1)) {
                            Some(i) => Value::int(i),
                            None => self.step(v, -1)?,
                        };
                    }
                    Op::Not { dst, src } => r!(dst) = Value::bool(!self.truthy(r!(src))),
                    Op::BitNot { dst, src } => {
                        let v = r!(src);
                        r!(dst) = match v.as_int() {
                            Some(i) => Value::int(!i),
                            None => self.bit_not(v)?,
                        };
                    }
                    Op::Typeof { dst, src } => r!(dst) = self.type_of(r!(src)).str().into(),
                    Op::Concat { dst, first, n } => {
                        let mut acc = atoms::empty.str();
                        for i in 0..n {
                            let v = r!(first + i);
                            let s = match v.as_str() {
                                Some(s) => s,
                                None => self.to_str(v)?,
                            };
                            acc = self.concat(acc, s)?;
                        }
                        r!(dst) = Value::str(acc);
                    }

                    Op::Jump { to } => pc = to as usize,
                    Op::JumpIf { c, to } => {
                        let v = r!(c);
                        jump_if!(v == Value::TRUE || self.truthy(v), to)
                    }
                    Op::JumpIfNot { c, to } => {
                        let v = r!(c);
                        jump_if!(v == Value::FALSE || !self.truthy(v), to)
                    }
                    Op::JumpNullish { c, to } => jump_if!(r!(c).is_nullish(), to),
                    Op::JumpNotNullish { c, to } => jump_if!(!r!(c).is_nullish(), to),
                    Op::JumpUndef { c, to } => jump_if!(r!(c).is_undefined(), to),
                    Op::JumpNotUndef { c, to } => jump_if!(!r!(c).is_undefined(), to),
                    Op::LoopHead => {
                        self.heap.temp.truncate(mark);
                        self.heap.fuel -= 1;
                        if self.heap.fuel < 0 {
                            self.safepoint()?;
                        }
                    }

                    Op::Call { dst, base: b, argc } => {
                        let at = base + b as usize;
                        let mut argc = argc as usize;
                        // `f.call(x, ...)` bez pośrednictwa funkcji natywnej.
                        if self.stack[at].as_obj() == Some(self.realms[self.realm].intr[I::FnCall as usize]) {
                            self.stack[at] = self.stack[at + 1];
                            if argc > 0 {
                                self.stack.copy_within(at + 2..at + 2 + argc, at + 1);
                                argc -= 1;
                            } else {
                                self.stack[at + 1] = Value::UNDEFINED;
                            }
                        }
                        call!(at, argc, Value::UNDEFINED, dst);
                    }
                    Op::New { dst, base: b, argc } => {
                        let at = base + b as usize;
                        let f = self.stack[at];
                        let nt = self.ctor_target(f)?;
                        call!(at, argc as usize, nt, dst);
                    }
                    Op::CallSpread { dst, base: b } => {
                        let at = base + b as usize;
                        let argc = self.unpack_args(at + 2)?;
                        call!(at, argc, Value::UNDEFINED, dst);
                    }
                    Op::NewSpread { dst, base: b } => {
                        let at = base + b as usize;
                        let argc = self.unpack_args(at + 2)?;
                        let f = self.stack[at];
                        let nt = self.ctor_target(f)?;
                        call!(at, argc, nt, dst);
                    }
                    Op::SuperCall { dst, base: b, argc } => {
                        let at = base + b as usize;
                        let nt = self.super_target(at)?;
                        call!(at, argc as usize, nt, dst);
                    }
                    Op::SuperCallSpread { dst, base: b } => {
                        let at = base + b as usize;
                        // Rodzica ustalamy przed argumentami, ale sprawdzamy po nich.
                        let argc = self.unpack_args(at + 2)?;
                        let nt = self.super_target(at)?;
                        call!(at, argc, nt, dst);
                    }
                    Op::InitFields { this, func } => {
                        if let Some(f) = r!(func).as_obj()
                            && let Kind::Function(c) = &self.heap.objs[f.0].kind
                            && !c.fields.is_none()
                        {
                            let fields = Value::obj(c.fields);
                            self.call(fields, r!(this), &[])?;
                        }
                    }
                    Op::BindThis { src } => {
                        if !self.stack[base - 1].is_empty() {
                            return Err(self.error(ErrKind::Reference, "Super constructor may only be called once"));
                        }
                        self.stack[base - 1] = r!(src);
                    }
                    Op::BindThisEnv { src, depth, slot } => {
                        let e = self.env_at(depth);
                        let v = &mut self.heap.envs[e].vars[slot as usize];
                        if !v.is_empty() {
                            return Err(self.error(ErrKind::Reference, "Super constructor may only be called once"));
                        }
                        *v = self.stack[base + src as usize];
                    }
                    Op::CallEval { dst, base: b, argc } => {
                        let at = base + b as usize;
                        pc += 1;
                        self.cur.pc = pc as u32;
                        let argc = if argc == u16::MAX { self.unpack_args(at + 2)? } else { argc as usize };
                        if self.stack[at].as_obj() == Some(self.intr(I::Eval)) {
                            let src = if argc > 0 { self.stack[at + 2] } else { Value::UNDEFINED };
                            let Op::Ext(site) = ops[pc - 1] else { continue };
                            r!(dst) = self.direct_eval(src, &code.evals[site as usize], code.strict)?;
                        } else {
                            call!(at, argc, Value::UNDEFINED, dst);
                        }
                    }
                    Op::Ext(_) => {}
                    Op::Return { src } => {
                        let mut v = r!(src);
                        if self.cur.flags & F_CTOR != 0 && !v.is_object() {
                            if code.derived {
                                return Err(self.type_error("Derived constructors may only return object or undefined"));
                            }
                            v = self.stack[base - 1];
                        }
                        if code.is_async || code.is_gen {
                            v = self.frame_returned(v)?;
                        }
                        let entry = self.pop_frame();
                        if entry {
                            return Ok(v);
                        }
                        self.stack[self.cur.base + self.last_dst as usize] = v;
                        continue 'frame;
                    }
                    Op::Throw { src } => return Err(Throw(r!(src))),

                    Op::NewObject { dst } => {
                        let shape = self.realms[self.realm].object_shape;
                        r!(dst) = Value::obj(self.heap.new_obj_shaped(shape, Vec::new(), Kind::Ordinary));
                    }
                    Op::ObjLit { dst, first, lit } => {
                        let l = &code.lits[lit as usize];
                        if l.shape.get() == NONE {
                            let mut s = self.realms[self.realm].object_shape;
                            for &k in &l.keys {
                                s = self.heap.shape_add(s, k, WEC);
                            }
                            l.shape.set(s);
                        }
                        let from = base + first as usize;
                        let slots = self.stack[from..from + l.keys.len()].to_vec();
                        r!(dst) = Value::obj(self.heap.new_obj_shaped(l.shape.get(), slots, Kind::Ordinary));
                    }
                    Op::NewArray { dst, first, n } => {
                        let from = base + first as usize;
                        let items = self.stack[from..from + n as usize].to_vec();
                        r!(dst) = Value::obj(self.new_array(items));
                    }
                    Op::ArrayPush { arr, val } => {
                        if let Some(o) = r!(arr).as_obj() {
                            self.array_push(o, r!(val));
                        }
                    }
                    Op::ArrayHole { arr } => {
                        if let Some(o) = r!(arr).as_obj() {
                            self.array_push(o, Value::EMPTY);
                        }
                    }
                    Op::ArraySpread { arr, src } => {
                        let Some(o) = r!(arr).as_obj() else { continue };
                        let mut it = self.iter_open(r!(src))?;
                        while let Some(v) = self.iter_next(&mut it)? {
                            self.array_push(o, v);
                            self.tick()?;
                        }
                    }
                    Op::DefField { obj, val, ic } => {
                        let (t, v) = (r!(obj), r!(val));
                        let ic = &code.ics[ic as usize];
                        if let Some(o) = t.as_obj() {
                            let c = ic.get();
                            let ob = &mut self.heap.objs[o.0];
                            if ob.shape == c.shape && ob.flags & (Obj::IS_PROTO | Obj::LAZY) == 0 {
                                ob.slots.push(v);
                                ob.shape = c.next;
                                self.heap.charge(8);
                                continue;
                            }
                            self.define_field_ic(o, v, ic)?;
                        }
                    }
                    Op::DefElem { obj, key, val } => {
                        let key = self.to_key(r!(key))?;
                        if let Some(o) = r!(obj).as_obj() {
                            self.create_data_or_throw(o, key, r!(val))?;
                        }
                    }
                    Op::DefMethod { kind, obj, key, val } => {
                        let key = self.to_key(r!(key))?;
                        if let (Some(o), Some(f)) = (r!(obj).as_obj(), r!(val).as_obj()) {
                            self.set_home(f, o);
                            let e = if kind & 16 != 0 { E } else { 0 };
                            let v = Some(r!(val));
                            let d = match kind & 15 {
                                2 => Desc { get: v, flags: e | C, mask: E | C, ..Desc::default() },
                                3 => Desc { set: v, flags: e | C, mask: E | C, ..Desc::default() },
                                _ => Desc { value: v, flags: e | WC, mask: WEC, ..Desc::default() },
                            };
                            self.define_or_throw(o, key, &d)?;
                        }
                    }
                    Op::SetProto { obj, val } => {
                        let v = r!(val);
                        if let Some(o) = r!(obj).as_obj()
                            && (v.is_object() || v.is_null())
                        {
                            self.heap.set_proto(o, v.as_obj().unwrap_or(ObjId::NONE));
                        }
                    }
                    Op::CopyProps { obj, src } => {
                        if let Some(o) = r!(obj).as_obj() {
                            self.copy_props(o, r!(src), &[])?;
                        }
                    }
                    Op::RestObj { dst, src, first } => {
                        let Op::Ext(n) = ops[pc] else { continue };
                        pc += 1;
                        let mut skip = Vec::with_capacity(n as usize);
                        for i in 0..n {
                            skip.push(self.to_key(r!(first + i as u16))?);
                        }
                        let o = self.new_object();
                        self.copy_props(o, r!(src), &skip)?;
                        r!(dst) = Value::obj(o);
                    }
                    Op::Closure { dst, f } => {
                        r!(dst) = Value::obj(self.new_closure(&code.funcs[f as usize]));
                    }
                    Op::SetHome { func, home } => {
                        if let (Some(f), Some(h)) = (r!(func).as_obj(), r!(home).as_obj()) {
                            self.set_home(f, h);
                        }
                    }
                    Op::SetFnName { prefix, func, key } => {
                        if let Some(f) = r!(func).as_obj() {
                            let key = self.to_key(r!(key))?;
                            self.set_fn_name(f, key, prefix);
                        }
                    }
                    Op::ClassCreate { derived, dst, heritage } => {
                        let Op::Ext(f) = ops[pc] else { continue };
                        pc += 1;
                        let h = if derived { Some(r!(heritage)) } else { None };
                        let (c, p) = self.create_class(&code.funcs[f as usize], h)?;
                        r!(dst) = Value::obj(c);
                        r!(dst + 1) = Value::obj(p);
                    }
                    Op::SetFields { ctor, func } => {
                        if let (Some(c), Some(f)) = (r!(ctor).as_obj(), r!(func).as_obj())
                            && let Kind::Function(cl) = &mut self.heap.objs[c.0].kind
                        {
                            cl.fields = f;
                        }
                    }
                    Op::RegExp { dst, k } => r!(dst) = self.regexp_literal(&code.regexes[k as usize])?,
                    Op::TemplateObj { dst, k } => r!(dst) = self.template_object(&code, k as usize)?,
                    Op::RequireObj { src } => {
                        let v = r!(src);
                        if v.is_nullish() {
                            let t = self.brief(v);
                            return Err(self.type_error(&format!("Cannot destructure '{t}' as it is {t}.")));
                        }
                    }
                    Op::MapArgs { args } => {
                        if let Some(o) = r!(args).as_obj()
                            && let Kind::Arguments(a) = &mut self.heap.objs[o.0].kind
                        {
                            a.env = self.cur.env;
                            a.slots = code.param_slots.clone();
                            a.slots.truncate(a.elems.len());
                        }
                    }
                    Op::ImportMeta { dst } => r!(dst) = self.import_meta_object()?,
                    Op::ImportCall { dst, spec, opts } => r!(dst) = self.import_call(r!(spec), r!(opts))?,

                    Op::GetIter { is_async, it, src } => {
                        let i = if is_async { self.iter_open_async(r!(src))? } else { self.iter_open(r!(src))? };
                        self.save_iter(base + it as usize, i);
                    }
                    Op::IterNext { dst, it } => {
                        let at = base + it as usize;
                        // Najczęstszy przypadek: zwykła tablica.
                        if self.stack[at + 1].is_empty()
                            && let (Some(o), Some(i)) = (self.stack[at].as_obj(), self.stack[at + 2].as_int())
                            && let Kind::Array(a) = &self.heap.objs[o.0].kind
                            && let Some(&v) = a.get(i as usize)
                            && !v.is_empty()
                        {
                            r!(dst) = v;
                            self.stack[at + 2] = Value::int(i + 1);
                            pc += 1;
                            continue;
                        }
                        let mut i = Iter { it: self.stack[at], next: self.stack[at + 1], pos: self.stack[at + 2] };
                        // Gdy `next` rzuci wyjątek, iterator uchodzi za skończony.
                        self.stack[at] = Value::UNDEFINED;
                        match self.iter_next(&mut i)? {
                            Some(v) => {
                                r!(dst) = v;
                                self.save_iter(at, i);
                                pc += 1;
                            }
                            None => r!(dst) = Value::UNDEFINED,
                        }
                    }
                    Op::IterCall { dst, it } => {
                        let at = base + it as usize;
                        r!(dst) = self.call(self.stack[at + 1], self.stack[at], &[])?;
                    }
                    Op::IterUnpack { dst, src, it } => {
                        let Some(o) = r!(src).as_obj() else { return Err(self.iter_result_error(r!(src))) };
                        let done = self.get(o, atoms::done)?;
                        if self.truthy(done) {
                            r!(it) = Value::UNDEFINED;
                            r!(dst) = Value::UNDEFINED;
                        } else {
                            r!(dst) = self.get(o, atoms::value)?;
                            pc += 1;
                        }
                    }
                    Op::IterClose { quiet, it } => {
                        let at = base + it as usize;
                        let i = Iter { it: self.stack[at], next: self.stack[at + 1], pos: self.stack[at + 2] };
                        self.stack[at] = Value::UNDEFINED;
                        let r = self.iter_close(&i);
                        match r {
                            Err(e) if !quiet || e.0.is_empty() => return Err(e),
                            _ => {}
                        }
                    }
                    Op::IterReturn { quiet, dst, it } => {
                        let i = std::mem::replace(&mut r!(it), Value::UNDEFINED);
                        r!(dst) = Value::UNDEFINED;
                        if let Some(o) = i.as_obj() {
                            let r = self.get_method(o, atoms::return_).and_then(|m| match m {
                                Some(m) => self.call(m, i, &[]).map(Some),
                                None => Ok(None),
                            });
                            match r {
                                // Undefined znaczy brak metody, więc jej wynik zmieniamy na null.
                                Ok(Some(v)) => r!(dst) = if v.is_undefined() { Value::NULL } else { v },
                                Ok(None) => {}
                                Err(e) if !quiet || e.0.is_empty() => return Err(e),
                                Err(_) => {}
                            }
                        }
                    }
                    Op::CheckObject { src } => {
                        if !r!(src).is_object() {
                            return Err(self.iter_result_error(r!(src)));
                        }
                    }
                    Op::IterRest { dst, it } => {
                        let at = base + it as usize;
                        let mut i = Iter { it: self.stack[at], next: self.stack[at + 1], pos: self.stack[at + 2] };
                        self.stack[at] = Value::UNDEFINED;
                        let arr = self.new_array(Vec::new());
                        while let Some(v) = self.iter_next(&mut i)? {
                            self.array_push(arr, v);
                            self.tick()?;
                        }
                        r!(dst) = Value::obj(arr);
                    }
                    Op::ForInStart { dst, src } => r!(dst) = self.for_in_start(r!(src))?,
                    Op::ForInNext { dst, it } => {
                        if let Some(k) = self.for_in_next(r!(it))? {
                            r!(dst) = k;
                            pc += 1;
                        }
                    }

                    Op::GenStart => {
                        let v = self.start_generator()?;
                        if self.pop_frame() {
                            return Ok(v);
                        }
                        self.stack[self.cur.base + self.last_dst as usize] = v;
                        continue 'frame;
                    }
                    Op::Yield { src, .. } | Op::YieldRaw { src, .. } => {
                        let v = r!(src);
                        self.suspend();
                        let v = self.yielded(v, matches!(op, Op::Yield { .. }))?;
                        // Wznawia zawsze funkcja natywna, więc wracamy do niej.
                        self.pop_frame();
                        return Ok(v);
                    }
                    Op::Await { src, .. } => {
                        let v = r!(src);
                        let out = self.await_value(v)?;
                        if self.pop_frame() {
                            return Ok(out);
                        }
                        self.stack[self.cur.base + self.last_dst as usize] = out;
                        continue 'frame;
                    }
                    Op::Delegate { it, mode, val } => {
                        let at = base + it as usize;
                        if self.stack[at + 1].is_empty() {
                            // Delegacja woła metody jawnie, więc potrzebuje prawdziwego iteratora.
                            if let Some(i) = self.stack[at + 2].as_int() {
                                let state = IterState::Array { target: self.stack[at], pos: i as f64, kind: 1 };
                                let p = self.intr(I::ArrayIteratorProto);
                                self.stack[at] = self.heap.new_obj(p, Kind::Iter(Box::new(state))).into();
                                self.stack[at + 2] = Value::UNDEFINED;
                            }
                            self.stack[at + 1] = self.get_v(self.stack[at], atoms::next)?;
                        }
                        let (iter, next, v) = (self.stack[at], self.stack[at + 1], r!(val));
                        let Some(o) = iter.as_obj() else { continue };
                        let r = match r!(mode).as_int() {
                            Some(0) => self.call(next, iter, &[v])?,
                            Some(1) => match self.get_method(o, atoms::return_)? {
                                Some(m) => self.call(m, iter, &[v])?,
                                None => continue,
                            },
                            _ => match self.get_method(o, atoms::throw)? {
                                Some(m) => self.call(m, iter, &[v])?,
                                None => {
                                    self.close_delegate(o, code.is_async)?;
                                    return Err(self.type_error("The iterator does not provide a 'throw' method"));
                                }
                            },
                        };
                        r!(val) = r;
                        pc += 1;
                    }

                    Op::AddResource { is_async, list, val } => self.add_resource(r!(list), r!(val), is_async)?,
                    Op::DisposeNext { dst, list } => {
                        if let Some(v) = self.dispose_next(r!(list))? {
                            r!(dst) = v;
                            pc += 1;
                        }
                    }
                    Op::Suppress { err, kind, val } => {
                        let e = r!(err);
                        r!(val) = if r!(kind).as_int() == Some(VAL_THROW) {
                            Value::obj(self.suppressed_error(e, r!(val)))
                        } else {
                            e
                        };
                        r!(kind) = Value::int(VAL_THROW);
                    }
                }
            }
        }
    }

    #[inline(always)]
    fn env_at(&self, depth: u16) -> u32 {
        let mut e = self.cur.env;
        for _ in 0..depth {
            e = self.heap.envs[e].parent;
        }
        e
    }
    fn const_key(&mut self, code: &Code, k: u32) -> PropKey {
        match code.consts[k as usize].as_str() {
            Some(s) => self.heap.key_of(s),
            None => PropKey::NONE,
        }
    }
    /// Rozkłada tablicę argumentów na stos od `at`.
    fn unpack_args(&mut self, at: usize) -> JsResult<usize> {
        let Some(o) = self.stack[at].as_obj() else { return Ok(0) };
        let Kind::Array(a) = &self.heap.objs[o.0].kind else { return Ok(0) };
        let args: Vec<Value> = a.iter().map(|v| v.or_undefined()).collect();
        self.reserve(at + args.len() + 1)?;
        self.stack[at..at + args.len()].copy_from_slice(&args);
        // Wartości za rejestrami ramki też muszą przeżyć odśmiecanie.
        self.top = self.top.max(at + args.len());
        Ok(args.len())
    }
    fn ctor_target(&mut self, f: Value) -> JsResult {
        if self.is_constructor(f) { Ok(f) } else { Err(self.not_callable(f, true)) }
    }
    /// Zamienia aktywną funkcję w `at` na konstruktor rodzica; zwraca new.target.
    fn super_target(&mut self, at: usize) -> JsResult {
        let nt = self.stack[at + 1];
        let parent = match self.stack[at].as_obj() {
            Some(f) => Value::obj_or_null(self.heap.proto_of(f)),
            None => Value::NULL,
        };
        if !self.is_constructor(parent) {
            let t = self.brief(parent);
            return Err(self.type_error(&format!("Super constructor {t} of anonymous class is not a constructor")));
        }
        self.stack[at] = parent;
        self.stack[at + 1] = Value::EMPTY;
        Ok(nt)
    }
    fn home_proto(&mut self) -> JsResult<Option<ObjId>> {
        // Strzałki nie mają własnego obiektu macierzystego, dostają go przy tworzeniu.
        let home = match &self.heap.objs[self.cur.func.0].kind {
            Kind::Function(c) => c.home,
            _ => ObjId::NONE,
        };
        if home.is_none() {
            return Err(self.error(ErrKind::Syntax, "'super' keyword unexpected here"));
        }
        self.get_proto(home)
    }
    pub(crate) fn set_home(&mut self, f: ObjId, home: ObjId) {
        if let Kind::Function(c) = &mut self.heap.objs[f.0].kind {
            c.home = home;
        }
    }
    pub(crate) fn new_closure(&mut self, t: &Rc<Template>) -> ObjId {
        // Strzałka i `eval` widzą `super` funkcji, w której powstały.
        let mut home = ObjId::NONE;
        if t.func.kind == FnKind::Arrow
            && let Some(Kind::Function(c)) = self.cur.func.some().map(|f| &self.heap.objs[f.0].kind)
        {
            home = c.home;
        }
        let realm = self.realm as u16;
        let c = Closure { tpl: t.clone(), env: self.cur.env, home, fields: ObjId::NONE, realm };
        let shape = match (t.func.is_async, t.func.is_gen) {
            (false, false) => self.realms[self.realm].function_shape,
            (a, g) => {
                let p = match (a, g) {
                    (true, true) => I::AsyncGeneratorFunctionProto,
                    (true, false) => I::AsyncFunctionProto,
                    _ => I::GeneratorFunctionProto,
                };
                let p = self.intr(p);
                self.heap.root_shape(p)
            }
        };
        let o = self.heap.new_obj_shaped(shape, Vec::new(), Kind::Function(c));
        self.heap.objs[o.0].flags |= Obj::LAZY;
        o
    }
    fn create_class(&mut self, t: &Rc<Template>, heritage: Option<Value>) -> JsResult<(ObjId, ObjId)> {
        let mut proto_parent = self.intr(I::ObjectProto);
        let mut ctor_parent = self.intr(I::FunctionProto);
        if let Some(h) = heritage {
            if h.is_null() {
                proto_parent = ObjId::NONE;
            } else {
                let Some(p) = h.as_obj().filter(|_| self.is_constructor(h)) else {
                    let t = self.brief(h);
                    return Err(self.type_error(&format!("Class extends value {t} is not a constructor or null")));
                };
                let v = self.get(p, atoms::prototype)?;
                proto_parent = match v.as_obj() {
                    Some(o) => o,
                    None if v.is_null() => ObjId::NONE,
                    None => {
                        let t = self.brief(v);
                        let m = format!("Class extends value does not have valid prototype property {t}");
                        return Err(self.type_error(&m));
                    }
                };
                ctor_parent = p;
            }
        }
        let proto = self.heap.new_obj(proto_parent, Kind::Ordinary);
        let ctor = self.new_closure(t);
        self.heap.set_proto(ctor, ctor_parent);
        self.set_home(ctor, proto);
        self.materialize(ctor);
        self.heap.add_prop(ctor, atoms::prototype, Value::obj(proto), 0);
        self.heap.add_prop(proto, atoms::constructor, Value::obj(ctor), WC);
        Ok((ctor, proto))
    }

    // ----- zmienne globalne -----

    fn load_global(&mut self, ic: &Cell<Ic>, typeof_: bool) -> JsResult {
        let mut c = ic.get();
        let realm = &self.realms[self.realm];
        if c.shape == LEX {
            let v = realm.lex_vals[c.slot as usize].value;
            return if v.is_empty() { Err(self.tdz_error()) } else { Ok(v) };
        }
        let g = realm.global;
        let shape = self.heap.objs[g.0].shape;
        if c.shape == shape && c.epoch == self.heap.proto_epoch {
            let v = self.heap.objs[g.0].slots[c.slot as usize];
            if !v.is_accessor() {
                return Ok(v);
            }
        }
        if let Some(&i) = realm.lex.get(&c.key) {
            c.shape = LEX;
            c.slot = i;
            ic.set(c);
            return self.load_global(ic, typeof_);
        }
        if let Some((slot, _)) = self.heap.find(shape, c.key) {
            self.heap.note_cached(shape);
            c = Ic { shape, slot, epoch: self.heap.proto_epoch, ..Ic::new(c.key) };
            ic.set(c);
            return self.get(g, c.key);
        }
        if self.has_property(g, c.key)? {
            return self.get(g, c.key);
        }
        if typeof_ { Ok(Value::UNDEFINED) } else { Err(self.not_defined(c.key)) }
    }
    fn store_global(&mut self, ic: &Cell<Ic>, v: Value, strict: bool) -> JsResult<()> {
        let mut c = ic.get();
        let realm = &mut self.realms[self.realm];
        if c.shape != LEX
            && let Some(&i) = realm.lex.get(&c.key)
        {
            c.shape = LEX;
            c.slot = i;
            ic.set(c);
        }
        if c.shape == LEX {
            let x = &mut realm.lex_vals[c.slot as usize];
            if x.value.is_empty() {
                return Err(self.tdz_error());
            }
            if x.is_const {
                return Err(self.type_error("Assignment to constant variable."));
            }
            x.value = v;
            return Ok(());
        }
        let g = realm.global;
        let shape = self.heap.objs[g.0].shape;
        if c.shape == shape {
            self.heap.objs[g.0].slots[c.slot as usize] = v;
            return Ok(());
        }
        match self.heap.find(shape, c.key) {
            Some((slot, f)) if f & (W | crate::heap::ACC) == W => {
                self.heap.note_cached(shape);
                ic.set(Ic { shape, slot, ..Ic::new(c.key) });
                self.heap.objs[g.0].slots[slot as usize] = v;
                return Ok(());
            }
            None if strict && !self.has_property(g, c.key)? => return Err(self.not_defined(c.key)),
            _ => {}
        }
        if !self.set_on(g, c.key, v, Value::obj(g))? && strict {
            return Err(self.readonly_error(Value::obj(g), c.key));
        }
        Ok(())
    }
    /// Zapowiada zmienne skryptu; przy konflikcie nic nie powstaje.
    fn declare_globals(&mut self, code: &Code) -> JsResult<()> {
        use crate::ast::DeclKind;
        let g = self.realms[self.realm].global;
        let clash = |vm: &mut Vm, k: PropKey| {
            let k = vm.key_text(k);
            vm.error(ErrKind::Syntax, &format!("Identifier '{k}' has already been declared"))
        };
        for d in &code.globals {
            if self.realms[self.realm].lex.contains_key(&d.name) {
                return Err(clash(self, d.name));
            }
            if d.kind.is_lexical()
                && let Some(p) = self.get_own(g, d.name)?
                && p.flags & C == 0
            {
                return Err(clash(self, d.name));
            }
        }
        for d in &code.globals {
            if d.kind.is_lexical() {
                continue;
            }
            let own = self.get_own(g, d.name)?;
            let ok = match own {
                None => self.is_extensible(g)?,
                Some(p) if d.kind == DeclKind::Func => {
                    p.flags & C != 0 || p.flags & (W | E | crate::heap::ACC) == W | E
                }
                Some(_) => true,
            };
            if !ok {
                let k = self.key_text(d.name);
                return Err(self.type_error(&format!("Cannot declare global '{k}'")));
            }
        }
        // Zmienne z `eval` można później usunąć.
        let is_eval = code.is_eval;
        for d in &code.globals {
            if d.kind.is_lexical() {
                let realm = &mut self.realms[self.realm];
                let i = realm.lex_vals.len() as u32;
                realm.lex_vals.push(LexVar { value: Value::EMPTY, is_const: d.kind.is_const() });
                realm.lex.insert(d.name, i);
                self.heap.proto_epoch = self.heap.proto_epoch.wrapping_add(1);
            } else if d.kind != DeclKind::Func && self.get_own(g, d.name)?.is_none() {
                self.heap.add_prop(g, d.name, Value::UNDEFINED, W | E | if is_eval { C } else { 0 });
            }
        }
        Ok(())
    }
    fn define_global_fn(&mut self, key: PropKey, v: Value) -> JsResult<()> {
        let g = self.realms[self.realm].global;
        let c = if self.cur.code.is_eval { C } else { 0 };
        let d = match self.get_own(g, key)? {
            Some(p) if p.flags & C == 0 => Desc { value: Some(v), ..Desc::default() },
            _ => Desc { value: Some(v), flags: W | E | c, mask: WEC, ..Desc::default() },
        };
        self.define_or_throw(g, key, &d)
    }
    /// Obiekt na zmienne z `eval` w najbliższej funkcji.
    fn declare_eval_var(&mut self, key: PropKey) {
        let mut e = self.cur.env;
        while e != NONE {
            let env = &self.heap.envs[e];
            if let Some(o) = env.vars.first().and_then(|v| v.as_obj())
                && matches!(self.heap.objs[o.0].kind, Kind::VarObj)
            {
                if self.heap.find(self.heap.objs[o.0].shape, key).is_none() {
                    self.heap.add_prop(o, key, Value::UNDEFINED, WEC);
                }
                return;
            }
            e = env.parent;
        }
    }
    /// Czy obiekt `with` dostarcza nazwę (z uwzględnieniem `Symbol.unscopables`).
    fn with_has(&mut self, v: Value, key: PropKey) -> JsResult<bool> {
        let Some(o) = v.as_obj() else { return Ok(false) };
        if !self.has_property(o, key)? {
            return Ok(false);
        }
        if matches!(self.heap.objs[o.0].kind, Kind::VarObj) {
            return Ok(true);
        }
        let u = self.get(o, atoms::sym_unscopables)?;
        if let Some(u) = u.as_obj() {
            let hidden = self.get(u, key)?;
            return Ok(!self.truthy(hidden));
        }
        Ok(true)
    }

    // ----- dostęp do właściwości z pamięcią podręczną -----

    /// Wartość z zapamiętanego miejsca (może być akcesorem) albo EMPTY.
    #[inline(always)]
    fn ic_hit(&self, v: Value, ic: &Cell<Ic>) -> Value {
        let Some(o) = v.as_obj() else { return Value::EMPTY };
        let (c, ob) = (ic.get(), &self.heap.objs[o.0]);
        if ob.shape != c.shape {
            Value::EMPTY
        } else if c.holder.is_none() {
            ob.slots[c.slot as usize]
        } else if c.epoch == self.heap.proto_epoch {
            self.heap.objs[c.holder.0].slots[c.slot as usize]
        } else {
            Value::EMPTY
        }
    }
    fn get_prop_ic(&mut self, v: Value, ic: &Cell<Ic>) -> JsResult {
        let key = ic.get().key;
        let start = match v.as_obj() {
            Some(o) => o,
            None => {
                if let Some(s) = v.as_str()
                    && key == atoms::length
                {
                    return Ok(Value::int(self.heap.str_len(s) as i32));
                }
                match self.proto_of_primitive(v) {
                    Some(p) => {
                        let c = ic.get();
                        if self.heap.objs[p.0].shape == c.shape && c.holder.is_none() {
                            let x = self.heap.objs[p.0].slots[c.slot as usize];
                            if !x.is_accessor() {
                                return Ok(x);
                            }
                        }
                        p
                    }
                    None => return Err(self.nullish_error(v, key, "read")),
                }
            }
        };
        if self.heap.objs[start.0].flags & Obj::LAZY != 0 && is_fn_prop(key) {
            self.materialize(start);
        }
        // Tablice typowane przechwytują tylko nazwy będące liczbami (`1`, `-0`,
        // `Infinity`, `NaN`); żadna z nich nie zaczyna się małą literą.
        let plain_name = |vm: &Vm| {
            matches!(vm.heap.objs[start.0].kind, Kind::Typed(_))
                && key.as_index().is_none()
                && vm.heap.peek(key.str()).code_points().next().is_some_and(|c| (97..=122).contains(&c))
        };
        let typed = plain_name(self);
        if self.is_exotic(start) && !typed {
            return self.get_from(start, key, v);
        }
        // Szukamy sami, żeby zapamiętać miejsce.
        let shape = self.heap.objs[start.0].shape;
        let mut o = start;
        loop {
            if self.is_exotic(o) {
                return self.get_from(o, key, v);
            }
            if let Some((slot, _)) = self.heap.find(self.heap.objs[o.0].shape, key) {
                let x = self.heap.objs[o.0].slots[slot as usize];
                let own = o == start;
                let dict = self.heap.shapes[shape].dict && self.heap.objs[start.0].flags & Obj::IS_PROTO == 0;
                if own || (typed || !is_fn_prop(key)) && !dict {
                    self.heap.note_cached(shape);
                    self.heap.note_cached(self.heap.objs[o.0].shape);
                    let holder = if own { ObjId::NONE } else { o };
                    ic.set(Ic { shape, slot, holder, epoch: self.heap.proto_epoch, ..Ic::new(key) });
                }
                if let Some(a) = x.as_accessor() {
                    return self.call_getter(a, v);
                }
                return Ok(x);
            }
            // Własne właściwości spoza klasy, np. długość tablicy.
            if key == atoms::length
                && let Some(p) = self.own(o, key)
            {
                return Ok(p.v);
            }
            o = self.heap.proto_of(o);
            if o.is_none() {
                return Ok(self.absent(v, key));
            }
            if self.heap.objs[o.0].flags & Obj::LAZY != 0 && is_fn_prop(key) {
                self.materialize(o);
            }
        }
    }
    fn set_prop_ic(&mut self, t: Value, v: Value, ic: &Cell<Ic>, strict: bool) -> JsResult<()> {
        let key = ic.get().key;
        let Some(o) = t.as_obj() else {
            let Some(p) = self.proto_of_primitive(t) else { return Err(self.nullish_error(t, key, "set")) };
            if !self.set_on(p, key, v, t)? && strict {
                let (k, b) = (self.key_text(key), self.brief(t));
                let ty = self.type_name(t);
                return Err(self.type_error(&format!("Cannot create property '{k}' on {ty} '{b}'")));
            }
            return Ok(());
        };
        let before = self.heap.objs[o.0].shape;
        let plain = !self.is_exotic(o) && self.heap.objs[o.0].flags & Obj::LAZY == 0;
        if plain
            && let Some((slot, f)) = self.heap.find(before, key)
            && f & (W | crate::heap::ACC) == W
        {
            self.heap.note_cached(before);
            ic.set(Ic { shape: before, slot, ..Ic::new(key) });
            self.heap.objs[o.0].slots[slot as usize] = v;
            return Ok(());
        }
        let fields = self.heap.objs[o.0].slots.len();
        let epoch = self.heap.proto_epoch;
        if !self.set_on(o, key, v, t)? {
            return if strict { Err(self.readonly_error(t, key)) } else { Ok(()) };
        }
        // Dodanie nowego pola: następny taki sam obiekt przejdzie wprost do nowej klasy.
        let ob = &self.heap.objs[o.0];
        if plain
            && ob.slots.len() == fields + 1
            && ob.shape != before
            && !self.heap.shapes[ob.shape].dict
            && !self.heap.shapes[before].dict
            && epoch == self.heap.proto_epoch
            && self.heap.find(ob.shape, key).is_some_and(|p| p == (fields as u32, WEC))
        {
            ic.set(Ic { shape: before, next: ob.shape, epoch, ..Ic::new(key) });
        }
        Ok(())
    }
    fn define_field_ic(&mut self, o: ObjId, v: Value, ic: &Cell<Ic>) -> JsResult<()> {
        let key = ic.get().key;
        let before = self.heap.objs[o.0].shape;
        let ob = &self.heap.objs[o.0];
        let plain = matches!(ob.kind, Kind::Ordinary)
            && ob.flags & (Obj::EXTENSIBLE | Obj::LAZY | Obj::IS_PROTO) == Obj::EXTENSIBLE
            && !self.heap.shapes[before].dict
            && self.heap.find(before, key).is_none();
        if !plain {
            return self.create_data_or_throw(o, key, v);
        }
        self.heap.add_prop(o, key, v, WEC);
        let next = self.heap.objs[o.0].shape;
        if !self.heap.shapes[next].dict {
            ic.set(Ic { shape: before, next, ..Ic::new(key) });
        }
        Ok(())
    }
    /// Sprawdza, czy prototypy tablic nie mają indeksów, i zapamiętuje wynik.
    pub(crate) fn protos_clean(&mut self) -> bool {
        if self.clean_protos == self.heap.proto_epoch {
            return true;
        }
        for (r, i) in (0..self.realms.len()).flat_map(|r| [(r, I::ArrayProto), (r, I::ObjectProto)]) {
            // Zwolniony realm nie ma już swoich obiektów.
            let Some(&o) = self.realms[r].intr.get(i as usize) else { continue };
            if matches!(&self.heap.objs[o.0].kind, Kind::Array(a) if !a.is_empty())
                || self.heap.props(o).any(|(_, k, _)| k.as_index().is_some())
            {
                return false;
            }
        }
        if self.heap.proto_of(self.intr(I::ArrayProto)) != self.intr(I::ObjectProto) {
            return false;
        }
        self.clean_protos = self.heap.proto_epoch;
        true
    }

    // ----- pola prywatne -----

    fn private_error(&mut self, key: PropKey, what: &str) -> Throw {
        let name = self.key_text(key);
        self.type_error(&format!("Cannot {what} private member {name} from an object whose class did not declare it"))
    }
    fn get_private(&mut self, t: Value, k: Value) -> JsResult {
        let key = PropKey(k.as_sym().unwrap_or(0));
        let Some(o) = t.as_obj() else { return Err(self.private_error(key, "read")) };
        let ob = &self.heap.objs[o.0];
        let Some((slot, _)) = self.heap.find(ob.shape, key) else { return Err(self.private_error(key, "read")) };
        let v = ob.slots[slot as usize];
        match v.as_accessor() {
            Some(a) => {
                if matches!(self.heap.objs[a.0].kind, Kind::Accessor(Value::UNDEFINED, _)) {
                    let name = self.key_text(key);
                    return Err(self.type_error(&format!("'{name}' was defined without a getter")));
                }
                self.call_getter(a, t)
            }
            None => Ok(v),
        }
    }
    fn set_private(&mut self, t: Value, k: Value, v: Value) -> JsResult<()> {
        let key = PropKey(k.as_sym().unwrap_or(0));
        let Some(o) = t.as_obj() else { return Err(self.private_error(key, "write")) };
        let Some((slot, f)) = self.heap.find(self.heap.objs[o.0].shape, key) else { return Err(self.private_error(key, "write")) };
        let old = self.heap.objs[o.0].slots[slot as usize];
        if let Some(a) = old.as_accessor() {
            let set = match self.heap.objs[a.0].kind {
                Kind::Accessor(_, s) => s,
                _ => Value::UNDEFINED,
            };
            if set.is_undefined() {
                let name = self.key_text(key);
                return Err(self.type_error(&format!("'{name}' was defined without a setter")));
            }
            self.call(set, t, &[v])?;
            return Ok(());
        }
        if f & W == 0 {
            let name = self.key_text(key);
            return Err(self.type_error(&format!("Private method '{name}' is not writable")));
        }
        self.heap.objs[o.0].slots[slot as usize] = v;
        Ok(())
    }
    fn def_private(&mut self, kind: u8, t: Value, k: Value, v: Value) -> JsResult<()> {
        let key = PropKey(k.as_sym().unwrap_or(0));
        let Some(o) = t.as_obj() else { return Ok(()) };
        let shape = self.heap.objs[o.0].shape;
        let found = self.heap.find(shape, key);
        if kind >= 2 {
            // Getter i setter tej samej nazwy dzielą jedno pole.
            if let Some((slot, _)) = found
                && let Some(a) = self.heap.objs[o.0].slots[slot as usize].as_accessor()
                && let Kind::Accessor(g, s) = &mut self.heap.objs[a.0].kind
            {
                let half = if kind == 2 { g } else { s };
                if half.is_undefined() {
                    *half = v;
                    return Ok(());
                }
            }
        }
        if found.is_some() {
            let name = self.key_text(key);
            return Err(self.type_error(&format!("Cannot initialize {name} twice on the same object")));
        }
        if !self.is_extensible(o)? {
            return Err(self.type_error("Cannot define private field on a non-extensible object"));
        }
        self.materialize(o);
        let (v, flags) = match kind {
            0 => (v, W),
            1 => (v, 0),
            _ => {
                let (g, s) = if kind == 2 { (v, Value::UNDEFINED) } else { (Value::UNDEFINED, v) };
                (Value::accessor(self.heap.new_obj(ObjId::NONE, Kind::Accessor(g, s))), crate::heap::ACC)
            }
        };
        self.heap.add_prop(o, key, v, flags);
        Ok(())
    }

    // ----- for-in -----

    fn for_in_start(&mut self, v: Value) -> JsResult {
        let (obj, keys) = if v.is_nullish() {
            (ObjId::NONE, Vec::new())
        } else {
            let o = self.to_object(v)?;
            (o, self.for_in_keys(o)?)
        };
        let shape = if obj.is_none() || self.is_exotic(obj) || !matches!(self.heap.objs[obj.0].kind, Kind::Ordinary) {
            NONE
        } else {
            self.heap.objs[obj.0].shape
        };
        let st = ForInState { obj, keys, pos: 0, seen: None, shape };
        let o = self.heap.new_obj(ObjId::NONE, Kind::ForIn(Box::new(st)));
        Ok(Value::obj(o))
    }
    fn for_in_keys(&mut self, o: ObjId) -> JsResult<Vec<PropKey>> {
        let mut keys = self.own_keys(o)?;
        keys.retain(|&k| !self.heap.is_symbol_key(k));
        Ok(keys)
    }
    fn for_in_next(&mut self, it: Value) -> JsResult<Option<Value>> {
        let Some(it) = it.as_obj() else { return Ok(None) };
        loop {
            let Kind::ForIn(st) = &mut self.heap.objs[it.0].kind else { return Ok(None) };
            if st.obj.is_none() {
                return Ok(None);
            }
            let obj = st.obj;
            if let Some(&key) = st.keys.get(st.pos) {
                st.pos += 1;
                let shape = st.shape;
                if st.seen.as_ref().is_some_and(|s| s.contains_key(&key)) {
                    continue;
                }
                if let Some(s) = &mut st.seen {
                    s.insert(key, ());
                }
                // Klucz mógł zniknąć w trakcie pętli.
                let flags = if shape != NONE && self.heap.objs[obj.0].shape == shape && !self.heap.shapes[shape].dict {
                    self.heap.find(shape, key).map(|p| p.1)
                } else {
                    self.get_own(obj, key)?.map(|p| p.flags)
                };
                if flags.is_some_and(|f| f & E != 0) {
                    return Ok(Some(self.heap.key_value(key)));
                }
                continue;
            }
            // Dalej prototyp. Zbiór odwiedzonych nazw powstaje dopiero, gdy ten ma
            // coś wyliczalnego, czyli prawie nigdy.
            let visited = std::mem::take(&mut st.keys);
            let mut p = self.get_proto(obj)?;
            let mut keys = Vec::new();
            while let Some(o) = p {
                if self.is_exotic(o) || self.heap.props(o).any(|(_, _, f)| f & E != 0) || self.has_elements(o) {
                    keys = self.for_in_keys(o)?;
                    break;
                }
                // Niewyliczalne nazwy też przesłaniają dalsze prototypy.
                let names: Vec<PropKey> = self.heap.props(o).map(|p| p.1).collect();
                if let Kind::ForIn(st) = &mut self.heap.objs[it.0].kind
                    && let Some(s) = &mut st.seen
                {
                    s.extend(names.into_iter().map(|k| (k, ())));
                }
                p = self.get_proto(o)?;
            }
            let Kind::ForIn(st) = &mut self.heap.objs[it.0].kind else { return Ok(None) };
            if p.is_some() {
                st.seen.get_or_insert_default().extend(visited.into_iter().map(|k| (k, ())));
            }
            st.obj = p.unwrap_or(ObjId::NONE);
            st.keys = keys;
            st.pos = 0;
            st.shape = NONE;
        }
    }
    fn has_elements(&self, o: ObjId) -> bool {
        match &self.heap.objs[o.0].kind {
            Kind::Array(a) => !a.is_empty(),
            Kind::Arguments(a) => !a.elems.is_empty(),
            Kind::Primitive(v) => v.is_string(),
            Kind::Typed(_) => true,
            _ => false,
        }
    }
}

const ACC_ONLY: u8 = crate::heap::ACC;

pub(crate) fn is_fn_prop(k: PropKey) -> bool {
    k == atoms::length || k == atoms::name || k == atoms::prototype
}
pub(crate) fn is_ctor_kind(t: &Template) -> bool {
    match t.func.kind {
        FnKind::Normal => !t.func.is_async && !t.func.is_gen,
        FnKind::Ctor | FnKind::DerivedCtor => true,
        _ => false,
    }
}
fn lit(l: Lit) -> Value {
    match l {
        Lit::Undefined => Value::UNDEFINED,
        Lit::Null => Value::NULL,
        Lit::True => Value::TRUE,
        Lit::False => Value::FALSE,
        Lit::Empty => Value::EMPTY,
    }
}

/// Stan iteracji. `next` równe `EMPTY` oznacza, że krok wykonuje sam silnik:
/// tablica (wtedy `pos` to indeks) albo iterator wbudowany.
#[derive(Clone, Copy)]
pub(crate) struct Iter {
    pub it: Value,
    pub next: Value,
    pub pos: Value,
}

impl Vm {
    fn save_iter(&mut self, at: usize, i: Iter) {
        self.stack[at] = i.it;
        self.stack[at + 1] = i.next;
        self.stack[at + 2] = i.pos;
    }
}

impl Vm {
    /// Tablica części szablonu ze znacznikiem, zamrożona razem z `raw`.
    fn template_object(&mut self, code: &Code, k: usize) -> JsResult {
        let t = &code.templates[k];
        if !t.object.get().is_empty() {
            return Ok(t.object.get());
        }
        let raw = self.new_array(t.raw.clone());
        let o = self.new_array(t.cooked.clone());
        self.heap.add_prop(o, atoms::raw, raw.into(), 0);
        self.freeze(raw, true)?;
        self.freeze(o, true)?;
        t.object.set(o.into());
        Ok(o.into())
    }
}
