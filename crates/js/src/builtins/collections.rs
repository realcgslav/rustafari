//! `Map`, `Set`, their weak counterparts, `WeakRef` and `FinalizationRegistry`.

use super::*;
use crate::heap::Heap;
use crate::interp::Iter;
use crate::heap::StrData;

/// The kind of collection that the method expects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum T {
    Map,
    Set,
    WeakMap,
    WeakSet,
}
impl T {
    fn name(self) -> &'static str {
        ["Map", "Set", "WeakMap", "WeakSet"][self as usize]
    }
    fn weak(self) -> bool {
        matches!(self, T::WeakMap | T::WeakSet)
    }
}

pub(crate) fn init(vm: &mut Vm) {
    let mp = vm.proto(I::MapProto, I::ObjectProto);
    let c = vm.ctor("Map", 0, |vm, a| construct(vm, a, T::Map, I::MapProto), mp);
    vm.species_getter(c);
    vm.method(c, &("groupBy", 2, |vm, a| {
        let groups = object::group_by(vm, a, true)?;
        let mut t = Table::default();
        for (k, items) in groups {
            let v = vm.new_array(items);
            t.set(&vm.heap.bigs, k, v.into());
        }
        let p = vm.intr(I::MapProto);
        Ok(vm.heap.new_obj(p, Kind::Map(Box::new(t))).into())
    }));
    vm.methods(
        mp,
        &[
            ("get", 1, |vm, a| get(vm, a, T::Map)),
            ("set", 2, |vm, a| set(vm, a, T::Map, true)),
            ("has", 1, |vm, a| has(vm, a, T::Map)),
            ("delete", 1, |vm, a| delete(vm, a, T::Map)),
            ("clear", 0, |vm, a| clear(vm, a, T::Map)),
            ("getOrInsert", 2, |vm, a| get_or_insert(vm, a, T::Map, false)),
            ("getOrInsertComputed", 2, |vm, a| get_or_insert(vm, a, T::Map, true)),
            ("forEach", 1, |vm, a| for_each(vm, a, T::Map)),
            ("keys", 0, |vm, a| iter(vm, a, T::Map, 0)),
            ("values", 0, |vm, a| iter(vm, a, T::Map, 1)),
        ],
    );
    let e = vm.method(mp, &("entries", 0, |vm, a| iter(vm, a, T::Map, 2)));
    vm.heap.add_prop(mp, atoms::sym_iterator, e.into(), WC);
    vm.quicken(mp, &[("get", |h, m, a| quick_get(h, m, a, T::Map)), ("has", |h, m, a| quick_has(h, m, a, T::Map))]);
    vm.getter(mp, "size", |vm, a| Ok(Value::int(table(vm, a, T::Map, "size")?.1.len() as i32)), None);
    vm.tag(mp, "Map");

    let sp = vm.proto(I::SetProto, I::ObjectProto);
    let c = vm.ctor("Set", 0, |vm, a| construct(vm, a, T::Set, I::SetProto), sp);
    vm.species_getter(c);
    vm.methods(
        sp,
        &[
            ("has", 1, |vm, a| has(vm, a, T::Set)),
            ("add", 1, |vm, a| set(vm, a, T::Set, false)),
            ("delete", 1, |vm, a| delete(vm, a, T::Set)),
            ("clear", 0, |vm, a| clear(vm, a, T::Set)),
            ("entries", 0, |vm, a| iter(vm, a, T::Set, 2)),
            ("forEach", 1, |vm, a| for_each(vm, a, T::Set)),
            ("union", 1, union),
            ("intersection", 1, intersection),
            ("difference", 1, difference),
            ("symmetricDifference", 1, symmetric_difference),
            ("isSubsetOf", 1, is_subset),
            ("isSupersetOf", 1, is_superset),
            ("isDisjointFrom", 1, is_disjoint),
        ],
    );
    let v = vm.method(sp, &("values", 0, |vm, a| iter(vm, a, T::Set, 1)));
    vm.heap.add_prop(sp, atoms::keys, v.into(), WC);
    vm.heap.add_prop(sp, atoms::sym_iterator, v.into(), WC);
    vm.quicken(sp, &[("has", |h, m, a| quick_has(h, m, a, T::Set))]);
    vm.getter(sp, "size", |vm, a| Ok(Value::int(table(vm, a, T::Set, "size")?.1.len() as i32)), None);
    vm.tag(sp, "Set");

    let p = vm.proto(I::WeakMapProto, I::ObjectProto);
    vm.ctor("WeakMap", 0, |vm, a| construct(vm, a, T::WeakMap, I::WeakMapProto), p);
    vm.methods(
        p,
        &[
            ("delete", 1, |vm, a| delete(vm, a, T::WeakMap)),
            ("get", 1, |vm, a| get(vm, a, T::WeakMap)),
            ("set", 2, |vm, a| set(vm, a, T::WeakMap, true)),
            ("has", 1, |vm, a| has(vm, a, T::WeakMap)),
            ("getOrInsert", 2, |vm, a| get_or_insert(vm, a, T::WeakMap, false)),
            ("getOrInsertComputed", 2, |vm, a| get_or_insert(vm, a, T::WeakMap, true)),
        ],
    );
    vm.quicken(p, &[("get", |h, m, a| quick_get(h, m, a, T::WeakMap)), ("has", |h, m, a| quick_has(h, m, a, T::WeakMap))]);
    vm.tag(p, "WeakMap");
    let p = vm.proto(I::WeakSetProto, I::ObjectProto);
    vm.ctor("WeakSet", 0, |vm, a| construct(vm, a, T::WeakSet, I::WeakSetProto), p);
    vm.methods(
        p,
        &[
            ("delete", 1, |vm, a| delete(vm, a, T::WeakSet)),
            ("has", 1, |vm, a| has(vm, a, T::WeakSet)),
            ("add", 1, |vm, a| set(vm, a, T::WeakSet, false)),
        ],
    );
    vm.quicken(p, &[("has", |h, m, a| quick_has(h, m, a, T::WeakSet))]);
    vm.tag(p, "WeakSet");

    let p = vm.proto(I::WeakRefProto, I::ObjectProto);
    vm.ctor(
        "WeakRef",
        1,
        |vm, a| {
            vm.need_new(&a, "WeakRef")?;
            let v = a.at(vm, 0);
            if !can_be_weak(vm, v) {
                return Err(vm.type_error("WeakRef: target must be an object"));
            }
            let p = vm.proto_from_ctor(a.new_target, I::WeakRefProto)?;
            vm.kept.insert(v, ());
            Ok(vm.heap.new_obj(p, Kind::WeakRef(v)).into())
        },
        p,
    );
    vm.method(p, &("deref", 0, |vm, a| match a.this.as_obj().map(|o| &vm.heap.objs[o.0].kind) {
        Some(Kind::WeakRef(v)) => {
            let v = *v;
            vm.kept.insert(v, ());
            Ok(v)
        }
        _ => Err(vm.incompatible("WeakRef.prototype.deref", a.this)),
    }));
    vm.tag(p, "WeakRef");

    let p = vm.proto(I::RegistryProto, I::ObjectProto);
    vm.ctor(
        "FinalizationRegistry",
        1,
        |vm, a| {
            vm.need_new(&a, "FinalizationRegistry")?;
            let f = a.at(vm, 0);
            if !vm.is_callable(f) {
                return Err(vm.type_error("FinalizationRegistry: cleanup must be callable"));
            }
            let p = vm.proto_from_ctor(a.new_target, I::RegistryProto)?;
            let r = Registry { callback: f, cells: Vec::new(), queued: false };
            Ok(vm.heap.new_obj(p, Kind::Registry(Box::new(r))).into())
        },
        p,
    );
    vm.methods(
        p,
        &[
            ("register", 2, |vm, a| {
                let (target, held, token) = (a.at(vm, 0), a.at(vm, 1), a.at(vm, 2));
                registry(vm, a, "register")?;
                if !can_be_weak(vm, target) {
                    return Err(vm.type_error("FinalizationRegistry.prototype.register: invalid target"));
                }
                if vm.same_value(target, held) {
                    return Err(vm.type_error(
                        "FinalizationRegistry.prototype.register: target and holdings must not be same",
                    ));
                }
                if !token.is_undefined() && !can_be_weak(vm, token) {
                    let t = vm.brief(token);
                    return Err(vm.type_error(&format!("Invalid unregisterToken ('{t}')")));
                }
                registry(vm, a, "register")?.cells.push(Cell { target, token, held, dead: false });
                Ok(Value::UNDEFINED)
            }),
            ("unregister", 1, |vm, a| {
                let token = a.at(vm, 0);
                registry(vm, a, "unregister")?;
                if !can_be_weak(vm, token) {
                    let t = vm.brief(token);
                    return Err(vm.type_error(&format!("Invalid unregisterToken ('{t}')")));
                }
                let r = registry(vm, a, "unregister")?;
                let n = r.cells.len();
                r.cells.retain(|c| c.token != token);
                let removed = r.cells.len() != n;
                Ok(removed.into())
            }),
        ],
    );
    vm.tag(p, "FinalizationRegistry");
    // The job that the collector adds after registered objects died.
    let f = vm.native(
        atoms::empty,
        1,
        |vm, a| {
            let Some(r) = a.at(vm, 0).as_obj() else { return Ok(Value::UNDEFINED) };
            loop {
                let Kind::Registry(d) = &mut vm.heap.objs[r.0].kind else { return Ok(Value::UNDEFINED) };
                let f = d.callback;
                let Some(i) = d.cells.iter().position(|c| c.dead) else {
                    d.queued = false;
                    return Ok(Value::UNDEFINED);
                };
                let held = d.cells.remove(i).held;
                vm.root(held);
                match vm.call(f, Value::UNDEFINED, &[held]) {
                    Err(e) if !e.0.is_empty() => vm.report_error(e.0),
                    r => {
                        r?;
                    }
                }
            }
        },
        0,
        false,
    );
    vm.set_intr(I::RegistryCleanup, f);
}

/// Objects and unregistered symbols can be weak keys.
fn can_be_weak(vm: &Vm, v: Value) -> bool {
    v.is_object()
        || v.as_sym().is_some_and(|s| !matches!(vm.heap.strs[s].data, StrData::Symbol { registered: true, .. }))
}
fn registry<'a>(vm: &'a mut Vm, a: Args, name: &str) -> JsResult<&'a mut Registry> {
    let ok = a.this.as_obj().filter(|o| matches!(vm.heap.objs[o.0].kind, Kind::Registry(_)));
    let Some(o) = ok else {
        return Err(vm.incompatible(&format!("FinalizationRegistry.prototype.{name}"), a.this));
    };
    match &mut vm.heap.objs[o.0].kind {
        Kind::Registry(r) => Ok(r),
        _ => unreachable!("rodzaj sprawdzony wyżej"),
    }
}
fn table_of(k: &Kind, what: T) -> Option<&Table> {
    match (k, what) {
        (Kind::Map(t), T::Map) | (Kind::Set(t), T::Set) => Some(t),
        (Kind::WeakMap(t), T::WeakMap) if !t.is_set => Some(t),
        (Kind::WeakMap(t), T::WeakSet) if t.is_set => Some(t),
        _ => None,
    }
}
fn table<'a>(vm: &'a mut Vm, a: Args, what: T, name: &str) -> JsResult<(ObjId, &'a Table)> {
    let Some(o) = a.this.as_obj().filter(|o| table_of(&vm.heap.objs[o.0].kind, what).is_some()) else {
        return Err(vm.incompatible(&format!("{}.prototype.{name}", what.name()), a.this));
    };
    match table_of(&vm.heap.objs[o.0].kind, what) {
        Some(t) => Ok((o, t)),
        None => unreachable!("rodzaj sprawdzony wyżej"),
    }
}
impl Vm {
    /// Changes the table of a collection and accounts for its memory.
    fn edit_table<R>(&mut self, o: ObjId, new: Option<(Value, Value)>, f: impl FnOnce(&mut Table, &crate::heap::Arena<crate::bigint::BigInt>) -> R) -> Option<R> {
        let known = if let Kind::WeakMap(_) = self.heap.objs[o.0].kind {
            self.heap.store_weak(o, new)
        } else {
            let (k, v) = new.unwrap_or((Value::UNDEFINED, Value::UNDEFINED));
            self.heap.stored(o, k);
            self.heap.stored(o, v)
        };
        let (Kind::Map(t) | Kind::Set(t) | Kind::WeakMap(t)) = &mut self.heap.objs.open(known).kind else { return None };
        let before = t.bytes();
        let r = f(t, &self.heap.bigs);
        let grown = t.bytes().saturating_sub(before);
        self.heap.charge(grown);
        Some(r)
    }
    pub(super) fn table_set(&mut self, o: ObjId, k: Value, v: Value) {
        let k = Table::normalize(&mut self.heap, k);
        self.edit_table(o, Some((k, v)), |t, h| t.set(h, k, v));
    }
}

fn construct(vm: &mut Vm, a: Args, what: T, proto: I) -> JsResult {
    vm.need_new(&a, what.name())?;
    let p = vm.proto_from_ctor(a.new_target, proto)?;
    let mut t = Box::<Table>::default();
    t.is_set = what == T::WeakSet;
    let kind = match what {
        T::Map => Kind::Map(t),
        T::Set => Kind::Set(t),
        _ => Kind::WeakMap(t),
    };
    let o = vm.heap.new_obj(p, kind);
    let src = a.at(vm, 0);
    if src.is_nullish() {
        return Ok(o.into());
    }
    let pairs = matches!(what, T::Map | T::WeakMap);
    let add = vm.get(o, if pairs { atoms::set } else { atoms::add })?;
    if !vm.is_callable(add) {
        let t = vm.brief(add);
        return Err(vm.type_error(&format!("'{t}' returned for property 'add' of object '#<{}>' is not a function", what.name())));
    }
    // The original method: we insert without calls.
    let plain: Option<NativeFn> = match &vm.heap.objs[add.as_obj().map_or(0, |o| o.0)].kind {
        Kind::Native(n) if !what.weak() => Some(n.f),
        _ => None,
    };
    let own = vm.realms[vm.realm].intr[proto as usize];
    let own = vm.get(own, if pairs { atoms::set } else { atoms::add })?;
    let direct = plain.is_some() && own == add;
    vm.for_each(src, |vm, e| {
        let (k, v) = if pairs { object::pair(vm, e)? } else { (e, Value::UNDEFINED) };
        if direct {
            vm.table_set(o, k, v);
        } else if pairs {
            vm.call(add, o.into(), &[k, v])?;
        } else {
            vm.call(add, o.into(), &[k])?;
        }
        Ok(())
    })?;
    Ok(o.into())
}
fn look_up(h: &mut Heap, this: Value, a: &[Value], what: T) -> Option<Option<Value>> {
    let (o, k) = (this.as_obj()?, *a.first()?);
    table_of(&h.objs[o.0].kind, what)?;
    let k = Table::normalize(h, k);
    Some(table_of(&h.objs[o.0].kind, what)?.get(&h.bigs, k))
}
fn quick_get(h: &mut Heap, this: Value, a: &[Value], what: T) -> Option<Value> {
    Some(look_up(h, this, a, what)?.unwrap_or(Value::UNDEFINED))
}
fn quick_has(h: &mut Heap, this: Value, a: &[Value], what: T) -> Option<Value> {
    Some(look_up(h, this, a, what)?.is_some().into())
}
fn get(vm: &mut Vm, a: Args, what: T) -> JsResult {
    let (o, _) = table(vm, a, what, "get")?;
    let k = a.at(vm, 0);
    let k = Table::normalize(&mut vm.heap, k);
    Ok(table_of(&vm.heap.objs[o.0].kind, what).and_then(|t| t.get(&vm.heap.bigs, k)).unwrap_or(Value::UNDEFINED))
}
fn has(vm: &mut Vm, a: Args, what: T) -> JsResult {
    let (o, _) = table(vm, a, what, "has")?;
    let k = a.at(vm, 0);
    Ok(contains(vm, o, k).into())
}
fn contains(vm: &mut Vm, o: ObjId, k: Value) -> bool {
    let k = Table::normalize(&mut vm.heap, k);
    match &vm.heap.objs[o.0].kind {
        Kind::Map(t) | Kind::Set(t) | Kind::WeakMap(t) => t.get(&vm.heap.bigs, k).is_some(),
        _ => false,
    }
}
fn weak_key(vm: &mut Vm, k: Value, what: T) -> JsResult<()> {
    if what.weak() && !can_be_weak(vm, k) {
        let t = vm.brief(k);
        let place = if what == T::WeakMap { "as weak map key" } else { "in weak set" };
        return Err(vm.type_error(&format!("Invalid value used {place}: {t}")));
    }
    Ok(())
}
fn set(vm: &mut Vm, a: Args, what: T, value: bool) -> JsResult {
    let (o, _) = table(vm, a, what, if value { "set" } else { "add" })?;
    let k = a.at(vm, 0);
    weak_key(vm, k, what)?;
    let v = if value { a.at(vm, 1) } else { Value::UNDEFINED };
    vm.table_set(o, k, v);
    Ok(a.this)
}
fn delete(vm: &mut Vm, a: Args, what: T) -> JsResult {
    let (o, _) = table(vm, a, what, "delete")?;
    let k = a.at(vm, 0);
    let k = Table::normalize(&mut vm.heap, k);
    Ok(vm.edit_table(o, None, |t, h| t.remove(h, k)).unwrap_or(false).into())
}
fn clear(vm: &mut Vm, a: Args, what: T) -> JsResult {
    let (o, _) = table(vm, a, what, "clear")?;
    vm.edit_table(o, None, |t, _| t.clear());
    Ok(Value::UNDEFINED)
}
fn get_or_insert(vm: &mut Vm, a: Args, what: T, computed: bool) -> JsResult {
    let (o, _) = table(vm, a, what, if computed { "getOrInsertComputed" } else { "getOrInsert" })?;
    let (k, mut v) = (a.at(vm, 0), a.at(vm, 1));
    weak_key(vm, k, what)?;
    if computed {
        vm.need_callable(v)?;
    }
    let k = Table::normalize(&mut vm.heap, k);
    vm.root(k);
    if let Some(old) = table_of(&vm.heap.objs[o.0].kind, what).and_then(|t| t.get(&vm.heap.bigs, k)) {
        return Ok(old);
    }
    if computed {
        v = vm.call(v, Value::UNDEFINED, &[k])?;
    }
    vm.table_set(o, k, v);
    Ok(v)
}
fn for_each(vm: &mut Vm, a: Args, what: T) -> JsResult {
    let (o, _) = table(vm, a, what, "forEach")?;
    let (f, this) = (a.at(vm, 0), a.at(vm, 1));
    vm.need_callable(f)?;
    let mut f = crate::interp::Callback::new(f, this);
    let mut seq = 0;
    while let Some((k, v, n)) = table_of(&vm.heap.objs[o.0].kind, what).and_then(|t| t.next(seq)) {
        seq = n;
        let v = if what == T::Set { k } else { v };
        let mark = vm.heap.temp.len();
        vm.call_back(&mut f, [v, k, o.into()])?;
        vm.heap.temp.truncate(mark);
        vm.tick()?;
    }
    Ok(Value::UNDEFINED)
}
fn iter(vm: &mut Vm, a: Args, what: T, kind: u8) -> JsResult {
    let (o, _) = table(vm, a, what, ["keys", "values", "entries"][kind as usize])?;
    let (p, s) = if what == T::Map {
        (I::MapIteratorProto, IterState::Map { map: o, seq: 0, kind })
    } else {
        (I::SetIteratorProto, IterState::Set { set: o, seq: 0, kind })
    };
    let p = vm.intr(p);
    Ok(vm.heap.new_obj(p, Kind::Iter(Box::new(s))).into())
}

// ----- operations on sets -----

/// Obiekt podobny do zbioru: rozmiar i metody `has` oraz `keys`.
struct SetLike {
    o: Value,
    size: f64,
    has: Value,
    keys: Value,
}
impl SetLike {
    fn has(&self, vm: &mut Vm, k: Value) -> JsResult<bool> {
        let r = vm.call(self.has, self.o, &[k])?;
        Ok(vm.truthy(r))
    }
    fn keys(&self, vm: &mut Vm) -> JsResult<Iter> {
        let it = vm.call(self.keys, self.o, &[])?;
        match it.as_obj() {
            Some(o) => vm.iter_direct(o),
            None => {
                let t = vm.brief(it);
                Err(vm.type_error(&format!("{t} is not an object")))
            }
        }
    }
}
fn sets(vm: &mut Vm, a: Args, name: &str) -> JsResult<(ObjId, SetLike)> {
    let (me, _) = table(vm, a, T::Set, name)?;
    let v = a.at(vm, 0);
    let Some(o) = v.as_obj() else {
        let t = vm.brief(v);
        return Err(vm.type_error(&format!("The \"other\" argument must be of type object, got {t}")));
    };
    let size = vm.get(o, atoms::size)?;
    let size = vm.to_number(size)?;
    if size.is_nan() {
        return Err(vm.type_error("The 'size' property must be a number"));
    }
    let size = size.trunc();
    if size < 0.0 {
        return Err(vm.range_error("The 'size' property must be non-negative"));
    }
    let has = vm.get(o, atoms::has)?;
    vm.need_callable(has)?;
    let keys = vm.get(o, atoms::keys)?;
    vm.need_callable(keys)?;
    Ok((me, SetLike { o: v, size, has, keys }))
}
fn size(vm: &Vm, o: ObjId) -> f64 {
    table_of(&vm.heap.objs[o.0].kind, T::Set).map_or(0.0, |t| t.len() as f64)
}
fn next_key(vm: &mut Vm, o: ObjId, seq: &mut u32) -> Option<Value> {
    let (k, _, n) = table_of(&vm.heap.objs[o.0].kind, T::Set)?.next(*seq)?;
    *seq = n;
    vm.root(k);
    Some(k)
}
fn new_set(vm: &mut Vm, copy: Option<ObjId>) -> ObjId {
    let mut t = Table::default();
    if let Some(from) = copy.and_then(|o| table_of(&vm.heap.objs[o.0].kind, T::Set)) {
        for (k, _) in from.entries() {
            t.set(&vm.heap.bigs, k, Value::UNDEFINED);
        }
    }
    vm.heap.charge(t.bytes());
    let p = vm.intr(I::SetProto);
    vm.heap.new_obj(p, Kind::Set(Box::new(t)))
}
fn remove(vm: &mut Vm, o: ObjId, k: Value) {
    let k = Table::normalize(&mut vm.heap, k);
    vm.edit_table(o, None, |t, h| t.remove(h, k));
}
fn union(vm: &mut Vm, a: Args) -> JsResult {
    let (me, other) = sets(vm, a, "union")?;
    let mut it = other.keys(vm)?;
    let out = new_set(vm, Some(me));
    while let Some(k) = vm.iter_next(&mut it)? {
        vm.table_set(out, k, Value::UNDEFINED);
        vm.tick()?;
    }
    Ok(out.into())
}
fn intersection(vm: &mut Vm, a: Args) -> JsResult {
    let (me, other) = sets(vm, a, "intersection")?;
    let out = new_set(vm, None);
    if size(vm, me) <= other.size {
        let mut seq = 0;
        while let Some(k) = next_key(vm, me, &mut seq) {
            if other.has(vm, k)? {
                vm.table_set(out, k, Value::UNDEFINED);
            }
            vm.tick()?;
        }
    } else {
        let mut it = other.keys(vm)?;
        while let Some(k) = vm.iter_next(&mut it)? {
            if contains(vm, me, k) {
                vm.table_set(out, k, Value::UNDEFINED);
            }
            vm.tick()?;
        }
    }
    Ok(out.into())
}
fn difference(vm: &mut Vm, a: Args) -> JsResult {
    let (me, other) = sets(vm, a, "difference")?;
    let out = new_set(vm, Some(me));
    if size(vm, me) <= other.size {
        let mut seq = 0;
        while let Some(k) = next_key(vm, me, &mut seq) {
            if other.has(vm, k)? {
                remove(vm, out, k);
            }
            vm.tick()?;
        }
    } else {
        let mut it = other.keys(vm)?;
        while let Some(k) = vm.iter_next(&mut it)? {
            remove(vm, out, k);
            vm.tick()?;
        }
    }
    Ok(out.into())
}
fn symmetric_difference(vm: &mut Vm, a: Args) -> JsResult {
    let (me, other) = sets(vm, a, "symmetricDifference")?;
    let mut it = other.keys(vm)?;
    let out = new_set(vm, Some(me));
    while let Some(k) = vm.iter_next(&mut it)? {
        // What counts is being in the original set, not in the result being built.
        if contains(vm, me, k) {
            remove(vm, out, k);
        } else {
            vm.table_set(out, k, Value::UNDEFINED);
        }
        vm.tick()?;
    }
    Ok(out.into())
}
fn is_subset(vm: &mut Vm, a: Args) -> JsResult {
    let (me, other) = sets(vm, a, "isSubsetOf")?;
    if size(vm, me) > other.size {
        return Ok(Value::FALSE);
    }
    let mut seq = 0;
    while let Some(k) = next_key(vm, me, &mut seq) {
        if !other.has(vm, k)? {
            return Ok(Value::FALSE);
        }
        vm.tick()?;
    }
    Ok(Value::TRUE)
}
fn is_superset(vm: &mut Vm, a: Args) -> JsResult {
    let (me, other) = sets(vm, a, "isSupersetOf")?;
    if size(vm, me) < other.size {
        return Ok(Value::FALSE);
    }
    let mut it = other.keys(vm)?;
    while let Some(k) = vm.iter_next(&mut it)? {
        if !contains(vm, me, k) {
            vm.iter_close(&it)?;
            return Ok(Value::FALSE);
        }
        vm.tick()?;
    }
    Ok(Value::TRUE)
}
fn is_disjoint(vm: &mut Vm, a: Args) -> JsResult {
    let (me, other) = sets(vm, a, "isDisjointFrom")?;
    if size(vm, me) <= other.size {
        let mut seq = 0;
        while let Some(k) = next_key(vm, me, &mut seq) {
            if other.has(vm, k)? {
                return Ok(Value::FALSE);
            }
            vm.tick()?;
        }
        return Ok(Value::TRUE);
    }
    let mut it = other.keys(vm)?;
    while let Some(k) = vm.iter_next(&mut it)? {
        if contains(vm, me, k) {
            vm.iter_close(&it)?;
            return Ok(Value::FALSE);
        }
        vm.tick()?;
    }
    Ok(Value::TRUE)
}
