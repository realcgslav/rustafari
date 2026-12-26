//! `Proxy` i `Reflect`.

use super::*;
use crate::heap::{E, W};
use crate::props::{Desc, Loc, Own};

pub(crate) fn init(vm: &mut Vm) {
    let k = vm.heap.key("Proxy");
    let c = vm.native(
        k,
        2,
        |vm, a| {
            vm.need_new(&a, "Proxy")?;
            Ok(create(vm, a)?.into())
        },
        0,
        true,
    );
    let g = vm.global();
    vm.heap.add_prop(g, k, c.into(), WC);
    vm.method(c, &("revocable", 2, |vm, a| {
        let p = create(vm, a)?;
        let f = vm.native_with(|vm, a| {
            let p = vm.captured(a.callee, 0);
            vm.set_captured(a.callee, 0, Value::NULL);
            if let Some(p) = p.as_obj()
                && let Kind::Proxy(d) = &mut vm.heap.objs[p.0].kind
            {
                d.handler = ObjId::NONE;
            }
            Ok(Value::UNDEFINED)
        }, atoms::empty, 0, vec![p.into()]);
        Ok(vm.object_with(&[(atoms::proxy, p.into()), (atoms::revoke, f.into())]).into())
    }));

    let r = vm.namespace_obj("Reflect");
    vm.methods(
        r,
        &[
            ("defineProperty", 3, |vm, a| {
                let o = target(vm, a, "defineProperty")?;
                let k = vm.to_key(a.at(vm, 1))?;
                let d = object::to_desc(vm, a.at(vm, 2))?;
                Ok(vm.define(o, k, &d)?.into())
            }),
            ("deleteProperty", 2, |vm, a| {
                let o = target(vm, a, "deleteProperty")?;
                let k = vm.to_key(a.at(vm, 1))?;
                Ok(vm.delete(o, k)?.into())
            }),
            ("apply", 3, |vm, a| {
                let f = a.at(vm, 0);
                vm.need_callable(f)?;
                let args = function::args_from(vm, a.at(vm, 2))?;
                vm.call(f, a.at(vm, 1), &args)
            }),
            ("construct", 2, |vm, a| {
                let f = a.at(vm, 0);
                let nt = if a.len() > 2 { a.at(vm, 2) } else { f };
                for x in [f, nt] {
                    if !vm.is_constructor(x) {
                        let t = vm.brief(x);
                        return Err(vm.type_error(&format!("{t} is not a constructor")));
                    }
                }
                let args = function::args_from(vm, a.at(vm, 1))?;
                match (f.as_obj(), nt.as_obj()) {
                    (Some(f), Some(nt)) => Ok(vm.construct(f, &args, nt)?.into()),
                    _ => Ok(Value::UNDEFINED),
                }
            }),
            ("get", 2, |vm, a| {
                let o = target(vm, a, "get")?;
                let k = vm.to_key(a.at(vm, 1))?;
                let recv = if a.len() > 2 { a.at(vm, 2) } else { o.into() };
                vm.get_from(o, k, recv)
            }),
            ("getOwnPropertyDescriptor", 2, |vm, a| {
                let o = target(vm, a, "getOwnPropertyDescriptor")?;
                let k = vm.to_key(a.at(vm, 1))?;
                Ok(match vm.get_own(o, k)? {
                    Some(p) => object::from_desc(vm, p.v, p.flags).into(),
                    None => Value::UNDEFINED,
                })
            }),
            ("getPrototypeOf", 1, |vm, a| {
                let o = target(vm, a, "getPrototypeOf")?;
                Ok(vm.get_proto(o)?.map_or(Value::NULL, Value::obj))
            }),
            ("has", 2, |vm, a| {
                let o = target(vm, a, "has")?;
                let k = vm.to_key(a.at(vm, 1))?;
                Ok(vm.has_property(o, k)?.into())
            }),
            ("isExtensible", 1, |vm, a| {
                let o = target(vm, a, "isExtensible")?;
                Ok(vm.is_extensible(o)?.into())
            }),
            ("ownKeys", 1, |vm, a| {
                let o = target(vm, a, "ownKeys")?;
                let keys = vm.own_keys(o)?;
                let v = keys.into_iter().map(|k| vm.heap.key_value(k)).collect();
                Ok(vm.new_array(v).into())
            }),
            ("preventExtensions", 1, |vm, a| {
                let o = target(vm, a, "preventExtensions")?;
                Ok(vm.prevent_extensions(o)?.into())
            }),
            ("set", 3, |vm, a| {
                let o = target(vm, a, "set")?;
                let k = vm.to_key(a.at(vm, 1))?;
                let recv = if a.len() > 3 { a.at(vm, 3) } else { o.into() };
                Ok(vm.set_on(o, k, a.at(vm, 2), recv)?.into())
            }),
            ("setPrototypeOf", 2, |vm, a| {
                let o = target(vm, a, "setPrototypeOf")?;
                let p = a.at(vm, 1);
                if !p.is_object() && !p.is_null() {
                    return Err(vm.type_error("Object prototype may only be an Object or null"));
                }
                Ok(vm.set_proto_of(o, p.as_obj())?.into())
            }),
        ],
    );
}
fn target(vm: &mut Vm, a: Args, name: &str) -> JsResult<ObjId> {
    match a.at(vm, 0).as_obj() {
        Some(o) => Ok(o),
        None => Err(vm.type_error(&format!("Reflect.{name} called on non-object"))),
    }
}
fn create(vm: &mut Vm, a: Args) -> JsResult<ObjId> {
    let (Some(target), Some(handler)) = (a.at(vm, 0).as_obj(), a.at(vm, 1).as_obj()) else {
        return Err(vm.type_error("Cannot create proxy with a non-object as target or handler"));
    };
    let (callable, ctor) = (vm.is_callable(target.into()), vm.is_constructor(target.into()));
    let p = ProxyData { target, handler, callable, ctor };
    let o = vm.heap.new_obj(ObjId::NONE, Kind::Proxy(Box::new(p)));
    // Własna klasa, żeby pamięci podręczne nigdy nie trafiły na pośrednika.
    vm.heap.make_dict(o);
    Ok(o)
}

/// Cel, obiekt obsługi i pułapka, jeśli jest.
type Trap = (ObjId, ObjId, Option<Value>);

impl Vm {
    fn trap(&mut self, o: ObjId, key: PropKey) -> JsResult<Trap> {
        self.guard()?;
        self.tick()?;
        let (target, handler) = match &self.heap.objs[o.0].kind {
            Kind::Proxy(p) => (p.target, p.handler),
            _ => (o, ObjId::NONE),
        };
        if handler.is_none() {
            let n = self.key_text(key);
            return Err(self.type_error(&format!("Cannot perform '{n}' on a proxy that has been revoked")));
        }
        self.root(target.into());
        self.root(handler.into());
        let f = self.get_method(handler, key)?;
        Ok((target, handler, f))
    }
    fn trap_error(&mut self, trap: &str, key: PropKey, why: &str) -> Throw {
        let k = self.key_text(key);
        self.type_error(&format!("'{trap}' on proxy: trap {why} for property '{k}'"))
    }
    pub(crate) fn proxy_call(&mut self, o: ObjId, this: Value, args: Vec<Value>, nt: Value) -> JsResult {
        let ctor = !nt.is_undefined();
        let (t, h, f) = self.trap(o, if ctor { atoms::construct } else { atoms::apply })?;
        let Some(f) = f else {
            return match nt.as_obj() {
                Some(nt) => Ok(self.construct(t, &args, nt)?.into()),
                None => self.call(t.into(), this, &args),
            };
        };
        let list = self.new_array(args);
        if !ctor {
            return self.call(f, h.into(), &[t.into(), this, list.into()]);
        }
        let r = self.call(f, h.into(), &[t.into(), list.into(), nt])?;
        if !r.is_object() {
            return Err(self.type_error("proxy [[Construct]] must return an object"));
        }
        Ok(r)
    }
    pub(crate) fn proxy_get_proto(&mut self, o: ObjId) -> JsResult<Option<ObjId>> {
        let (t, h, f) = self.trap(o, atoms::get_prototype_of)?;
        let Some(f) = f else { return self.get_proto(t) };
        let r = self.call(f, h.into(), &[t.into()])?;
        if !r.is_object() && !r.is_null() {
            return Err(self.type_error("'getPrototypeOf' on proxy: trap returned neither object nor null"));
        }
        if !self.is_extensible(t)? && self.get_proto(t)? != r.as_obj() {
            return Err(self.type_error(
                "'getPrototypeOf' on proxy: proxy target is non-extensible but the trap did not return its actual prototype",
            ));
        }
        Ok(r.as_obj())
    }
    pub(crate) fn proxy_set_proto(&mut self, o: ObjId, p: Option<ObjId>) -> JsResult<bool> {
        let (t, h, f) = self.trap(o, atoms::set_prototype_of)?;
        let Some(f) = f else { return self.set_proto_of(t, p) };
        let r = self.call(f, h.into(), &[t.into(), p.map_or(Value::NULL, Value::obj)])?;
        if !self.truthy(r) {
            return Ok(false);
        }
        if !self.is_extensible(t)? && self.get_proto(t)? != p {
            return Err(self.type_error(
                "'setPrototypeOf' on proxy: trap returned truish for setting a new prototype on the non-extensible proxy target",
            ));
        }
        Ok(true)
    }
    pub(crate) fn proxy_is_extensible(&mut self, o: ObjId) -> JsResult<bool> {
        let (t, h, f) = self.trap(o, atoms::is_extensible)?;
        let Some(f) = f else { return self.is_extensible(t) };
        let r = self.call(f, h.into(), &[t.into()])?;
        let r = self.truthy(r);
        if r != self.is_extensible(t)? {
            return Err(self.type_error("'isExtensible' on proxy: trap result does not reflect extensibility of proxy target"));
        }
        Ok(r)
    }
    pub(crate) fn proxy_prevent_extensions(&mut self, o: ObjId) -> JsResult<bool> {
        let (t, h, f) = self.trap(o, atoms::prevent_extensions)?;
        let Some(f) = f else { return self.prevent_extensions(t) };
        let r = self.call(f, h.into(), &[t.into()])?;
        let r = self.truthy(r);
        if r && self.is_extensible(t)? {
            return Err(self.type_error("'preventExtensions' on proxy: trap returned truish but the proxy target is extensible"));
        }
        Ok(r)
    }
    pub(crate) fn proxy_get_own(&mut self, o: ObjId, key: PropKey) -> JsResult<Option<Own>> {
        let (t, h, f) = self.trap(o, atoms::get_own_property_descriptor)?;
        let Some(f) = f else { return self.get_own(t, key) };
        let k = self.heap.key_value(key);
        let r = self.call(f, h.into(), &[t.into(), k])?;
        const NAME: &str = "getOwnPropertyDescriptor";
        let cur = self.get_own(t, key)?;
        if r.is_undefined() {
            if let Some(c) = cur {
                if c.flags & C == 0 {
                    return Err(self.trap_error(NAME, key, "returned undefined for a non-configurable property"));
                }
                if !self.is_extensible(t)? {
                    return Err(self.trap_error(NAME, key, "returned undefined for a non-extensible proxy target"));
                }
            }
            return Ok(None);
        }
        if !r.is_object() {
            return Err(self.trap_error(NAME, key, "returned neither object nor undefined"));
        }
        let ext = self.is_extensible(t)?;
        let d = object::to_desc(self, r)?;
        // Brakujące pola opisu przyjmują wartości domyślne.
        let acc = d.get.is_some() || d.set.is_some();
        let full = Desc {
            value: if acc { None } else { Some(d.value.unwrap_or(Value::UNDEFINED)) },
            get: if acc { Some(d.get.unwrap_or(Value::UNDEFINED)) } else { None },
            set: if acc { Some(d.set.unwrap_or(Value::UNDEFINED)) } else { None },
            flags: d.flags & d.mask,
            mask: E | C | if acc { 0 } else { W },
        };
        if !self.compatible(ext, &full, cur) {
            return Err(self.trap_error(NAME, key, "returned descriptor that is incompatible with the existing property in the proxy target"));
        }
        if full.flags & C == 0 {
            let bad = match cur {
                None => true,
                Some(c) => c.flags & C != 0 || !acc && full.flags & W == 0 && c.flags & W != 0,
            };
            if bad {
                return Err(self.trap_error(NAME, key, "reported non-configurability for a property which is either non-existent or configurable in the proxy target"));
            }
        }
        let (v, flags) = match (full.get, full.set) {
            (Some(g), Some(s)) => (Value::accessor(self.heap.new_obj(ObjId::NONE, Kind::Accessor(g, s))), full.flags | ACC),
            _ => (full.value.unwrap_or(Value::UNDEFINED), full.flags),
        };
        Ok(Some(Own { v, flags, loc: Loc::Virtual }))
    }
    /// Czy opis `d` mógłby opisywać istniejącą właściwość `cur`.
    fn compatible(&mut self, ext: bool, d: &Desc, cur: Option<Own>) -> bool {
        let Some(c) = cur else { return ext };
        if c.flags & C != 0 {
            return true;
        }
        if d.mask & C & d.flags != 0 || d.mask & E != 0 && (d.flags ^ c.flags) & E != 0 {
            return false;
        }
        let acc = d.get.is_some() || d.set.is_some();
        let data = d.value.is_some() || d.mask & W != 0;
        if !acc && !data {
            return true;
        }
        if acc != c.v.is_accessor() {
            return false;
        }
        if let Some(Kind::Accessor(g, s)) = c.v.as_accessor().map(|x| &self.heap.objs[x.0].kind) {
            return d.get.is_none_or(|x| x == *g) && d.set.is_none_or(|x| x == *s);
        }
        if c.flags & W != 0 {
            return true;
        }
        d.mask & W & d.flags == 0 && d.value.is_none_or(|v| self.same_value(v, c.v))
    }
    pub(crate) fn proxy_define(&mut self, o: ObjId, key: PropKey, d: &Desc) -> JsResult<bool> {
        let (t, h, f) = self.trap(o, atoms::define_property)?;
        let Some(f) = f else { return self.define(t, key, d) };
        let k = self.heap.key_value(key);
        let desc = self.new_object();
        let flag = |b: u8| Value::bool(d.flags & b != 0);
        for (name, v) in [
            (atoms::value, d.value),
            (atoms::writable, (d.mask & W != 0).then(|| flag(W))),
            (atoms::get, d.get),
            (atoms::set, d.set),
            (atoms::enumerable, (d.mask & E != 0).then(|| flag(E))),
            (atoms::configurable, (d.mask & C != 0).then(|| flag(C))),
        ] {
            if let Some(v) = v {
                self.heap.add_prop(desc, name, v, crate::heap::WEC);
            }
        }
        let r = self.call(f, h.into(), &[t.into(), k, desc.into()])?;
        if !self.truthy(r) {
            return Ok(false);
        }
        const NAME: &str = "defineProperty";
        let cur = self.get_own(t, key)?;
        let ext = self.is_extensible(t)?;
        let fixed = d.mask & C != 0 && d.flags & C == 0;
        let ok = match cur {
            None => ext && !fixed,
            Some(c) => {
                self.compatible(ext, d, cur)
                    && !(fixed && c.flags & C != 0)
                    && !(!c.v.is_accessor()
                        && c.flags & (C | W) == W
                        && d.mask & W != 0
                        && d.flags & W == 0)
            }
        };
        if !ok {
            return Err(self.trap_error(NAME, key, "returned truish for an incompatible property"));
        }
        Ok(true)
    }
    pub(crate) fn proxy_has(&mut self, o: ObjId, key: PropKey) -> JsResult<bool> {
        let (t, h, f) = self.trap(o, atoms::has)?;
        let Some(f) = f else { return self.has_property(t, key) };
        let k = self.heap.key_value(key);
        let r = self.call(f, h.into(), &[t.into(), k])?;
        let r = self.truthy(r);
        if !r && let Some(c) = self.get_own(t, key)? {
            if c.flags & C == 0 {
                return Err(self.trap_error("has", key, "returned falsish for a non-configurable property"));
            }
            if !self.is_extensible(t)? {
                return Err(self.trap_error("has", key, "returned falsish but the proxy target is not extensible"));
            }
        }
        Ok(r)
    }
    pub(crate) fn proxy_get(&mut self, o: ObjId, key: PropKey, recv: Value) -> JsResult {
        let (t, h, f) = self.trap(o, atoms::get)?;
        let Some(f) = f else { return self.get_from(t, key, recv) };
        let k = self.heap.key_value(key);
        let r = self.call(f, h.into(), &[t.into(), k, recv])?;
        if let Some(c) = self.get_own(t, key)?
            && c.flags & C == 0
        {
            let bad = match c.v.as_accessor().map(|x| &self.heap.objs[x.0].kind) {
                Some(Kind::Accessor(g, _)) => g.is_undefined() && !r.is_undefined(),
                _ => c.flags & W == 0 && !self.same_value(r, c.v),
            };
            if bad {
                return Err(self.trap_error("get", key, "returned a value different from the read-only, non-configurable one"));
            }
        }
        Ok(r)
    }
    pub(crate) fn proxy_set(&mut self, o: ObjId, key: PropKey, v: Value, recv: Value) -> JsResult<bool> {
        let (t, h, f) = self.trap(o, atoms::set)?;
        let Some(f) = f else { return self.set_on(t, key, v, recv) };
        let k = self.heap.key_value(key);
        let r = self.call(f, h.into(), &[t.into(), k, v, recv])?;
        if !self.truthy(r) {
            return Ok(false);
        }
        if let Some(c) = self.get_own(t, key)?
            && c.flags & C == 0
        {
            let bad = match c.v.as_accessor().map(|x| &self.heap.objs[x.0].kind) {
                Some(Kind::Accessor(_, s)) => s.is_undefined(),
                _ => c.flags & W == 0 && !self.same_value(v, c.v),
            };
            if bad {
                return Err(self.trap_error("set", key, "returned truish for a read-only, non-configurable property"));
            }
        }
        Ok(true)
    }
    pub(crate) fn proxy_delete(&mut self, o: ObjId, key: PropKey) -> JsResult<bool> {
        let (t, h, f) = self.trap(o, atoms::delete_property)?;
        let Some(f) = f else { return self.delete(t, key) };
        let k = self.heap.key_value(key);
        let r = self.call(f, h.into(), &[t.into(), k])?;
        if !self.truthy(r) {
            return Ok(false);
        }
        if let Some(c) = self.get_own(t, key)? {
            if c.flags & C == 0 {
                return Err(self.trap_error("deleteProperty", key, "returned truish for a non-configurable property"));
            }
            if !self.is_extensible(t)? {
                return Err(self.trap_error("deleteProperty", key, "returned truish but the proxy target is non-extensible"));
            }
        }
        Ok(true)
    }
    pub(crate) fn proxy_own_keys(&mut self, o: ObjId) -> JsResult<Vec<PropKey>> {
        let (t, h, f) = self.trap(o, atoms::own_keys)?;
        let Some(f) = f else { return self.own_keys(t) };
        let r = self.call(f, h.into(), &[t.into()])?;
        let Some(list) = r.as_obj() else {
            return Err(self.type_error("CreateListFromArrayLike called on non-object"));
        };
        let n = self.length_of(list)?;
        let mut out = Vec::new();
        let mut seen: crate::heap::FxMap<PropKey, ()> = Default::default();
        let mut i = 0.0;
        while i < n {
            let k = self.num_key(i);
            let v = self.get(list, k)?;
            if !v.is_string() && !v.is_symbol() {
                let s = self.brief(v);
                return Err(self.type_error(&format!("{s} is not a valid property name")));
            }
            let k = self.to_key(v)?;
            if seen.insert(k, ()).is_some() {
                return Err(self.type_error("'ownKeys' on proxy: trap returned duplicate entries"));
            }
            out.push(k);
            i += 1.0;
            self.tick()?;
        }
        let ext = self.is_extensible(t)?;
        let mut missing = false;
        let keys = self.own_keys(t)?;
        for &k in &keys {
            let fixed = self.get_own(t, k)?.is_some_and(|p| p.flags & C == 0);
            missing |= (fixed || !ext) && !seen.contains_key(&k);
        }
        if missing || !ext && keys.len() != out.len() {
            return Err(self.type_error("'ownKeys' on proxy: trap result did not include all required keys of the target"));
        }
        Ok(out)
    }
}
