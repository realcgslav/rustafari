//! `Promise` and its combinators.

use super::*;

pub(crate) fn init(vm: &mut Vm) {
    let p = vm.proto(I::PromiseProto, I::ObjectProto);
    let c = vm.ctor("Promise", 1, construct, p);
    vm.set_intr(I::Promise, c);
    vm.known_species_getter(c, I::PromiseSpecies);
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
    // `prototype` of the built-in constructor can't change.
    let p = if a.new_target.as_obj() == Some(vm.intr(I::Promise)) {
        vm.new_promise()
    } else {
        let proto = vm.proto_from_ctor(a.new_target, I::PromiseProto)?;
        vm.new_promise_in(proto)
    };
    let resolve = vm.resolve_function(p);
    let r = if vm.sees_one_argument(f) {
        vm.call(f, Value::UNDEFINED, &[resolve.into()])
    } else {
        let reject = vm.reject_function(p, resolve);
        vm.call(f, Value::UNDEFINED, &[resolve.into(), reject.into()])
    };
    match r {
        Err(e) if e.0.is_empty() => return Err(e),
        Err(e) if vm.first_answer(resolve) => vm.reject_promise(p, e.0),
        _ => {}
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
                // After the function ends, the original value or error comes back.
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
/// What the functions of one combinator share: an array that scripts never see, with these elements.
#[derive(Clone, Copy)]
enum Shared {
    Values,
    /// How many promises are still awaited, and one more until all of them are known.
    Left,
    /// The function to call at the end.
    Done,
    /// Whether the values are errors, reported together.
    Errors,
}
fn shared(vm: &Vm, state: ObjId, what: Shared) -> Value {
    match &vm.heap.objs[state.0].kind {
        Kind::Array(a) => a[what as usize],
        _ => Value::UNDEFINED,
    }
}
fn combine_inner(vm: &mut Vm, c: ObjId, src: Value, cap: &Cap, what: Comb) -> JsResult<()> {
    let resolve = vm.get(c, atoms::resolve)?;
    vm.need_callable(resolve)?;
    let values = vm.new_array(Vec::new());
    let done = if what == Comb::Any { cap.reject } else { cap.resolve };
    let state = vm.new_array(vec![values.into(), Value::int(1), done, (what == Comb::Any).into()]);
    let mut i = 0;
    vm.for_each(src, |vm, v| {
        let p = vm.call(resolve, c.into(), &[v])?;
        let mut args = [cap.resolve, cap.reject];
        if what != Comb::Race {
            vm.heap.array_push(values, Value::UNDEFINED);
            count(vm, state, 1);
            // A function used up gives its number away. Of a pair the first one holds it for both.
            let mut make = |f: NativeFn, number: Value| vm.native_with(f, atoms::empty, 1, [state.into(), number]).into();
            match what {
                Comb::All => args[0] = make(|vm, a| element(vm, a, |_, v| v), Value::int(i)),
                Comb::Any => args[1] = make(|vm, a| element(vm, a, |_, v| v), Value::int(i)),
                _ => {
                    args[0] = make(|vm, a| element(vm, a, |vm, v| outcome(vm, atoms::fulfilled, atoms::value, v)), Value::int(i));
                    args[1] = make(|vm, a| element(vm, a, |vm, v| outcome(vm, atoms::rejected, atoms::reason, v)), args[0]);
                }
            }
        }
        i += 1;
        let then = vm.get_v(p, atoms::then)?;
        vm.call(then, p, &args)?;
        Ok(())
    })?;
    if what != Comb::Race { count_down(vm, state) } else { Ok(()) }
}
fn count(vm: &mut Vm, state: ObjId, by: i32) -> i32 {
    match &mut vm.heap.objs[state.0].kind {
        Kind::Array(a) => {
            let left = &mut a[Shared::Left as usize];
            let n = left.as_int().unwrap_or(0) + by;
            *left = Value::int(n);
            n
        }
        _ => 0,
    }
}
/// One promise less to wait for; after the last one the whole is settled.
fn count_down(vm: &mut Vm, state: ObjId) -> JsResult<()> {
    if count(vm, state, -1) > 0 {
        return Ok(());
    }
    let (mut v, done) = (shared(vm, state, Shared::Values), shared(vm, state, Shared::Done));
    if shared(vm, state, Shared::Errors) == Value::TRUE {
        let e = vm.error(crate::code::ErrKind::Aggregate, "All promises were rejected").0;
        if let Some(o) = e.as_obj() {
            vm.heap.add_prop(o, atoms::errors, v, WC);
        }
        v = e;
    }
    vm.call(done, Value::UNDEFINED, &[v]).map(|_| ())
}
/// The entry of `allSettled` for one promise.
fn outcome(vm: &mut Vm, status: PropKey, key: PropKey, v: Value) -> Value {
    vm.object_with(&[(atoms::status, Value::str(status.str())), (key, v)]).into()
}
/// Takes the result of one promise, changed by `f`.
fn element(vm: &mut Vm, a: Args, f: impl Fn(&mut Vm, Value) -> Value) -> JsResult {
    let holder = vm.captured(a.callee, 1).as_obj().unwrap_or(a.callee);
    let Some(i) = vm.captured(holder, 1).as_int() else { return Ok(Value::UNDEFINED) };
    vm.set_captured(holder, 1, Value::UNDEFINED);
    let v = a.at(vm, 0);
    let v = f(vm, v);
    let Some(state) = vm.captured(a.callee, 0).as_obj() else { return Ok(Value::UNDEFINED) };
    if let Some(values) = shared(vm, state, Shared::Values).as_obj()
        && let Kind::Array(x) = &mut vm.heap.store(values, v).kind
    {
        x[i as usize] = v;
    }
    count_down(vm, state)?;
    Ok(Value::UNDEFINED)
}
