//! `DisposableStack` i `AsyncDisposableStack`; zasoby trzymają w tej samej
//! postaci co deklaracje `using`.

use super::*;
use crate::code::ErrKind;
use crate::object::DisposeStack;


pub(crate) fn init(vm: &mut Vm) {
    let p = vm.proto(I::DisposableStackProto, I::ObjectProto);
    vm.ctor("DisposableStack", 0, |vm, a| construct(vm, a, false), p);
    vm.getter(p, "disposed", |vm, a| Ok(this(vm, a, false)?.1.is_undefined().into()), None);
    vm.methods(
        p,
        &[
            ("adopt", 2, |vm, a| adopt(vm, a, false)),
            ("defer", 1, |vm, a| defer(vm, a, false)),
            ("move", 0, |vm, a| move_all(vm, a, false)),
            ("use", 1, |vm, a| use_one(vm, a, false)),
        ],
    );
    let f = vm.method(p, &("dispose", 0, dispose));
    vm.heap.add_prop(p, atoms::sym_dispose, f.into(), WC);
    vm.tag(p, "DisposableStack");

    let p = vm.proto(I::AsyncDisposableStackProto, I::ObjectProto);
    vm.ctor("AsyncDisposableStack", 0, |vm, a| construct(vm, a, true), p);
    vm.getter(p, "disposed", |vm, a| Ok(this(vm, a, true)?.1.is_undefined().into()), None);
    vm.methods(
        p,
        &[
            ("adopt", 2, |vm, a| adopt(vm, a, true)),
            ("defer", 1, |vm, a| defer(vm, a, true)),
            ("move", 0, |vm, a| move_all(vm, a, true)),
            ("use", 1, |vm, a| use_one(vm, a, true)),
        ],
    );
    let f = vm.method(p, &("disposeAsync", 0, dispose_async));
    vm.heap.add_prop(p, atoms::sym_async_dispose, f.into(), WC);
    vm.tag(p, "AsyncDisposableStack");
}
fn proto(is_async: bool) -> I {
    if is_async { I::AsyncDisposableStackProto } else { I::DisposableStackProto }
}
fn construct(vm: &mut Vm, a: Args, is_async: bool) -> JsResult {
    vm.need_new(&a, if is_async { "AsyncDisposableStack" } else { "DisposableStack" })?;
    let p = vm.proto_from_ctor(a.new_target, proto(is_async))?;
    let list = vm.new_array(Vec::new()).into();
    Ok(vm.heap.new_obj(p, Kind::DisposeStack(DisposeStack { is_async, list })).into())
}
/// Stos i jego lista zasobów.
fn this(vm: &mut Vm, a: Args, is_async: bool) -> JsResult<(ObjId, Value)> {
    if let Some(o) = a.this.as_obj()
        && let Kind::DisposeStack(d) = vm.heap.objs[o.0].kind
        && d.is_async == is_async
    {
        return Ok((o, d.list));
    }
    Err(vm.incompatible(if is_async { "AsyncDisposableStack method" } else { "DisposableStack method" }, a.this))
}
fn live(vm: &mut Vm, a: Args, is_async: bool) -> JsResult<(ObjId, Value)> {
    let (o, list) = this(vm, a, is_async)?;
    if list.is_undefined() {
        return Err(vm.error(ErrKind::Reference, "Cannot use a stack that has already been disposed"));
    }
    Ok((o, list))
}
/// Zabiera listę, przez co stos uchodzi za zwolniony.
fn take(vm: &mut Vm, o: ObjId) {
    if let Kind::DisposeStack(d) = &mut vm.heap.objs[o.0].kind {
        d.list = Value::UNDEFINED;
    }
}
fn push(vm: &mut Vm, list: Value, method: Value, is_async: bool) {
    if let Some(l) = list.as_obj() {
        for x in [Value::UNDEFINED, method, Value::int(is_async as i32)] {
            vm.heap.array_push(l, x);
        }
    }
}
fn use_one(vm: &mut Vm, a: Args, is_async: bool) -> JsResult {
    let (_, list) = live(vm, a, is_async)?;
    let v = a.at(vm, 0);
    vm.add_resource(list, v, is_async)?;
    Ok(v)
}
fn adopt(vm: &mut Vm, a: Args, is_async: bool) -> JsResult {
    let (_, list) = live(vm, a, is_async)?;
    let (v, f) = (a.at(vm, 0), a.at(vm, 1));
    vm.need_callable(f)?;
    let run: NativeFn = |vm, a| {
        let (v, f) = (vm.captured(a.callee, 0), vm.captured(a.callee, 1));
        vm.call(f, Value::UNDEFINED, &[v])
    };
    let m = vm.native_with(run, atoms::empty, 0, vec![v, f]);
    push(vm, list, m.into(), is_async);
    Ok(v)
}
fn defer(vm: &mut Vm, a: Args, is_async: bool) -> JsResult {
    let (_, list) = live(vm, a, is_async)?;
    let f = a.at(vm, 0);
    vm.need_callable(f)?;
    push(vm, list, f, is_async);
    Ok(Value::UNDEFINED)
}
fn move_all(vm: &mut Vm, a: Args, is_async: bool) -> JsResult {
    let (o, list) = live(vm, a, is_async)?;
    take(vm, o);
    let p = vm.intr(proto(is_async));
    Ok(vm.heap.new_obj(p, Kind::DisposeStack(DisposeStack { is_async, list })).into())
}
fn dispose(vm: &mut Vm, a: Args) -> JsResult {
    let (o, list) = this(vm, a, false)?;
    take(vm, o);
    vm.root(list);
    let mut err: Option<Value> = None;
    loop {
        match vm.dispose_next(list) {
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(e) if e.0.is_empty() => return Err(e),
            Err(e) => {
                let e = err.map_or(e.0, |old| vm.suppressed_error(e.0, old).into());
                vm.root(e);
                err = Some(e);
            }
        }
        vm.tick()?;
    }
    err.map_or(Ok(Value::UNDEFINED), |e| Err(Throw(e)))
}
/// Pętla z `await` jest krótsza w samym JS; `next` zwraca siebie, gdy lista jest pusta.
const DISPOSE_ASYNC: &str = "(next, suppress) => async (list) => {
    let bad = false, err;
    for (;;) {
        try {
            const r = next(list);
            if (r === next) break;
            await r;
        } catch (e) { err = bad ? suppress(e, err) : e; bad = true; }
    }
    if (bad) throw err;
}";
fn dispose_async(vm: &mut Vm, a: Args) -> JsResult {
    let list = match this(vm, a, true) {
        Ok((o, list)) => {
            take(vm, o);
            list
        }
        Err(e) => {
            let p = vm.new_promise();
            vm.reject_promise(p, e.0);
            return Ok(p.into());
        }
    };
    vm.root(list);
    let make = vm.eval(DISPOSE_ASYNC, "native")?;
    let next: NativeFn = |vm, a| {
        let list = a.at(vm, 0);
        Ok(vm.dispose_next(list)?.unwrap_or(a.callee.into()))
    };
    let suppress: NativeFn = |vm, a| {
        let (e, old) = (a.at(vm, 0), a.at(vm, 1));
        Ok(vm.suppressed_error(e, old).into())
    };
    let next = vm.native(atoms::empty, 0, next, 0, false).into();
    let suppress = vm.native(atoms::empty, 0, suppress, 0, false).into();
    let f = vm.call(make, Value::UNDEFINED, &[next, suppress])?;
    vm.call(f, Value::UNDEFINED, &[list])
}
