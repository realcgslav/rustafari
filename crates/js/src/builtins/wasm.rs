//! `WebAssembly`: the interface that pages see. What is behind it is in `crate::wasm`.

use super::*;
use crate::code::ErrKind;
use crate::heap::{E, WEC};
use crate::ops::error_proto;
use rf_wasm::{ExternKind, FuncType, GlobalType, Limits, MAX_PAGES, MAX_TABLE, Module, PAGE, Store, TableType, Thing, ValType};
use std::sync::{Arc, Mutex};

/// Methods and getters as WebIDL describes them: a page can list them.
fn put_methods(vm: &mut Vm, o: ObjId, defs: &[Def]) {
    for d in defs {
        let key = vm.heap.key(d.0);
        let f = vm.native(key, d.1, d.2, 0, false);
        vm.materialize(o);
        vm.heap.add_prop(o, key, f.into(), WEC);
    }
}
fn put_getter(vm: &mut Vm, o: ObjId, name: &str, get: NativeFn, set: Option<NativeFn>) {
    let key = vm.heap.key(name);
    let g = vm.native(key, 0, get, 1, false).into();
    let s = set.map_or(Value::UNDEFINED, |s| vm.native(key, 1, s, 2, false).into());
    let a = vm.heap.new_obj(ObjId::NONE, Kind::Accessor(g, s));
    vm.heap.add_prop(o, key, Value::accessor(a), ACC | E | C);
}

/// The object `WebAssembly` of the current realm.
pub(crate) fn namespace(vm: &mut Vm) -> ObjId {
    if let Some(o) = vm.intr(I::WebAssembly).some() {
        return o;
    }
    let ns = vm.proto(I::WebAssembly, I::ObjectProto);
    vm.tag(ns, "WebAssembly");
    put_methods(
        vm,
        ns,
        &[
            ("validate", 1, |vm, a| {
                let bytes = source(vm, a.at(vm, 0), "WebAssembly.validate()")?;
                Ok(Module::new(bytes).is_ok().into())
            }),
            ("compile", 1, |vm, a| Ok(compile_later(vm, a, "WebAssembly.compile()")?.into())),
            ("instantiate", 1, instantiate),
            ("compileStreaming", 1, |vm, a| Ok(compile_answer(vm, a)?.into())),
            ("instantiateStreaming", 1, |vm, a| {
                let module = compile_answer(vm, a)?;
                let imports = a.at(vm, 1);
                Ok(then(vm, module, make_instance, vec![imports]))
            }),
        ],
    );
    let class = |vm: &mut Vm, name: &str, i: I, len: u8, f: NativeFn| {
        let p = vm.proto(i, I::ObjectProto);
        let c = vm.ctor_hidden(name, len, f, p, WC);
        let key = vm.heap.key(name);
        vm.heap.add_prop(ns, key, c.into(), WC);
        vm.tag(p, &format!("WebAssembly.{name}"));
        (c, p)
    };

    let (c, _) = class(vm, "Module", I::WasmModuleProto, 1, |vm, a| {
        vm.need_new(&a, "WebAssembly.Module")?;
        let bytes = source(vm, a.at(vm, 0), "WebAssembly.Module()")?;
        let m = compile(vm, bytes, "WebAssembly.Module()")?;
        adopt(vm, m, &a, I::WasmModuleProto)
    });
    put_methods(
        vm,
        c,
        &[
            ("exports", 1, |vm, a| {
                let m = module(vm, a.at(vm, 0), "WebAssembly.Module.exports()")?;
                let list = m.exports.iter().map(|e| describe(vm, &[("name", &e.name), ("kind", kind(e.kind))])).collect();
                Ok(vm.new_array(list).into())
            }),
            ("imports", 1, |vm, a| {
                let m = module(vm, a.at(vm, 0), "WebAssembly.Module.imports()")?;
                let list = m.imports.iter().map(|i| describe(vm, &[("module", &i.module), ("name", &i.name), ("kind", kind(i.item.kind()))])).collect();
                Ok(vm.new_array(list).into())
            }),
            ("customSections", 2, |vm, a| {
                let m = module(vm, a.at(vm, 0), "WebAssembly.Module.customSections()")?;
                if a.at(vm, 1).is_undefined() {
                    return Err(vm.type_error("WebAssembly.Module.customSections(): Argument 1 is required"));
                }
                let name = vm.to_str(a.at(vm, 1))?;
                // Half of a pair of surrogates is in no name of a module.
                let Ok(name) = String::from_utf16(&vm.text_units(name)) else { return Ok(vm.new_array(vec![]).into()) };
                let list = m.custom_sections(&name).map(|b| vm.array_buffer(b.to_vec()).into()).collect();
                Ok(vm.new_array(list).into())
            }),
        ],
    );

    let (_, p) = class(vm, "Instance", I::WasmInstanceProto, 1, |vm, a| {
        vm.need_new(&a, "WebAssembly.Instance")?;
        let name = "WebAssembly.Instance()";
        let m = module(vm, a.at(vm, 0), name)?;
        let imports = vm.read_imports(&m, a.at(vm, 1), name)?;
        let i = vm.instantiate(&m, &imports, name)?;
        adopt(vm, i.into(), &a, I::WasmInstanceProto)
    });
    let exports: NativeFn = |vm, a| match vm.wasm_thing(a.this) {
        Some(t @ Thing::Instance(_)) => Ok(vm.wasm().things.get(&t).map_or(Value::UNDEFINED, |s| s.part.into())),
        _ => Err(vm.incompatible("WebAssembly.Instance.exports", a.this)),
    };
    put_getter(vm, p, "exports", exports, None);

    let (_, p) = class(vm, "Memory", I::WasmMemoryProto, 1, new_memory);
    put_methods(
        vm,
        p,
        &[
            ("grow", 1, |vm, a| {
                let m = this_memory(vm, a)?;
                vm.need_args(&a, 1, "grow")?;
                let by = natural(vm, a.at(vm, 0), "WebAssembly.Memory.grow(): Argument 0")?;
                match vm.grow_memory(m, by) {
                    Some(old) => Ok(Value::num(old as f64)),
                    None => Err(vm.range_error("WebAssembly.Memory.grow(): Maximum memory size exceeded")),
                }
            }),
            ("toFixedLengthBuffer", 0, |vm, a| {
                let m = this_memory(vm, a)?;
                Ok(vm.change_buffer(m, None).into())
            }),
            ("toResizableBuffer", 0, |vm, a| {
                let m = this_memory(vm, a)?;
                let Some(max) = vm.wasm().store.memory_limits(m).max else {
                    return Err(vm.type_error("WebAssembly.Memory.toResizableBuffer(): Memory must have a maximum"));
                };
                Ok(vm.change_buffer(m, Some(max as usize * PAGE)).into())
            }),
        ],
    );
    let buffer: NativeFn = |vm, a| {
        let m = this_memory(vm, a)?;
        Ok(vm.buffer_of(m).into())
    };
    put_getter(vm, p, "buffer", buffer, None);

    let (_, p) = class(vm, "Table", I::WasmTableProto, 1, new_table);
    put_methods(
        vm,
        p,
        &[
            ("grow", 1, |vm, a| {
                let t = this_table(vm, a)?;
                vm.need_args(&a, 1, "grow")?;
                let by = natural(vm, a.at(vm, 0), "WebAssembly.Table.grow(): Argument 0")?;
                let v = element(vm, &a, t)?;
                match vm.with_memory(None, |s| s.grow_table(t, by, v)) {
                    Some(old) => Ok(Value::num(old as f64)),
                    None => Err(vm.range_error("WebAssembly.Table.grow(): failed to grow table")),
                }
            }),
            ("set", 1, |vm, a| {
                let t = this_table(vm, a)?;
                vm.need_args(&a, 1, "set")?;
                let i = natural(vm, a.at(vm, 0), "WebAssembly.Table.set(): Argument 0")?;
                let v = element(vm, &a, t)?;
                match vm.wasm().store.set_table(t, i, v) {
                    Some(()) => Ok(Value::UNDEFINED),
                    None => Err(vm.range_error("WebAssembly.Table.set(): invalid address in table")),
                }
            }),
            ("get", 1, |vm, a| {
                let t = this_table(vm, a)?;
                vm.need_args(&a, 1, "get")?;
                let i = natural(vm, a.at(vm, 0), "WebAssembly.Table.get(): Argument 0")?;
                let store = &vm.wasm().store;
                let (x, ty) = (store.table(t).get(i as usize).copied(), store.table_type(t).elem);
                match x {
                    Some(x) => vm.from_wasm(x, ty),
                    None => Err(vm.range_error("WebAssembly.Table.get(): invalid address in table")),
                }
            }),
        ],
    );
    let length: NativeFn = |vm, a| {
        let t = this_table(vm, a)?;
        Ok(Value::num(vm.wasm().store.table(t).len() as f64))
    };
    put_getter(vm, p, "length", length, None);

    let (_, p) = class(vm, "Global", I::WasmGlobalProto, 1, new_global);
    put_methods(vm, p, &[("valueOf", 0, global_value)]);
    let set: NativeFn = |vm, a| {
        let g = this_global(vm, a)?;
        let ty = vm.wasm().store.global(g).0;
        if !ty.mutable {
            return Err(vm.type_error("set WebAssembly.Global.value: Can't set the value of an immutable global."));
        }
        let x = vm.to_wasm(a.at(vm, 0), ty.ty)?;
        vm.wasm().store.set_global(g, [x, 0]);
        Ok(Value::UNDEFINED)
    };
    put_getter(vm, p, "value", global_value, Some(set));

    class(vm, "Tag", I::WasmTagProto, 1, |vm, a| {
        vm.need_new(&a, "WebAssembly.Tag")?;
        let d = descriptor(vm, &a, "WebAssembly.Tag()")?;
        let list = field(vm, d, "parameters")?;
        if !list.is_object() {
            return Err(vm.type_error("WebAssembly.Tag(): Argument 0 must be a tag type with 'parameters'"));
        }
        let mut params = Vec::new();
        for v in vm.collect_iter(list)? {
            let name = vm.to_text(v)?;
            params.push(value_type(vm, &name, "WebAssembly.Tag()")?);
        }
        let store = &mut vm.wasm().store;
        let ty = store.intern(&FuncType { params: params.into(), results: [].into() });
        let t = store.new_tag(ty);
        let o = vm.wasm_object(Thing::Tag(t));
        adopt(vm, o.into(), &a, I::WasmTagProto)
    });

    let (_, p) = class(vm, "Exception", I::WasmExceptionProto, 2, new_exception);
    put_methods(
        vm,
        p,
        &[
            ("is", 1, |vm, a| {
                let e = this_exn(vm, a)?;
                let t = tag_at(vm, &a, "WebAssembly.Exception.is()")?;
                Ok((vm.wasm().store.exn(e).0 == t).into())
            }),
            ("getArg", 2, |vm, a| {
                let e = this_exn(vm, a)?;
                vm.need_args(&a, 2, "getArg")?;
                let t = tag_at(vm, &a, "WebAssembly.Exception.getArg()")?;
                let i = natural(vm, a.at(vm, 1), "WebAssembly.Exception.getArg(): Index")? as usize;
                let store = &vm.wasm().store;
                let (tag, values) = store.exn(e);
                if tag != t {
                    return Err(vm.type_error("WebAssembly.Exception.getArg(): First argument does not match the exception tag"));
                }
                let types = &store.tag_type(t).params;
                let Some(&ty) = types.get(i) else {
                    return Err(vm.range_error("WebAssembly.Exception.getArg(): Index must be convertible to a valid number"));
                };
                let x = values[rf_wasm::slots(&types[..i]) as usize];
                vm.from_wasm(x, ty)
            }),
        ],
    );
    // An object with the property `stack` gets one of its own, see `new_exception`.
    put_getter(vm, p, "stack", |_, _| Ok(Value::UNDEFINED), None);

    let base = vm.intr(I::ErrorProto);
    let base = match vm.heap.find(vm.heap.objs[base.0].shape, atoms::constructor) {
        Some((slot, _)) => vm.heap.objs[base.0].slots[slot as usize].as_obj(),
        None => None,
    };
    let errors: [(&str, ErrKind, NativeFn); 3] = [
        ("CompileError", ErrKind::WasmCompile, |vm, a| error::construct(vm, a, ErrKind::WasmCompile)),
        ("LinkError", ErrKind::WasmLink, |vm, a| error::construct(vm, a, ErrKind::WasmLink)),
        ("RuntimeError", ErrKind::WasmRuntime, |vm, a| error::construct(vm, a, ErrKind::WasmRuntime)),
    ];
    for (name, kind, f) in errors {
        let p = vm.proto(error_proto(kind), I::ErrorProto);
        let c = vm.ctor_hidden(name, 1, f, p, WC);
        if let Some(b) = base {
            vm.heap.set_proto(c, b);
        }
        error::describe(vm, p, name);
        let key = vm.heap.key(name);
        vm.heap.add_prop(ns, key, c.into(), WC);
    }
    let get: NativeFn = |vm, _| {
        let t = vm.wasm().js_tag;
        Ok(vm.wasm_object(Thing::Tag(t)).into())
    };
    put_getter(vm, ns, "JSTag", get, None);
    ns
}

// ----- arguments -----

/// A copy of the bytes of a buffer or a view.
fn source(vm: &mut Vm, v: Value, name: &str) -> JsResult<Vec<u8>> {
    let o = v.as_obj().filter(|o| matches!(vm.heap.objs[o.0].kind, Kind::Buffer(_) | Kind::Typed(_) | Kind::DataView(_)));
    match o {
        Some(o) => Ok(vm.bytes(o).unwrap_or(&[]).to_vec()),
        None => Err(vm.type_error(&format!("{name}: Argument 0 must be a buffer source"))),
    }
}
fn descriptor(vm: &mut Vm, a: &Args, name: &str) -> JsResult<ObjId> {
    a.at(vm, 0).as_obj().ok_or_else(|| vm.type_error(&format!("{name}: Argument 0 must be a descriptor")))
}
fn field(vm: &mut Vm, o: ObjId, name: &str) -> JsResult {
    let k = vm.key(name);
    vm.get(o, k)
}
/// A whole number of 32 bits. Others aren't changed to one, they are errors.
fn natural(vm: &mut Vm, v: Value, what: &str) -> JsResult<u32> {
    let n = vm.to_number(v)?.trunc();
    if (0.0..=u32::MAX as f64).contains(&n) {
        return Ok(n as u32);
    }
    Err(vm.type_error(&format!("{what} must be convertible to a valid number")))
}
/// The sizes in a descriptor of a memory or a table.
fn limits(vm: &mut Vm, d: ObjId, most: u32, name: &str) -> JsResult<Limits> {
    let min = field(vm, d, "initial")?;
    if min.is_undefined() {
        return Err(vm.type_error(&format!("{name}: Property 'initial' is required")));
    }
    let min = natural(vm, min, &format!("{name}: Property 'initial'"))?;
    let max = match field(vm, d, "maximum")? {
        v if v.is_undefined() => None,
        v => Some(natural(vm, v, &format!("{name}: Property 'maximum'"))?),
    };
    if max.is_some_and(|m| min > m) {
        return Err(vm.range_error(&format!("{name}: Property 'maximum': value is below the lower bound")));
    }
    if min > most {
        return Err(vm.range_error(&format!("{name}: Property 'initial': value {min} is above the upper bound")));
    }
    Ok(Limits { min, max })
}
fn value_type(vm: &mut Vm, name: &str, what: &str) -> JsResult<ValType> {
    Ok(match name {
        "i32" => ValType::I32,
        "i64" => ValType::I64,
        "f32" => ValType::F32,
        "f64" => ValType::F64,
        "v128" => ValType::V128,
        "externref" => ValType::Extern,
        "anyfunc" => ValType::Func,
        _ => return Err(vm.type_error(&format!("{what}: '{name}' is not a WebAssembly type"))),
    })
}
fn kind(k: ExternKind) -> &'static str {
    match k {
        ExternKind::Func => "function",
        ExternKind::Table => "table",
        ExternKind::Memory => "memory",
        ExternKind::Global => "global",
        ExternKind::Tag => "tag",
    }
}
fn describe(vm: &mut Vm, props: &[(&str, &str)]) -> Value {
    let props: Vec<_> = props.iter().map(|p| (vm.key(p.0), vm.string(p.1))).collect();
    vm.object_with(&props).into()
}
fn module(vm: &mut Vm, v: Value, name: &str) -> JsResult<Arc<Module>> {
    if let Some(o) = v.as_obj()
        && let Kind::WasmModule(m) = &vm.heap.objs[o.0].kind
    {
        return Ok(m.clone());
    }
    Err(vm.type_error(&format!("{name}: Argument 0 must be a WebAssembly.Module")))
}
fn this_memory(vm: &mut Vm, a: Args) -> JsResult<u32> {
    match vm.wasm_thing(a.this) {
        Some(Thing::Memory(m)) => Ok(m),
        _ => Err(vm.incompatible("WebAssembly.Memory method", a.this)),
    }
}
fn this_table(vm: &mut Vm, a: Args) -> JsResult<u32> {
    match vm.wasm_thing(a.this) {
        Some(Thing::Table(t)) => Ok(t),
        _ => Err(vm.incompatible("WebAssembly.Table method", a.this)),
    }
}
fn this_global(vm: &mut Vm, a: Args) -> JsResult<u32> {
    match vm.wasm_thing(a.this) {
        Some(Thing::Global(g)) => Ok(g),
        _ => Err(vm.incompatible("WebAssembly.Global method", a.this)),
    }
}
fn this_exn(vm: &mut Vm, a: Args) -> JsResult<u64> {
    match vm.wasm_thing(a.this) {
        Some(Thing::Exn(e)) => Ok(Store::exn_ref(e)),
        _ => Err(vm.incompatible("WebAssembly.Exception method", a.this)),
    }
}
fn tag_at(vm: &mut Vm, a: &Args, name: &str) -> JsResult<u32> {
    match vm.wasm_thing(a.at(vm, 0)) {
        Some(Thing::Tag(t)) => Ok(t),
        _ => Err(vm.type_error(&format!("{name}: Argument 0 must be a WebAssembly tag"))),
    }
}
/// The second argument as an element of a table.
fn element(vm: &mut Vm, a: &Args, t: u32) -> JsResult<u64> {
    let ty = vm.wasm().store.table_type(t).elem;
    if a.len() < 2 { Ok(Vm::wasm_default(ty)) } else { vm.to_wasm(a.at(vm, 1), ty) }
}

// ----- making things -----

/// A new object gets the prototype of a class that a page derived from ours.
fn adopt(vm: &mut Vm, made: Value, a: &Args, i: I) -> JsResult {
    let mut p = vm.proto_from_ctor(a.new_target, i)?;
    if p.is_none()
        && let Some(f) = a.new_target.as_obj()
    {
        // A class from a window that has not used WebAssembly yet.
        let there = vm.function_realm(f)?;
        let here = std::mem::replace(&mut vm.realm, there);
        namespace(vm);
        p = vm.intr(i);
        vm.realm = here;
    }
    if let Some(o) = made.as_obj()
        && vm.heap.proto_of(o) != p
    {
        vm.heap.set_proto(o, p);
    }
    Ok(made)
}
fn compile(vm: &mut Vm, bytes: Vec<u8>, name: &str) -> JsResult {
    finish(vm, Module::new(bytes), name)
}
fn finish(vm: &mut Vm, made: Result<Module, rf_wasm::Error>, name: &str) -> JsResult {
    match made {
        Ok(m) => Ok(vm.wasm_module(Arc::new(m)).into()),
        Err(e) => Err(vm.error(ErrKind::WasmCompile, &format!("{name}: {e}"))),
    }
}
/// A promise of what `f` gives. Errors reject it.
fn promised(vm: &mut Vm, f: impl FnOnce(&mut Vm) -> JsResult) -> JsResult<ObjId> {
    let p = vm.new_promise();
    match f(vm) {
        Ok(v) => vm.fulfill_promise(p, v),
        Err(e) if e.is_termination() => return Err(e),
        Err(e) => vm.reject_promise(p, e.0),
    }
    Ok(p)
}
/// `p.then(f)`, whatever a page did to `then`. `f` finds `data` among what it captured.
fn then(vm: &mut Vm, p: ObjId, f: NativeFn, data: Vec<Value>) -> Value {
    let ok = vm.native_with(f, atoms::empty, 1, data).into();
    let promise = vm.new_promise().into();
    vm.add_reaction(p, Reaction::Then { ok, err: Value::UNDEFINED, cap: Some(Cap { promise, resolve: Value::EMPTY, reject: Value::EMPTY }) });
    promise
}
fn compile_later(vm: &mut Vm, a: Args, name: &'static str) -> JsResult<ObjId> {
    let bytes = source(vm, a.at(vm, 0), name);
    match bytes {
        Ok(b) if b.len() > SMALL => Ok(compile_apart(vm, b, name)),
        b => promised(vm, |vm| compile(vm, b?, name)),
    }
}
/// Modules with more bytes are checked away from the thread of the page. A smaller one takes less than a millisecond.
const SMALL: usize = 100_000;
fn compile_apart(vm: &mut Vm, bytes: Vec<u8>, name: &'static str) -> ObjId {
    let p = vm.new_promise();
    let waiting = vm.handle(p);
    let made = Arc::new(Mutex::new(None));
    let slot = made.clone();
    let work = Box::new(move || *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Module::new(bytes)));
    let done = vm.function("", 0, move |vm, _| {
        let made = made.lock().unwrap_or_else(|e| e.into_inner()).take();
        let p = waiting.get(vm).as_obj();
        if let (Some(m), Some(p)) = (made, p) {
            match finish(vm, m, name) {
                Ok(m) => vm.fulfill_promise(p, m),
                Err(e) => vm.reject_promise(p, e.0),
            }
        }
        Ok(Value::UNDEFINED)
    });
    match vm.wasm_host {
        Some(h) => (h.apart)(vm, work, done.into()),
        None => vm.reject_promise(p, Value::UNDEFINED),
    }
    p
}
/// A promise of the module in an answer of a server.
fn compile_answer(vm: &mut Vm, a: Args) -> JsResult<ObjId> {
    let first = a.at(vm, 0);
    let bytes = match vm.wasm_host {
        Some(h) => (h.answer)(vm, first)?,
        None => first,
    };
    let Some(bytes) = bytes.as_obj() else { return Err(vm.type_error("no answer")) };
    let compile: NativeFn = |vm, a| {
        Ok(compile_later(vm, a, "WebAssembly.compileStreaming()")?.into())
    };
    Ok(then(vm, bytes, compile, vec![]).as_obj().unwrap_or(bytes))
}
const INSTANTIATE: &str = "WebAssembly.instantiate()";
/// After the module comes: what `instantiate` gives for bytes.
fn make_instance(vm: &mut Vm, a: Args) -> JsResult {
    let (first, imports) = (a.at(vm, 0), vm.captured(a.callee, 0));
    let m = module(vm, first, INSTANTIATE)?;
    let values = vm.read_imports(&m, imports, INSTANTIATE)?;
    let i = vm.instantiate(&m, &values, INSTANTIATE)?;
    let props = [(vm.key("module"), first), (vm.key("instance"), i.into())];
    Ok(vm.object_with(&props).into())
}
/// With bytes it gives the module and the instance, with a module the instance alone. The instance is always made in a job
/// of its own, never before the caller gets the promise.
fn instantiate(vm: &mut Vm, a: Args) -> JsResult {
    let (first, imports) = (a.at(vm, 0), a.at(vm, 1));
    let ready = first.as_obj().is_some_and(|o| matches!(vm.heap.objs[o.0].kind, Kind::WasmModule(_)));
    if !imports.is_undefined() && !imports.is_object() {
        let e = vm.type_error(&format!("{INSTANTIATE}: Argument 1 must be an object"));
        return Ok(promised(vm, |_| Err(e))?.into());
    }
    if !ready {
        let module = compile_later(vm, a, INSTANTIATE)?;
        return Ok(then(vm, module, make_instance, vec![imports]));
    }
    // The imports are read at once.
    let values = promised(vm, |vm| {
        let m = module(vm, first, INSTANTIATE)?;
        let values = vm.read_imports(&m, imports, INSTANTIATE)?;
        Ok(vm.new_array(values).into())
    })?;
    let make: NativeFn = |vm, a| {
        let first = vm.captured(a.callee, 0);
        let m = module(vm, first, INSTANTIATE)?;
        let values = match a.at(vm, 0).as_obj().map(|o| &vm.heap.objs[o.0].kind) {
            Some(Kind::Array(l)) => l.clone(),
            _ => vec![],
        };
        Ok(vm.instantiate(&m, &values, INSTANTIATE)?.into())
    };
    Ok(then(vm, values, make, vec![first]))
}
fn new_memory(vm: &mut Vm, a: Args) -> JsResult {
    const NAME: &str = "WebAssembly.Memory()";
    vm.need_new(&a, "WebAssembly.Memory")?;
    let d = descriptor(vm, &a, NAME)?;
    let limits = limits(vm, d, MAX_PAGES, NAME)?;
    let shared = field(vm, d, "shared")?;
    if vm.truthy(shared) {
        return Err(vm.type_error(&format!("{NAME}: shared memory is not supported")));
    }
    let Some(m) = vm.new_wasm_memory(limits) else {
        return Err(vm.range_error(&format!("{NAME}: could not allocate memory")));
    };
    let o = vm.wasm_object(Thing::Memory(m));
    adopt(vm, o.into(), &a, I::WasmMemoryProto)
}
fn new_table(vm: &mut Vm, a: Args) -> JsResult {
    const NAME: &str = "WebAssembly.Table()";
    vm.need_new(&a, "WebAssembly.Table")?;
    let d = descriptor(vm, &a, NAME)?;
    let elem = field(vm, d, "element")?;
    let elem = match vm.to_text(elem)?.as_str() {
        "anyfunc" => ValType::Func,
        "externref" => ValType::Extern,
        _ => return Err(vm.type_error(&format!("{NAME}: Descriptor property 'element' must be a WebAssembly reference type"))),
    };
    let limits = limits(vm, d, MAX_TABLE, NAME)?;
    let init = if a.at(vm, 1).is_undefined() { Vm::wasm_default(elem) } else { vm.to_wasm(a.at(vm, 1), elem)? };
    let Some(t) = vm.with_memory(None, |s| s.new_table(TableType { elem, limits }, init)) else {
        return Err(vm.range_error(&format!("{NAME}: could not allocate table")));
    };
    let o = vm.wasm_object(Thing::Table(t));
    adopt(vm, o.into(), &a, I::WasmTableProto)
}
fn new_global(vm: &mut Vm, a: Args) -> JsResult {
    const NAME: &str = "WebAssembly.Global()";
    vm.need_new(&a, "WebAssembly.Global")?;
    let d = descriptor(vm, &a, NAME)?;
    let mutable = field(vm, d, "mutable")?;
    let mutable = vm.truthy(mutable);
    let ty = field(vm, d, "value")?;
    let ty = vm.to_text(ty)?;
    let ty = value_type(vm, &ty, NAME)?;
    if ty == ValType::V128 {
        return Err(vm.type_error(&format!("{NAME}: a value of type v128 can't be made by a script")));
    }
    let v = a.at(vm, 1);
    // `undefined` can be a value of the type `externref`, but not of others.
    let x = if v.is_undefined() { Vm::wasm_default(ty) } else { vm.to_wasm(v, ty)? };
    let g = vm.wasm().store.new_global(GlobalType { ty, mutable }, [x, 0]);
    let o = vm.wasm_object(Thing::Global(g));
    adopt(vm, o.into(), &a, I::WasmGlobalProto)
}
fn global_value(vm: &mut Vm, a: Args) -> JsResult {
    let g = this_global(vm, a)?;
    let (ty, x) = vm.wasm().store.global(g);
    vm.from_wasm(x[0], ty.ty)
}
fn new_exception(vm: &mut Vm, a: Args) -> JsResult {
    const NAME: &str = "WebAssembly.Exception()";
    vm.need_new(&a, "WebAssembly.Exception")?;
    let tag = tag_at(vm, &a, NAME)?;
    if tag == vm.wasm().js_tag {
        return Err(vm.type_error(&format!("{NAME}: Argument 0 cannot be WebAssembly.JSTag")));
    }
    if !a.at(vm, 1).is_object() {
        return Err(vm.type_error(&format!("{NAME}: Argument 1 must be iterable")));
    }
    let list = vm.collect_iter(a.at(vm, 1))?;
    let types = vm.wasm().store.tag_type(tag).params.clone();
    if list.len() != types.len() {
        return Err(vm.type_error(&format!("{NAME}: Number of exception values does not match signature length")));
    }
    let kept = vm.new_array(list.clone());
    vm.root(kept.into());
    let mut values = Vec::with_capacity(list.len());
    for (v, &ty) in list.into_iter().zip(&types) {
        values.push(vm.to_wasm(v, ty)?);
    }
    let options = a.at(vm, 2);
    let traced = match options.as_obj() {
        Some(o) => {
            let v = field(vm, o, "traceStack")?;
            vm.truthy(v)
        }
        None if options.is_nullish() => false,
        None => return Err(vm.type_error(&format!("{NAME}: Argument 2 is not an object"))),
    };
    let exn = vm.wasm().store.new_exn(tag, values.into());
    let o = vm.wasm_object(Thing::Exn(exn as u32));
    if traced {
        let trace = vm.capture_trace(None);
        let text = vm.frames_text(&trace);
        let text = vm.string(text);
        vm.heap.add_prop(o, atoms::stack, text, WC);
    }
    adopt(vm, o.into(), &a, I::WasmExceptionProto)
}
