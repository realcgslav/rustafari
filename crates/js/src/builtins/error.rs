//! `Error` i typy pochodne.

use super::*;
use crate::code::ErrKind;
use crate::ops::error_proto;

const TYPES: [(&str, ErrKind); 8] = [
    ("TypeError", ErrKind::Type),
    ("RangeError", ErrKind::Range),
    ("ReferenceError", ErrKind::Reference),
    ("SyntaxError", ErrKind::Syntax),
    ("EvalError", ErrKind::Eval),
    ("URIError", ErrKind::Uri),
    ("AggregateError", ErrKind::Aggregate),
    ("SuppressedError", ErrKind::Suppressed),
];

pub(crate) fn init(vm: &mut Vm) {
    let p = vm.proto(I::ErrorProto, I::ObjectProto);
    let base = vm.ctor("Error", 1, |vm, a| construct(vm, a, ErrKind::Error), p);
    describe(vm, p, "Error");
    vm.method(p, &("toString", 0, to_string));
    vm.getter(p, "stack", stack, Some(set_stack));
    vm.methods(
        base,
        &[
            ("captureStackTrace", 2, |vm, a| {
                let Some(o) = a.at(vm, 0).as_obj() else {
                    return Err(vm.type_error("Invalid object passed to captureStackTrace"));
                };
                let trace = vm.capture_trace(a.at(vm, 1).as_obj());
                let e = vm.heap.new_obj(ObjId::NONE, Kind::Error(Box::new(trace)));
                let tail = vm.stack_text(e);
                let head = vm.error_text(o.into());
                let at = tail.find("\n    at ").unwrap_or(tail.len());
                let s = vm.string(head + &tail[at..]);
                let d = crate::props::Desc::data(s, WC);
                vm.define_or_throw(o, atoms::stack, &d)?;
                Ok(Value::UNDEFINED)
            }),
            ("isError", 1, |vm, a| {
                let e = a.at(vm, 0).as_obj().is_some_and(|o| matches!(vm.heap.objs[o.0].kind, Kind::Error(_)));
                Ok(e.into())
            }),
        ],
    );
    vm.define_value(base, "stackTraceLimit", Value::int(10), true);
    // Osobna funkcja dla każdego typu, bo wskaźnik nie niesie danych.
    let ctors: [NativeFn; 8] = [
        |vm, a| construct(vm, a, ErrKind::Type),
        |vm, a| construct(vm, a, ErrKind::Range),
        |vm, a| construct(vm, a, ErrKind::Reference),
        |vm, a| construct(vm, a, ErrKind::Syntax),
        |vm, a| construct(vm, a, ErrKind::Eval),
        |vm, a| construct(vm, a, ErrKind::Uri),
        |vm, a| construct(vm, a, ErrKind::Aggregate),
        |vm, a| construct(vm, a, ErrKind::Suppressed),
    ];
    for ((name, kind), f) in TYPES.into_iter().zip(ctors) {
        let p = vm.proto(error_proto(kind), I::ErrorProto);
        let len = match kind {
            ErrKind::Aggregate => 2,
            ErrKind::Suppressed => 3,
            _ => 1,
        };
        let c = vm.ctor(name, len, f, p);
        vm.heap.set_proto(c, base);
        describe(vm, p, name);
    }
}
pub(super) fn describe(vm: &mut Vm, p: ObjId, name: &str) {
    let n = Value::str(vm.heap.key(name).str());
    vm.heap.add_prop(p, atoms::name, n, WC);
    vm.heap.add_prop(p, atoms::message, Value::str(atoms::empty.str()), WC);
}

pub(super) fn construct(vm: &mut Vm, a: Args, kind: ErrKind) -> JsResult {
    let nt = if a.is_new() { a.new_target } else { a.callee.into() };
    let p = vm.proto_from_ctor(nt, error_proto(kind))?;
    let trace = vm.capture_trace(None);
    let o = vm.heap.new_obj(p, Kind::Error(Box::new(trace)));
    let first = match kind {
        ErrKind::Aggregate => 1,
        ErrKind::Suppressed => 2,
        _ => 0,
    };
    let msg = a.at(vm, first);
    if !msg.is_undefined() {
        let s = vm.to_str(msg)?;
        vm.heap.add_prop(o, atoms::message, Value::str(s), WC);
    }
    if kind == ErrKind::Suppressed {
        let (e, s) = (a.at(vm, 0), a.at(vm, 1));
        vm.heap.add_prop(o, atoms::error, e, WC);
        vm.heap.add_prop(o, atoms::suppressed, s, WC);
        return Ok(o.into());
    }
    if let Some(opts) = a.at(vm, first + 1).as_obj()
        && vm.has_property(opts, atoms::cause)?
    {
        let c = vm.get(opts, atoms::cause)?;
        vm.heap.add_prop(o, atoms::cause, c, WC);
    }
    if kind == ErrKind::Aggregate {
        let list = vm.collect_iter(a.at(vm, 0))?;
        let arr = vm.new_array(list);
        vm.heap.add_prop(o, atoms::errors, arr.into(), WC);
    }
    Ok(o.into())
}
fn to_string(vm: &mut Vm, a: Args) -> JsResult {
    let Some(o) = a.this.as_obj() else { return Err(vm.incompatible("Error.prototype.toString", a.this)) };
    let mut part = |k: PropKey, default: &str| -> JsResult<String> {
        let v = vm.get(o, k)?;
        if v.is_undefined() { Ok(default.into()) } else { vm.to_text(v) }
    };
    let name = part(atoms::name, "Error")?;
    let msg = part(atoms::message, "")?;
    let s = match (name.is_empty(), msg.is_empty()) {
        (true, _) => msg,
        (_, true) => name,
        _ => format!("{name}: {msg}"),
    };
    Ok(vm.string(s))
}
fn stack(vm: &mut Vm, a: Args) -> JsResult {
    let Some(o) = a.this.as_obj() else { return Err(vm.incompatible("get Error.prototype.stack", a.this)) };
    if !matches!(vm.heap.objs[o.0].kind, Kind::Error(_)) {
        return Ok(Value::UNDEFINED);
    }
    let s = vm.stack_text(o);
    Ok(vm.string(s))
}
fn set_stack(vm: &mut Vm, a: Args) -> JsResult {
    let Some(o) = a.this.as_obj() else { return Err(vm.incompatible("set Error.prototype.stack", a.this)) };
    let v = a.at(vm, 0);
    vm.create_data_or_throw(o, atoms::stack, v)?;
    Ok(Value::UNDEFINED)
}
