//! `Object` i `Object.prototype`.

use super::*;
use crate::heap::{E, W, WEC};
use crate::props::Desc;

pub(crate) fn init(vm: &mut Vm) {
    let p = vm.intr(I::ObjectProto);
    let c = vm.ctor("Object", 1, construct, p);
    vm.methods(
        p,
        &[
            ("__defineGetter__", 2, |vm, a| define_half(vm, a, false)),
            ("__defineSetter__", 2, |vm, a| define_half(vm, a, true)),
            ("hasOwnProperty", 1, |vm, a| {
                let k = vm.to_key(a.at(vm, 0))?;
                let o = vm.to_object(a.this)?;
                Ok(vm.get_own(o, k)?.is_some().into())
            }),
            ("__lookupGetter__", 1, |vm, a| lookup_half(vm, a, false)),
            ("__lookupSetter__", 1, |vm, a| lookup_half(vm, a, true)),
            ("isPrototypeOf", 1, is_prototype_of),
            ("propertyIsEnumerable", 1, |vm, a| {
                let k = vm.to_key(a.at(vm, 0))?;
                let o = vm.to_object(a.this)?;
                Ok(vm.get_own(o, k)?.is_some_and(|p| p.flags & E != 0).into())
            }),
            ("valueOf", 0, |vm, a| Ok(vm.to_object(a.this)?.into())),
            ("toLocaleString", 0, |vm, a| {
                let f = vm.get_v(a.this, atoms::to_string)?;
                vm.call(f, a.this, &[])
            }),
        ],
    );
    vm.quicken(
        p,
        &[("hasOwnProperty", |h, this, a| {
            let (ob, k) = (&h.objs[this.as_obj()?.0], h.known_key(a.first()?.as_str()?)?);
            // An object may still make the names it lacks, the global one of a page does.
            (matches!(ob.kind, Kind::Ordinary) && h.find(ob.shape, k).is_some()).then_some(Value::TRUE)
        })],
    );
    let ts = vm.method(p, &("toString", 0, |vm, a| to_string(vm, a.this)));
    vm.set_intr(I::ObjectToString, ts);
    vm.getter(
        p,
        "__proto__",
        |vm, a| {
            let o = vm.to_object(a.this)?;
            Ok(vm.get_proto(o)?.map_or(Value::NULL, Value::obj))
        },
        Some(|vm, a| {
            let (t, p) = (a.this, a.at(vm, 0));
            if t.is_nullish() {
                return Err(vm.type_error("Object.prototype.__proto__ called on null or undefined"));
            }
            if let Some(o) = t.as_obj()
                && (p.is_object() || p.is_null())
                && !vm.set_proto_of(o, p.as_obj())?
            {
                return Err(vm.type_error("Cyclic __proto__ value"));
            }
            Ok(Value::UNDEFINED)
        }),
    );
    vm.methods(
        c,
        &[
            ("assign", 2, assign),
            ("getOwnPropertyDescriptor", 2, |vm, a| {
                let o = vm.to_object(a.at(vm, 0))?;
                let k = vm.to_key(a.at(vm, 1))?;
                Ok(match vm.get_own(o, k)? {
                    Some(p) => from_desc(vm, p.v, p.flags).into(),
                    None => Value::UNDEFINED,
                })
            }),
            ("getOwnPropertyDescriptors", 1, |vm, a| {
                let o = vm.to_object(a.at(vm, 0))?;
                let out = vm.new_object();
                // An ordinary object: the names stay, and every value gives way to its description.
                if vm.copy_whole(out, o) {
                    for i in 0..vm.heap.objs[out.0].slots.len() {
                        let v = vm.heap.objs[out.0].slots[i];
                        let d = from_desc(vm, v, WEC).into();
                        vm.heap.store(out, d).slots[i] = d;
                    }
                    return Ok(out.into());
                }
                for k in vm.own_keys(o)? {
                    if let Some(p) = vm.get_own(o, k)? {
                        let d = from_desc(vm, p.v, p.flags);
                        vm.create_data_or_throw(out, k, d.into())?;
                    }
                }
                Ok(out.into())
            }),
            ("getOwnPropertyNames", 1, |vm, a| own_names(vm, a, false)),
            ("getOwnPropertySymbols", 1, |vm, a| own_names(vm, a, true)),
            ("hasOwn", 2, |vm, a| {
                let o = vm.to_object(a.at(vm, 0))?;
                let k = vm.to_key(a.at(vm, 1))?;
                Ok(vm.get_own(o, k)?.is_some().into())
            }),
            ("is", 2, |vm, a| Ok(vm.same_value(a.at(vm, 0), a.at(vm, 1)).into())),
            ("preventExtensions", 1, |vm, a| {
                let v = a.at(vm, 0);
                if let Some(o) = v.as_obj()
                    && !vm.prevent_extensions(o)?
                {
                    return Err(vm.type_error("Cannot prevent extensions"));
                }
                Ok(v)
            }),
            ("seal", 1, |vm, a| integrity(vm, a, false)),
            ("create", 2, |vm, a| {
                let p = a.at(vm, 0);
                if !p.is_object() && !p.is_null() {
                    let t = vm.brief(p);
                    return Err(vm.type_error(&format!("Object prototype may only be an Object or null: {t}")));
                }
                let o = vm.heap.new_obj(p.as_obj().unwrap_or(ObjId::NONE), Kind::Ordinary);
                let d = a.at(vm, 1);
                if !d.is_undefined() {
                    define_all(vm, o, d)?;
                }
                Ok(o.into())
            }),
            ("defineProperties", 2, |vm, a| {
                let Some(o) = a.at(vm, 0).as_obj() else {
                    return Err(vm.type_error("Object.defineProperties called on non-object"));
                };
                define_all(vm, o, a.at(vm, 1))?;
                Ok(o.into())
            }),
            ("defineProperty", 3, |vm, a| {
                let Some(o) = a.at(vm, 0).as_obj() else {
                    return Err(vm.type_error("Object.defineProperty called on non-object"));
                };
                let k = vm.to_key(a.at(vm, 1))?;
                let d = to_desc(vm, a.at(vm, 2))?;
                vm.define_or_throw(o, k, &d)?;
                Ok(o.into())
            }),
            ("freeze", 1, |vm, a| integrity(vm, a, true)),
            ("getPrototypeOf", 1, |vm, a| {
                let o = vm.to_object(a.at(vm, 0))?;
                Ok(vm.get_proto(o)?.map_or(Value::NULL, Value::obj))
            }),
            ("setPrototypeOf", 2, |vm, a| {
                let (t, p) = (a.at(vm, 0), a.at(vm, 1));
                if t.is_nullish() {
                    return Err(vm.type_error("Object.setPrototypeOf called on null or undefined"));
                }
                if !p.is_object() && !p.is_null() {
                    let b = vm.brief(p);
                    return Err(vm.type_error(&format!("Object prototype may only be an Object or null: {b}")));
                }
                if let Some(o) = t.as_obj()
                    && !vm.set_proto_of(o, p.as_obj())?
                {
                    let b = vm.brief(t);
                    let ext = vm.is_extensible(o)?;
                    return Err(vm.type_error(&if ext {
                        "Cyclic __proto__ value".into()
                    } else {
                        format!("{b} is not extensible")
                    }));
                }
                Ok(t)
            }),
            ("isExtensible", 1, |vm, a| match a.at(vm, 0).as_obj() {
                Some(o) => Ok(vm.is_extensible(o)?.into()),
                None => Ok(Value::FALSE),
            }),
            ("isFrozen", 1, |vm, a| test_integrity(vm, a, true)),
            ("isSealed", 1, |vm, a| test_integrity(vm, a, false)),
            ("keys", 1, |vm, a| enumerable(vm, a, 0)),
            ("entries", 1, |vm, a| enumerable(vm, a, 2)),
            ("fromEntries", 1, |vm, a| {
                let out = vm.new_object();
                let src = a.at(vm, 0);
                if src.is_nullish() {
                    let t = vm.brief(src);
                    return Err(vm.type_error(&format!("{t} is not iterable")));
                }
                vm.for_each(src, |vm, e| {
                    let (k, v) = pair(vm, e)?;
                    let k = vm.to_key(k)?;
                    vm.create_data_or_throw(out, k, v)
                })?;
                Ok(out.into())
            }),
            ("values", 1, |vm, a| enumerable(vm, a, 1)),
            ("groupBy", 2, |vm, a| {
                let groups = group_by(vm, a, false)?;
                let out = vm.heap.new_obj(ObjId::NONE, Kind::Ordinary);
                for (k, items) in groups {
                    let k = vm.to_key(k)?;
                    let arr = vm.new_array(items);
                    vm.create_data_or_throw(out, k, arr.into())?;
                }
                Ok(out.into())
            }),
        ],
    );
}

fn construct(vm: &mut Vm, a: Args) -> JsResult {
    if a.is_new() && a.new_target != Value::obj(a.callee) {
        let p = vm.proto_from_ctor(a.new_target, I::ObjectProto)?;
        return Ok(vm.heap.new_obj(p, Kind::Ordinary).into());
    }
    let v = a.at(vm, 0);
    if v.is_nullish() { Ok(vm.new_object().into()) } else { Ok(vm.to_object(v)?.into()) }
}

/// Elements 0 and 1 of an entry `[key, value]`.
pub(crate) fn pair(vm: &mut Vm, e: Value) -> JsResult<(Value, Value)> {
    let Some(o) = e.as_obj() else {
        let t = vm.brief(e);
        return Err(vm.type_error(&format!("Iterator value {t} is not an entry object")));
    };
    Ok((vm.get(o, PropKey::index(0))?, vm.get(o, PropKey::index(1))?))
}

/// Grouping for `Object.groupBy` (property keys) and `Map.groupBy`.
pub(crate) fn group_by(vm: &mut Vm, a: Args, as_map: bool) -> JsResult<Vec<(Value, Vec<Value>)>> {
    let (items, f) = (a.at(vm, 0), a.at(vm, 1));
    if items.is_nullish() {
        let t = vm.brief(items);
        return Err(vm.type_error(&format!("{t} is not iterable")));
    }
    vm.need_callable(f)?;
    let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
    let mut index = Table::default();
    let mut i = 0.0;
    vm.for_each(items, |vm, v| {
        let mut k = vm.call(f, Value::UNDEFINED, &[v, Value::num(i)])?;
        if !as_map {
            let p = vm.to_key(k)?;
            k = vm.heap.key_value(p);
        }
        vm.root(k);
        i += 1.0;
        let nk = Table::normalize(&mut vm.heap, k);
        match index.get(&vm.heap.bigs, nk).and_then(|g| g.as_int()) {
            Some(g) => groups[g as usize].1.push(v),
            None => {
                index.set(&vm.heap.bigs, nk, Value::int(groups.len() as i32));
                groups.push((nk, vec![v]));
            }
        }
        Ok(())
    })?;
    Ok(groups)
}

pub(crate) fn to_string(vm: &mut Vm, t: Value) -> JsResult {
    if t.is_undefined() {
        return Ok(vm.string("[object Undefined]"));
    }
    if t.is_null() {
        return Ok(vm.string("[object Null]"));
    }
    let o = vm.to_object(t)?;
    let is_array = vm.is_array(o.into())?;
    let base = match &vm.heap.objs[o.0].kind {
        _ if is_array => "Array",
        Kind::Arguments(_) => "Arguments",
        Kind::Error(_) => "Error",
        Kind::Date(_) => "Date",
        Kind::RegExp(_) => "RegExp",
        Kind::Primitive(v) if v.is_bool() => "Boolean",
        Kind::Primitive(v) if v.is_number() => "Number",
        Kind::Primitive(v) if v.is_string() => "String",
        _ if vm.is_callable(o.into()) => "Function",
        _ => "Object",
    };
    let tag = vm.get(o, atoms::sym_to_string_tag)?;
    let tag = match tag.as_str() {
        Some(s) => vm.text(s),
        None => base.into(),
    };
    Ok(vm.string(format!("[object {tag}]")))
}

fn define_half(vm: &mut Vm, a: Args, setter: bool) -> JsResult {
    let o = vm.to_object(a.this)?;
    let f = a.at(vm, 1);
    vm.need_callable(f)?;
    let k = vm.to_key(a.at(vm, 0))?;
    let mut d = Desc { flags: E | C, mask: E | C, ..Desc::default() };
    *(if setter { &mut d.set } else { &mut d.get }) = Some(f);
    vm.define_or_throw(o, k, &d)?;
    Ok(Value::UNDEFINED)
}
fn lookup_half(vm: &mut Vm, a: Args, setter: bool) -> JsResult {
    let mut o = vm.to_object(a.this)?;
    let k = vm.to_key(a.at(vm, 0))?;
    loop {
        if let Some(p) = vm.get_own(o, k)? {
            return Ok(match p.v.as_accessor().map(|x| &vm.heap.objs[x.0].kind) {
                Some(Kind::Accessor(g, s)) => {
                    if setter {
                        *s
                    } else {
                        *g
                    }
                }
                _ => Value::UNDEFINED,
            });
        }
        match vm.get_proto(o)? {
            Some(p) => o = p,
            None => return Ok(Value::UNDEFINED),
        }
    }
}
fn is_prototype_of(vm: &mut Vm, a: Args) -> JsResult {
    let Some(mut v) = a.at(vm, 0).as_obj() else { return Ok(Value::FALSE) };
    let o = vm.to_object(a.this)?;
    while let Some(p) = vm.get_proto(v)? {
        if p == o {
            return Ok(Value::TRUE);
        }
        vm.tick()?;
        v = p;
    }
    Ok(Value::FALSE)
}

pub(crate) fn from_desc(vm: &mut Vm, v: Value, flags: u8) -> ObjId {
    let flag = |f: u8| Value::bool(flags & f != 0);
    let Some(Kind::Accessor(g, s)) = v.as_accessor().map(|a| &vm.heap.objs[a.0].kind) else {
        let shape = vm.realms[vm.realm].desc_shape;
        return vm.heap.new_obj_shaped(shape, Slots::from(&[v, flag(W), flag(E), flag(C)][..]), Kind::Ordinary);
    };
    let (g, s) = (*g, *s);
    let o = vm.new_object();
    vm.heap.add_prop(o, atoms::get, g, WEC);
    vm.heap.add_prop(o, atoms::set, s, WEC);
    vm.heap.add_prop(o, atoms::enumerable, flag(E), WEC);
    vm.heap.add_prop(o, atoms::configurable, flag(C), WEC);
    o
}
pub(crate) fn to_desc(vm: &mut Vm, v: Value) -> JsResult<Desc> {
    let Some(o) = v.as_obj() else {
        let t = vm.brief(v);
        return Err(vm.type_error(&format!("Property description must be an object: {t}")));
    };
    if let Some(d) = literal_desc(vm, o) {
        return Ok(d);
    }
    let mut d = Desc::default();
    let read = |vm: &mut Vm, k: PropKey| -> JsResult<Option<Value>> {
        if vm.has_property(o, k)? { vm.get(o, k).map(Some) } else { Ok(None) }
    };
    for (k, f) in [(atoms::enumerable, E), (atoms::configurable, C)] {
        if let Some(v) = read(vm, k)? {
            d.mask |= f;
            d.flags |= if vm.truthy(v) { f } else { 0 };
        }
    }
    d.value = read(vm, atoms::value)?;
    if let Some(v) = read(vm, atoms::writable)? {
        d.mask |= W;
        d.flags |= if vm.truthy(v) { W } else { 0 };
    }
    d.get = read(vm, atoms::get)?;
    if let Some(g) = d.get
        && !g.is_undefined()
        && !vm.is_callable(g)
    {
        let t = vm.brief(g);
        return Err(vm.type_error(&format!("Getter must be a function: {t}")));
    }
    d.set = read(vm, atoms::set)?;
    if let Some(s) = d.set
        && !s.is_undefined()
        && !vm.is_callable(s)
    {
        let t = vm.brief(s);
        return Err(vm.type_error(&format!("Setter must be a function: {t}")));
    }
    if (d.get.is_some() || d.set.is_some()) && (d.value.is_some() || d.mask & W != 0) {
        return Err(vm.type_error(
            "Invalid property descriptor. Cannot both specify accessors and a value or writable attribute",
        ));
    }
    Ok(d)
}
/// A descriptor written as an object literal, which is how nearly all of them come: its own fields are all there is.
fn literal_desc(vm: &mut Vm, o: ObjId) -> Option<Desc> {
    let proto = vm.intr(I::ObjectProto);
    if vm.heap.proto_of(o) != proto {
        return None;
    }
    if vm.no_descriptor != (proto, vm.heap.proto_epoch) {
        let keys = [atoms::enumerable, atoms::configurable, atoms::value, atoms::writable, atoms::get, atoms::set];
        let shape = vm.heap.objs[proto.0].shape;
        if keys.into_iter().any(|k| vm.heap.find(shape, k).is_some()) {
            return None;
        }
        vm.no_descriptor = (proto, vm.heap.proto_epoch);
    }
    let mut d = Desc::default();
    for (&(k, _), &v) in vm.heap.fields(o)?.iter().zip(&*vm.heap.objs[o.0].slots) {
        if v.is_accessor() {
            return None;
        }
        let flag = match k {
            atoms::value => {
                d.value = Some(v);
                continue;
            }
            // Anything wrong is left to the full reading, which knows the right error.
            atoms::get | atoms::set => {
                if !v.is_undefined() && !vm.is_callable(v) {
                    return None;
                }
                *(if k == atoms::get { &mut d.get } else { &mut d.set }) = Some(v);
                continue;
            }
            atoms::enumerable => E,
            atoms::configurable => C,
            atoms::writable => W,
            _ => continue,
        };
        d.mask |= flag;
        d.flags |= if vm.heap.truthy(v) { flag } else { 0 };
    }
    let mixed = (d.get.is_some() || d.set.is_some()) && (d.value.is_some() || d.mask & W != 0);
    (!mixed).then_some(d)
}
fn define_all(vm: &mut Vm, o: ObjId, props: Value) -> JsResult<()> {
    let p = vm.to_object(props)?;
    let mut list = Vec::new();
    for k in vm.own_keys(p)? {
        if let Some(x) = vm.get_own(p, k)?.filter(|x| x.flags & E != 0) {
            let known = matches!(vm.heap.objs[p.0].kind, Kind::Ordinary) && !x.v.is_accessor();
            let v = if known { x.v } else { vm.get(p, k)? };
            list.push((k, to_desc(vm, v)?));
        }
    }
    for (k, d) in list {
        vm.define_or_throw(o, k, &d)?;
    }
    Ok(())
}
fn assign(vm: &mut Vm, a: Args) -> JsResult {
    let to = vm.to_object(a.at(vm, 0))?;
    for i in 1..a.len() {
        let v = a.at(vm, i);
        if v.is_nullish() {
            continue;
        }
        let from = vm.to_object(v)?;
        if assign_plain(vm, to, from) {
            continue;
        }
        for k in vm.own_keys(from)? {
            if vm.get_own(from, k)?.is_some_and(|p| p.flags & E != 0) {
                let v = vm.get(from, k)?;
                vm.set(to, k, v)?;
            }
        }
    }
    Ok(to.into())
}
/// Copies the fields of an ordinary object when neither reading nor writing them can call a script.
fn assign_plain(vm: &mut Vm, to: ObjId, from: ObjId) -> bool {
    let slots = &vm.heap.objs[from.0].slots;
    if to == from || vm.heap.plain_fields(from).is_none() || slots.iter().any(|v| v.is_accessor()) {
        return false;
    }
    // Writing asks the prototypes, a copy as a whole doesn't: so none of them may know any of these names.
    let proto = vm.intr(I::ObjectProto);
    let shape = vm.heap.objs[proto.0].shape;
    if vm.heap.proto_of(to) == proto
        && vm.heap.fields(from).is_some_and(|f| f.iter().all(|p| vm.heap.find(shape, p.0).is_none()))
        && vm.copy_whole(to, from)
    {
        return true;
    }
    for i in 0..vm.heap.objs[from.0].slots.len() {
        let Some(&(key, _)) = vm.heap.fields(from).and_then(|f| f.get(i)) else { return false };
        let v = vm.heap.objs[from.0].slots[i];
        // What was written so far is written again by the ordinary way, with the same values.
        if !vm.heap.quick_set(to, key, v) {
            return false;
        }
    }
    true
}
fn own_names(vm: &mut Vm, a: Args, symbols: bool) -> JsResult {
    let o = vm.to_object(a.at(vm, 0))?;
    if symbols && vm.heap.plain_fields(o).is_some() {
        return Ok(vm.new_array(Vec::new()).into());
    }
    let keys = vm.own_keys(o)?;
    let mut out = Vec::new();
    for k in keys {
        if vm.heap.is_symbol_key(k) == symbols {
            out.push(vm.heap.key_value(k));
        }
    }
    Ok(vm.new_array(out).into())
}
/// Own enumerable text names: 0 keys, 1 values, 2 pairs.
fn enumerable(vm: &mut Vm, a: Args, what: u8) -> JsResult {
    let o = vm.to_object(a.at(vm, 0))?;
    let out = enumerable_of(vm, o, what)?;
    Ok(vm.new_array(out).into())
}
pub(crate) fn enumerable_of(vm: &mut Vm, o: ObjId, what: u8) -> JsResult<Vec<Value>> {
    if let Some(props) = vm.heap.plain_fields(o) {
        let slots = &vm.heap.objs[o.0].slots;
        let names = props.iter().map(|p| Value::str(p.0.str()));
        if what == 0 {
            return Ok(names.collect());
        }
        if !slots.iter().any(|v| v.is_accessor()) {
            if what == 1 {
                return Ok(slots.to_vec());
            }
            let pairs: Vec<_> = names.zip(slots.iter()).map(|(k, &v)| vec![k, v]).collect();
            return Ok(pairs.into_iter().map(|p| vm.new_array(p).into()).collect());
        }
    }
    let mut out = Vec::new();
    for k in vm.own_keys(o)? {
        if vm.heap.is_symbol_key(k) || vm.get_own(o, k)?.is_none_or(|p| p.flags & E == 0) {
            continue;
        }
        let name = if what == 1 { Value::UNDEFINED } else { vm.heap.key_value(k) };
        if what == 0 {
            out.push(name);
            continue;
        }
        let v = vm.get(o, k)?;
        out.push(if what == 1 { v } else { vm.new_array(vec![name, v]).into() });
    }
    Ok(out)
}
fn integrity(vm: &mut Vm, a: Args, freeze: bool) -> JsResult {
    let v = a.at(vm, 0);
    if let Some(o) = v.as_obj() {
        vm.freeze(o, freeze)?;
    }
    Ok(v)
}
impl Vm {
    /// Freezes an object or, with `freeze == false`, only seals it.
    pub fn freeze(&mut self, o: ObjId, freeze: bool) -> JsResult<()> {
        if freeze
            && let Kind::Typed(_) = self.heap.objs[o.0].kind
            && self.heap.typed_len(o).unwrap_or(0) > 0
        {
            return Err(self.type_error("Cannot freeze array buffer views with elements"));
        }
        if !self.prevent_extensions(o)? {
            return Err(self.type_error("Cannot prevent extensions"));
        }
        for k in self.own_keys(o)? {
            let mut d = Desc { mask: C, ..Desc::default() };
            if freeze {
                match self.get_own(o, k)? {
                    Some(p) if !p.v.is_accessor() => d.mask |= W,
                    Some(_) => {}
                    None => continue,
                }
            }
            self.define_or_throw(o, k, &d)?;
        }
        Ok(())
    }
}
fn test_integrity(vm: &mut Vm, a: Args, frozen: bool) -> JsResult {
    let Some(o) = a.at(vm, 0).as_obj() else { return Ok(Value::TRUE) };
    if vm.is_extensible(o)? {
        return Ok(Value::FALSE);
    }
    for k in vm.own_keys(o)? {
        if let Some(p) = vm.get_own(o, k)?
            && (p.flags & C != 0 || frozen && !p.v.is_accessor() && p.flags & W != 0)
        {
            return Ok(Value::FALSE);
        }
    }
    Ok(Value::TRUE)
}
