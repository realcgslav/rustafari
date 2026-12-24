//! `Promise` i jego kombinatory.

use super::*;

pub(crate) fn init(vm: &mut Vm) {
    let p = vm.proto(I::PromiseProto, I::ObjectProto);
    let c = vm.ctor("Promise", 1, construct, p);
    vm.set_intr(I::Promise, c);
    vm.species_getter(c);
    vm.tag(p, "Promise");
    vm.methods(
        c,
        &[
            ("all", 1, |vm, a| combine(vm, a, Comb::All)),
            ("allSettled", 1, |vm, a| combine(vm, a, Comb::Settled)),
            ("any", 1, |vm, a| combine(vm, a, Comb::Any)),
            ("race", 1, |vm, a| combine(vm, a, Comb::Race)),
            ("resolve", 1, |vm, a| {
                let c = this_ctor(vm, a, "resolve")?;
                promise_resolve(vm, c, a.at(vm, 0))
            }),
            ("reject", 1, |vm, a| {
                let c = this_ctor(vm, a, "reject")?;
                let cap = vm.new_capability(c.into())?;
                vm.cap_reject(&cap, a.at(vm, 0))?;
                Ok(cap.promise)
            }),
            ("withResolvers", 0, |vm, a| {
                let c = this_ctor(vm, a, "withResolvers")?;
                let cap = vm.new_capability(c.into())?;
                let cap = vm.cap_functions(cap);
                let o = vm.object_with(&[
                    (atoms::promise, cap.promise),
                    (atoms::resolve, cap.resolve),
                    (atoms::reject, cap.reject),
                ]);
                Ok(o.into())
            }),
            ("try", 1, |vm, a| {
                let c = this_ctor(vm, a, "try")?;
                let args = a.rest(vm, 1);
                match vm.call(a.at(vm, 0), Value::UNDEFINED, &args) {
                    Ok(v) => promise_resolve(vm, c, v),
                    Err(e) if e.0.is_empty() => Err(e),
                    Err(e) => {
                        let cap = vm.new_capability(c.into())?;
                        vm.cap_reject(&cap, e.0)?;
                        Ok(cap.promise)
                    }
                }
            }),
        ],
    );
    vm.methods(
        p,
        &[
            ("then", 2, then),
            ("catch", 1, |vm, a| {
                let f = vm.get_v(a.this, atoms::then)?;
                let h = a.at(vm, 0);
                vm.call(f, a.this, &[Value::UNDEFINED, h])
            }),
            ("finally", 1, finally),
        ],
    );
}

fn this_ctor(vm: &mut Vm, a: Args, name: &str) -> JsResult<ObjId> {
    match a.this.as_obj() {
        Some(o) => Ok(o),
        None => Err(vm.type_error(&format!("Promise.{name} called on non-object"))),
    }
}
fn construct(vm: &mut Vm, a: Args) -> JsResult {
    if !a.is_new() {
        return Err(vm.type_error("Promise constructor cannot be invoked without 'new'"));
    }
    let f = a.at(vm, 0);
    if !vm.is_callable(f) {
        let t = vm.brief(f);
        return Err(vm.type_error(&format!("Promise resolver {t} is not a function")));
    }
    let proto = vm.proto_from_ctor(a.new_target, I::PromiseProto)?;
    let p = vm.new_promise_in(proto);
    let (res, rej) = vm.resolving_functions(p);
    match vm.call(f, Value::UNDEFINED, &[res, rej]) {
        Err(e) if e.0.is_empty() => return Err(e),
        Err(e) => {
            vm.call(rej, Value::UNDEFINED, &[e.0])?;
        }
        Ok(_) => {}
    }
    Ok(p.into())
}
/// `PromiseResolve(C, x)`.
fn promise_resolve(vm: &mut Vm, c: ObjId, v: Value) -> JsResult {
    if let Some(o) = v.as_obj()
        && matches!(vm.heap.objs[o.0].kind, Kind::Promise(_))
        && vm.get(o, atoms::constructor)? == Value::obj(c)
    {
        return Ok(v);
    }
    let cap = vm.new_capability(c.into())?;
    vm.cap_resolve(&cap, v)?;
    Ok(cap.promise)
}
fn then(vm: &mut Vm, a: Args) -> JsResult {
    let Some(p) = a.this.as_obj().filter(|p| matches!(vm.heap.objs[p.0].kind, Kind::Promise(_))) else {
        return Err(vm.incompatible("Promise.prototype.then", a.this));
    };
    let c = vm.species(p, I::Promise)?;
    let cap = vm.new_capability(c.into())?;
    let mut f = [a.at(vm, 0), a.at(vm, 1)];
    for f in &mut f {
        if !vm.is_callable(*f) {
            *f = Value::UNDEFINED;
        }
    }
    vm.add_reaction(p, Reaction::Then { ok: f[0], err: f[1], cap: Some(cap) });
    Ok(cap.promise)
}
fn finally(vm: &mut Vm, a: Args) -> JsResult {
    let Some(p) = a.this.as_obj() else {
        return Err(vm.type_error("Promise.prototype.finally called on a non-object"));
    };
    let c = vm.species(p, I::Promise)?;
    let f = a.at(vm, 0);
    let mut args = [f, f];
    if vm.is_callable(f) {
        for (i, x) in args.iter_mut().enumerate() {
            let g: NativeFn = |vm, a| {
                let (f, c, rejected) = (vm.captured(a.callee, 0), vm.captured(a.callee, 1), vm.captured(a.callee, 2));
                let v = a.at(vm, 0);
                let r = vm.call(f, Value::UNDEFINED, &[])?;
                let Some(c) = c.as_obj() else { return Ok(v) };
                let p = promise_resolve(vm, c, r)?;
                // Po zakończeniu funkcji wraca pierwotna wartość lub błąd.
                let back: NativeFn = |vm, a| {
                    let v = vm.captured(a.callee, 0);
                    if vm.captured(a.callee, 1) == Value::TRUE { Err(Throw(v)) } else { Ok(v) }
                };
                let back = vm.native_with(back, atoms::empty, 0, vec![v, rejected]);
                let then = vm.get_v(p, atoms::then)?;
                vm.call(then, p, &[back.into()])
            };
            *x = vm.native_with(g, atoms::empty, 1, vec![f, c.into(), (i == 1).into()]).into();
        }
    }
    let then = vm.get(p, atoms::then)?;
    vm.call(then, p.into(), &args)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Comb {
    All,
    Settled,
    Any,
    Race,
}
fn combine(vm: &mut Vm, a: Args, what: Comb) -> JsResult {
    let c = this_ctor(vm, a, "all")?;
    let cap = vm.new_capability(c.into())?;
    let cap = vm.cap_functions(cap);
    let r = combine_inner(vm, c, a.at(vm, 0), &cap, what);
    match r {
        Ok(()) => {}
        Err(e) if e.0.is_empty() => return Err(e),
        Err(e) => vm.cap_reject(&cap, e.0)?,
    }
    Ok(cap.promise)
}
/// Wspólny stan kombinatora: tablica wyników i licznik oczekujących.
fn combine_inner(vm: &mut Vm, c: ObjId, src: Value, cap: &Cap, what: Comb) -> JsResult<()> {
    let resolve = vm.get(c, atoms::resolve)?;
    vm.need_callable(resolve)?;
    let values = vm.new_array(Vec::new());
    let left = vm.heap.new_obj(ObjId::NONE, Kind::Primitive(Value::int(1)));
    let mut i = 0;
    vm.for_each(src, |vm, v| {
        let p = vm.call(resolve, c.into(), &[v])?;
        let mut args = [cap.resolve, cap.reject];
        if what != Comb::Race {
            vm.heap.array_push(values, Value::UNDEFINED);
            count(vm, left.into(), 1);
            let used = vm.heap.new_obj(ObjId::NONE, Kind::Primitive(Value::FALSE));
            let mut make = |mode: i32| -> Value {
                let done = if what == Comb::Any { cap.reject } else { cap.resolve };
                let data = vec![used.into(), values.into(), left.into(), Value::int(i), done, Value::int(mode)];
                vm.native_with(element, atoms::empty, 1, data).into()
            };
            match what {
                Comb::All => args[0] = make(0),
                Comb::Any => args[1] = make(3),
                _ => args = [make(1), make(2)],
            }
        }
        i += 1;
        let then = vm.get_v(p, atoms::then)?;
        vm.call(then, p, &args)?;
        Ok(())
    })?;
    if what != Comb::Race && count(vm, left.into(), -1) == 0 {
        finish(vm, values, if what == Comb::Any { cap.reject } else { cap.resolve }, what == Comb::Any)?;
    }
    Ok(())
}
fn count(vm: &mut Vm, left: Value, by: i32) -> i32 {
    match left.as_obj().map(|o| &mut vm.heap.objs[o.0].kind) {
        Some(Kind::Primitive(v)) => {
            let n = v.as_int().unwrap_or(0) + by;
            *v = Value::int(n);
            n
        }
        _ => 0,
    }
}
fn finish(vm: &mut Vm, values: ObjId, f: Value, any: bool) -> JsResult<()> {
    let v = if any {
        let e = vm.error(crate::code::ErrKind::Aggregate, "All promises were rejected").0;
        if let Some(o) = e.as_obj() {
            vm.heap.add_prop(o, atoms::errors, values.into(), WC);
        }
        e
    } else {
        values.into()
    };
    vm.call(f, Value::UNDEFINED, &[v]).map(|_| ())
}
/// Obsługa jednej obietnicy: 0 wartość, 1 i 2 opis dla `allSettled`, 3 błąd.
fn element(vm: &mut Vm, a: Args) -> JsResult {
    let used = vm.captured(a.callee, 0);
    if !vm.use_once(used) {
        return Ok(Value::UNDEFINED);
    }
    let get = |vm: &Vm, i: usize| vm.captured(a.callee, i);
    let (values, left, i, f, mode) = (get(vm, 1), get(vm, 2), get(vm, 3), get(vm, 4), get(vm, 5));
    let mut v = a.at(vm, 0);
    let mode = mode.as_int().unwrap_or(0);
    if mode == 1 || mode == 2 {
        let (status, key) = if mode == 1 { (atoms::fulfilled, atoms::value) } else { (atoms::rejected, atoms::reason) };
        v = vm.object_with(&[(atoms::status, Value::str(status.str())), (key, v)]).into();
    }
    let Some(values) = values.as_obj() else { return Ok(Value::UNDEFINED) };
    if let (Kind::Array(x), Some(i)) = (&mut vm.heap.objs[values.0].kind, i.as_int()) {
        x[i as usize] = v;
    }
    if count(vm, left, -1) == 0 {
        finish(vm, values, f, mode == 3)?;
    }
    Ok(Value::UNDEFINED)
}
