//! `Array`.

use super::*;
use crate::heap::WEC;
use crate::interp::{Callback, Run, Turn};
use crate::props::DENSE_MAX;
use crate::string::{MAX_LEN, StrBuf};
use crate::value::StrId;
use std::cmp::Ordering;

pub(crate) const MAX_SAFE: f64 = 9007199254740991.0;

pub(crate) fn init(vm: &mut Vm) {
    let p = vm.intr(I::ArrayProto);
    let c = vm.ctor("Array", 1, construct, p);
    vm.set_intr(I::Array, c);
    vm.known_species_getter(c, I::ArraySpecies);
    vm.methods(
        c,
        &[
            ("isArray", 1, |vm, a| Ok(vm.is_array(a.at(vm, 0))?.into())),
            ("from", 1, from),
            ("fromAsync", 1, from_async),
            ("of", 0, |vm, a| {
                let n = a.len();
                let o = create_from(vm, a.this, &[Value::int(n as i32)])?;
                for i in 0..n {
                    let v = a.at(vm, i);
                    vm.create_data_or_throw(o, PropKey::index(i as u32), v)?;
                }
                set_len(vm, o, n as f64)?;
                Ok(o.into())
            }),
        ],
    );
    vm.quicken(
        c,
        &[("isArray", |h, _, a| match a.first()?.as_obj().map(|o| &h.objs[o.0].kind) {
            Some(Kind::Proxy(_)) => None,
            k => Some(matches!(k, Some(Kind::Array(_) | Kind::SlowArray(_))).into()),
        })],
    );
    vm.methods(
        p,
        &[
            ("at", 1, |vm, a| {
                let (o, n) = this_len(vm, a)?;
                let i = vm.to_integer(a.at(vm, 0))?;
                let i = if i < 0.0 { n + i } else { i };
                if i < 0.0 || i >= n { Ok(Value::UNDEFINED) } else { get(vm, o, i) }
            }),
            ("concat", 1, concat),
            ("copyWithin", 2, copy_within),
            ("fill", 1, fill),
            ("find", 1, |vm, a| find(vm, a, false, false)),
            ("findIndex", 1, |vm, a| find(vm, a, false, true)),
            ("findLast", 1, |vm, a| find(vm, a, true, false)),
            ("findLastIndex", 1, |vm, a| find(vm, a, true, true)),
            ("lastIndexOf", 1, last_index_of),
            ("pop", 0, pop),
            ("push", 1, push),
            ("reverse", 0, reverse),
            ("shift", 0, shift),
            ("unshift", 1, unshift),
            ("slice", 2, slice),
            ("sort", 1, sort),
            ("splice", 2, splice),
            ("includes", 1, includes),
            ("indexOf", 1, index_of),
            ("join", 1, |vm, a| {
                let (o, n) = this_len(vm, a)?;
                let sep = a.at(vm, 0);
                let sep = if sep.is_undefined() { vm.heap.str_from(",") } else { vm.to_str(sep)? };
                join(vm, o, n, sep, None)
            }),
            ("keys", 0, |vm, a| iterator(vm, a, 0)),
            ("entries", 0, |vm, a| iterator(vm, a, 2)),
            ("forEach", 1, |vm, a| {
                each(vm, a, Turn::Ignored, |_, _, _, _| Ok(None))?;
                Ok(Value::UNDEFINED)
            }),
            ("filter", 1, filter),
            ("flat", 0, |vm, a| {
                let (o, n) = this_len(vm, a)?;
                let d = a.at(vm, 0);
                let depth = if d.is_undefined() { 1.0 } else { vm.to_integer(d)? };
                let out = species_create(vm, o, 0.0)?;
                flatten(vm, out, &mut 0.0, o, n, depth, None)?;
                Ok(out.into())
            }),
            ("flatMap", 1, |vm, a| {
                let (o, n) = this_len(vm, a)?;
                let (f, this) = (a.at(vm, 0), a.at(vm, 1));
                vm.need_callable(f)?;
                let out = species_create(vm, o, 0.0)?;
                flatten(vm, out, &mut 0.0, o, n, 1.0, Some((f, this)))?;
                Ok(out.into())
            }),
            ("map", 1, map),
            ("every", 1, |vm, a| {
                let r = each(vm, a, Turn::While(true), |vm, _, _, r| Ok(if vm.truthy(r) { None } else { Some(Value::FALSE) }))?;
                Ok(r.unwrap_or(Value::TRUE))
            }),
            ("some", 1, |vm, a| {
                let r = each(vm, a, Turn::While(false), |vm, _, _, r| Ok(if vm.truthy(r) { Some(Value::TRUE) } else { None }))?;
                Ok(r.unwrap_or(Value::FALSE))
            }),
            ("reduce", 1, |vm, a| reduce(vm, a, false)),
            ("reduceRight", 1, |vm, a| reduce(vm, a, true)),
            ("toReversed", 0, |vm, a| {
                let (o, n) = this_len(vm, a)?;
                if dense(vm, o) {
                    let mut v = copy_of(vm, o, n)?;
                    v.reverse();
                    return Ok(vm.new_array(v).into());
                }
                // Getters of the page see the order from the end.
                copy_with(vm, n, |vm, i| {
                    let k = vm.num_key(n - 1.0 - i);
                    vm.get(o, k)
                })
            }),
            ("toSorted", 1, |vm, a| {
                let cmp = comparator(vm, a)?;
                let mut v = copy_all(vm, a)?;
                sort_values(vm, &mut v, cmp)?;
                Ok(vm.new_array(v).into())
            }),
            ("toSpliced", 2, to_spliced),
            ("toString", 0, |vm, a| {
                let o = vm.to_object(a.this)?;
                let f = vm.get(o, atoms::join)?;
                if vm.is_callable(f) { vm.call(f, o.into(), &[]) } else { object::to_string(vm, o.into()) }
            }),
            ("toLocaleString", 0, |vm, a| {
                let (o, n) = this_len(vm, a)?;
                let sep = vm.heap.str_from(",");
                join(vm, o, n, sep, Some([a.at(vm, 0), a.at(vm, 1)]))
            }),
            ("with", 2, |vm, a| {
                let (o, n) = this_len(vm, a)?;
                let i = vm.to_integer(a.at(vm, 0))?;
                let i = if i < 0.0 { n + i } else { i };
                if i < 0.0 || i >= n {
                    return Err(vm.range_error("Invalid index"));
                }
                let x = a.at(vm, 1);
                if dense(vm, o) {
                    let mut v = copy_of(vm, o, n)?;
                    v[i as usize] = x;
                    return Ok(vm.new_array(v).into());
                }
                copy_with(vm, n, |vm, j| {
                    if i == j {
                        return Ok(x);
                    }
                    let k = vm.num_key(j);
                    vm.get(o, k)
                })
            }),
        ],
    );
    let values = vm.method(p, &("values", 0, |vm, a| iterator(vm, a, 1)));
    vm.set_intr(I::ArrayValues, values);
    vm.heap.add_prop(p, atoms::sym_iterator, values.into(), WC);
    let u = vm.heap.new_obj(ObjId::NONE, Kind::Ordinary);
    for n in [
        "at", "copyWithin", "entries", "fill", "find", "findIndex", "findLast", "findLastIndex", "flat", "flatMap",
        "includes", "keys", "toReversed", "toSorted", "toSpliced", "values",
    ] {
        let k = vm.heap.key(n);
        vm.heap.add_prop(u, k, Value::TRUE, WEC);
    }
    vm.heap.add_prop(p, atoms::sym_unscopables, u.into(), C);
}

fn this_len(vm: &mut Vm, a: Args) -> JsResult<(ObjId, f64)> {
    let o = vm.to_object(a.this)?;
    Ok((o, vm.length_of(o)?))
}
/// An ordinary dense array, when the prototypes have no elements: working directly on the vector is allowed.
fn dense(vm: &mut Vm, o: ObjId) -> bool {
    let ob = &vm.heap.objs[o.0];
    matches!(ob.kind, Kind::Array(_))
        && ob.shape == vm.realms[vm.realm].array_shape
        && ob.flags & (Obj::EXTENSIBLE | Obj::LEN_RO) == Obj::EXTENSIBLE
        && vm.protos_clean()
}
fn items(vm: &mut Vm, o: ObjId) -> Option<&mut Vec<Value>> {
    match &mut vm.heap.objs[o.0].kind {
        Kind::Array(a) => Some(a),
        _ => None,
    }
}
/// An element of a dense array without asking the prototypes.
fn quick(vm: &mut Vm, o: ObjId, i: f64) -> Option<Value> {
    if let Kind::Array(a) = &vm.heap.objs[o.0].kind
        && let Some(&v) = a.get(i as usize)
        && !v.is_empty()
    {
        vm.root(v);
        return Some(v);
    }
    None
}
fn get(vm: &mut Vm, o: ObjId, i: f64) -> JsResult {
    if let Some(v) = quick(vm, o, i) {
        return Ok(v);
    }
    let k = vm.num_key(i);
    vm.get(o, k)
}
/// The element, if it exists (holes are skipped).
fn get_if(vm: &mut Vm, o: ObjId, i: f64) -> JsResult<Option<Value>> {
    if let Some(v) = quick(vm, o, i) {
        return Ok(Some(v));
    }
    let k = vm.num_key(i);
    if vm.has_property(o, k)? { vm.get(o, k).map(Some) } else { Ok(None) }
}
/// Moves an element or a hole from `from` to `to`.
fn move_item(vm: &mut Vm, o: ObjId, from: f64, to: f64) -> JsResult<()> {
    let v = get_if(vm, o, from)?;
    let to = vm.num_key(to);
    match v {
        Some(v) => vm.set(o, to, v),
        None => vm.delete_or_throw(o, to),
    }
}
fn set_len(vm: &mut Vm, o: ObjId, n: f64) -> JsResult<()> {
    vm.set(o, atoms::length, Value::num(n))
}
fn species_create(vm: &mut Vm, o: ObjId, len: f64) -> JsResult<ObjId> {
    if !vm.is_array(o.into())? {
        return array_create(vm, len);
    }
    if ordinary_species(vm, o) {
        return array_create(vm, len);
    }
    let mut c = vm.get(o, atoms::constructor)?;
    if let Some(co) = c.as_obj()
        && vm.is_constructor(c)
    {
        let r = vm.function_realm(co)?;
        if r != vm.realm && vm.realms[r].intr[I::Array as usize] == co {
            c = Value::UNDEFINED;
        }
    }
    if let Some(co) = c.as_obj() {
        c = vm.get(co, atoms::sym_species)?;
        if c.is_null() {
            c = Value::UNDEFINED;
        }
    }
    if c.is_undefined() || c == Value::obj(vm.intr(I::Array)) {
        return array_create(vm, len);
    }
    match c.as_obj() {
        Some(co) if vm.is_constructor(c) => vm.construct(co, &[Value::num(len)], co),
        _ => Err(vm.type_error("object.constructor[Symbol.species] is not a constructor")),
    }
}
fn ordinary_species(vm: &Vm, o: ObjId) -> bool {
    matches!(vm.heap.objs[o.0].kind, Kind::Array(_)) && vm.ordinary_species(o, I::ArrayProto, I::Array, I::ArraySpecies)
}
fn array_create(vm: &mut Vm, len: f64) -> JsResult<ObjId> {
    if len > u32::MAX as f64 {
        return Err(vm.range_error("Invalid array length"));
    }
    let o = vm.new_array(Vec::new());
    presize(vm, o, len as u32);
    vm.tick()?;
    Ok(o)
}
fn presize(vm: &mut Vm, o: ObjId, n: u32) {
    if n as usize > DENSE_MAX {
        vm.set_array_len(o, n);
        return;
    }
    vm.heap.charge(n as usize * 8);
    if let Some(a) = items(vm, o) {
        a.resize(n as usize, Value::EMPTY);
    }
}
fn construct(vm: &mut Vm, a: Args) -> JsResult {
    let nt = if a.is_new() { a.new_target } else { a.callee.into() };
    let p = vm.proto_from_ctor(nt, I::ArrayProto)?;
    let o = vm.heap.new_obj(p, Kind::Array(Vec::new()));
    if a.len() == 1
        && let Some(f) = a.at(vm, 0).as_num()
    {
        if f < 0.0 || f != f.trunc() || f > u32::MAX as f64 {
            return Err(vm.range_error("Invalid array length"));
        }
        presize(vm, o, f as u32);
        vm.tick()?;
        return Ok(o.into());
    }
    let list = a.rest(vm, 0);
    vm.heap.charge(list.len() * 8);
    if let Some(x) = items(vm, o) {
        *x = list;
    }
    Ok(o.into())
}
/// The new object for `Array.from`/`of`: `this` can be any constructor.
fn create_from(vm: &mut Vm, c: Value, args: &[Value]) -> JsResult<ObjId> {
    match c.as_obj() {
        Some(co) if vm.is_constructor(c) && co != vm.intr(I::Array) => vm.construct(co, args, co),
        _ => array_create(vm, args.first().and_then(|v| v.as_num()).unwrap_or(0.0)),
    }
}
fn not_iterable(vm: &mut Vm, v: Value) -> Throw {
    let t = vm.brief(v);
    vm.type_error(&format!("{t} is not iterable"))
}
fn from(vm: &mut Vm, a: Args) -> JsResult {
    let (src, f, this) = (a.at(vm, 0), a.at(vm, 1), a.at(vm, 2));
    let mapping = !f.is_undefined();
    if mapping {
        vm.need_callable(f)?;
    }
    if src.is_nullish() {
        return Err(not_iterable(vm, src));
    }
    // A copy of an ordinary array.
    if !mapping
        && a.this == Value::obj(vm.intr(I::Array))
        && let Some(o) = src.as_obj()
        && vm.plain_array_iteration(o)
        && let Kind::Array(all) = &vm.heap.objs[o.0].kind
        && !all.iter().any(|v| v.is_empty())
    {
        let all = all.clone();
        return Ok(vm.new_array(all).into());
    }
    if let Some(m) = vm.get_method_v(src, atoms::sym_iterator)? {
        let o = create_from(vm, a.this, &[])?;
        let plain = dense(vm, o);
        // Arrays are walked without creating an iterator.
        let mut it = if m == Value::obj(vm.intr(I::ArrayValues)) { vm.iter_open(src)? } else { vm.iter_from(src, m)? };
        let mut i = 0u32;
        let mut f = Callback::new(f, this);
        while let Some(mut v) = vm.iter_next(&mut it)? {
            if mapping {
                v = match vm.call_back(&mut f, [v, Value::int(i as i32)]) {
                    Ok(v) => v,
                    Err(e) => return Err(vm.close_with(&it, e)),
                };
            }
            if plain {
                vm.heap.array_push(o, v);
            } else if let Err(e) = vm.create_data_or_throw(o, PropKey::index(i), v) {
                return Err(vm.close_with(&it, e));
            }
            i += 1;
            vm.tick()?;
        }
        if !plain {
            set_len(vm, o, i as f64)?;
        }
        return Ok(o.into());
    }
    let s = vm.to_object(src)?;
    let n = vm.length_of(s)?;
    let o = create_from(vm, a.this, &[Value::num(n)])?;
    let mut i = 0.0;
    while i < n {
        let mut v = get(vm, s, i)?;
        if mapping {
            v = vm.call(f, this, &[v, Value::num(i)])?;
        }
        let k = vm.num_key(i);
        vm.create_data_or_throw(o, k, v)?;
        i += 1.0;
        vm.tick()?;
    }
    set_len(vm, o, n)?;
    Ok(o.into())
}

/// `Array.fromAsync` waits for values every now and then, so the simplest way is to write it as an async function in
/// JS. It is compiled at first use.
const FROM_ASYNC: &str = "'use strict'; (fail, isCtor, define, wrap, asyncIt, syncIt) => async (C, items, mapfn, thisArg) => {
    const mapping = mapfn !== undefined;
    if (mapping && typeof mapfn !== 'function') fail(mapfn);
    let ma = items[asyncIt], ms;
    if (ma === undefined || ma === null) { ma = undefined; ms = items[syncIt] ?? undefined; }
    const m = ma ?? ms;
    if (m !== undefined) {
        if (typeof m !== 'function') fail(m);
        const A = isCtor(C) ? new C() : define(null, 0);
        let i = 0;
        for await (const v of wrap(items, ma, ms)) {
            let x = v;
            if (mapping) x = await wrap(mapfn, thisArg)(x, i);
            define(A, i++, x);
        }
        A.length = i;
        return A;
    }
    const src = define(undefined, items), n = define(src);
    const A = isCtor(C) ? new C(n) : define(null, n);
    for (let i = 0; i < n; i++) {
        let x = await src[i];
        if (mapping) x = await wrap(mapfn, thisArg)(x, i);
        define(A, i, x);
    }
    A.length = n;
    return A;
}";
fn from_async(vm: &mut Vm, a: Args) -> JsResult {
    // Compiled at the first call.
    let mut f = Value::obj(vm.intr(I::ArrayFromAsync));
    if vm.intr(I::ArrayFromAsync).is_none() {
        let make = vm.eval(FROM_ASYNC, "native")?;
        let helpers: [NativeFn; 4] = [
            |vm, a| Err(vm.not_callable(a.at(vm, 0), false)),
            |vm, a| Ok(vm.is_constructor(a.at(vm, 0)).into()),
            // (object) length; (null, n) a new array; (undefined, x) ToObject; (object, i, x) writing an element.
            |vm, a| {
                let (t, x) = (a.at(vm, 0), a.at(vm, 1));
                let Some(o) = t.as_obj() else {
                    if t.is_undefined() {
                        return Ok(vm.to_object(x)?.into());
                    }
                    let n = vm.to_number(x)?;
                    return Ok(array_create(vm, n)?.into());
                };
                if a.len() == 1 {
                    return Ok(Value::num(vm.length_of(o)?));
                }
                let k = vm.to_key(x)?;
                vm.create_data_or_throw(o, k, a.at(vm, 2))?;
                Ok(Value::UNDEFINED)
            },
            // (function, this) binding; (object, ma, ms) an iterable object with a method read earlier, because it can
            // be asked for only once.
            |vm, a| {
                let (x, y) = (a.at(vm, 0), a.at(vm, 1));
                let bound = |vm: &mut Vm, f: Value, this: Value| -> Value {
                    let run: NativeFn = |vm, a| {
                        let (f, this) = (vm.captured(a.callee, 0), vm.captured(a.callee, 1));
                        let args = a.rest(vm, 0);
                        vm.call(f, this, &args)
                    };
                    vm.native_with(run, atoms::empty, 0, vec![f, this]).into()
                };
                if a.len() == 2 {
                    return Ok(bound(vm, x, y));
                }
                let (key, m) = match y.is_undefined() {
                    true => (atoms::sym_iterator, a.at(vm, 2)),
                    false => (atoms::sym_async_iterator, y),
                };
                let f = bound(vm, m, x);
                let o = vm.heap.new_obj(ObjId::NONE, Kind::Ordinary);
                vm.heap.add_prop(o, key, f, WEC);
                Ok(o.into())
            },
        ];
        let mut args: Vec<Value> = Vec::new();
        for h in helpers {
            args.push(vm.native(atoms::empty, 0, h, 0, false).into());
        }
        args.extend([atoms::sym_async_iterator.sym(), atoms::sym_iterator.sym()]);
        f = vm.call(make, Value::UNDEFINED, &args)?;
        if let Some(f) = f.as_obj() {
            vm.set_intr(I::ArrayFromAsync, f);
        }
    }
    let args = [a.this, a.at(vm, 0), a.at(vm, 1), a.at(vm, 2)];
    vm.call(f, Value::UNDEFINED, &args)
}

fn too_long(vm: &mut Vm) -> Throw {
    vm.type_error("Array length exceeds the maximum safe integer")
}
fn concat(vm: &mut Vm, a: Args) -> JsResult {
    let o = vm.to_object(a.this)?;
    let out = species_create(vm, o, 0.0)?;
    let mut n = 0.0;
    let list: Vec<Value> = std::iter::once(o.into()).chain(a.rest(vm, 0)).collect();
    for e in list {
        let spread = match e.as_obj() {
            Some(eo) => {
                let s = vm.get(eo, atoms::sym_is_concat_spreadable)?;
                if s.is_undefined() { vm.is_array(e)? } else { vm.truthy(s) }
            }
            None => false,
        };
        let Some(eo) = e.as_obj().filter(|_| spread) else {
            if n >= MAX_SAFE {
                return Err(too_long(vm));
            }
            let k = vm.num_key(n);
            vm.create_data_or_throw(out, k, e)?;
            n += 1.0;
            continue;
        };
        let len = vm.length_of(eo)?;
        if n + len > MAX_SAFE {
            return Err(too_long(vm));
        }
        if out != eo && dense(vm, out) && dense(vm, eo) && vm.array_len(out) == Some(n as u32) {
            let part = items(vm, eo).map(|a| a.clone()).unwrap_or_default();
            if n as usize + part.len() <= DENSE_MAX {
                vm.heap.charge(part.len() * 8);
                if let Some(x) = items(vm, out) {
                    x.extend(part);
                }
                n += len;
                vm.tick()?;
                continue;
            }
        }
        let mut i = 0.0;
        while i < len {
            if let Some(v) = get_if(vm, eo, i)? {
                let k = vm.num_key(n + i);
                vm.create_data_or_throw(out, k, v)?;
            }
            i += 1.0;
            vm.tick()?;
        }
        n += len;
    }
    set_len(vm, out, n)?;
    Ok(out.into())
}
fn copy_within(vm: &mut Vm, a: Args) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    let to = vm.relative(a.at(vm, 0), n, 0.0)?;
    let from = vm.relative(a.at(vm, 1), n, 0.0)?;
    let end = vm.relative(a.at(vm, 2), n, n)?;
    let count = (end - from).min(n - to);
    let back = from < to && to < from + count;
    let mut i = 0.0;
    while i < count {
        let d = if back { count - 1.0 - i } else { i };
        move_item(vm, o, from + d, to + d)?;
        i += 1.0;
        vm.tick()?;
    }
    Ok(o.into())
}
fn fill(vm: &mut Vm, a: Args) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    let v = a.at(vm, 0);
    let mut i = vm.relative(a.at(vm, 1), n, 0.0)?;
    let end = vm.relative(a.at(vm, 2), n, n)?;
    if i < end
        && dense(vm, o)
        && let Some(x) = items(vm, o)
        && end as usize <= x.len()
    {
        x[i as usize..end as usize].fill(v);
        return Ok(o.into());
    }
    while i < end {
        let k = vm.num_key(i);
        vm.set(o, k, v)?;
        i += 1.0;
        vm.tick()?;
    }
    Ok(o.into())
}
fn find(vm: &mut Vm, a: Args, last: bool, index: bool) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    let (f, this) = (a.at(vm, 0), a.at(vm, 1));
    vm.need_callable(f)?;
    let mut f = Callback::new(f, this);
    let mut i = 0.0;
    while i < n {
        let mark = vm.heap.temp.len();
        let mut k = if last { n - 1.0 - i } else { i };
        let mut v = get(vm, o, k)?;
        let r = if !last && let Some(mut run) = run(o, i, n, Turn::While(false)) {
            let r;
            (v, r) = vm.call_run(&mut f, v, &mut run)?;
            i = run.i as f64;
            k = i;
            r
        } else {
            vm.call_back(&mut f, [v, Value::num(k), o.into()])?
        };
        if vm.truthy(r) {
            return Ok(if index { Value::num(k) } else { v });
        }
        vm.heap.temp.truncate(mark);
        i += 1.0;
        vm.tick()?;
    }
    Ok(if index { Value::int(-1) } else { Value::UNDEFINED })
}
/// A loop over an array from element `i` that the interpreter can go on with.
fn run(o: ObjId, i: f64, n: f64, turn: Turn) -> Option<Run> {
    (n <= i32::MAX as f64).then_some(Run { array: o, i: i as u32, n: n as u32, turn })
}
/// What to do with the element and the result of the call; `Some` ends the loop.
type Then<'a> = &'a mut dyn FnMut(&mut Vm, f64, Value, Value) -> JsResult<Option<Value>>;

fn each(
    vm: &mut Vm,
    a: Args,
    turn: Turn,
    mut then: impl FnMut(&mut Vm, f64, Value, Value) -> JsResult<Option<Value>>,
) -> JsResult<Option<Value>> {
    let (o, n) = this_len(vm, a)?;
    each_of(vm, a, o, n, turn, &mut then)
}
/// Calls the function for each existing element. `then` sees only the results that `turn` doesn't deal with.
fn each_of(vm: &mut Vm, a: Args, o: ObjId, n: f64, turn: Turn, then: Then) -> JsResult<Option<Value>> {
    let (f, this) = (a.at(vm, 0), a.at(vm, 1));
    vm.need_callable(f)?;
    let mut f = Callback::new(f, this);
    let mut i = 0.0;
    while i < n {
        let mark = vm.heap.temp.len();
        if let Some(v) = get_if(vm, o, i)? {
            let (v, r) = match run(o, i, n, turn) {
                Some(mut run) => {
                    let done = vm.call_run(&mut f, v, &mut run)?;
                    i = run.i as f64;
                    done
                }
                None => (v, vm.call_back(&mut f, [v, Value::num(i), o.into()])?),
            };
            if let Some(out) = then(vm, i, v, r)? {
                return Ok(Some(out));
            }
        }
        // Values of this turn are already in the result or not needed.
        vm.heap.temp.truncate(mark);
        i += 1.0;
        vm.tick()?;
    }
    Ok(None)
}
fn filter(vm: &mut Vm, a: Args) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    vm.need_callable(a.at(vm, 0))?;
    let out = species_create(vm, o, 0.0)?;
    let mut k = 0.0;
    each_of(vm, a, o, n, Turn::While(false), &mut |vm, _, v, r| {
        if vm.truthy(r) {
            if dense(vm, out) && items(vm, out).is_some_and(|x| x.len() == k as usize) {
                vm.heap.array_push(out, v);
            } else {
                let key = vm.num_key(k);
                vm.create_data_or_throw(out, key, v)?;
            }
            k += 1.0;
        }
        Ok(None)
    })?;
    Ok(out.into())
}
fn map(vm: &mut Vm, a: Args) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    vm.need_callable(a.at(vm, 0))?;
    let out = species_create(vm, o, n)?;
    each_of(vm, a, o, n, Turn::Into(out), &mut |vm, i, _, r| {
        if dense(vm, out)
            && let Some(x) = items(vm, out).and_then(|x| x.get_mut(i as usize))
        {
            *x = r;
            return Ok(None);
        }
        let k = vm.num_key(i);
        vm.create_data_or_throw(out, k, r)?;
        Ok(None)
    })?;
    Ok(out.into())
}
fn flatten(
    vm: &mut Vm,
    out: ObjId,
    at: &mut f64,
    src: ObjId,
    n: f64,
    depth: f64,
    f: Option<(Value, Value)>,
) -> JsResult<()> {
    vm.guard()?;
    let mut i = 0.0;
    while i < n {
        vm.tick()?;
        if let Some(mut v) = get_if(vm, src, i)? {
            if let Some((f, this)) = f {
                v = vm.call(f, this, &[v, Value::num(i), src.into()])?;
            }
            if depth > 0.0
                && vm.is_array(v)?
                && let Some(x) = v.as_obj()
            {
                let len = vm.length_of(x)?;
                flatten(vm, out, at, x, len, depth - 1.0, None)?;
            } else {
                let k = vm.num_key(*at);
                vm.create_data_or_throw(out, k, v)?;
                *at += 1.0;
            }
        }
        i += 1.0;
    }
    Ok(())
}
/// The next place from `i` in an ordinary array that may hold `x`: skips elements surely different from it.
fn skip_different(vm: &Vm, o: ObjId, i: f64, x: Value) -> f64 {
    let Kind::Array(a) = &vm.heap.objs[o.0].kind else { return i };
    let Some(rest) = a.get(i as usize..) else { return i };
    let may_be = |v: &Value| match (v.as_num(), x.as_num()) {
        (Some(v), Some(x)) => !(v < x || v > x),
        _ => match (v.as_str(), x.as_str()) {
            (Some(v), Some(x)) => vm.heap.same_str_quick(v, x) != Some(false),
            _ => *v == x || v.is_empty() || v.as_big().is_some(),
        },
    };
    i + rest.iter().position(may_be).unwrap_or(rest.len()) as f64
}
fn includes(vm: &mut Vm, a: Args) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    if n == 0.0 {
        return Ok(Value::FALSE);
    }
    let x = a.at(vm, 0);
    let mut i = vm.relative(a.at(vm, 1), n, 0.0)?;
    loop {
        i = skip_different(vm, o, i, x);
        if i >= n {
            break;
        }
        let v = get(vm, o, i)?;
        if vm.same_value_zero(v, x) {
            return Ok(Value::TRUE);
        }
        i += 1.0;
        vm.tick()?;
    }
    Ok(Value::FALSE)
}
fn index_of(vm: &mut Vm, a: Args) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    if n == 0.0 {
        return Ok(Value::int(-1));
    }
    let x = a.at(vm, 0);
    let mut i = vm.relative(a.at(vm, 1), n, 0.0)?;
    loop {
        i = skip_different(vm, o, i, x);
        if i >= n {
            break;
        }
        if let Some(v) = get_if(vm, o, i)?
            && vm.strict_eq(v, x)
        {
            return Ok(Value::num(i));
        }
        i += 1.0;
        vm.tick()?;
    }
    Ok(Value::int(-1))
}
fn last_index_of(vm: &mut Vm, a: Args) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    if n == 0.0 {
        return Ok(Value::int(-1));
    }
    let x = a.at(vm, 0);
    let mut i = n - 1.0;
    if a.len() > 1 {
        let f = vm.to_integer(a.at(vm, 1))?;
        i = if f >= 0.0 { f.min(n - 1.0) } else { n + f };
    }
    while i >= 0.0 {
        if let Some(v) = get_if(vm, o, i)?
            && vm.strict_eq(v, x)
        {
            return Ok(Value::num(i));
        }
        i -= 1.0;
        vm.tick()?;
    }
    Ok(Value::int(-1))
}
fn pop(vm: &mut Vm, a: Args) -> JsResult {
    let o = vm.to_object(a.this)?;
    if dense(vm, o)
        && let Kind::Array(x) = &mut vm.heap.store(o, Value::EMPTY).kind
    {
        return Ok(x.pop().unwrap_or(Value::UNDEFINED).or_undefined());
    }
    let n = vm.length_of(o)?;
    if n == 0.0 {
        set_len(vm, o, 0.0)?;
        return Ok(Value::UNDEFINED);
    }
    let k = vm.num_key(n - 1.0);
    let v = vm.get(o, k)?;
    vm.delete_or_throw(o, k)?;
    set_len(vm, o, n - 1.0)?;
    Ok(v)
}
fn push(vm: &mut Vm, a: Args) -> JsResult {
    let o = vm.to_object(a.this)?;
    if dense(vm, o) && vm.array_len(o).is_some_and(|n| n as usize + a.len() <= DENSE_MAX) {
        for i in 0..a.len() {
            vm.heap.array_push(o, a.at(vm, i));
        }
        return Ok(Value::num(vm.length_of(o)?));
    }
    let n = vm.length_of(o)?;
    if n + a.len() as f64 > MAX_SAFE {
        return Err(too_long(vm));
    }
    for i in 0..a.len() {
        let k = vm.num_key(n + i as f64);
        vm.set(o, k, a.at(vm, i))?;
    }
    let n = n + a.len() as f64;
    set_len(vm, o, n)?;
    Ok(Value::num(n))
}
fn reverse(vm: &mut Vm, a: Args) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    if dense(vm, o)
        && let Some(x) = items(vm, o)
    {
        x.reverse();
        return Ok(o.into());
    }
    let mut i = 0.0;
    while i < (n / 2.0).floor() {
        let j = n - 1.0 - i;
        let x = get_if(vm, o, i)?;
        let y = get_if(vm, o, j)?;
        for (to, v, other) in [(i, y, x), (j, x, y)] {
            let k = vm.num_key(to);
            match v {
                Some(v) => vm.set(o, k, v)?,
                None if other.is_some() => vm.delete_or_throw(o, k)?,
                None => {}
            }
        }
        i += 1.0;
        vm.tick()?;
    }
    Ok(o.into())
}
fn shift(vm: &mut Vm, a: Args) -> JsResult {
    let o = vm.to_object(a.this)?;
    if dense(vm, o)
        && let Kind::Array(x) = &mut vm.heap.shuffle(o).kind
    {
        return Ok(if x.is_empty() { Value::UNDEFINED } else { x.remove(0).or_undefined() });
    }
    let n = vm.length_of(o)?;
    if n == 0.0 {
        set_len(vm, o, 0.0)?;
        return Ok(Value::UNDEFINED);
    }
    let first = get(vm, o, 0.0)?;
    let mut i = 1.0;
    while i < n {
        move_item(vm, o, i, i - 1.0)?;
        i += 1.0;
        vm.tick()?;
    }
    let k = vm.num_key(n - 1.0);
    vm.delete_or_throw(o, k)?;
    set_len(vm, o, n - 1.0)?;
    Ok(first)
}
fn unshift(vm: &mut Vm, a: Args) -> JsResult {
    let o = vm.to_object(a.this)?;
    let add = a.len() as f64;
    if dense(vm, o) && vm.array_len(o).is_some_and(|n| n as usize + a.len() <= DENSE_MAX) {
        let new = a.rest(vm, 0);
        vm.heap.charge(new.len() * 8);
        if let Some(x) = items(vm, o) {
            x.splice(0..0, new);
            return Ok(Value::int(x.len() as i32));
        }
    }
    let n = vm.length_of(o)?;
    if add > 0.0 {
        if n + add > MAX_SAFE {
            return Err(too_long(vm));
        }
        let mut i = n;
        while i > 0.0 {
            i -= 1.0;
            move_item(vm, o, i, i + add)?;
            vm.tick()?;
        }
        for i in 0..a.len() {
            vm.set(o, PropKey::index(i as u32), a.at(vm, i))?;
        }
    }
    set_len(vm, o, n + add)?;
    Ok(Value::num(n + add))
}
fn slice(vm: &mut Vm, a: Args) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    let from = vm.relative(a.at(vm, 0), n, 0.0)?;
    let end = vm.relative(a.at(vm, 1), n, n)?;
    let count = (end - from).max(0.0);
    if dense(vm, o)
        && ordinary_species(vm, o)
        && let Some(part) = items(vm, o).and_then(|x| x.get(from as usize..(from + count) as usize)).map(|x| x.to_vec())
    {
        return Ok(vm.new_array(part).into());
    }
    let out = species_create(vm, o, count)?;
    if out != o
        && dense(vm, o)
        && dense(vm, out)
        && let Some(part) = items(vm, o).and_then(|x| x.get(from as usize..(from + count) as usize)).map(|x| x.to_vec())
        && let Some(x) = items(vm, out)
    {
        *x = part;
        return Ok(out.into());
    }
    let mut i = 0.0;
    while i < count {
        if let Some(v) = get_if(vm, o, from + i)? {
            let k = vm.num_key(i);
            vm.create_data_or_throw(out, k, v)?;
        }
        i += 1.0;
        vm.tick()?;
    }
    set_len(vm, out, count)?;
    Ok(out.into())
}
/// The start and the number of removed elements for `splice` and `toSpliced`.
fn splice_range(vm: &mut Vm, a: Args, n: f64) -> JsResult<(f64, f64)> {
    let from = vm.relative(a.at(vm, 0), n, 0.0)?;
    let del = match a.len() {
        0 => 0.0,
        1 => n - from,
        _ => vm.to_integer(a.at(vm, 1))?.clamp(0.0, n - from),
    };
    Ok((from, del))
}
fn splice(vm: &mut Vm, a: Args) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    let (from, del) = splice_range(vm, a, n)?;
    let new = a.rest(vm, 2);
    let add = new.len() as f64;
    if n + add - del > MAX_SAFE {
        return Err(too_long(vm));
    }
    let out = species_create(vm, o, del)?;
    if out != o
        && dense(vm, o)
        && dense(vm, out)
        && vm.array_len(o) == Some(n as u32)
        && n as usize + new.len() <= DENSE_MAX
    {
        vm.heap.charge(new.len() * 8);
        let removed: Vec<Value> = match items(vm, o) {
            Some(x) => x.splice(from as usize..(from + del) as usize, new).collect(),
            None => Vec::new(),
        };
        if let Some(x) = items(vm, out) {
            *x = removed;
        }
        return Ok(out.into());
    }
    let mut i = 0.0;
    while i < del {
        if let Some(v) = get_if(vm, o, from + i)? {
            let k = vm.num_key(i);
            vm.create_data_or_throw(out, k, v)?;
        }
        i += 1.0;
        vm.tick()?;
    }
    set_len(vm, out, del)?;
    if add != del {
        let count = n - del - from;
        let mut i = 0.0;
        while i < count {
            // When inserting we move from the end, so as not to overwrite the source.
            let k = from + if add > del { count - 1.0 - i } else { i };
            move_item(vm, o, k + del, k + add)?;
            i += 1.0;
            vm.tick()?;
        }
        let mut k = n;
        while k > n - del + add {
            k -= 1.0;
            let key = vm.num_key(k);
            vm.delete_or_throw(o, key)?;
            vm.tick()?;
        }
    }
    for (i, v) in new.into_iter().enumerate() {
        let k = vm.num_key(from + i as f64);
        vm.set(o, k, v)?;
    }
    set_len(vm, o, n - del + add)?;
    Ok(out.into())
}
fn copy_of(vm: &mut Vm, o: ObjId, n: f64) -> JsResult<Vec<Value>> {
    if n > u32::MAX as f64 {
        return Err(vm.range_error("Invalid array length"));
    }
    let mut out = Vec::with_capacity((n as usize).min(1 << 16));
    let mut i = 0.0;
    while i < n {
        out.push(get(vm, o, i)?);
        i += 1.0;
        vm.heap.charge(8);
        vm.tick()?;
    }
    Ok(out)
}
/// A new array with elements given by `f`.
fn copy_with(vm: &mut Vm, n: f64, mut f: impl FnMut(&mut Vm, f64) -> JsResult) -> JsResult {
    let out = array_create(vm, n)?;
    vm.root(out.into());
    let mut i = 0.0;
    while i < n {
        let v = f(vm, i)?;
        let k = vm.num_key(i);
        vm.create_data_or_throw(out, k, v)?;
        i += 1.0;
        vm.tick()?;
    }
    Ok(out.into())
}
fn copy_all(vm: &mut Vm, a: Args) -> JsResult<Vec<Value>> {
    let (o, n) = this_len(vm, a)?;
    copy_of(vm, o, n)
}
fn to_spliced(vm: &mut Vm, a: Args) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    let (from, del) = splice_range(vm, a, n)?;
    let new = a.rest(vm, 2);
    let total = n + new.len() as f64 - del;
    if total > MAX_SAFE {
        return Err(too_long(vm));
    }
    if total > u32::MAX as f64 {
        return Err(vm.range_error("Invalid array length"));
    }
    let mut out = Vec::new();
    let mut i = 0.0;
    while i < from {
        out.push(get(vm, o, i)?);
        i += 1.0;
        vm.tick()?;
    }
    out.extend(new);
    i += del;
    while i < n {
        out.push(get(vm, o, i)?);
        i += 1.0;
        vm.tick()?;
    }
    Ok(vm.new_array(out).into())
}
fn reduce(vm: &mut Vm, a: Args, right: bool) -> JsResult {
    let (o, n) = this_len(vm, a)?;
    let f = a.at(vm, 0);
    vm.need_callable(f)?;
    let mut f = Callback::new(f, Value::UNDEFINED);
    let mut acc = (a.len() > 1).then(|| a.at(vm, 1));
    let mut i = 0.0;
    while i < n {
        let k = if right { n - 1.0 - i } else { i };
        if let Some(v) = get_if(vm, o, k)? {
            acc = Some(match acc {
                Some(x) => vm.call_back(&mut f, [x, v, Value::num(k), o.into()])?,
                None => v,
            });
        }
        i += 1.0;
        vm.tick()?;
    }
    acc.ok_or_else(|| vm.type_error("Reduce of empty array with no initial value"))
}
pub(crate) fn join(vm: &mut Vm, o: ObjId, n: f64, sep: StrId, locale: Option<[Value; 2]>) -> JsResult {
    // An array that contains itself gives an empty string in that place.
    if vm.join_stack.contains(&o) {
        return Ok(Value::str(atoms::empty.str()));
    }
    vm.guard()?;
    vm.join_stack.push(o);
    let r = join_inner(vm, o, n, sep, locale);
    vm.join_stack.pop();
    r
}
fn join_inner(vm: &mut Vm, o: ObjId, n: f64, sep: StrId, locale: Option<[Value; 2]>) -> JsResult {
    let sep = vm.heap.str(sep);
    let mut b = StrBuf::new();
    let mut i = 0.0;
    while i < n {
        if i > 0.0 {
            b.push_view(sep.view());
        }
        let mut v = get(vm, o, i)?;
        if !v.is_nullish() {
            if let Some(args) = locale {
                let k = vm.key("toLocaleString");
                let f = vm.get_v(v, k)?;
                v = vm.call(f, v, &args)?;
            }
            let s = vm.to_str(v)?;
            b.push_view(vm.heap.flat(s));
        }
        if b.len() > MAX_LEN {
            return Err(vm.range_error("Invalid string length"));
        }
        i += 1.0;
        vm.tick()?;
    }
    vm.string_buf(b)
}
fn iterator(vm: &mut Vm, a: Args, kind: u8) -> JsResult {
    let o = vm.to_object(a.this)?;
    let p = vm.intr(I::ArrayIteratorProto);
    let st = IterState::Array { target: o.into(), pos: 0.0, kind };
    Ok(vm.heap.new_obj(p, Kind::Iter(Box::new(st))).into())
}

// ----- sortowanie -----

pub(crate) fn comparator(vm: &mut Vm, a: Args) -> JsResult {
    let f = a.at(vm, 0);
    if !f.is_undefined() && !vm.is_callable(f) {
        return Err(vm.type_error("The comparison function must be either a function or undefined"));
    }
    Ok(f)
}
fn sort(vm: &mut Vm, a: Args) -> JsResult {
    let cmp = comparator(vm, a)?;
    let (o, n) = this_len(vm, a)?;
    if n == 1.0 {
        return Ok(o.into());
    }
    let mut v = Vec::new();
    let mut i = 0.0;
    while i < n {
        if let Some(x) = get_if(vm, o, i)? {
            v.push(x);
        }
        i += 1.0;
        vm.tick()?;
    }
    sort_values(vm, &mut v, cmp)?;
    if dense(vm, o)
        && let Some(x) = items(vm, o)
        && x.len() == n as usize
    {
        x[..v.len()].copy_from_slice(&v);
        x[v.len()..].fill(Value::EMPTY);
        return Ok(o.into());
    }
    let mut i = 0.0;
    for x in v {
        let k = vm.num_key(i);
        vm.set(o, k, x)?;
        i += 1.0;
        vm.tick()?;
    }
    while i < n {
        let k = vm.num_key(i);
        vm.delete_or_throw(o, k)?;
        i += 1.0;
        vm.tick()?;
    }
    Ok(o.into())
}
/// A stable sort; undefined goes to the end without comparing.
fn sort_values(vm: &mut Vm, v: &mut Vec<Value>, cmp: Value) -> JsResult<()> {
    let total = v.len();
    v.retain(|x| !x.is_undefined());
    if cmp.is_undefined() {
        // Klucze tekstowe liczymy raz.
        let mut keyed = Vec::with_capacity(v.len());
        for &x in v.iter() {
            keyed.push((vm.to_js(x)?, x));
            vm.tick()?;
        }
        keyed.sort_by(|a, b| a.0.view().cmp(b.0.view()));
        *v = keyed.into_iter().map(|k| k.1).collect();
    } else {
        *v = merge_sort(vm, std::mem::take(v), cmp)?;
    }
    v.resize(total, Value::UNDEFINED);
    Ok(())
}
/// Merge sort: a function of the page can throw or be inconsistent, and the result still has the same elements.
pub(crate) fn merge_sort(vm: &mut Vm, mut v: Vec<Value>, f: Value) -> JsResult<Vec<Value>> {
    const RUN: usize = 8;
    let mark = vm.heap.temp.len();
    let mut f = Callback::new(f, Value::UNDEFINED);
    let mut greater = |vm: &mut Vm, x: Value, y: Value| -> JsResult<bool> {
        let r = vm.call_back(&mut f, [x, y])?;
        let r = if let Some(x) = r.as_num() { x } else { vm.to_number(r)? };
        vm.heap.temp.truncate(mark);
        vm.tick()?;
        Ok(r.partial_cmp(&0.0) == Some(Ordering::Greater))
    };
    for run in v.chunks_mut(RUN) {
        for i in 1..run.len() {
            let x = run[i];
            let mut j = i;
            while j > 0 && greater(vm, run[j - 1], x)? {
                run[j] = run[j - 1];
                j -= 1;
            }
            run[j] = x;
        }
    }
    let n = v.len();
    let mut w = RUN;
    let mut out = Vec::with_capacity(n);
    while w < n {
        out.clear();
        for s in (0..n).step_by(2 * w) {
            let (mid, end) = ((s + w).min(n), (s + 2 * w).min(n));
            // Runs already in order are copied without comparing every element.
            if mid == end || !greater(vm, v[mid - 1], v[mid])? {
                out.extend_from_slice(&v[s..end]);
                continue;
            }
            let (mut i, mut j) = (s, mid);
            while i < mid && j < end {
                if greater(vm, v[i], v[j])? {
                    out.push(v[j]);
                    j += 1;
                } else {
                    out.push(v[i]);
                    i += 1;
                }
            }
            out.extend_from_slice(&v[i..mid]);
            out.extend_from_slice(&v[j..end]);
        }
        std::mem::swap(&mut v, &mut out);
        w *= 2;
    }
    Ok(v)
}
