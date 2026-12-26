//! `Function` i pokrewne konstruktory.

use super::*;
use crate::ast::FnKind;
use crate::props::Desc;

pub(crate) fn init(vm: &mut Vm) {
    let p = vm.intr(I::FunctionProto);
    vm.ctor("Function", 1, |vm, a| create(vm, a, "function", I::FunctionProto), p);
    vm.methods(p, &[("apply", 2, apply), ("bind", 1, bind), ("toString", 0, to_string)]);
    let call = vm.method(p, &("call", 1, |vm, a| {
        let args = a.rest(vm, 1);
        let this = a.at(vm, 0);
        vm.need_callable(a.this)?;
        vm.call(a.this, this, &args)
    }));
    vm.set_intr(I::FnCall, call);
    let key = atoms::sym_has_instance;
    let h = vm.native(key, 1, |vm, a| Ok(vm.ordinary_has_instance(a.this, a.at(vm, 0))?.into()), 0, false);
    vm.heap.add_prop(p, key, h.into(), 0);
    vm.set_intr(I::FnHasInstance, h);
    let thrower = vm.native(atoms::empty, 0, |vm, a| {
        // Old scripts ask for `f.caller`; ordinary functions give no error.
        if let Some(Kind::Function(c)) = a.this.as_obj().map(|o| &vm.heap.objs[o.0].kind)
            && !c.tpl.func.strict
            && matches!(c.tpl.func.kind, FnKind::Normal)
            && !c.tpl.func.is_gen
            && !c.tpl.func.is_async
        {
            return Ok(Value::UNDEFINED);
        }
        Err(vm.type_error("'caller', 'callee', and 'arguments' properties may not be accessed on strict mode functions or the arguments objects for calls to them"))
    }, 0, false);
    vm.materialize(thrower);
    let _ = vm.prevent_extensions(thrower);
    for k in [atoms::length, atoms::name] {
        let _ = vm.define(thrower, k, &Desc { mask: C, ..Desc::default() });
    }
    vm.set_intr(I::ThrowTypeError, thrower);
    let t = Value::obj(thrower);
    let acc = vm.heap.new_obj(ObjId::NONE, Kind::Accessor(t, t));
    for k in [atoms::caller, atoms::arguments] {
        vm.heap.add_prop(p, k, Value::accessor(acc), ACC | C);
    }

    let ctor = vm.heap.find(vm.heap.objs[p.0].shape, atoms::constructor).map(|(s, _)| vm.heap.objs[p.0].slots[s as usize]);
    for (i, name, f) in [
        (I::GeneratorFunctionProto, "GeneratorFunction", (|vm, a| create(vm, a, "function*", I::GeneratorFunctionProto)) as NativeFn),
        (I::AsyncFunctionProto, "AsyncFunction", |vm, a| create(vm, a, "async function", I::AsyncFunctionProto)),
        (I::AsyncGeneratorFunctionProto, "AsyncGeneratorFunction", |vm, a| {
            create(vm, a, "async function*", I::AsyncGeneratorFunctionProto)
        }),
    ] {
        let proto = vm.proto(i, I::FunctionProto);
        let c = vm.ctor_hidden(name, 1, f, proto, C);
        if let Some(parent) = ctor.and_then(|c| c.as_obj()) {
            vm.heap.set_proto(c, parent);
        }
        vm.tag(proto, name);
    }
}

fn create(vm: &mut Vm, a: Args, head: &str, proto: I) -> JsResult {
    let mut params = Vec::new();
    let n = a.len();
    for i in 0..n.saturating_sub(1) {
        let v = a.at(vm, i);
        params.push(String::from_utf8_lossy(&vm.to_js(v)?.view().to_wtf8()).into_owned());
    }
    let body = if n > 0 { vm.to_js(a.at(vm, n - 1))?.view().to_utf8() } else { String::new() };
    let params = params.join(",");
    // The parameters and the body have to be correct separately, so that they don't close each other.
    let check = |vm: &mut Vm, p: &str, b: &str| vm.compile_check(&format!("({head} anonymous({p}\n) {{\n{b}\n}})"));
    // Without parameters the whole is the same text as the check would be.
    if !params.is_empty() {
        check(vm, "", &body)?;
        check(vm, &params, "")?;
    }
    let src = format!("({head} anonymous({params}\n) {{\n{body}\n}})");
    let f = vm.indirect_eval_text(&src)?;
    if a.is_new()
        && a.new_target != Value::obj(a.callee)
        && let Some(o) = f.as_obj()
    {
        let p = vm.proto_from_ctor(a.new_target, proto)?;
        vm.heap.set_proto(o, p);
    }
    Ok(f)
}

/// A list of arguments from an array-like object.
pub(crate) fn args_from(vm: &mut Vm, v: Value) -> JsResult<Vec<Value>> {
    let Some(o) = v.as_obj() else {
        return Err(vm.type_error("CreateListFromArrayLike called on non-object"));
    };
    if let Kind::Array(a) = &vm.heap.objs[o.0].kind
        && a.iter().all(|v| !v.is_empty())
    {
        return Ok(a.clone());
    }
    let n = vm.length_of(o)?;
    if n > 500_000.0 {
        return Err(vm.range_error("Invalid array length"));
    }
    (0..n as u32).map(|i| vm.get(o, PropKey::index(i))).collect()
}
fn apply(vm: &mut Vm, a: Args) -> JsResult {
    vm.need_callable(a.this)?;
    let list = a.at(vm, 1);
    let args = if list.is_nullish() { Vec::new() } else { args_from(vm, list)? };
    vm.call(a.this, a.at(vm, 0), &args)
}
fn bind(vm: &mut Vm, a: Args) -> JsResult {
    let Some(target) = a.this.as_obj().filter(|_| vm.is_callable(a.this)) else {
        return Err(vm.type_error("Bind must be called on a function"));
    };
    let args = a.rest(vm, 1);
    let proto = vm.get_proto(target)?.unwrap_or(ObjId::NONE);
    let bound = Bound { target, this: a.at(vm, 0), args };
    let nargs = bound.args.len() as f64;
    let o = vm.heap.new_obj(proto, Kind::Bound(Box::new(bound)));
    let mut len = 0.0;
    if vm.get_own(target, atoms::length)?.is_some() {
        let v = vm.get(target, atoms::length)?;
        if let Some(f) = v.as_num() {
            len = if f.is_nan() { 0.0 } else { (f.trunc() - nargs).max(0.0) };
        }
    }
    vm.heap.add_prop(o, atoms::length, Value::num(len), C);
    let name = vm.get(target, atoms::name)?;
    let name = name.as_str().unwrap_or(atoms::empty.str());
    let pre = vm.heap.str_from("bound ");
    let name = vm.concat(pre, name)?;
    vm.heap.add_prop(o, atoms::name, Value::str(name), C);
    Ok(o.into())
}
fn to_string(vm: &mut Vm, a: Args) -> JsResult {
    let Some(o) = a.this.as_obj().filter(|_| vm.is_callable(a.this)) else {
        return Err(vm.type_error("Function.prototype.toString requires that 'this' be a Function"));
    };
    let name = match &vm.heap.objs[o.0].kind {
        // Host interfaces written in JS pretend to be built-in functions.
        Kind::Function(c) if c.tpl.script.name.starts_with(crate::INTERNAL) => Some((c.tpl.func.name, 0)),
        Kind::Function(c) => {
            let t = &c.tpl;
            let src = &t.script.src;
            let text = &src[(t.func.start as usize).min(src.len())..(t.func.end as usize).min(src.len())];
            let s = crate::lexer::raw_text(text);
            return Ok(vm.string(s));
        }
        Kind::Native(n) => Some((n.name, n.prefix)),
        Kind::HostFn(n) => Some((n.n.name, n.n.prefix)),
        _ => None,
    };
    let name = match name {
        Some((k, p)) => vm.fn_name_text(k, p).as_str().map(|s| vm.text(s)).unwrap_or_default(),
        None => String::new(),
    };
    // The specification wants something that could be a function, which `$&` can't be the name of.
    let name = if name.contains(['&', '+', '`', '\'']) { "" } else { &name };
    Ok(vm.string(format!("function {name}() {{ [native code] }}")))
}

impl Vm {
    /// Checks only the syntax.
    fn compile_check(&mut self, src: &str) -> JsResult<()> {
        let opt = crate::parser::Options {
            module: false,
            eval: false,
            ctx: Default::default(),
            private_names: &[],
            stack_limit: self.stack_limit,
        };
        self.compile_source(src.as_bytes().into(), "anonymous", opt, None).map(|_| ())
    }
    fn indirect_eval_text(&mut self, src: &str) -> JsResult {
        let s = self.string(src);
        self.indirect_eval(s)
    }
    pub(crate) fn length_of(&mut self, o: ObjId) -> JsResult<f64> {
        if let Some(n) = self.array_len(o) {
            return Ok(n as f64);
        }
        let v = self.get(o, atoms::length)?;
        self.to_length(v)
    }
}
