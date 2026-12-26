//! Obiekty wbudowane i budowa realmu.

pub(crate) mod array;
pub(crate) mod clone;
pub(crate) mod collections;
pub(crate) mod date;
mod dispose;
pub(crate) mod error;
pub(crate) mod function;
pub(crate) mod globals;
pub(crate) mod intl;
pub(crate) mod iterator;
pub(crate) mod json;
pub(crate) mod locale;
pub(crate) mod number;
pub(crate) mod object;
pub(crate) mod promise;
pub(crate) mod proxy;
pub(crate) mod regexp;
pub(crate) mod string;
pub(crate) mod symbol;
pub(crate) mod typed;
pub(crate) mod wasm;

use crate::atoms;
use crate::heap::{ACC, C, W, WC};
use crate::interp::{Args, Realm, Vm};
use crate::object::*;
use crate::value::{ObjId, PropKey, Value};

macro_rules! intrinsics {
    ($($name:ident)*) => {
        /// Built-in objects that the engine itself reaches for.
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[repr(u16)]
        pub(crate) enum I { $($name,)* Count }
    };
}
intrinsics! {
    ObjectProto FunctionProto ArrayProto StringProto NumberProto BooleanProto SymbolProto BigIntProto
    ErrorProto TypeErrorProto RangeErrorProto ReferenceErrorProto SyntaxErrorProto EvalErrorProto URIErrorProto
    AggregateErrorProto SuppressedErrorProto
    Iterator IteratorProto AsyncIteratorProto ArrayIteratorProto MapIteratorProto SetIteratorProto StringIteratorProto
    RegExpStringIteratorProto HelperProto WrapProto AsyncFromSyncProto
    GeneratorFunctionProto GeneratorProto AsyncGeneratorFunctionProto AsyncGeneratorProto AsyncFunctionProto
    PromiseProto Promise MapProto SetProto WeakMapProto WeakSetProto WeakRefProto RegistryProto DateProto
    RegExpProto RegExp ArrayBufferProto SharedArrayBufferProto ArrayBuffer SharedArrayBuffer DataViewProto TypedArrayProto TypedArray
    I8Proto U8Proto U8CProto I16Proto U16Proto I32Proto U32Proto F16Proto F32Proto F64Proto I64Proto U64Proto
    I8 U8 U8C I16 U16 I32 U32 F16 F32 F64 I64 U64
    Array ArraySpecies ArrayFromAsync PromiseSpecies ArrayValues ArrayIterNext MapIterNext SetIterNext StringIterNext HelperNext GeneratorNext
    CollatorProto NumberFormatProto DateTimeFormatProto PluralRulesProto RelativeTimeFormatProto ListFormatProto
    SegmenterProto SegmentsProto SegmentIteratorProto LocaleProto DisplayNamesProto
    FnCall FnHasInstance Eval ThrowTypeError RegistryCleanup RegExpExec ObjectToString
    DisposableStackProto AsyncDisposableStackProto
    WebAssembly WasmModuleProto WasmInstanceProto WasmMemoryProto WasmTableProto WasmGlobalProto WasmTagProto WasmExceptionProto
    WasmCompileErrorProto WasmLinkErrorProto WasmRuntimeErrorProto
}

pub(crate) type Def = (&'static str, u8, NativeFn);

/// A stand-in for functions that have another way in, and a shared empty function.
pub(crate) fn nothing(_: &mut Vm, _: Args) -> JsResult {
    Ok(Value::UNDEFINED)
}
pub(crate) fn return_this(_: &mut Vm, a: Args) -> JsResult {
    Ok(a.this)
}

impl Vm {
    /// A key from a table: `@@name` is a built-in symbol.
    fn def_key(&mut self, name: &str) -> PropKey {
        let Some(s) = name.strip_prefix("@@") else { return self.heap.key(name) };
        let i = atoms::SYMBOLS.iter().position(|d| d["Symbol.".len()..] == *s).unwrap_or(0);
        PropKey((atoms::NAMES.len() + i) as u32)
    }
    pub(crate) fn native(&mut self, name: PropKey, len: u8, f: NativeFn, prefix: u8, ctor: bool) -> ObjId {
        let n = Native { f, quick: None, name, len, ctor, prefix, realm: self.realm as u16, host: false };
        let shape = self.realms[self.realm].function_shape;
        let o = self.heap.new_obj_shaped(shape, Slots::None, Kind::Native(n));
        self.heap.objs[o.0].flags |= Obj::LAZY;
        o
    }
    pub(crate) fn method(&mut self, o: ObjId, d: &Def) -> ObjId {
        let key = self.def_key(d.0);
        let f = self.native(key, d.1, d.2, 0, false);
        // Methods of the conversion symbols are read-only.
        let flags = if key == atoms::sym_to_primitive { C } else { WC };
        self.materialize(o);
        self.heap.add_prop(o, key, Value::obj(f), flags);
        f
    }
    pub(crate) fn methods(&mut self, o: ObjId, defs: &[Def]) {
        for d in defs {
            self.method(o, d);
        }
    }
    /// Gives methods that `o` already has their quick versions.
    pub(crate) fn quicken(&mut self, o: ObjId, defs: &[(&'static str, Quick)]) {
        for d in defs {
            let key = self.def_key(d.0);
            let ob = &self.heap.objs[o.0];
            let f = self.heap.find(ob.shape, key).and_then(|(slot, _)| ob.slots[slot as usize].as_obj());
            if let Some(f) = f
                && let Kind::Native(n) = &mut self.heap.objs[f.0].kind
            {
                n.quick = Some(d.1);
            }
        }
    }
    pub(crate) fn getter(&mut self, o: ObjId, name: &str, g: NativeFn, s: Option<NativeFn>) {
        let key = self.def_key(name);
        let g = Value::obj(self.native(key, 0, g, 1, false));
        let s = s.map_or(Value::UNDEFINED, |s| Value::obj(self.native(key, 1, s, 2, false)));
        let a = self.heap.new_obj(ObjId::NONE, Kind::Accessor(g, s));
        self.materialize(o);
        self.heap.add_prop(o, key, Value::accessor(a), ACC | C);
    }
    pub(crate) fn getters(&mut self, o: ObjId, defs: &[(&'static str, NativeFn)]) {
        for d in defs {
            self.getter(o, d.0, d.1, None);
        }
    }
    pub(crate) fn constant_prop(&mut self, o: ObjId, name: &str, v: Value) {
        let k = self.def_key(name);
        self.materialize(o);
        self.heap.add_prop(o, k, v, 0);
    }
    pub(crate) fn tag(&mut self, o: ObjId, name: &str) {
        let v = Value::str(self.heap.key(name).str());
        self.heap.add_prop(o, atoms::sym_to_string_tag, v, C);
    }
    pub(crate) fn set_intr(&mut self, i: I, o: ObjId) {
        self.realms[self.realm].intr[i as usize] = o;
    }
    /// A new ordinary object remembered as built-in.
    pub(crate) fn proto(&mut self, i: I, parent: I) -> ObjId {
        let parent = self.intr(parent);
        let o = self.heap.new_obj(parent, Kind::Ordinary);
        self.set_intr(i, o);
        o
    }
    /// A constructor tied to a prototype, visible in the global object.
    pub(crate) fn ctor(&mut self, name: &str, len: u8, f: NativeFn, proto: ObjId) -> ObjId {
        let c = self.ctor_hidden(name, len, f, proto, WC);
        let g = self.global();
        let key = self.heap.key(name);
        self.heap.add_prop(g, key, Value::obj(c), WC);
        c
    }
    pub(crate) fn ctor_hidden(&mut self, name: &str, len: u8, f: NativeFn, proto: ObjId, flags: u8) -> ObjId {
        let key = self.heap.key(name);
        let c = self.native(key, len, f, 0, true);
        self.materialize(c);
        self.heap.add_prop(c, atoms::prototype, Value::obj(proto), 0);
        self.heap.add_prop(proto, atoms::constructor, Value::obj(c), flags);
        c
    }
    pub(crate) fn species_getter(&mut self, c: ObjId) {
        self.getter(c, "@@species", return_this, None);
    }
    /// The same, and the engine remembers the function to know later whether a page has replaced it.
    pub(crate) fn known_species_getter(&mut self, c: ObjId, slot: I) {
        self.species_getter(c);
        if let Some(g) = self.getter_of(c, atoms::sym_species) {
            self.set_intr(slot, g);
        }
    }
    /// The function behind an own accessor.
    pub(crate) fn getter_of(&self, o: ObjId, key: PropKey) -> Option<ObjId> {
        let ob = &self.heap.objs[o.0];
        let a = ob.slots[self.heap.find(ob.shape, key)?.0 as usize].as_accessor()?;
        let Kind::Accessor(g, _) = self.heap.objs[a.0].kind else { return None };
        g.as_obj()
    }
    pub(crate) fn namespace_obj(&mut self, name: &str) -> ObjId {
        let o = self.new_object();
        self.tag(o, name);
        let g = self.global();
        let key = self.heap.key(name);
        self.heap.add_prop(g, key, Value::obj(o), WC);
        o
    }
    /// The error of calling a method on a wrong object.
    pub(crate) fn incompatible(&mut self, method: &str, v: Value) -> Throw {
        let t = self.brief(v);
        self.type_error(&format!("Method {method} called on incompatible receiver {t}"))
    }
    pub(crate) fn need_new(&mut self, a: &Args, name: &str) -> JsResult<()> {
        if a.is_new() {
            return Ok(());
        }
        Err(self.type_error(&format!("Constructor {name} requires 'new'")))
    }
    pub(crate) fn need_callable(&mut self, v: Value) -> JsResult<()> {
        if self.is_callable(v) {
            return Ok(());
        }
        let t = self.brief(v);
        Err(self.type_error(&format!("{t} is not a function")))
    }
}

/// A realm with the global object `global`, which has to be an empty object.
pub(crate) fn create_realm(vm: &mut Vm, global: ObjId) -> usize {
    let slot = vm.realms.iter().position(|r| r.is_dead()).unwrap_or(vm.realms.len());
    let object_proto = vm.heap.new_obj(ObjId::NONE, Kind::Ordinary);
    let nop = Native { f: nothing, quick: None, name: PropKey::NONE, len: 0, ctor: false, prefix: 0, realm: slot as u16, host: false };
    let function_proto = vm.heap.new_obj(object_proto, Kind::Native(nop));
    vm.heap.objs[function_proto.0].flags |= Obj::LAZY;
    let array_proto = vm.heap.new_obj(object_proto, Kind::Array(Vec::new()));
    vm.heap.set_proto(global, object_proto);
    let object_shape = vm.heap.root_shape(object_proto);
    let array_shape = vm.heap.root_shape(array_proto);
    let function_shape = vm.heap.root_shape(function_proto);
    let s = vm.heap.shape_add(object_shape, atoms::value, crate::heap::WEC);
    let result_shape = vm.heap.shape_add(s, atoms::done, crate::heap::WEC);
    let desc_shape = [atoms::writable, atoms::enumerable, atoms::configurable]
        .into_iter()
        .fold(s, |s, k| vm.heap.shape_add(s, k, crate::heap::WEC));
    let s = vm.heap.shape_add(object_shape, atoms::length, crate::heap::WC);
    let s = vm.heap.shape_add(s, atoms::sym_iterator, crate::heap::WC);
    let args_shapes = [crate::heap::WC, crate::heap::ACC].map(|flags| vm.heap.shape_add(s, atoms::callee, flags));
    let mut intr = vec![ObjId::NONE; I::Count as usize];
    intr[I::ObjectProto as usize] = object_proto;
    intr[I::FunctionProto as usize] = function_proto;
    intr[I::ArrayProto as usize] = array_proto;
    let realm = Realm {
        global,
        lex: Default::default(),
        lex_vals: Vec::new(),
        intr,
        object_shape,
        array_shape,
        function_shape,
        capturing_shapes: Vec::new(),
        args_shapes,
        args_callee: ObjId::NONE,
        result_shape,
        desc_shape,
        regexp_shape: object_shape,
        regexp_slots: Vec::new(),
        last_match: Default::default(),
        intl_symbol: Value::UNDEFINED,
        data: None,
        host: None,
        pinned: true,
    };
    match vm.realms.get_mut(slot) {
        Some(r) => *r = realm,
        None => vm.realms.push(realm),
    }
    let old = std::mem::replace(&mut vm.realm, slot);
    let id = vm.realm;
    vm.cur.realm = if vm.frames.is_empty() { id as u16 } else { vm.cur.realm };
    // The global object has over a hundred fields: it gets a dictionary class at once.
    vm.heap.make_dict(global);
    globals::init(vm);
    object::init(vm);
    function::init(vm);
    error::init(vm);
    symbol::init(vm);
    iterator::init(vm);
    array::init(vm);
    string::init(vm);
    number::init(vm);
    promise::init(vm);
    collections::init(vm);
    dispose::init(vm);
    regexp::init(vm);
    json::init(vm);
    date::init(vm);
    proxy::init(vm);
    typed::init(vm);
    intl::init(vm);
    vm.heap.add_prop(global, atoms::global_this, Value::obj(global), WC);
    vm.realm = old;
    if vm.realms.len() == 1 {
        vm.cur.realm = 0;
    } else if vm.frames.is_empty() {
        vm.cur.realm = old as u16;
    }
    id
}
