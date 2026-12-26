//! Between the heap of JavaScript and the store of WebAssembly (`rf_wasm`): values, calls both ways, and what keeps what
//! alive. The interface that pages see is in `builtins/wasm.rs`.
//!
//! The bytes of a memory lie in its `ArrayBuffer`, so scripts reach them like those of any other buffer, and the heap
//! counts them. They move to the store only when WebAssembly runs that needs them, and go back before any script,
//! collection or pause. Moving is swapping a vector.

use crate::bigint::BigInt;
use crate::builtins::I;
use crate::code::ErrKind;
use crate::heap::{E, FxMap, Heap, Marker};
use crate::interp::{Args, Vm};
use crate::object::{BufferData, JsResult, Kind, NativeFn, Obj, Throw};
use crate::value::{ObjId, PropKey, Value};
use rf_wasm::{Call, Extern, GlobalType, HostCall, Item, Marks, Module, NULL, NewError, Outcome, PAGE, Store, Thing, Trap, ValType};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

/// Jumps between two looks at the limits of time and memory: about a millisecond.
const FUEL: i32 = 1 << 16;
/// Calls with at most so many arguments need no memory of their own.
const FEW: usize = 8;

/// What scripts have for something in the store.
#[derive(Clone, Copy)]
pub(crate) struct Shown {
    object: ObjId,
    /// The buffer of a memory or the exports of an instance.
    pub part: ObjId,
}
const HIDDEN: Shown = Shown { object: ObjId::NONE, part: ObjId::NONE };

pub(crate) struct Wasm {
    pub store: Store,
    /// Objects live as long as their things and the other way round, so a page always gets the same one.
    pub things: FxMap<Thing, Shown>,
    funcs: FxMap<u64, ObjId>,
    /// Memories whose bytes are in the store now.
    here: Vec<u32>,
    /// The tag of exceptions that come from JavaScript.
    pub js_tag: u32,
    /// Bytes of tables that the heap has been told about.
    told: usize,
}

impl Wasm {
    fn new() -> Wasm {
        let mut store = Store::default();
        let ty = store.intern(&rf_wasm::FuncType { params: [ValType::Extern].into(), results: [].into() });
        let js_tag = store.new_tag(ty);
        Wasm { store, things: FxMap::default(), funcs: FxMap::default(), here: Vec::new(), js_tag, told: 0 }
    }
    /// Marks what is needed whatever scripts hold.
    pub fn trace_roots(&self, m: &mut Marker, h: &Heap, marks: &mut Marks) {
        marks.add(Thing::Tag(self.js_tag));
        self.store.trace_calls(marks, &mut |v| see(m, h, v));
    }
    /// Marks what follows from the objects marked so far.
    pub fn trace(&self, m: &mut Marker, h: &Heap, marks: &mut Marks) {
        for (&t, s) in &self.things {
            if !s.object.is_none() && m.is_live(s.object.into()) {
                marks.add(t);
            }
        }
        for (&f, &o) in &self.funcs {
            if m.is_live(o.into()) {
                self.store.trace_ref(f, marks);
            }
        }
        self.store.trace_marked(marks, &mut |v| see(m, h, v));
        for (&t, s) in &self.things {
            if marks.has(t) {
                m.obj(s.object);
                m.obj(s.part);
            }
        }
        for (&f, &o) in &self.funcs {
            if marks.has(Thing::Instance(rf_wasm::instance_of(f))) {
                m.obj(o);
            }
        }
    }
    pub fn swept(&mut self, marks: &Marks) {
        self.things.retain(|&t, _| marks.has(t));
        self.funcs.retain(|&f, _| marks.has(Thing::Instance(rf_wasm::instance_of(f))));
        self.store.sweep(marks);
    }
}
/// A register can hold any number, so it is checked whether it stands for something that exists.
fn see(m: &mut Marker, h: &Heap, v: u64) {
    let v = Value::from_bits(v);
    if h.holds(v) {
        m.value(v);
    }
}

impl Vm {
    pub(crate) fn wasm(&mut self) -> &mut Wasm {
        self.wasm.get_or_insert_with(|| Box::new(Wasm::new()))
    }

    // ----- memories -----

    /// Memories and tables may grow by as much as the heap has left.
    fn make_room(&mut self) {
        let room = self.heap.room();
        let w = self.wasm();
        w.store.memory_limit = w.store.memory_used() + room;
    }
    /// Moves the bytes of a memory to the store.
    fn lend(&mut self, m: u32) {
        let data = match self.heap.buffer(self.buffer_of(m)) {
            Some(b) => std::mem::take(&mut b.data),
            None => Vec::new(),
        };
        let w = self.wasm();
        w.store.put_memory(m, data);
        w.here.push(m);
    }
    /// Moves all bytes back. A memory that has grown gets a new buffer, unless its buffer can grow too.
    fn give_back(&mut self) {
        while let Some(m) = self.wasm().here.pop() {
            let (data, grown) = self.wasm().store.take_memory(m);
            self.heap.charge(grown.unwrap_or(0) as usize * PAGE);
            match self.heap.buffer(self.buffer_of(m)) {
                Some(b) if grown.is_none() || b.max.is_some() => b.data = data,
                _ => self.renew_buffer(m, data, None),
            }
        }
        // The heap counts buffers, but knows nothing of exceptions and tables.
        let Some(w) = &mut self.wasm else { return };
        self.heap.charge(w.store.take_debt());
        let now = w.store.tables_used();
        if now != w.told {
            self.heap.outside.fetch_add(now.wrapping_sub(w.told), Relaxed);
            w.told = now;
        }
    }
    pub(crate) fn buffer_of(&self, m: u32) -> ObjId {
        self.wasm.as_ref().and_then(|w| w.things.get(&Thing::Memory(m))).map_or(ObjId::NONE, |s| s.part)
    }
    /// A new buffer for a memory. The old one loses its bytes.
    fn renew_buffer(&mut self, m: u32, data: Vec<u8>, max: Option<usize>) {
        if let Some(b) = self.heap.buffer(self.buffer_of(m)) {
            b.detached = true;
        }
        let p = self.intr(I::ArrayBufferProto);
        // Empty at first, because the bytes are counted already.
        let new = self.heap.new_obj(p, Kind::Buffer(Box::new(BufferData { data: Vec::new(), max, detached: false, shared: false, fixed: true })));
        if let Some(b) = self.heap.buffer(new) {
            b.data = data;
        }
        self.wasm().things.entry(Thing::Memory(m)).or_insert(HIDDEN).part = new;
    }
    /// The buffer of a memory that can grow with it, or one that can't.
    pub(crate) fn change_buffer(&mut self, m: u32, max: Option<usize>) -> ObjId {
        let old = self.buffer_of(m);
        if self.heap.buffer(old).is_some_and(|b| b.max.is_some() != max.is_some()) {
            let data = self.heap.buffer(old).map(|b| std::mem::take(&mut b.data)).unwrap_or_default();
            self.renew_buffer(m, data, max);
        }
        self.buffer_of(m)
    }
    /// `resize` of the buffer of a memory. `false`: it can't have that size.
    pub(crate) fn resize_memory(&mut self, buf: ObjId, n: usize) -> bool {
        let Some(have) = self.heap.buffer(buf).map(|b| b.data.len()) else { return false };
        let m = self.wasm.as_ref().and_then(|w| w.things.iter().find(|(_, s)| s.part == buf)).map(|(t, _)| *t);
        let (Some(Thing::Memory(m)), Some(more), 0) = (m, n.checked_sub(have), n % PAGE) else { return false };
        self.grow_memory(m, (more / PAGE) as u32).is_some()
    }
    pub(crate) fn grow_memory(&mut self, m: u32, by: u32) -> Option<u32> {
        self.with_memory(Some(m), |s| s.grow_memory(m, by))
    }
    /// Runs `f` while the store has the bytes of the memory `m`. If `f` finds no room, garbage is collected and it tries again.
    pub(crate) fn with_memory<T>(&mut self, m: Option<u32>, mut f: impl FnMut(&mut Store) -> Option<T>) -> Option<T> {
        for last in [false, true] {
            if let Some(m) = m {
                self.lend(m);
            }
            self.make_room();
            let r = f(&mut self.wasm().store);
            self.give_back();
            if r.is_some() || last || !self.wasm().store.was_short() {
                return r;
            }
            self.collect_garbage();
        }
        None
    }
}

/// The objects of a page and what WebAssembly has for them.
impl Vm {
    pub(crate) fn wasm_module(&mut self, m: Arc<Module>) -> ObjId {
        crate::builtins::wasm::namespace(self);
        let p = self.intr(I::WasmModuleProto);
        self.heap.new_obj(p, Kind::WasmModule(m))
    }
    pub(crate) fn new_wasm_memory(&mut self, limits: rf_wasm::Limits) -> Option<u32> {
        let m = self.with_memory(None, |s| s.new_memory(limits))?;
        self.wasm().here.push(m);
        self.give_back();
        Some(m)
    }
    /// The object of something in the store, always the same one.
    pub(crate) fn wasm_object(&mut self, t: Thing) -> ObjId {
        if let Some(o) = self.wasm().things.get(&t).and_then(|s| s.object.some()) {
            return o;
        }
        let proto = self.intr(match t {
            Thing::Instance(_) => I::WasmInstanceProto,
            Thing::Memory(_) => I::WasmMemoryProto,
            Thing::Table(_) => I::WasmTableProto,
            Thing::Global(_) => I::WasmGlobalProto,
            Thing::Tag(_) => I::WasmTagProto,
            Thing::Exn(_) => I::WasmExceptionProto,
        });
        let o = self.heap.new_obj(proto, Kind::Wasm(t));
        self.wasm().things.entry(t).or_insert(HIDDEN).object = o;
        o
    }
    pub(crate) fn wasm_thing(&self, v: Value) -> Option<Thing> {
        match self.heap.objs[v.as_obj()?.0].kind {
            Kind::Wasm(t) => Some(t),
            _ => None,
        }
    }
    /// The function of a page for a function of an instance.
    fn wasm_function(&mut self, func: u64) -> ObjId {
        if let Some(&o) = self.wasm().funcs.get(&func) {
            return o;
        }
        let store = &self.wasm().store;
        let len = store.func_type(store.type_of(func)).params.len().min(255) as u8;
        let run: NativeFn = |vm, a| {
            let func = vm.captured(a.callee, 0).bits();
            vm.call_wasm(func, a)
        };
        // To the collector a reference is a number.
        let o = self.native_with(run, PropKey::index(rf_wasm::number_of(func)), len, vec![Value::from_bits(func)]);
        self.wasm().funcs.insert(func, o);
        o
    }
    /// The reference behind a function from [`Vm::wasm_function`].
    fn func_behind(&self, v: Value) -> Option<u64> {
        let o = v.as_obj()?;
        let ob = &self.heap.objs[o.0];
        let func = matches!(ob.kind, Kind::Native(_)).then(|| ob.slots.first())??.bits();
        (self.wasm.as_ref()?.funcs.get(&func) == Some(&o)).then_some(func)
    }

    // ----- values -----

    /// A value of a page as a register of the type `ty`.
    pub(crate) fn to_wasm(&mut self, v: Value, ty: ValType) -> JsResult<u64> {
        Ok(match ty {
            ValType::I32 => self.to_int32(v)? as u32 as u64,
            ValType::I64 => self.to_big(v)?.to_u64_wrap(),
            ValType::F32 => (self.to_number(v)? as f32).to_bits() as u64,
            ValType::F64 => self.to_number(v)?.to_bits(),
            ValType::Extern | ValType::Func if v.is_null() => NULL,
            ValType::Extern => v.bits(),
            ValType::Func => match self.func_behind(v) {
                Some(f) => f,
                None => return Err(self.type_error("WebAssembly objects are opaque: function-typed object expected")),
            },
            ValType::V128 | ValType::Exn => return Err(self.type_error("type incompatibility when transforming from/to JS")),
        })
    }
    pub(crate) fn from_wasm(&mut self, x: u64, ty: ValType) -> JsResult {
        Ok(match ty {
            ValType::I32 => Value::int(x as i32),
            ValType::I64 => self.heap.new_big(BigInt::from_i64(x as i64)),
            ValType::F32 => Value::num(f32::from_bits(x as u32) as f64),
            ValType::F64 => Value::num(f64::from_bits(x)),
            ValType::Extern | ValType::Func if x == NULL => Value::NULL,
            ValType::Extern => Value::from_bits(x),
            ValType::Func => self.wasm_function(x).into(),
            ValType::V128 | ValType::Exn => return Err(self.type_error("type incompatibility when transforming from/to JS")),
        })
    }
    /// What a variable, a table or an exception gets for `undefined`.
    pub(crate) fn wasm_default(ty: ValType) -> u64 {
        match ty {
            ValType::Extern => Value::UNDEFINED.bits(),
            ValType::Func | ValType::Exn => NULL,
            _ => 0,
        }
    }

    // ----- calls -----

    /// Whether pages have values for all types of the function.
    fn can_cross(&mut self, ty: u32) -> JsResult<()> {
        let t = self.wasm().store.func_type(ty);
        if t.params.iter().chain(&t.results).any(|t| matches!(t, ValType::V128 | ValType::Exn)) {
            return Err(self.type_error("type incompatibility when transforming from/to JS"));
        }
        Ok(())
    }
    fn call_wasm(&mut self, func: u64, a: Args) -> JsResult {
        let ty = self.wasm().store.type_of(func);
        self.can_cross(ty)?;
        let n = self.wasm().store.func_type(ty).params.len();
        let (mut few, mut many) = ([0; FEW], Vec::new());
        let regs = if n <= FEW { &mut few[..n] } else { many.resize(n, 0); &mut many[..] };
        for (i, r) in regs.iter_mut().enumerate() {
            let t = self.wasm().store.func_type(ty).params[i];
            *r = self.to_wasm(a.at(self, i), t)?;
        }
        let call = self.run_wasm(func, regs)?;
        let store = &self.wasm().store;
        // Making values for scripts collects nothing, so the registers may be read one by one after the end of the call.
        let r = match store.func_type(ty).results.len() {
            0 => Ok(Value::UNDEFINED),
            1 => {
                let (x, t) = (store.results(&call)[0], store.func_type(ty).results[0]);
                self.from_wasm(x, t)
            }
            n => (0..n)
                .map(|i| {
                    let store = &self.wasm().store;
                    let (x, t) = (store.results(&call)[i], store.func_type(ty).results[i]);
                    self.from_wasm(x, t)
                })
                .collect::<JsResult<Vec<_>>>()
                .map(|l| self.new_array(l).into()),
        };
        self.wasm().store.finish(call);
        r
    }
    /// Runs a function to its end. The results are in the store until the call is finished.
    fn run_wasm(&mut self, func: u64, regs: &[u64]) -> JsResult<Call> {
        self.make_room();
        let call = match self.wasm().store.begin(func, regs) {
            Ok(c) => c,
            Err(t) => return Err(self.wasm_trap(t)),
        };
        let mark = self.heap.temp.len();
        let end = loop {
            match self.wasm().store.resume(FUEL) {
                Outcome::Done => break Ok(()),
                Outcome::Memory(m) => self.lend(m),
                Outcome::Pause => {
                    self.give_back();
                    if let Err(t) = self.safepoint() {
                        break Err(t);
                    }
                    self.make_room();
                }
                Outcome::Host(h) => {
                    self.give_back();
                    if let Err(t) = self.call_host(&h) {
                        // Nobody catches the end of a script.
                        if t.is_termination() {
                            break Err(t);
                        }
                        let exn = self.to_exn(t.0);
                        if !self.wasm().store.throw(exn) {
                            break Err(t);
                        }
                    }
                    self.heap.temp.truncate(mark);
                    self.make_room();
                }
                Outcome::Trap(t) => break Err(self.wasm_trap(t)),
                Outcome::Throw(e) => break Err(self.from_exn(e)),
            }
        };
        self.give_back();
        match end {
            Ok(()) => Ok(call),
            Err(t) => {
                self.wasm().store.finish(call);
                self.root(t.0);
                Err(t)
            }
        }
    }
    /// Calls a function of the page that WebAssembly has imported.
    fn call_host(&mut self, h: &HostCall) -> JsResult<()> {
        self.can_cross(h.ty)?;
        let n = self.wasm().store.func_type(h.ty).params.len();
        let (mut few, mut many) = ([Value::UNDEFINED; FEW], Vec::new());
        let args = if n <= FEW { &mut few[..n] } else { many.resize(n, Value::UNDEFINED); &mut many[..] };
        for (i, v) in args.iter_mut().enumerate() {
            let store = &self.wasm().store;
            let (x, t) = (store.args(h)[i], store.func_type(h.ty).params[i]);
            *v = self.from_wasm(x, t)?;
        }
        let r = self.call(Value::from_bits(h.host), Value::UNDEFINED, args)?;
        match self.wasm().store.func_type(h.ty).results.len() {
            0 => {}
            1 => {
                let t = self.wasm().store.func_type(h.ty).results[0];
                let x = self.to_wasm(r, t)?;
                self.wasm().store.give(h, &[x]);
            }
            n => {
                if !r.is_object() {
                    return Err(self.type_error("multi-return value must be iterable"));
                }
                let list = self.collect_iter(r)?;
                if list.len() != n {
                    return Err(self.type_error("multi-return length mismatch"));
                }
                // Converting one may run a script and collect the others.
                let list_object = self.new_array(list.clone());
                self.root(list_object.into());
                let mut regs = Vec::with_capacity(n);
                for (i, v) in list.into_iter().enumerate() {
                    let t = self.wasm().store.func_type(h.ty).results[i];
                    regs.push(self.to_wasm(v, t)?);
                }
                self.wasm().store.give(h, &regs);
            }
        }
        Ok(())
    }
    fn wasm_trap(&mut self, t: Trap) -> Throw {
        let kind = if t == Trap::StackOverflow { ErrKind::Range } else { ErrKind::WasmRuntime };
        self.error(kind, t.message())
    }
    /// What a script threw, as an exception of WebAssembly.
    fn to_exn(&mut self, v: Value) -> u64 {
        if let Some(Thing::Exn(e)) = self.wasm_thing(v) {
            return Store::exn_ref(e);
        }
        let x = if v.is_null() { NULL } else { v.bits() };
        let w = self.wasm();
        w.store.new_exn(w.js_tag, [x].into())
    }
    fn from_exn(&mut self, exn: u64) -> Throw {
        let w = self.wasm();
        let (tag, values) = w.store.exn(exn);
        if tag == w.js_tag {
            let v = values[0];
            return Throw(if v == NULL { Value::NULL } else { Value::from_bits(v) });
        }
        Throw(self.wasm_object(Thing::Exn(exn as u32)).into())
    }

    // ----- instances -----

    /// Reads what a module imports.
    pub(crate) fn read_imports(&mut self, module: &Module, from: Value, name: &str) -> JsResult<Vec<Value>> {
        if !from.is_undefined() && !from.is_object() {
            return Err(self.type_error(&format!("{name}: Argument 1 must be an object")));
        }
        let mut out = Vec::with_capacity(module.imports.len());
        for (n, i) in module.imports.iter().enumerate() {
            let Some(o) = from.as_obj() else {
                return Err(self.type_error(&format!("{name}: Imports argument must be present and must be an object")));
            };
            let key = self.key(&i.module);
            let Some(m) = self.get(o, key)?.as_obj() else {
                return Err(self.type_error(&format!("{name}: Import #{n} \"{}\": module is not an object or function", i.module)));
            };
            let key = self.key(&i.name);
            let v = self.get(m, key)?;
            self.root(v);
            out.push(v);
        }
        Ok(out)
    }
    /// Makes an instance and runs its start function.
    pub(crate) fn instantiate(&mut self, module: &Arc<Module>, values: &[Value], name: &str) -> JsResult<ObjId> {
        let mut imports = Vec::with_capacity(values.len());
        for (n, (i, &v)) in module.imports.iter().zip(values).enumerate() {
            imports.push(match self.wasm_import(i.item, v) {
                Ok(e) => e,
                Err(why) => {
                    let e = rf_wasm::LinkError { import: n, message: why.into() };
                    return Err(self.link_error(module, name, e));
                }
            });
        }
        let memory = imports.iter().find_map(|e| if let Extern::Memory(m) = e { Some(*m) } else { None });
        let mut first = true;
        let made = loop {
            if let Some(m) = memory {
                self.lend(m);
            }
            self.make_room();
            let w = self.wasm();
            let before = w.store.memory_used();
            let r = w.store.instantiate(module.clone(), &imports);
            let used = w.store.memory_used() - before;
            if let Ok(i) = r
                && let (Some(m), None) = (w.store.memory_of(i), memory)
            {
                w.here.push(m);
            }
            self.give_back();
            match r {
                Err(NewError::Memory(_)) if first && self.wasm().store.was_short() => {
                    first = false;
                    self.collect_garbage();
                }
                Err(e) => {
                    // What was made for it is garbage now, and the heap should know how much.
                    self.heap.charge(used);
                    break Err(e);
                }
                Ok(i) => break Ok(i),
            }
        };
        let i = match made {
            Ok(i) => i,
            Err(NewError::Link(e)) => return Err(self.link_error(module, name, e)),
            Err(NewError::Trap(t)) => return Err(self.error(ErrKind::WasmRuntime, &format!("{name}: {}", t.message()))),
            Err(NewError::Memory(m)) => return Err(self.range_error(&format!("{name}: {m}"))),
        };
        let o = self.wasm_object(Thing::Instance(i));
        let exports = self.heap.new_obj(ObjId::NONE, Kind::Ordinary);
        for e in &module.exports {
            let v = match self.wasm().store.export(i, e.kind, e.index) {
                Extern::Func(f) => self.wasm_function(f),
                Extern::Host(_) => continue,
                Extern::Table(t) => self.wasm_object(Thing::Table(t)),
                Extern::Memory(m) => self.wasm_object(Thing::Memory(m)),
                Extern::Global(g) => self.wasm_object(Thing::Global(g)),
                Extern::Tag(t) => self.wasm_object(Thing::Tag(t)),
            };
            let key = self.key(&e.name);
            self.heap.add_prop(exports, key, v.into(), E);
        }
        self.heap.objs[exports.0].flags &= !Obj::EXTENSIBLE;
        self.wasm().things.entry(Thing::Instance(i)).or_insert(HIDDEN).part = exports;
        if let Some(f) = self.wasm().store.start(i) {
            let call = self.run_wasm(f, &[])?;
            self.wasm().store.finish(call);
        }
        Ok(o)
    }
    /// What the store gets for an imported value. What fits nowhere becomes a function, and the store refuses that.
    fn wasm_import(&mut self, item: Item, v: Value) -> Result<Extern, &'static str> {
        const NOT_GLOBAL: &str = "global import must be a number, valid Wasm reference, or WebAssembly.Global object";
        let other = Extern::Host(v.bits());
        Ok(match (item, self.wasm_thing(v)) {
            (Item::Func(_), _) => match self.func_behind(v) {
                Some(f) => Extern::Func(f),
                None if self.is_callable(v) => other,
                None => return Err("function import requires a callable"),
            },
            (Item::Global(_), Some(Thing::Global(g))) => Extern::Global(g),
            (Item::Global(g), _) => {
                let fits = match g.ty {
                    ValType::I64 => v.is_bigint(),
                    ValType::I32 | ValType::F32 | ValType::F64 => v.is_number(),
                    _ => true,
                };
                if g.mutable {
                    return Err("imported mutable global must be a WebAssembly.Global object");
                }
                if !fits {
                    return Err(NOT_GLOBAL);
                }
                // Converting numbers runs no script.
                let x = self.to_wasm(v, g.ty).map_err(|_| NOT_GLOBAL)?;
                Extern::Global(self.wasm().store.new_global(GlobalType { ty: g.ty, mutable: false }, [x, 0]))
            }
            (Item::Table(_), Some(Thing::Table(t))) => Extern::Table(t),
            (Item::Memory(_), Some(Thing::Memory(m))) => Extern::Memory(m),
            (Item::Tag(_), Some(Thing::Tag(t))) => Extern::Tag(t),
            _ => other,
        })
    }
    fn link_error(&mut self, module: &Module, name: &str, e: rf_wasm::LinkError) -> Throw {
        let i = &module.imports[e.import];
        self.error(ErrKind::WasmLink, &format!("{name}: Import #{} \"{}\" \"{}\": {}", e.import, i.module, i.name, e.message))
    }
}
