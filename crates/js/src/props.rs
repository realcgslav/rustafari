//! Properties of objects: reading, writing, defining, deleting and listing, together with the behaviour of special
//! kinds of objects.

use crate::atoms;
use crate::builtins::I;
use crate::code::ErrKind;
use crate::heap::{ACC, C, E, NONE, W, WC, WEC, parse_index};
use crate::interp::{Vm, is_ctor_kind, is_fn_prop};
use crate::object::*;
use crate::value::{ObjId, PropKey, Value};

/// A description of a change of a property, like the argument of `Object.defineProperty`.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Desc {
    pub value: Option<Value>,
    pub get: Option<Value>,
    pub set: Option<Value>,
    /// Values of the attributes and a mask of those that were given.
    pub flags: u8,
    pub mask: u8,
}
impl Desc {
    pub fn data(v: Value, flags: u8) -> Desc {
        Desc { value: Some(v), flags, mask: WEC, ..Desc::default() }
    }
    fn is_accessor(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }
    fn is_data(&self) -> bool {
        self.value.is_some() || self.mask & W != 0
    }
}

/// Where the found property lies.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Loc {
    Slot(u32),
    Elem(u32),
    /// A computed value (length of an array, a character of a string, an element of a typed array).
    Virtual,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Own {
    /// With `flags & ACC` the number of the object with the pair of functions.
    pub v: Value,
    pub flags: u8,
    pub loc: Loc,
}

/// Up to this length `new Array(n)` is dense.
pub(crate) const DENSE_MAX: usize = 1 << 25;
/// The greatest hole that writing beyond the end can leave in a dense array.
const MAX_GAP: usize = 1024;

impl Vm {
    /// Objects that have to be asked about properties separately.
    #[inline]
    pub(crate) fn is_exotic(&self, o: ObjId) -> bool {
        match &self.heap.objs[o.0].kind {
            Kind::Proxy(_) | Kind::ModuleNs(_) => true,
            Kind::Host(h) => h.class.exotic(),
            _ => false,
        }
    }
    /// Runs `f` in the realm where the host object comes from.
    fn at_home<T>(&mut self, o: ObjId, f: impl FnOnce(&mut Vm) -> T) -> T {
        let old = self.realm;
        self.realm = self.home_realm(o).unwrap_or(old);
        let out = f(self);
        self.realm = old;
        out
    }
    pub(crate) fn root(&mut self, v: Value) {
        self.heap.temp.push(v);
    }

    /// An own property of an ordinary object, array, string or function.
    pub(crate) fn own(&mut self, o: ObjId, key: PropKey) -> Option<Own> {
        let ob = &self.heap.objs[o.0];
        if let Some(i) = key.as_index() {
            let elem = match &ob.kind {
                Kind::Array(a) => a.get(i as usize).copied(),
                Kind::Arguments(a) => match a.elems.get(i as usize) {
                    Some(v) if !v.is_empty() => {
                        let i = i as usize;
                        return Some(Own { v: self.heap.arg_value(a, i), flags: a.attr(i), loc: Loc::Elem(i as u32) });
                    }
                    _ => None,
                },
                Kind::Primitive(v) => {
                    if let Some(s) = v.as_str()
                        && (i as usize) < self.heap.str_len(s)
                    {
                        let c = self.heap.flat(s).at(i as usize);
                        let v = Value::str(self.heap.char_str(c));
                        return Some(Own { v, flags: E, loc: Loc::Virtual });
                    }
                    None
                }
                Kind::Typed(_) => {
                    let v = self.typed_get(o, i as usize)?;
                    return Some(Own { v, flags: WEC, loc: Loc::Virtual });
                }
                _ => None,
            };
            if let Some(v) = elem
                && !v.is_empty()
            {
                return Some(Own { v, flags: WEC, loc: Loc::Elem(i) });
            }
        } else if is_fn_prop(key) || matches!(ob.kind, Kind::Typed(_)) {
            if ob.flags & Obj::LAZY != 0 {
                self.materialize(o);
            } else {
                let ro = if ob.flags & Obj::LEN_RO != 0 { 0 } else { W };
                let len = match &ob.kind {
                    Kind::Array(a) if key == atoms::length => Some((a.len() as f64, ro)),
                    Kind::SlowArray(n) if key == atoms::length => Some((*n as f64, ro)),
                    Kind::Primitive(v) if key == atoms::length => {
                        v.as_str().map(|s| (self.heap.str_len(s) as f64, 0))
                    }
                    Kind::Typed(_) if self.canonical_number(key).is_some() => return None,
                    _ => None,
                };
                if let Some((n, flags)) = len {
                    return Some(Own { v: Value::num(n), flags, loc: Loc::Virtual });
                }
            }
        }
        let ob = &self.heap.objs[o.0];
        let (slot, flags) = self.heap.find(ob.shape, key)?;
        Some(Own { v: ob.slots[slot as usize], flags, loc: Loc::Slot(slot) })
    }
    /// A text key that a typed array treats as a number (such as `-0`, `1.5`).
    pub(crate) fn canonical_number(&self, key: PropKey) -> Option<f64> {
        let s = self.heap.peek(crate::value::StrId(key.as_atom()?));
        if s.is_empty() || self.heap.is_symbol_key(key) {
            return None;
        }
        let c = s.at(0);
        if !(48..58).contains(&c) && c != b'-' as u16 && c != b'I' as u16 && c != b'N' as u16 {
            return None;
        }
        if s.eq_ascii("-0") {
            return Some(-0.0);
        }
        let f = crate::number::from_str(s);
        crate::number::to_js(f).view().eq(s).then_some(f)
    }

    /// An own property of any object ([[GetOwnProperty]]).
    pub(crate) fn get_own(&mut self, o: ObjId, key: PropKey) -> JsResult<Option<Own>> {
        match &self.heap.objs[o.0].kind {
            Kind::Proxy(_) => return self.proxy_get_own(o, key),
            Kind::ModuleNs(m) if !self.heap.is_symbol_key(key) => {
                let m = *m;
                return Ok(self.ns_get(m, key)?.map(|v| Own { v, flags: W | E, loc: Loc::Virtual }));
            }
            Kind::Host(h) if h.class.exotic() => {
                let class = h.class.clone();
                if let Some(p) = self.own(o, key) {
                    return Ok(Some(p));
                }
                let visible = key.as_index().is_some() || class.overrides() || {
                    match self.heap.proto_of(o).some() {
                        Some(p) => !self.has_property(p, key)?,
                        None => true,
                    }
                };
                if visible && let Some(v) = self.at_home(o, |vm| class.get(vm, o, key))? {
                    self.root(v);
                    let e = if key.as_index().is_some() || class.names_enumerable() { E } else { 0 };
                    let w = if class.writable() { W } else { 0 };
                    return Ok(Some(Own { v, flags: C | e | w, loc: Loc::Virtual }));
                }
                return Ok(None);
            }
            _ => {}
        }
        let found = self.own(o, key);
        // The window of a page creates its properties only when somebody asks for them.
        if found.is_none()
            && self.heap.objs[o.0].flags & Obj::GLOBAL != 0
            && let Some(p) = self.heap.proto_of(o).some()
        {
            self.has_property(p, key)?;
            return Ok(self.own(o, key));
        }
        Ok(found)
    }

    /// Reading a property of an object, also from the prototype chain.
    pub fn get(&mut self, o: ObjId, key: PropKey) -> JsResult {
        let v = self.get_from(o, key, Value::obj(o))?;
        self.root(v);
        Ok(v)
    }
    /// Reading in which getters get `recv` as `this`.
    pub(crate) fn get_from(&mut self, mut o: ObjId, key: PropKey, recv: Value) -> JsResult {
        loop {
            match &self.heap.objs[o.0].kind {
                Kind::Proxy(_) => return self.proxy_get(o, key, recv),
                Kind::ModuleNs(m) if !self.heap.is_symbol_key(key) => {
                    let m = *m;
                    return Ok(self.ns_get(m, key)?.unwrap_or(Value::UNDEFINED));
                }
                Kind::Host(h) if h.class.exotic() => {
                    if let Some(p) = self.get_own(o, key)? {
                        return self.own_value(p, recv);
                    }
                }
                k => {
                    let typed = matches!(k, Kind::Typed(_));
                    if let Some(p) = self.own(o, key) {
                        return self.own_value(p, recv);
                    }
                    if typed && (key.as_index().is_some() || self.canonical_number(key).is_some()) {
                        return Ok(Value::UNDEFINED);
                    }
                }
            }
            o = self.heap.proto_of(o);
            if o.is_none() {
                return Ok(self.absent(recv, key));
            }
        }
    }
    /// The result of reading that found nothing. The host has the last word.
    pub(crate) fn absent(&mut self, recv: Value, key: PropKey) -> Value {
        let Some(o) = recv.as_obj() else { return Value::UNDEFINED };
        let Kind::Foreign(tag, _) = self.heap.objs[o.0].kind else { return Value::UNDEFINED };
        let Some(h) = self.realms[(tag >> 8) as usize].host.clone() else { return Value::UNDEFINED };
        self.at_home(o, |vm| h.missing(vm, o, key)).unwrap_or(Value::UNDEFINED)
    }
    pub(crate) fn own_value(&mut self, p: Own, recv: Value) -> JsResult {
        match p.v.as_accessor() {
            Some(a) => self.call_getter(a, recv),
            None => Ok(p.v),
        }
    }
    pub(crate) fn call_getter(&mut self, a: ObjId, recv: Value) -> JsResult {
        match self.heap.objs[a.0].kind {
            Kind::Accessor(g, _) if !g.is_undefined() => self.call(g, recv, &[]),
            _ => Ok(Value::UNDEFINED),
        }
    }
    pub(crate) fn proto_of_primitive(&self, v: Value) -> Option<ObjId> {
        Some(self.intr(if v.is_string() {
            I::StringProto
        } else if v.is_number() {
            I::NumberProto
        } else if v.is_bool() {
            I::BooleanProto
        } else if v.is_symbol() {
            I::SymbolProto
        } else if v.is_bigint() {
            I::BigIntProto
        } else {
            return v.as_ghost();
        }))
    }
    /// Reading a property of any value, like `v.key` in code.
    pub fn get_v(&mut self, v: Value, key: PropKey) -> JsResult {
        if let Some(o) = v.as_obj() {
            return self.get(o, key);
        }
        if let Some(s) = v.as_str() {
            let n = self.heap.str_len(s);
            if key == atoms::length {
                return Ok(Value::int(n as i32));
            }
            if let Some(i) = key.as_index()
                && (i as usize) < n
            {
                let c = self.heap.flat(s).at(i as usize);
                return Ok(Value::str(self.heap.char_str(c)));
            }
        }
        if let Some(o) = v.as_ghost() {
            return self.get(o, key);
        }
        let Some(p) = self.proto_of_primitive(v) else { return Err(self.nullish_error(v, key, "read")) };
        let r = self.get_from(p, key, v)?;
        self.root(r);
        Ok(r)
    }
    pub(crate) fn get_elem(&mut self, o: Value, k: Value) -> JsResult {
        if o.is_nullish() {
            // The key only for a message, without calling its `toString`.
            let key = if k.is_object() { PropKey::NONE } else { self.to_key(k)? };
            return Err(self.nullish_error(o, key, "read"));
        }
        if let (Some(s), Some(i)) = (o.as_str(), k.as_int())
            && (i as usize) < self.heap.str_len(s)
        {
            let c = self.heap.flat(s).at(i as usize);
            return Ok(Value::str(self.heap.char_str(c)));
        }
        let key = self.to_key(k)?;
        self.get_v(o, key)
    }
    pub(crate) fn set_elem(&mut self, o: Value, k: Value, v: Value, strict: bool) -> JsResult<()> {
        if o.is_nullish() {
            let key = if k.is_object() { PropKey::NONE } else { self.to_key(k)? };
            return Err(self.nullish_error(o, key, "set"));
        }
        let key = self.to_key(k)?;
        self.set_v(o, key, v, strict)
    }
    pub(crate) fn set_v(&mut self, t: Value, key: PropKey, v: Value, strict: bool) -> JsResult<()> {
        let start = match t.as_obj().or_else(|| self.proto_of_primitive(t)) {
            Some(o) => o,
            None => return Err(self.nullish_error(t, key, "set")),
        };
        if !self.set_on(start, key, v, t)? && strict {
            return Err(self.readonly_error(t, key));
        }
        Ok(())
    }
    /// Writing a property; a failure is an exception.
    pub fn set(&mut self, o: ObjId, key: PropKey, v: Value) -> JsResult<()> {
        self.set_v(Value::obj(o), key, v, true)
    }

    /// Writing ([[Set]]) from the object `start` with the receiver `recv`.
    pub(crate) fn set_on(&mut self, start: ObjId, key: PropKey, v: Value, recv: Value) -> JsResult<bool> {
        if self.heap.objs[start.0].flags & Obj::GLOBAL != 0 {
            self.get_own(start, key)?;
        }
        let mut o = start;
        let recv_obj = recv.as_obj();
        loop {
            match &self.heap.objs[o.0].kind {
                Kind::Proxy(_) => return self.proxy_set(o, key, v, recv),
                Kind::ModuleNs(_) => return Ok(false),
                Kind::Typed(_) if key.as_index().is_some() || self.canonical_number(key).is_some() => {
                    let i = key.as_index().map(|i| i as usize);
                    if recv_obj == Some(o) {
                        self.typed_set(o, i, v)?;
                        return Ok(true);
                    }
                    if i.is_none_or(|i| self.typed_get(o, i).is_none()) {
                        return Ok(true);
                    }
                    break;
                }
                Kind::Host(h) if h.class.exotic() => {
                    let class = h.class.clone();
                    let own = self.own(o, key);
                    if own.is_none() && recv_obj == Some(o) {
                        // A setter of the prototype goes first, unless the object hides it.
                        let proto = self.heap.proto_of(o);
                        let inherited = !class.overrides()
                            && key.as_index().is_none()
                            && !proto.is_none()
                            && self.has_property(proto, key)?;
                        if !inherited && self.at_home(o, |vm| class.set(vm, o, key, v))? {
                            return Ok(true);
                        }
                        if !inherited && !class.writable() && self.at_home(o, |vm| class.get(vm, o, key))?.is_some() {
                            return Ok(false);
                        }
                    } else if let Some(p) = own
                        && let Some(done) = self.write_found(o, key, p, v, recv)?
                    {
                        return Ok(done);
                    }
                }
                _ => {
                    if let Some(p) = self.own(o, key) {
                        match self.write_found(o, key, p, v, recv)? {
                            Some(done) => return Ok(done),
                            None => break,
                        }
                    }
                }
            }
            o = self.heap.proto_of(o);
            if o.is_none() {
                break;
            }
        }
        // The property is created on the receiver.
        let Some(r) = recv_obj else { return Ok(false) };
        if r != start || self.is_exotic(r) {
            if let Some(p) = self.get_own(r, key)? {
                if p.flags & ACC != 0 || p.flags & W == 0 {
                    return Ok(false);
                }
                return self.define(r, key, &Desc { value: Some(v), ..Desc::default() });
            }
            return self.define(r, key, &Desc::data(v, WEC));
        }
        self.add_new(r, key, v, WEC)
    }
    /// Writing when the prototype chain already has the property `p`. `None`: a new property should be created on the
    /// receiver.
    fn write_found(&mut self, o: ObjId, key: PropKey, p: Own, v: Value, recv: Value) -> JsResult<Option<bool>> {
        if let Some(a) = p.v.as_accessor() {
            let set = match self.heap.objs[a.0].kind {
                Kind::Accessor(_, s) => s,
                _ => Value::UNDEFINED,
            };
            if set.is_undefined() {
                return Ok(Some(false));
            }
            self.call(set, recv, &[v])?;
            return Ok(Some(true));
        }
        if p.flags & W == 0 {
            return Ok(Some(false));
        }
        if recv.as_obj() != Some(o) {
            return Ok(None);
        }
        self.write_own(o, key, p.loc, v).map(Some)
    }
    /// Overwrites the value of an existing writable property.
    fn write_own(&mut self, o: ObjId, key: PropKey, loc: Loc, v: Value) -> JsResult<bool> {
        let known = self.heap.stored(o, v);
        let ob = self.heap.objs.open(known);
        match loc {
            Loc::Slot(s) => ob.slots[s as usize] = v,
            Loc::Elem(i) => match &mut ob.kind {
                Kind::Array(a) => a[i as usize] = v,
                Kind::Arguments(a) => {
                    a.elems[i as usize] = v;
                    if let Some(&s) = a.slots.get(i as usize)
                        && s != u16::MAX
                    {
                        self.heap.envs[a.env].vars[s as usize] = v;
                    }
                }
                _ => {}
            },
            Loc::Virtual => {
                if key == atoms::length {
                    let n = self.array_length_arg(v)?;
                    return Ok(self.set_array_len(o, n));
                }
                if let Some(i) = key.as_index() {
                    self.typed_set(o, Some(i as usize), v)?;
                }
            }
        }
        Ok(true)
    }

    /// Adds a property that the object does not have. `false` when that is not allowed.
    fn add_new(&mut self, o: ObjId, key: PropKey, v: Value, flags: u8) -> JsResult<bool> {
        let index = match self.heap.objs[o.0].kind {
            Kind::Array(_) | Kind::SlowArray(_) => self.array_index(key),
            _ => key.as_index(),
        };
        let known = self.heap.stored(o, v);
        let ob = self.heap.objs.open(known);
        if ob.flags & Obj::EXTENSIBLE == 0 {
            return Ok(false);
        }
        let locked = ob.flags & Obj::LEN_RO != 0;
        match (&mut ob.kind, index) {
            (Kind::Array(a), Some(i)) => {
                let (i, n) = (i as usize, a.len());
                if i >= n && locked {
                    return Ok(false);
                }
                if flags == WEC && (i < n + MAX_GAP || i < n * 2) && i < DENSE_MAX {
                    if ob.flags & Obj::IS_PROTO != 0 {
                        self.heap.proto_epoch = self.heap.proto_epoch.wrapping_add(1);
                    }
                    if i < n {
                        a[i] = v;
                    } else {
                        let cap = a.capacity();
                        a.resize(i, Value::EMPTY);
                        a.push(v);
                        let grown = a.capacity() - cap;
                        self.heap.charge(grown * 8);
                    }
                    return Ok(true);
                }
                self.to_slow_array(o);
                return self.add_new(o, key, v, flags);
            }
            (Kind::Arguments(a), Some(i)) if (i as usize) < a.elems.len() && flags == WEC => {
                a.elems[i as usize] = v;
                if let Some(s) = a.slots.get_mut(i as usize) {
                    *s = u16::MAX;
                }
                return Ok(true);
            }
            (Kind::SlowArray(len), Some(i)) if i >= *len => {
                if locked {
                    return Ok(false);
                }
                *len = i + 1;
            }
            _ => {}
        }
        if self.heap.objs[o.0].flags & Obj::LAZY != 0 {
            self.materialize(o);
        }
        if key.as_index().is_some() {
            // An object used as a dictionary of numbers: without a tree of classes for every key.
            self.heap.make_dict(o);
        }
        self.heap.add_prop(o, key, v, flags);
        Ok(true)
    }
    pub(crate) fn to_slow_array(&mut self, o: ObjId) {
        let ob = &mut self.heap.objs[o.0];
        if let Kind::Array(a) = &mut ob.kind {
            let a = std::mem::take(a);
            ob.kind = Kind::SlowArray(a.len() as u32);
            self.heap.make_dict(o);
            for (i, v) in a.into_iter().enumerate().filter(|(_, v)| !v.is_empty()) {
                self.heap.add_prop(o, PropKey::index(i as u32), v, WEC);
            }
        }
    }
    pub(crate) fn array_len(&self, o: ObjId) -> Option<u32> {
        match &self.heap.objs[o.0].kind {
            Kind::Array(a) => Some(a.len() as u32),
            Kind::SlowArray(n) => Some(*n),
            _ => None,
        }
    }
    fn array_length_arg(&mut self, v: Value) -> JsResult<u32> {
        if let Some(i) = v.as_int()
            && i >= 0
        {
            return Ok(i as u32);
        }
        // By the specification the conversion happens twice.
        let a = crate::number::to_int32(self.to_number(v)?) as u32;
        if a as f64 != self.to_number(v)? {
            return Err(self.range_error("Invalid array length"));
        }
        Ok(a)
    }
    /// Changes the length of an array; `false` when an element that can't be deleted stood in the way.
    pub(crate) fn set_array_len(&mut self, o: ObjId, n: u32) -> bool {
        let ob = self.heap.store(o, Value::UNDEFINED);
        if self_len(&ob.kind) == n {
            return true;
        }
        if ob.flags & Obj::LEN_RO != 0 {
            return false;
        }
        match &mut ob.kind {
            Kind::Array(a) if (n as usize) <= a.len() => {
                a.truncate(n as usize);
                if a.capacity() > 64 && a.capacity() > a.len() * 4 {
                    a.shrink_to(a.len() * 2);
                }
                true
            }
            Kind::Array(a) if (n as usize) < a.len() + (1 << 16) => {
                let grow = n as usize - a.len();
                a.resize(n as usize, Value::EMPTY);
                self.heap.charge(grow * 8);
                true
            }
            Kind::Array(_) => {
                self.to_slow_array(o);
                self.set_array_len(o, n)
            }
            Kind::SlowArray(len) => {
                let old = std::mem::replace(len, n);
                if n >= old {
                    return true;
                }
                let mut doomed: Vec<(u32, PropKey, u8)> = Vec::new();
                let items: Vec<(PropKey, u8)> = self.heap.props(o).map(|(_, k, f)| (k, f)).collect();
                for (k, f) in items {
                    if let Some(i) = self.array_index(k)
                        && i >= n
                    {
                        doomed.push((i, k, f));
                    }
                }
                doomed.sort_unstable_by_key(|d| std::cmp::Reverse(d.0));
                for (i, k, f) in doomed {
                    if f & C == 0 {
                        self.heap.objs[o.0].kind = Kind::SlowArray(i + 1);
                        return false;
                    }
                    let shape = self.heap.objs[o.0].shape;
                    if let Some((slot, _)) = self.heap.find(shape, k) {
                        self.heap.remove_prop(o, slot);
                    }
                }
                true
            }
            _ => false,
        }
    }
    /// The index of an array from a key; those from 2^31 are written as strings.
    pub(crate) fn array_index(&self, k: PropKey) -> Option<u32> {
        match k.as_index() {
            Some(i) => Some(i),
            None if self.heap.is_symbol_key(k) => None,
            None => parse_index(self.heap.peek(crate::value::StrId(k.0))),
        }
    }

    /// Defines an own property ([[DefineOwnProperty]]).
    pub(crate) fn define(&mut self, o: ObjId, key: PropKey, d: &Desc) -> JsResult<bool> {
        let ob = &self.heap.objs[o.0];
        match &ob.kind {
            Kind::Proxy(_) => return self.proxy_define(o, key, d),
            Kind::ModuleNs(m) if !self.heap.is_symbol_key(key) => {
                let m = *m;
                let Some(cur) = self.ns_get(m, key)? else { return Ok(false) };
                return Ok(d.mask & C & d.flags == 0
                    && (d.mask & E == 0 || d.flags & E != 0)
                    && !d.is_accessor()
                    && (d.mask & W == 0 || d.flags & W != 0)
                    && d.value.is_none_or(|v| self.same_value(v, cur)));
            }
            Kind::Typed(_) if key.as_index().is_some() || self.canonical_number(key).is_some() => {
                let Some(i) = key.as_index().map(|i| i as usize) else { return Ok(false) };
                if self.typed_get(o, i).is_none() || d.is_accessor() || d.mask & !d.flags & WEC != 0 {
                    return Ok(false);
                }
                if let Some(v) = d.value {
                    self.typed_set(o, Some(i), v)?;
                }
                return Ok(true);
            }
            Kind::Host(h) if h.class.exotic() => {
                let class = h.class.clone();
                if let Some(v) = d.value
                    && self.own(o, key).is_none()
                    && self.at_home(o, |vm| class.set(vm, o, key, v))?
                {
                    return Ok(true);
                }
            }
            Kind::Array(_) | Kind::SlowArray(_) if key == atoms::length => return self.define_length(o, d),
            _ => {}
        }
        let Some(cur) = self.own(o, key) else {
            if ob_ext(self, o) {
                let (v, flags) = self.new_prop_value(d);
                return self.add_new(o, key, v, flags);
            }
            return Ok(false);
        };
        // Checking agreement with what is already there.
        let cur_acc = cur.flags & ACC != 0;
        if cur.flags & C == 0 {
            if d.flags & d.mask & C != 0 || (d.mask & E != 0 && (d.flags ^ cur.flags) & E != 0) {
                return Ok(false);
            }
            if (d.is_accessor() || d.is_data()) && d.is_accessor() != cur_acc {
                return Ok(false);
            }
            if let Some(a) = cur.v.as_accessor()
                && let Kind::Accessor(g, s) = self.heap.objs[a.0].kind
            {
                if d.get.is_some_and(|x| x != g) || d.set.is_some_and(|x| x != s) {
                    return Ok(false);
                }
            } else if cur.flags & W == 0
                && (d.flags & d.mask & W != 0 || d.value.is_some_and(|v| !self.same_value(v, cur.v)))
            {
                return Ok(false);
            }
        }
        let mut flags = (cur.flags & !d.mask) | (d.flags & d.mask);
        let value = if d.is_accessor() {
            let (mut g, mut s) = (Value::UNDEFINED, Value::UNDEFINED);
            if let Some(a) = cur.v.as_accessor()
                && let Kind::Accessor(x, y) = self.heap.objs[a.0].kind
            {
                (g, s) = (x, y);
            }
            flags = flags & !W | ACC;
            let kind = Kind::Accessor(d.get.unwrap_or(g), d.set.unwrap_or(s));
            Some(Value::accessor(self.heap.new_obj(ObjId::NONE, kind)))
        } else if d.is_data() && cur_acc {
            flags = flags & !(ACC | W) | (d.flags & d.mask & W);
            Some(d.value.unwrap_or(Value::UNDEFINED))
        } else {
            d.value
        };
        let mut loc = cur.loc;
        if let (Loc::Elem(i), Kind::Arguments(a)) = (loc, &mut self.heap.objs[o.0].kind)
            && flags & (W | ACC) == W
        {
            // A writable element stays in place together with its tie to the parameter.
            if flags != a.attr(i as usize) {
                a.attrs.resize(a.elems.len(), WEC);
                a.attrs[i as usize] = flags;
            }
        } else if let Loc::Elem(i) = loc
            && flags != WEC
        {
            // The element stops being ordinary, so it moves to properties.
            match &mut self.heap.objs[o.0].kind {
                Kind::Arguments(_) => {
                    if let Some(v) = value.filter(|v| !v.is_accessor()) {
                        self.write_own(o, key, loc, v)?;
                    }
                    if let Kind::Arguments(a) = &mut self.heap.objs[o.0].kind {
                        a.elems[i as usize] = Value::EMPTY;
                        if let Some(s) = a.slots.get_mut(i as usize) {
                            *s = u16::MAX;
                        }
                    }
                    self.heap.make_dict(o);
                    self.heap.add_prop(o, key, cur.v, WEC);
                }
                _ => self.to_slow_array(o),
            }
            loc = self.own(o, key).map_or(loc, |p| p.loc);
        }
        match (loc, value) {
            (Loc::Slot(s), v) => {
                if let Some(v) = v {
                    self.heap.objs[o.0].slots[s as usize] = v;
                }
                self.heap.set_prop_flags(o, s, flags);
            }
            (Loc::Elem(_), Some(v)) => {
                self.write_own(o, key, loc, v)?;
            }
            // Characters of a string: agreement is already checked, nothing changes.
            _ => {}
        }
        Ok(true)
    }
    fn new_prop_value(&mut self, d: &Desc) -> (Value, u8) {
        let flags = d.flags & d.mask;
        if d.is_accessor() {
            let u = Value::UNDEFINED;
            let a = self.heap.new_obj(ObjId::NONE, Kind::Accessor(d.get.unwrap_or(u), d.set.unwrap_or(u)));
            return (Value::accessor(a), flags & !W | ACC);
        }
        (d.value.unwrap_or(Value::UNDEFINED), flags)
    }
    fn define_length(&mut self, o: ObjId, d: &Desc) -> JsResult<bool> {
        let n = match d.value {
            Some(v) => Some(self.array_length_arg(v)?),
            None => None,
        };
        let locked = self.heap.objs[o.0].flags & Obj::LEN_RO != 0;
        if d.is_accessor() || d.flags & d.mask & (E | C) != 0 || locked && d.flags & d.mask & W != 0 {
            return Ok(false);
        }
        let ok = n.is_none_or(|n| self.set_array_len(o, n));
        if d.mask & W != 0 && d.flags & W == 0 {
            self.heap.objs[o.0].flags |= Obj::LEN_RO;
        }
        Ok(ok)
    }
    pub(crate) fn define_or_throw(&mut self, o: ObjId, key: PropKey, d: &Desc) -> JsResult<()> {
        if self.define(o, key, d)? {
            return Ok(());
        }
        let k = self.key_text(key);
        if self.get_own(o, key)?.is_none() {
            return Err(self.type_error(&format!("Cannot define property {k}, object is not extensible")));
        }
        Err(self.type_error(&format!("Cannot redefine property: {k}")))
    }
    pub(crate) fn create_data(&mut self, o: ObjId, key: PropKey, v: Value) -> JsResult<bool> {
        self.define(o, key, &Desc::data(v, WEC))
    }
    pub(crate) fn create_data_or_throw(&mut self, o: ObjId, key: PropKey, v: Value) -> JsResult<()> {
        self.define_or_throw(o, key, &Desc::data(v, WEC))
    }

    /// Deletes a property; `false` when it can't be deleted.
    pub fn delete(&mut self, o: ObjId, key: PropKey) -> JsResult<bool> {
        match &self.heap.objs[o.0].kind {
            Kind::Proxy(_) => return self.proxy_delete(o, key),
            Kind::ModuleNs(m) if !self.heap.is_symbol_key(key) => {
                let m = *m;
                return Ok(!self.ns_has(m, key));
            }
            Kind::Host(h) if h.class.exotic() => {
                let class = h.class.clone();
                if self.own(o, key).is_none()
                    && let Some(r) = self.at_home(o, |vm| class.delete(vm, o, key))?
                {
                    return Ok(r);
                }
            }
            _ => {}
        }
        let Some(p) = self.own(o, key) else { return Ok(true) };
        if p.flags & C == 0 {
            return Ok(false);
        }
        match p.loc {
            Loc::Slot(s) => self.heap.remove_prop(o, s),
            Loc::Elem(i) => match &mut self.heap.store(o, Value::EMPTY).kind {
                Kind::Array(a) => a[i as usize] = Value::EMPTY,
                Kind::Arguments(a) => {
                    a.elems[i as usize] = Value::EMPTY;
                    if let Some(s) = a.slots.get_mut(i as usize) {
                        *s = u16::MAX;
                    }
                }
                _ => {}
            },
            // Elements of typed arrays can't be deleted despite their attributes.
            Loc::Virtual => return Ok(false),
        }
        Ok(true)
    }
    pub(crate) fn delete_or_throw(&mut self, o: ObjId, key: PropKey) -> JsResult<()> {
        if self.delete(o, key)? {
            return Ok(());
        }
        let (k, t) = (self.key_text(key), self.brief(Value::obj(o)));
        Err(self.type_error(&format!("Cannot delete property '{k}' of {t}")))
    }
    /// Operator `in`.
    pub fn has_property(&mut self, mut o: ObjId, key: PropKey) -> JsResult<bool> {
        loop {
            match &self.heap.objs[o.0].kind {
                Kind::Proxy(_) => return self.proxy_has(o, key),
                Kind::ModuleNs(m) if !self.heap.is_symbol_key(key) => return Ok(self.ns_has(*m, key)),
                Kind::Host(h) if h.class.exotic() => {
                    if self.get_own(o, key)?.is_some() {
                        return Ok(true);
                    }
                }
                k => {
                    let typed = matches!(k, Kind::Typed(_));
                    if self.own(o, key).is_some() {
                        return Ok(true);
                    }
                    if typed && (key.as_index().is_some() || self.canonical_number(key).is_some()) {
                        return Ok(false);
                    }
                }
            }
            o = self.heap.proto_of(o);
            if o.is_none() {
                return Ok(false);
            }
        }
    }

    /// Own keys: indices in rising order, strings, symbols.
    pub fn own_keys(&mut self, o: ObjId) -> JsResult<Vec<PropKey>> {
        let mut out: Vec<PropKey> = Vec::new();
        match &self.heap.objs[o.0].kind {
            Kind::Proxy(_) => return self.proxy_own_keys(o),
            Kind::ModuleNs(m) => {
                out = self.ns_names(*m);
                out.extend(self.heap.props(o).map(|p| p.1));
                return Ok(out);
            }
            Kind::Host(h) if h.class.exotic() => {
                let class = h.class.clone();
                out = self.at_home(o, |vm| class.keys(vm, o))?;
            }
            Kind::Array(a) => {
                out.extend(a.iter().enumerate().filter(|(_, v)| !v.is_empty()).map(|(i, _)| PropKey::index(i as u32)))
            }
            Kind::Arguments(a) => out.extend(
                a.elems.iter().enumerate().filter(|(_, v)| !v.is_empty()).map(|(i, _)| PropKey::index(i as u32)),
            ),
            Kind::Primitive(v) => {
                if let Some(s) = v.as_str() {
                    out.extend((0..self.heap.str_len(s) as u32).map(PropKey::index));
                }
            }
            Kind::Typed(_) => {
                let n = self.heap.typed_len(o).unwrap_or(0);
                out.extend((0..n as u32).map(PropKey::index));
            }
            _ => {}
        }
        self.materialize(o);
        let has_len = match &self.heap.objs[o.0].kind {
            Kind::Array(_) | Kind::SlowArray(_) => true,
            Kind::Primitive(v) => v.is_string(),
            _ => false,
        };
        let elems = out.len();
        let mut symbols = Vec::new();
        let mut strings = if has_len { vec![atoms::length] } else { Vec::new() };
        let mut big = Vec::new();
        for (_, k, _) in self.heap.props(o) {
            if k.as_index().is_some() {
                out.push(k);
            } else if self.heap.is_symbol_key(k) {
                if !self.heap.is_private_key(k) {
                    symbols.push(k);
                }
            } else {
                // Indices from 2^31 to 2^32-2 also go before strings, in rising order.
                match parse_index(self.heap.peek(crate::value::StrId(k.0))) {
                    Some(i) => big.push((i, k)),
                    None => strings.push(k),
                }
            }
        }
        if out.len() > elems {
            out.sort_unstable_by_key(|k| k.as_index());
        }
        big.sort_unstable_by_key(|b| b.0);
        out.extend(big.into_iter().map(|b| b.1));
        out.extend(strings);
        out.extend(symbols);
        Ok(out)
    }

    pub(crate) fn get_proto(&mut self, o: ObjId) -> JsResult<Option<ObjId>> {
        if let Kind::Proxy(_) = self.heap.objs[o.0].kind {
            return self.proxy_get_proto(o);
        }
        Ok(self.heap.proto_of(o).some())
    }
    pub(crate) fn set_proto_of(&mut self, o: ObjId, p: Option<ObjId>) -> JsResult<bool> {
        if let Kind::Proxy(_) = self.heap.objs[o.0].kind {
            return self.proxy_set_proto(o, p);
        }
        let p = p.unwrap_or(ObjId::NONE);
        if self.heap.proto_of(o) == p {
            return Ok(true);
        }
        if self.heap.objs[o.0].flags & Obj::EXTENSIBLE == 0
            || matches!(self.heap.objs[o.0].kind, Kind::ModuleNs(_))
            || o == self.intr(I::ObjectProto)
        {
            return Ok(false);
        }
        let mut q = p;
        while !q.is_none() {
            if q == o {
                return Ok(false);
            }
            if matches!(self.heap.objs[q.0].kind, Kind::Proxy(_)) {
                break;
            }
            q = self.heap.proto_of(q);
        }
        self.heap.set_proto(o, p);
        Ok(true)
    }
    pub(crate) fn is_extensible(&mut self, o: ObjId) -> JsResult<bool> {
        if let Kind::Proxy(_) = self.heap.objs[o.0].kind {
            return self.proxy_is_extensible(o);
        }
        Ok(ob_ext(self, o))
    }
    pub(crate) fn prevent_extensions(&mut self, o: ObjId) -> JsResult<bool> {
        match &self.heap.objs[o.0].kind {
            Kind::Proxy(_) => return self.proxy_prevent_extensions(o),
            // An array of a variable length can still gain elements.
            Kind::Typed(t) => {
                let growing = t.len.is_none()
                    || matches!(&self.heap.objs[t.buf.0].kind, Kind::Buffer(b) if b.max.is_some() && !b.shared);
                if growing {
                    return Ok(false);
                }
            }
            _ => {}
        }
        self.materialize(o);
        // A separate class, so that caches don't add a new field here.
        self.heap.make_dict(o);
        self.heap.objs[o.0].flags &= !Obj::EXTENSIBLE;
        Ok(true)
    }

    /// Creates the put off `length`, `name` and `prototype` of a function.
    pub(crate) fn materialize(&mut self, o: ObjId) {
        let ob = &mut self.heap.objs[o.0];
        if ob.flags & Obj::LAZY == 0 {
            return;
        }
        ob.flags &= !Obj::LAZY;
        let (len, name, prefix, proto, realm) = match &ob.kind {
            Kind::Function(c) => {
                let t = &c.tpl;
                let p = if t.func.is_gen {
                    2
                } else if is_ctor_kind(t) && !t.is_class {
                    1
                } else {
                    0
                };
                (t.func.length as i32, t.name, 0, p, c.realm)
            }
            Kind::Native(n) => (n.len as i32, n.name, n.prefix, 0, n.realm),
            Kind::HostFn(n) => (n.n.len as i32, n.n.name, n.n.prefix, 0, n.n.realm),
            _ => return,
        };
        let is_async = matches!(&ob.kind, Kind::Function(c) if c.tpl.func.is_async);
        let mark = self.heap.temp.len();
        self.root(Value::obj(o));
        let name = self.fn_name_text(name, prefix);
        self.add_if_missing(o, atoms::length, Value::int(len), C);
        self.add_if_missing(o, atoms::name, name, C);
        if proto > 0 {
            let r = &self.realms[realm as usize];
            let parent = match (proto, is_async) {
                (2, true) => I::AsyncGeneratorProto,
                (2, false) => I::GeneratorProto,
                _ => I::ObjectProto,
            };
            let parent = r.intr[parent as usize];
            let p = self.heap.new_obj(parent, Kind::Ordinary);
            if proto == 1 {
                self.heap.add_prop(p, atoms::constructor, Value::obj(o), WC);
            }
            self.add_if_missing(o, atoms::prototype, Value::obj(p), W);
        }
        self.heap.temp.truncate(mark);
    }
    fn add_if_missing(&mut self, o: ObjId, key: PropKey, v: Value, flags: u8) {
        if self.heap.find(self.heap.objs[o.0].shape, key).is_none() {
            self.heap.add_prop(o, key, v, flags);
        }
    }
    /// The name of a function from a key: symbols in brackets, prefixes of getters.
    pub(crate) fn fn_name_text(&mut self, key: PropKey, prefix: u8) -> Value {
        let pre = ["", "get ", "set "][prefix as usize];
        if key == PropKey::NONE {
            return Value::str(self.heap.str_from(pre));
        }
        let name = if let Some(crate::heap::StrData::Symbol { desc, private, .. }) =
            key.as_atom().map(|a| &self.heap.strs[a].data)
        {
            match desc {
                Some(d) if *private => *d,
                Some(d) => {
                    let mut b = crate::string::StrBuf::new();
                    b.push(b'[' as u16);
                    b.push_view(self.heap.peek(*d));
                    b.push(b']' as u16);
                    self.heap.str_from(b.finish())
                }
                None => atoms::empty.str(),
            }
        } else {
            self.heap.key_value(key).as_str().unwrap_or(atoms::empty.str())
        };
        if prefix == 0 {
            return Value::str(name);
        }
        let p = self.heap.str_from(pre);
        Value::str(self.heap.concat(p, name))
    }
    pub(crate) fn set_fn_name(&mut self, f: ObjId, key: PropKey, prefix: u8) {
        self.materialize(f);
        let v = self.fn_name_text(key, prefix);
        if let Some((slot, _)) = self.heap.find(self.heap.objs[f.0].shape, atoms::name) {
            self.heap.objs[f.0].slots[slot as usize] = v;
        } else {
            self.heap.add_prop(f, atoms::name, v, C);
        }
    }

    // ----- pomocnicze -----

    /// The method under a key, or `None` when it is undefined or null.
    pub(crate) fn get_method(&mut self, o: ObjId, key: PropKey) -> JsResult<Option<Value>> {
        self.get_method_v(Value::obj(o), key)
    }
    pub(crate) fn get_method_v(&mut self, v: Value, key: PropKey) -> JsResult<Option<Value>> {
        let f = self.get_v(v, key)?;
        if f.is_nullish() {
            return Ok(None);
        }
        if !self.is_callable(f) {
            let t = self.brief(f);
            return Err(self.type_error(&format!("{t} is not a function")));
        }
        Ok(Some(f))
    }
    /// A copy of an ordinary object to an empty one: the same fields and the same class.
    pub(crate) fn copy_whole(&mut self, to: ObjId, from: ObjId) -> bool {
        let a = &self.heap.objs[from.0];
        let b = &self.heap.objs[to.0];
        let same = b.slots.is_empty()
            && matches!((&a.kind, &b.kind), (Kind::Ordinary, Kind::Ordinary))
            && !self.heap.shapes[a.shape].dict
            && !self.heap.shapes[b.shape].dict
            && self.heap.shapes[a.shape].proto == self.heap.shapes[b.shape].proto
            && b.flags & (Obj::IS_PROTO | Obj::EXTENSIBLE) == Obj::EXTENSIBLE
            && self.heap.props(from).all(|p| p.2 == WEC);
        if same {
            let (shape, slots) = (a.shape, a.slots.clone());
            self.heap.charge(slots.heap_bytes());
            let b = &mut self.heap.objs[to.0];
            b.shape = shape;
            b.slots = slots;
        }
        same
    }
    /// Copies own enumerable properties of `src` without the keys `skip`.
    pub(crate) fn copy_props(&mut self, to: ObjId, src: Value, skip: &[PropKey]) -> JsResult<()> {
        if src.is_nullish() {
            return Ok(());
        }
        let from = self.to_object(src)?;
        if skip.is_empty() && self.copy_whole(to, from) {
            return Ok(());
        }
        for k in self.own_keys(from)? {
            if skip.contains(&k) {
                continue;
            }
            if let Some(p) = self.get_own(from, k)?
                && p.flags & E != 0
            {
                let v = self.get(from, k)?;
                self.create_data_or_throw(to, k, v)?;
            }
        }
        Ok(())
    }
    pub(crate) fn new_object(&mut self) -> ObjId {
        let shape = self.realms[self.realm].object_shape;
        self.heap.new_obj_shaped(shape, Slots::None, Kind::Ordinary)
    }
    pub(crate) fn new_array(&mut self, items: Vec<Value>) -> ObjId {
        self.new_array_in(items, self.realm)
    }
    pub(crate) fn new_array_in(&mut self, items: Vec<Value>, realm: usize) -> ObjId {
        let shape = self.realms[realm].array_shape;
        self.heap.new_obj_shaped(shape, Slots::None, Kind::Array(items))
    }
    pub(crate) fn iter_result(&mut self, value: Value, done: bool) -> Value {
        let shape = self.realms[self.realm].result_shape;
        let slots = Slots::Two([value, Value::bool(done)]);
        Value::obj(self.heap.new_obj_shaped(shape, slots, Kind::Ordinary))
    }
    /// The prototype of a new object from `newTarget.prototype`; when that is no object, the default one from the
    /// realm of the function.
    pub(crate) fn proto_from_ctor(&mut self, nt: Value, default: I) -> JsResult<ObjId> {
        let Some(f) = nt.as_obj() else { return Ok(self.intr(default)) };
        if let Some(p) = self.get(f, atoms::prototype)?.as_obj() {
            return Ok(p);
        }
        let r = self.function_realm(f)?;
        Ok(self.realms[r].intr[default as usize])
    }
    pub(crate) fn function_realm(&mut self, mut f: ObjId) -> JsResult<usize> {
        loop {
            f = match &self.heap.objs[f.0].kind {
                Kind::Function(c) => return Ok(c.realm as usize),
                Kind::Native(n) => return Ok(n.realm as usize),
                Kind::HostFn(n) => return Ok(n.n.realm as usize),
                Kind::Bound(b) => b.target,
                Kind::Proxy(p) => {
                    if p.handler.is_none() {
                        return Err(self.type_error("Cannot perform 'get' on a proxy that has been revoked"));
                    }
                    p.target
                }
                _ => return Ok(self.realm),
            };
        }
    }
    pub(crate) fn is_callable(&self, v: Value) -> bool {
        self.heap.is_callable(v)
    }
    pub(crate) fn is_constructor(&self, v: Value) -> bool {
        let Some(mut o) = v.as_obj() else { return false };
        loop {
            match &self.heap.objs[o.0].kind {
                Kind::Function(c) => return is_ctor_kind(&c.tpl),
                Kind::Native(n) => return n.ctor,
                Kind::HostFn(n) => return n.n.ctor,
                Kind::Bound(b) => o = b.target,
                Kind::Proxy(p) => return p.ctor,
                _ => return false,
            }
        }
    }
    pub(crate) fn is_array(&mut self, v: Value) -> JsResult<bool> {
        let Some(mut o) = v.as_obj() else { return Ok(false) };
        loop {
            match &self.heap.objs[o.0].kind {
                Kind::Array(_) | Kind::SlowArray(_) => return Ok(true),
                Kind::Proxy(p) => {
                    if p.handler.is_none() {
                        return Err(self.type_error("Cannot perform 'IsArray' on a proxy that has been revoked"));
                    }
                    o = p.target;
                }
                _ => return Ok(false),
            }
        }
    }
    /// Whether an object without own properties has the given prototype, and nobody has touched what decides about the
    /// class of its descendants: `constructor` and `Symbol.species`.
    pub(crate) fn ordinary_species(&self, o: ObjId, proto: I, ctor: I, getter: I) -> bool {
        let r = &self.realms[self.realm];
        let (p, c) = (r.intr[proto as usize], r.intr[ctor as usize]);
        if !self.heap.is_bare(self.heap.objs[o.0].shape, p) {
            return false;
        }
        let p = &self.heap.objs[p.0];
        self.heap.find(p.shape, atoms::constructor).is_some_and(|(i, _)| p.slots[i as usize] == c.into())
            && self.getter_of(c, atoms::sym_species) == Some(r.intr[getter as usize])
    }
    /// The constructor of the species, independent of `new.target` ([[SpeciesConstructor]]).
    pub(crate) fn species(&mut self, o: ObjId, default: I) -> JsResult<ObjId> {
        let def = self.intr(default);
        if matches!(default, I::Promise) && self.ordinary_species(o, I::PromiseProto, I::Promise, I::PromiseSpecies) {
            return Ok(def);
        }
        let c = self.get(o, atoms::constructor)?;
        if c.is_undefined() {
            return Ok(def);
        }
        let Some(c) = c.as_obj() else {
            return Err(self.type_error("The .constructor property is not an object"));
        };
        let s = self.get(c, atoms::sym_species)?;
        if s.is_nullish() {
            return Ok(def);
        }
        match s.as_obj() {
            Some(x) if self.is_constructor(s) => Ok(x),
            _ => Err(self.type_error("object.constructor[Symbol.species] is not a constructor")),
        }
    }
    pub(crate) fn not_defined(&mut self, key: PropKey) -> Throw {
        let k = self.key_text(key);
        self.error(ErrKind::Reference, &format!("{k} is not defined"))
    }
}

fn ob_ext(vm: &Vm, o: ObjId) -> bool {
    vm.heap.objs[o.0].flags & Obj::EXTENSIBLE != 0
}
fn self_len(k: &Kind) -> u32 {
    match k {
        Kind::Array(a) => a.len() as u32,
        Kind::SlowArray(n) => *n,
        _ => NONE,
    }
}

impl crate::heap::Heap {
    pub(crate) fn is_callable(&self, v: Value) -> bool {
        let Some(o) = v.as_obj() else { return false };
        match &self.objs[o.0].kind {
            Kind::Function(_) | Kind::Native(_) | Kind::HostFn(_) | Kind::Bound(_) => true,
            Kind::Proxy(p) => p.callable,
            _ => false,
        }
    }
}
