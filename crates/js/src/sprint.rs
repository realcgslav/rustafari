//! A short loop for the most common simple operations.
//!
//! The compiler can't keep the state of the huge main loop in CPU registers, so merely moving on to the next
//! operation costs more there than adding two numbers. This loop holds only what can't throw,
//! plus plain calls between script functions. Everything else, including rare variants of the same operations,
//! is left to the main loop.

use crate::atoms;
use crate::builtins::I;
use crate::code::{ABSENT, Cond, Ic, ObjLit, Op, R};
use crate::heap::{ACC, Heap, NONE, StrData, W, WEC};
use crate::interp::{F_CTOR, F_RUN, Frame, LEX, Realm, Turn, Vm, WINDOW, lit};
use crate::number::to_int32;
use crate::object::{Kind, Native, Obj, Slots, Throw};
use crate::string::{INLINE, JsStr, MAX_LEN, View};
use crate::value::{ObjId, PropKey, Value};
use std::cell::Cell;

impl Realm {
    /// A global variable read from its remembered place, or an empty value.
    #[inline(always)]
    pub(crate) fn recall(&self, heap: &Heap, c: Ic) -> Value {
        if c.shape == LEX {
            return self.lex_vals[c.slot as usize].value;
        }
        let g = &heap.objs[self.global.0];
        if g.shape != c.shape || c.epoch != heap.proto_epoch {
            return Value::EMPTY;
        }
        let v = g.slots[c.slot as usize];
        if v.is_accessor() { Value::EMPTY } else { v }
    }
}

impl Realm {
    /// A method of a string or a number. The hidden class remembered at the place of the call is the one of the
    /// prototype.
    fn recall_primitive(&self, heap: &Heap, v: Value, c: &Cell<Ic>) -> Value {
        let c = c.get();
        let p = match v {
            v if v.is_string() => I::StringProto,
            v if v.is_number() => I::NumberProto,
            _ => return Value::EMPTY,
        };
        let p = &heap.objs[self.intr[p as usize].0];
        if p.shape == c.shape && c.holder.is_none() { p.slots[c.slot as usize] } else { Value::EMPTY }
    }
}

impl Heap {
    /// An own data property under a computed key, or a character of a string.
    fn quick_elem(&mut self, o: Value, k: Value) -> Option<Value> {
        if let (Some(s), Some(i)) = (o.as_str(), k.as_int()) {
            let c = match &self.strs[s.0].data {
                StrData::Flat(s) if (i as usize) < s.len() => s.at(i as usize),
                _ => return None,
            };
            return Some(Value::str(self.char_str(c)));
        }
        let ob = &self.objs[o.as_obj()?.0];
        if !matches!(ob.kind, Kind::Ordinary) {
            return None;
        }
        let key = self.quick_key(k)?;
        let v = ob.slots[self.find(ob.shape, key)?.0 as usize];
        if v.is_accessor() { None } else { Some(v) }
    }
    /// The key that a value is without conversion, unless a string has to be looked up first.
    fn quick_key(&self, k: Value) -> Option<PropKey> {
        match (k.as_str(), k.as_sym(), k.as_int()) {
            (Some(s), ..) => self.known_key(s),
            (_, Some(s), _) => Some(PropKey(s)),
            (.., Some(i)) if i >= 0 => Some(PropKey::index(i as u32)),
            _ => None,
        }
    }
    /// Writes a field of an ordinary object under a computed key, or adds one that no prototype knows.
    fn quick_put(&mut self, o: ObjId, k: Value, v: Value) -> bool {
        self.quick_key(k).is_some_and(|key| self.quick_set(o, key, v))
    }
    pub(crate) fn quick_set(&mut self, o: ObjId, key: PropKey, v: Value) -> bool {
        let ob = &self.objs[o.0];
        if !matches!(ob.kind, Kind::Ordinary) {
            return false;
        }
        if let Some((slot, flags)) = self.find(ob.shape, key) {
            if flags & (W | ACC) != W {
                return false;
            }
            self.store(o, v).slots[slot as usize] = v;
            return true;
        }
        if ob.flags & Obj::EXTENSIBLE == 0 {
            return false;
        }
        let mut above = self.proto_of(o);
        while let Some(p) = above.some() {
            let ob = &self.objs[p.0];
            if !matches!(ob.kind, Kind::Ordinary) || self.find(ob.shape, key).is_some() {
                return false;
            }
            above = self.proto_of(p);
        }
        self.add_prop(o, key, v, WEC);
        true
    }
    /// Joins the texts of primitive values.
    fn quick_concat(&mut self, parts: &[Value]) -> Option<Value> {
        if parts.is_empty() || parts.iter().any(|v| v.is_object() || v.is_symbol()) {
            return None;
        }
        // Something long is left to `glue`.
        if parts[0].as_str().is_some_and(|s| self.str_len(s) > 64) {
            return None;
        }
        // Short results, which are the most common, are put together at once instead of being glued piece by piece.
        let mut buf = [0u8; 64];
        let mut n = 0;
        let short = parts.iter().all(|&v| {
            let mut number = [0; 32];
            let text = if let Some(s) = v.as_str() {
                match &self.strs[s.0].data {
                    StrData::Flat(s) => s.view(),
                    _ => return false,
                }
            } else if let Some(f) = v.as_num() {
                View::L(crate::number::text(f, &mut number))
            } else { return false };
            let View::L(text) = text else { return false };
            let Some(to) = buf.get_mut(n..n + text.len()) else { return false };
            to.copy_from_slice(text);
            n += text.len();
            true
        });
        short.then(|| Value::str(self.str_from(JsStr::latin1(&buf[..n]))))
    }
    /// The result of a comparison that needs no conversion.
    #[inline(always)]
    fn compare(&self, op: Cond, a: Value, b: Value) -> Option<bool> {
        if let Some((x, y)) = a.ints(b) {
            return Some(op.ints(x, y));
        }
        if let Some((x, y)) = a.nums(b) {
            return Some(op.ordered(x.partial_cmp(&y)));
        }
        self.compare_other(op, a, b)
    }
    #[inline(never)]
    fn compare_other(&self, op: Cond, a: Value, b: Value) -> Option<bool> {
        let same = if let (Some(x), Some(y)) = (a.as_str(), b.as_str()) {
            let equality = op.is_strict() || op.is_loose();
            if equality && let Some(same) = self.same_str_quick(x, y) {
                return Some(op.equal(same));
            }
            let (StrData::Flat(x), StrData::Flat(y)) = (&self.strs[x.0].data, &self.strs[y.0].data) else { return None };
            let (x, y) = (x.view(), y.view());
            if !equality {
                return Some(op.ordered(Some(x.cmp(y))));
            }
            x.eq(y)
        } else if op.is_strict() && !(a.is_bigint() && b.is_bigint()) || a.is_object() && b.is_object() && op.is_loose()
        {
            a == b
        } else if op.is_loose() && (a.is_nullish() || b.is_nullish()) {
            let empty = |v: Value| v.is_nullish() || v.as_ghost().is_some();
            empty(a) && empty(b)
        } else { return None };
        Some(op.equal(same))
    }
    #[inline(always)]
    pub fn truthy(&self, v: Value) -> bool {
        if let Some(i) = v.as_int() {
            return i != 0;
        }
        if v.is_object() {
            return true;
        }
        if let Some(s) = v.as_str() {
            return self.str_len(s) != 0;
        }
        if let Some(f) = v.as_num() {
            return f != 0.0 && !f.is_nan();
        }
        if let Some(b) = v.as_big() {
            return !self.bigs[b].is_zero();
        }
        v == Value::TRUE || v.is_symbol()
    }
    /// A property read from its remembered place, or an empty value.
    #[inline(always)]
    pub(crate) fn recall(&self, v: Value, ic: &Cell<Ic>) -> Value {
        let Some(o) = v.as_obj() else { return Value::EMPTY };
        let (c, ob) = (ic.get(), &self.objs[o.0]);
        if ob.shape != c.shape {
            Value::EMPTY
        } else if c.holder.is_none() {
            ob.slots[c.slot as usize]
        } else if c.epoch != self.proto_epoch {
            Value::EMPTY
        } else if c.holder == ABSENT {
            Value::UNDEFINED
        } else {
            self.objs[c.holder.0].slots[c.slot as usize]
        }
    }
    /// The environment `depth` levels up.
    #[inline(always)]
    pub(crate) fn env_above(&self, mut env: u32, depth: u16) -> u32 {
        for _ in 0..depth {
            env = self.envs[env].parent;
        }
        env
    }
}

fn shl(x: i32, y: i32) -> Value {
    Value::int(x.wrapping_shl(y as u32))
}
fn sar(x: i32, y: i32) -> Value {
    Value::int(x.wrapping_shr(y as u32))
}
fn shr(x: i32, y: i32) -> Value {
    Value::num((x as u32).wrapping_shr(y as u32) as f64)
}
/// A product of zero with a negative number is minus zero, which only floating point has.
#[inline(always)]
fn mul(x: i32, y: i32) -> Option<i32> {
    x.checked_mul(y).filter(|&v| v != 0 || x | y >= 0)
}

/// Why the fast loop stopped.
pub(crate) enum Pause {
    /// The next operation belongs to the main loop.
    Stuck,
    /// The same, and another frame may be current now.
    Moved,
    /// The function called from Rust returned.
    Done(Value),
    Threw(Throw),
}

impl Vm {
    /// Runs simple operations from where the current frame stands, up to the first one it can't handle, and leaves
    /// the state from before that one.
    #[inline(never)]
    pub(crate) fn sprint(&mut self, mark: usize) -> Pause {
        // Between operations everything alive is in registers.
        self.heap.temp.truncate(mark);
        let mut moved = false;
        loop {
            match self.sprint_frame() {
                None => {}
                Some(Pause::Moved) => moved = true,
                Some(Pause::Stuck) if moved => return Pause::Moved,
                Some(p) => return p,
            }
        }
    }
    /// Operations that are too big for the fast loop, but whose usual case neither throws, calls a script nor
    /// collects memory. `false`: this one is unusual, and nothing has changed. They get only what they need, so the
    /// loop goes on with everything it knows about the frame.
    #[inline(never)]
    fn near(heap: &mut Heap, realm: &Realm, lits: &[ObjLit], regs: &mut [Value; WINDOW], op: Op) -> bool {
        macro_rules! r {
            ($i:expr) => {
                regs[$i as usize]
            };
        }
        let mark = heap.temp.len();
        let (dst, v) = match op {
            Op::NewObject { dst } => {
                let shape = realm.object_shape;
                (dst, Value::obj(heap.new_obj_shaped(shape, Slots::None, Kind::Ordinary)))
            }
            Op::ObjLit { dst, first, lit } => {
                let l = &lits[lit as usize];
                if l.shape.get() == NONE {
                    let mut s = realm.object_shape;
                    for &k in &l.keys {
                        s = heap.shape_add(s, k, WEC);
                    }
                    l.shape.set(s);
                    heap.keep_shape(s);
                }
                let slots = Slots::from(&regs[first as usize..][..l.keys.len()]);
                (dst, Value::obj(heap.new_obj_shaped(l.shape.get(), slots, Kind::Ordinary)))
            }
            Op::NewArray { dst, first, n } => {
                let items = regs[first as usize..][..n as usize].to_vec();
                (dst, Value::obj(heap.new_obj_shaped(realm.array_shape, Slots::None, Kind::Array(items))))
            }
            Op::GetElem { dst, obj, key } => {
                let (o, k) = (r!(obj), r!(key));
                let Some(v) = heap.quick_elem(o, k) else { return false };
                (dst, v)
            }
            Op::GetPrivate { dst, obj, key } => {
                let (Some(o), Some(k)) = (r!(obj).as_obj(), r!(key).as_sym()) else { return false };
                let ob = &heap.objs[o.0];
                let Some((slot, _)) = heap.find(ob.shape, PropKey(k)) else { return false };
                let v = ob.slots[slot as usize];
                if v.is_accessor() {
                    return false;
                }
                (dst, v)
            }
            Op::SetPrivate { obj, key, val } => {
                let (Some(o), Some(k)) = (r!(obj).as_obj(), r!(key).as_sym()) else { return false };
                let ob = &heap.objs[o.0];
                let Some((slot, flags)) = heap.find(ob.shape, PropKey(k)) else { return false };
                if flags & W == 0 || ob.slots[slot as usize].is_accessor() {
                    return false;
                }
                heap.objs[o.0].slots[slot as usize] = r!(val);
                return true;
            }
            Op::SetElem { obj, key, val } => {
                let Some(o) = r!(obj).as_obj() else { return false };
                return heap.quick_put(o, r!(key), r!(val));
            }
            Op::In { dst, a, b } => {
                let Some(mut o) = r!(b).as_obj() else { return false };
                let Some(key) = heap.quick_key(r!(a)) else { return false };
                let found = loop {
                    let ob = &heap.objs[o.0];
                    if !matches!(ob.kind, Kind::Ordinary) {
                        return false;
                    }
                    if heap.find(ob.shape, key).is_some() {
                        break true;
                    }
                    match heap.proto_of(o).some() {
                        Some(p) => o = p,
                        None => break false,
                    }
                };
                (dst, Value::bool(found))
            }
            Op::Typeof { dst, src } => (dst, Value::str(heap.type_of(r!(src)).str())),
            Op::Add { dst, a, b } => {
                let (a, b) = (r!(a), r!(b));
                // Two texts were joined in the fast loop, unless the result is too long for a string.
                if !a.is_string() && !b.is_string() {
                    return false;
                }
                let made = |v: Value| v.as_str().or_else(|| heap.int_str_made(v.as_int()?));
                if let (Some(x), Some(y)) = (made(a), made(b))
                    && heap.str_len(x) + heap.str_len(y) <= INLINE
                {
                    (dst, heap.concat(x, y).into())
                } else {
                    let Some(v) = heap.quick_concat(&[a, b]) else { return false };
                    (dst, v)
                }
            }
            Op::AddI { dst, a, i } => {
                let a = r!(a);
                if !a.is_string() {
                    return false;
                }
                let Some(v) = heap.quick_concat(&[a, Value::int(i as i32)]) else { return false };
                (dst, v)
            }
            Op::Concat { dst, first, n } => {
                let Some(v) = heap.quick_concat(&regs[first as usize..][..n as usize]) else { return false };
                (dst, v)
            }
            _ => unreachable!(),
        };
        r!(dst) = v;
        // The register keeps it alive now.
        heap.temp.truncate(mark);
        true
    }
    /// The same for operations that need the whole machine. After them the loop looks at the frame anew.
    #[inline(never)]
    fn quick(&mut self, op: Op) -> bool {
        let base = self.cur.base;
        let from = |first: R| base + first as usize;
        macro_rules! r {
            ($i:expr) => {
                self.stack[from($i)]
            };
        }
        let mark = self.heap.temp.len();
        let (dst, v) = match op {
            Op::Closure { dst, f } => {
                let t = self.cur.code.funcs[f as usize].clone();
                (dst, Value::obj(self.new_closure(t)))
            }
            Op::GetArg { dst, args, key } => {
                let (Some(n), Some(i)) = (r!(args).as_int(), r!(key).as_int()) else { return false };
                if i as u32 >= n as u32 {
                    return false;
                }
                (dst, self.loose_arg(n as usize, i as usize))
            }
            Op::MapArgs { args } => {
                if let Some(o) = r!(args).as_obj()
                    && let Kind::Arguments(a) = &mut self.heap.objs[o.0].kind
                {
                    let slots = &self.cur.code.param_slots;
                    a.env = self.cur.env;
                    a.slots = slots[..slots.len().min(a.elems.len())].to_vec();
                }
                return true;
            }
            Op::GetIter { is_async: false, it, src } => {
                let v = r!(src);
                let Some(o) = v.as_obj() else { return false };
                if !self.plain_array_iteration(o) {
                    return false;
                }
                let at = from(it);
                self.stack[at..at + 3].copy_from_slice(&[v, Value::EMPTY, Value::ZERO]);
                return true;
            }
            Op::ArraySpread { arr, src } => {
                let (Some(to), Some(o)) = (r!(arr).as_obj(), r!(src).as_obj()) else { return false };
                if !self.plain_array_iteration(o) {
                    return false;
                }
                let Kind::Array(items) = &self.heap.objs[o.0].kind else { return false };
                if items.iter().any(|v| v.is_empty()) {
                    return false;
                }
                // Both arrays are in the same place, so the copied one is taken out for a moment.
                let mut out = match &mut self.heap.objs[to.0].kind {
                    Kind::Array(a) if to != o => std::mem::take(a),
                    _ => return false,
                };
                let before = out.capacity();
                if let Kind::Array(items) = &self.heap.objs[o.0].kind {
                    out.extend_from_slice(items);
                }
                self.heap.charge((out.capacity() - before) * 8);
                self.heap.objs[to.0].kind = Kind::Array(out);
                return true;
            }
            Op::Add { dst, a, b } => {
                let parts = [r!(a), r!(b)];
                if !parts.iter().any(|v| v.is_string()) {
                    return false;
                }
                let Some(v) = self.glue(&parts) else { return false };
                (dst, v)
            }
            Op::Concat { dst, first, n } => {
                let mut parts = [Value::UNDEFINED; 16];
                let Some(parts) = parts.get_mut(..n as usize) else { return false };
                parts.copy_from_slice(&self.stack[from(first)..][..n as usize]);
                let Some(v) = self.glue(parts) else { return false };
                (dst, v)
            }
            Op::InstanceOf { dst, a, b } => {
                let Some(v) = self.quick_instance_of(r!(a), r!(b)) else { return false };
                (dst, Value::bool(v))
            }
            _ => unreachable!(),
        };
        self.stack[from(dst)] = v;
        // The register keeps it alive now.
        self.heap.temp.truncate(mark);
        true
    }
    /// Calls the getter that a property read found.
    #[inline(never)]
    fn call_getter_out(&mut self, getter: Value, this: Value, dst: R) -> Option<Pause> {
        let Kind::Accessor(g, _) = self.heap.objs[getter.as_accessor()?.0].kind else { return None };
        if g.is_undefined() {
            self.stack[self.cur.base + dst as usize] = g;
            return None;
        }
        let at = match self.push_call(g, this, &[]) {
            Ok(at) => at,
            Err(e) => return Some(Pause::Threw(e)),
        };
        if self.enter_plain(at, 0, dst, 0) {
            return Some(Pause::Moved);
        }
        self.call_out(at, 0, Value::UNDEFINED, dst)
    }
    fn glue(&mut self, parts: &[Value]) -> Option<Value> {
        if parts.iter().any(|v| v.is_object() || v.is_symbol()) {
            return None;
        }
        let (&first, rest) = parts.split_first()?;
        let mut all = self.to_str(first).ok()?;
        for &v in rest {
            let s = self.to_str(v).ok()?;
            all = self.concat(all, s).ok()?;
        }
        Some(Value::str(all))
    }
    /// `instanceof` for an ordinary function and a chain of prototypes without a proxy.
    fn quick_instance_of(&self, v: Value, c: Value) -> Option<bool> {
        let co = c.as_obj()?;
        let f = &self.heap.objs[co.0];
        if !matches!(f.kind, Kind::Function(_)) || f.flags & Obj::LAZY != 0 {
            return None;
        }
        // `Symbol.hasInstance` must come from `Function.prototype`, where it can't be replaced.
        let proto = self.intr(I::FunctionProto);
        let mut p = co;
        while p != proto {
            let ob = &self.heap.objs[p.0];
            if !matches!(ob.kind, Kind::Function(_)) || self.heap.find(ob.shape, atoms::sym_has_instance).is_some() {
                return None;
            }
            p = self.heap.proto_of(p).some()?;
        }
        let want = f.slots[self.heap.find(f.shape, atoms::prototype)?.0 as usize].as_obj()?;
        let Some(mut o) = v.as_obj() else { return Some(false) };
        for _ in 0..100 {
            if matches!(self.heap.objs[o.0].kind, Kind::Proxy(_)) {
                return None;
            }
            match self.heap.proto_of(o).some() {
                Some(p) if p == want => return Some(true),
                Some(p) => o = p,
                None => return Some(false),
            }
        }
        None
    }
    /// A call the fast loop can't make by itself: of a native function, a constructor or something rarer.
    #[inline(never)]
    fn call_out(&mut self, at: usize, mut argc: usize, nt: Value, dst: R) -> Option<Pause> {
        let base = self.cur.base;
        let r = if nt.is_undefined()
            && let Some(f) = self.stack[at].as_obj()
            && let Kind::Native(n) = &self.heap.objs[f.0].kind
        {
            // `f.call(x, ...)` needs no native function in between.
            if f == self.intr(I::FnCall) {
                self.stack[at] = self.stack[at + 1];
                if argc > 0 {
                    self.stack.copy_within(at + 2..at + 2 + argc, at + 1);
                    argc -= 1;
                } else {
                    self.stack[at + 1] = Value::UNDEFINED;
                }
                self.enter(at, argc, nt, dst, 0)
            } else {
                let n = *n;
                self.call_native(n.f, self.native_realm(&n, at), f, at, argc, nt).map(Some)
            }
        } else {
            self.enter_other(at, argc, nt, dst, 0)
        };
        match r {
            Ok(None) => Some(Pause::Moved),
            Ok(Some(v)) => {
                self.stack[base + dst as usize] = v;
                self.heap.temp.pop();
                None
            }
            Err(e) => Some(Pause::Threw(e)),
        }
    }
    /// The callback of a native loop returned `v`. `true`: its frame is ready for the next element. `false`: the native
    /// function has to see the result, and nothing has changed for it.
    #[inline]
    pub(crate) fn next_turn(&mut self, v: Value) -> bool {
        let Some(run) = self.runs.last_mut() else { return false };
        let i = run.i + 1;
        let Kind::Array(a) = &self.heap.objs[run.array.0].kind else { return false };
        let Some(&x) = a.get(i as usize) else { return false };
        if i >= run.n || x.is_empty() || self.heap.fuel <= 0 {
            return false;
        }
        match run.turn {
            Turn::Ignored => {}
            Turn::While(want) if self.heap.truthy(v) == want => {}
            Turn::While(_) => return false,
            Turn::Into(out) => {
                let known = self.heap.stored(out, v);
                let ob = self.heap.objs.open(known);
                let plain = ob.flags & (Obj::EXTENSIBLE | Obj::LEN_RO) == Obj::EXTENSIBLE
                    && ob.shape == self.realms[self.realm].array_shape
                    && self.clean_protos == self.heap.proto_epoch;
                match &mut ob.kind {
                    Kind::Array(to) if plain && (run.i as usize) < to.len() => to[run.i as usize] = v,
                    _ => return false,
                }
            }
        }
        self.heap.fuel -= 1;
        run.i = i;
        let f = &mut self.cur;
        // Blocks left by `return` take their environments with them.
        f.env = self.heap.env_above(f.env, f.envs);
        (f.pc, f.envs) = (0, 0);
        let (base, nregs) = (f.base, f.code.nregs as usize);
        let args = [x, Value::int(i as i32), run.array.into()];
        self.stack[base - 3] = x;
        self.stack[base..base + 3].copy_from_slice(&args);
        for r in &mut self.stack[base + 3.min(f.code.nparams as usize)..base + nregs.max(3)] {
            *r = Value::UNDEFINED;
        }
        true
    }
    /// Runs the current frame. `None`: the same frame goes on, but its environment may have changed.
    #[inline(always)]
    fn sprint_frame(&mut self) -> Option<Pause> {
        let Frame { mut env, base, .. } = self.cur;
        let code = &*self.cur.code;
        let mut pc = self.cur.pc as usize;
        let heap = &mut self.heap;
        let (below, regs) = self.stack.split_at_mut(base);
        let regs: &mut [Value; WINDOW] =
            regs.first_chunk_mut().expect("the stack ends with a spare window");
        let (ops, ics) = (&code.ops[..], &code.ics[..]);
        // Only a few operations ask about these two, and every call comes through here.
        macro_rules! realm {
            () => {
                self.realms[self.realm]
            };
        }
        // It sits right before the registers.
        macro_rules! this {
            () => {
                below[base - 1]
            };
        }
        macro_rules! stop {
            () => {{
                self.cur.pc = pc as u32;
                return Some(Pause::Stuck);
            }};
        }
        macro_rules! quick {
            ($op:expr) => {{
                self.cur.pc = pc as u32 + 1;
                if self.quick($op) {
                    return None;
                }
                self.cur.pc = pc as u32;
                return Some(Pause::Stuck);
            }};
        }
        macro_rules! r {
            ($i:expr) => {
                regs[$i as usize]
            };
        }
        macro_rules! near {
            ($op:expr, $else:expr) => {{
                if Vm::near(heap, &realm!(), &code.lits, regs, $op) {
                    pc += 1;
                    continue;
                }
                $else
            }};
        }
        // Integer arithmetic that falls back to floating point on overflow.
        macro_rules! arith {
            ($dst:expr, $a:expr, $b:expr, $int:path, $f:tt, $other:expr) => {{
                let (a, b): (Value, Value) = ($a, $b);
                r!($dst) = if let Some((x, y)) = a.ints(b)
                    && let Some(v) = $int(x, y)
                {
                    Value::int(v)
                } else if let Some((x, y)) = a.nums(b) {
                    Value::float(x $f y)
                } else {
                    $other
                }
            }};
        }
        macro_rules! bits {
            ($dst:expr, $a:expr, $b:expr, $f:expr) => {{
                let (a, b): (Value, Value) = ($a, $b);
                let (x, y) = if let Some(p) = a.ints(b) {
                    p
                } else if let Some((x, y)) = a.nums(b) {
                    (to_int32(x), to_int32(y))
                } else { stop!() };
                r!($dst) = $f(x, y);
            }};
        }
        macro_rules! modulo {
            ($dst:expr, $a:expr, $b:expr) => {
                match $a.ints($b) {
                    Some((x, y)) if x >= 0 && y > 0 => r!($dst) = Value::int(x % y),
                    _ => stop!(),
                }
            };
        }
        // The places where scripts can be interrupted and memory collected: jumps back and calls.
        macro_rules! burn {
            () => {{
                heap.fuel -= 1;
                if heap.fuel < 0 {
                    stop!();
                }
            }};
        }
        macro_rules! jump_if {
            ($cond:expr, $to:expr) => {
                if $cond {
                    let to = $to as usize;
                    if to <= pc {
                        burn!();
                    }
                    pc = to;
                    continue;
                }
            };
        }
        // A jump follows the comparison: either run it or skip it.
        macro_rules! compare_jump {
            ($op:expr, $a:expr, $b:expr) => {{
                let Some(v) = heap.compare($op, $a, $b) else { stop!() };
                pc += 1;
                if v && let Op::Jump { to } = ops[pc] {
                    jump_if!(true, to);
                }
                pc += 1;
                continue;
            }};
        }
        loop {
            match ops[pc] {
                Op::LoadInt { dst, v } => r!(dst) = Value::int(v),
                Op::LoadConst { dst, k } => r!(dst) = code.consts[k as usize],
                Op::Load { dst, v } => r!(dst) = lit(v),
                Op::Move { dst, src } => r!(dst) = r!(src),
                Op::LoadThis { dst } => {
                    if this!().is_empty() {
                        stop!();
                    }
                    r!(dst) = this!();
                }
                Op::LoadCallee { dst } => r!(dst) = Value::obj(self.cur.func),
                Op::LoadNewTarget { dst } => r!(dst) = self.cur.new_target,
                Op::CheckInit { src } => {
                    if r!(src).is_empty() {
                        stop!();
                    }
                }
                Op::LoadGlobal { dst, ic } => {
                    let v = realm!().recall(heap, ics[ic as usize].get());
                    if v.is_empty() {
                        stop!();
                    }
                    r!(dst) = v;
                }
                Op::StoreGlobal { src, ic } => {
                    let c = ics[ic as usize].get();
                    if c.shape == LEX {
                        let x = &mut realm!().lex_vals[c.slot as usize];
                        if x.value.is_empty() || x.is_const {
                            stop!();
                        }
                        x.value = r!(src);
                    } else {
                        let g = realm!().global;
                        if heap.objs[g.0].shape != c.shape {
                            stop!();
                        }
                        heap.objs[g.0].slots[c.slot as usize] = r!(src);
                    }
                }
                Op::LoadEnv { dst, depth, slot } => {
                    let v = heap.envs[heap.env_above(env, depth)].vars[slot as usize];
                    if v.is_empty() {
                        stop!();
                    }
                    r!(dst) = v;
                }
                Op::StoreEnv { src, depth, slot } => {
                    let e = heap.env_above(env, depth);
                    heap.envs[e].vars[slot as usize] = r!(src);
                }
                Op::GetProp { dst, obj, ic } => {
                    let o = r!(obj);
                    if !o.is_object() {
                        let v = realm!().recall_primitive(heap, o, &ics[ic as usize]);
                        if v.is_empty() || v.is_accessor() {
                            stop!();
                        }
                        r!(dst) = v;
                        pc += 1;
                        continue;
                    }
                    let v = heap.recall(o, &ics[ic as usize]);
                    if v.is_empty() {
                        stop!();
                    }
                    if v.is_accessor() {
                        burn!();
                        self.cur.pc = pc as u32 + 1;
                        return self.call_getter_out(v, o, dst);
                    }
                    r!(dst) = v;
                }
                Op::SetProp { obj, val, ic } => {
                    let Some(o) = r!(obj).as_obj() else { stop!() };
                    let (c, v) = (ics[ic as usize].get(), r!(val));
                    let known = heap.stored(o, v);
                    let ob = heap.objs.open(known);
                    if ob.shape != c.shape {
                        stop!();
                    } else if c.next == NONE {
                        ob.slots[c.slot as usize] = v;
                    } else if c.epoch == heap.proto_epoch && ob.flags & (Obj::IS_PROTO | Obj::LAZY) == 0 {
                        ob.slots.push(v);
                        ob.shape = c.next;
                        heap.keep_shape(c.next);
                        heap.charge(8);
                    } else {
                        stop!();
                    }
                }
                Op::GetLength { dst, obj, .. } => {
                    let v = r!(obj);
                    r!(dst) = if let Some(o) = v.as_obj() {
                        let ob = &heap.objs[o.0];
                        match &ob.kind {
                            Kind::Array(a) => Value::int(a.len() as i32),
                            // `length` of `arguments` is the first field.
                            Kind::Arguments(_) if realm!().args_shapes.contains(&ob.shape) => ob.slots[0],
                            _ => stop!(),
                        }
                    } else if let Some(s) = v.as_str() {
                        Value::int(heap.str_len(s) as i32)
                    } else {
                        stop!();
                    }
                }
                op @ Op::GetArg { dst, args, key } => {
                    let (Some(n), Some(i)) = (r!(args).as_int(), r!(key).as_int()) else { stop!() };
                    if i as u32 >= n as u32 || !code.strict && i < i32::from(code.nparams) {
                        quick!(op);
                    }
                    r!(dst) = below[base - 2 - n as usize + i as usize];
                }
                op @ Op::GetElem { dst, obj, key } => {
                    let (Some(o), Some(i)) = (r!(obj).as_obj(), r!(key).as_int()) else { near!(op, stop!()) };
                    r!(dst) = match &heap.objs[o.0].kind {
                        Kind::Array(a)
                            if let Some(&v) = a.get(i as usize)
                                && !v.is_empty() =>
                        {
                            v
                        }
                        Kind::Typed(t) if let Some(v) = heap.typed_fast(t, i as usize) => v,
                        Kind::Arguments(a) if a.elems.get(i as usize).is_some_and(|v| !v.is_empty()) => {
                            heap.arg_value(a, i as usize)
                        }
                        _ => near!(op, stop!()),
                    };
                }
                op @ Op::SetElem { obj, key, val } => {
                    let (Some(o), Some(i)) = (r!(obj).as_obj(), r!(key).as_int()) else { near!(op, stop!()) };
                    let (i, v) = (i as usize, r!(val));
                    let known = heap.stored(o, v);
                    let ob = heap.objs.open(known);
                    if let Kind::Array(a) = &mut ob.kind {
                        let n = a.len();
                        match a.get_mut(i) {
                            Some(x) if !x.is_empty() => *x = v,
                            None if i == n
                                && ob.flags & (Obj::EXTENSIBLE | Obj::LEN_RO) == Obj::EXTENSIBLE
                                && ob.shape == realm!().array_shape
                                && self.clean_protos == heap.proto_epoch =>
                            {
                                heap.array_push(o, v)
                            }
                            _ => stop!(),
                        }
                    } else if !heap.typed_put(o, i, v) {
                        stop!();
                    }
                }
                op @ Op::Add { dst, a, b } => {
                    if let (Some(x), Some(y)) = (r!(a).as_str(), r!(b).as_str()) {
                        if let Some(s) = heap.joined(x, y) {
                            r!(dst) = s.into();
                            pc += 1;
                            continue;
                        }
                        if heap.str_len(x) + heap.str_len(y) <= MAX_LEN {
                            let mark = heap.temp.len();
                            r!(dst) = heap.concat(x, y).into();
                            heap.temp.truncate(mark);
                            pc += 1;
                            continue;
                        }
                    }
                    arith!(dst, r!(a), r!(b), i32::checked_add, +, near!(op, quick!(op)))
                }
                Op::Sub { dst, a, b } => arith!(dst, r!(a), r!(b), i32::checked_sub, -, stop!()),
                op @ Op::AddI { dst, a, i } => {
                    arith!(dst, r!(a), Value::int(i as i32), i32::checked_add, +, near!(op, stop!()))
                }
                Op::SubI { dst, a, i } => {
                    arith!(dst, r!(a), Value::int(i as i32), i32::checked_sub, -, stop!())
                }
                Op::Inc { dst, src } => {
                    arith!(dst, r!(src), Value::int(1), i32::checked_add, +, stop!())
                }
                Op::Dec { dst, src } => {
                    arith!(dst, r!(src), Value::int(1), i32::checked_sub, -, stop!())
                }
                Op::Mul { dst, a, b } => arith!(dst, r!(a), r!(b), mul, *, stop!()),
                Op::MulI { dst, a, i } => arith!(dst, r!(a), Value::int(i as i32), mul, *, stop!()),
                Op::Div { dst, a, b } => {
                    let Some((x, y)) = r!(a).nums(r!(b)) else { stop!() };
                    r!(dst) = Value::num(x / y);
                }
                Op::Mod { dst, a, b } => modulo!(dst, r!(a), r!(b)),
                Op::ModI { dst, a, i } => modulo!(dst, r!(a), Value::int(i as i32)),
                Op::BitAnd { dst, a, b } => bits!(dst, r!(a), r!(b), |x, y| Value::int(x & y)),
                Op::BitAndI { dst, a, i } => {
                    bits!(dst, r!(a), Value::int(i as i32), |x, y| Value::int(x & y))
                }
                Op::BitOr { dst, a, b } => bits!(dst, r!(a), r!(b), |x, y| Value::int(x | y)),
                Op::BitOrI { dst, a, i } => {
                    bits!(dst, r!(a), Value::int(i as i32), |x, y| Value::int(x | y))
                }
                Op::BitXor { dst, a, b } => bits!(dst, r!(a), r!(b), |x, y| Value::int(x ^ y)),
                Op::Shl { dst, a, b } => bits!(dst, r!(a), r!(b), shl),
                Op::ShlI { dst, a, i } => bits!(dst, r!(a), Value::int(i as i32), shl),
                Op::Sar { dst, a, b } => bits!(dst, r!(a), r!(b), sar),
                Op::SarI { dst, a, i } => bits!(dst, r!(a), Value::int(i as i32), sar),
                Op::Shr { dst, a, b } => bits!(dst, r!(a), r!(b), shr),
                Op::ShrI { dst, a, i } => bits!(dst, r!(a), Value::int(i as i32), shr),
                Op::BitNot { dst, src } => {
                    let Some(i) = r!(src).as_int() else { stop!() };
                    r!(dst) = Value::int(!i);
                }
                Op::Neg { dst, src } => {
                    let Some(f) = r!(src).as_num() else { stop!() };
                    r!(dst) = Value::num(-f);
                }
                Op::ToNumber { dst, src } | Op::ToNumeric { dst, src } => {
                    let v = r!(src);
                    if !v.is_number() {
                        stop!();
                    }
                    r!(dst) = v;
                }
                Op::ToText { dst, src } => {
                    let v = r!(src);
                    if v.is_object() || v.is_symbol() {
                        stop!();
                    }
                    r!(dst) = v;
                }
                Op::Cmp { op, dst, a, b } => {
                    let Some(v) = heap.compare(op, r!(a), r!(b)) else { stop!() };
                    r!(dst) = Value::bool(v);
                }
                Op::Not { dst, src } => r!(dst) = Value::bool(!heap.truthy(r!(src))),
                Op::CmpJump { op, a, b } => compare_jump!(op, r!(a), r!(b)),
                Op::CmpJumpI { op, a, i } => compare_jump!(op, r!(a), Value::int(i as i32)),
                Op::Jump { to } => jump_if!(true, to),
                Op::JumpIf { c, to } => jump_if!(heap.truthy(r!(c)), to),
                Op::JumpIfNot { c, to } => jump_if!(!heap.truthy(r!(c)), to),
                Op::JumpNullish { c, to } => jump_if!(r!(c).is_nullish(), to),
                Op::JumpNotNullish { c, to } => jump_if!(!r!(c).is_nullish(), to),
                Op::JumpUndef { c, to } => jump_if!(r!(c).is_undefined(), to),
                Op::JumpNotUndef { c, to } => jump_if!(!r!(c).is_undefined(), to),
                Op::PushEnv { n, undef } => {
                    env = heap.new_env(env, Slots::vars(n as usize, undef as usize));
                    self.cur.env = env;
                    self.cur.envs += 1;
                }
                Op::PopEnv { n } => {
                    env = heap.env_above(env, n);
                    self.cur.env = env;
                    self.cur.envs -= n;
                }
                Op::CopyEnv => {
                    let e = &heap.envs[env];
                    let (parent, vars) = (e.parent, e.vars.clone());
                    env = heap.new_env(parent, vars);
                    self.cur.env = env;
                }
                op @ (Op::NewObject { .. }
                | Op::ObjLit { .. }
                | Op::NewArray { .. }
                | Op::GetPrivate { .. }
                | Op::SetPrivate { .. }
                | Op::Typeof { .. }
                | Op::In { .. }) => near!(op, stop!()),
                op @ Op::Concat { .. } => near!(op, quick!(op)),
                op @ (Op::Closure { .. }
                | Op::GetIter { is_async: false, .. }
                | Op::ArraySpread { .. }
                | Op::MapArgs { .. }
                | Op::InstanceOf { .. }) => quick!(op),
                Op::RequireObj { src } => {
                    if r!(src).is_nullish() {
                        stop!();
                    }
                }
                Op::ToKey { dst, src } => {
                    let v = r!(src);
                    if !(v.is_int() || v.is_string() || v.is_symbol()) {
                        stop!();
                    }
                    r!(dst) = v;
                }
                Op::ArrayPush { arr, val } => {
                    if let Some(o) = r!(arr).as_obj() {
                        heap.array_push(o, r!(val));
                    }
                }
                Op::DefField { obj, val, ic } => {
                    let Some(o) = r!(obj).as_obj() else { stop!() };
                    let (c, ob) = (ics[ic as usize].get(), &mut heap.objs[o.0]);
                    if ob.shape != c.shape || ob.flags & (Obj::IS_PROTO | Obj::LAZY) != 0 {
                        stop!();
                    }
                    ob.slots.push(r!(val));
                    ob.shape = c.next;
                    heap.charge(8);
                }
                Op::StoreEnvChecked { src, depth, slot } => {
                    let v = r!(src);
                    let e = heap.env_above(env, depth);
                    let var = &mut heap.envs[e].vars[slot as usize];
                    if var.is_empty() {
                        stop!();
                    }
                    *var = v;
                }
                // The next element of an ordinary array. The operation after this one handles the end.
                Op::IterNext { dst, it } => {
                    let (o, next, i) = (r!(it), r!(it + 1), r!(it + 2));
                    if let (Some(o), true, Some(i)) = (o.as_obj(), next.is_empty(), i.as_int())
                        && let Kind::Array(a) = &heap.objs[o.0].kind
                    {
                        match a.get(i as usize) {
                            Some(&v) if !v.is_empty() => {
                                r!(dst) = v;
                                r!(it + 2) = Value::int(i + 1);
                                pc += 1;
                            }
                            None => {
                                r!(it) = Value::UNDEFINED;
                                r!(dst) = Value::UNDEFINED;
                            }
                            _ => stop!(),
                        }
                    } else {
                        stop!();
                    }
                }
                Op::IterClose { it, .. } => {
                    // Finished already, or an array, which has nothing to close.
                    if r!(it).is_object() && !(r!(it + 1).is_empty() && r!(it + 2).is_int()) {
                        stop!();
                    }
                    r!(it) = Value::UNDEFINED;
                }
                Op::Call { dst, base: b, argc } => {
                    burn!();
                    let argc = argc as usize;
                    if let Some(f) = r!(b).as_obj()
                        && let Kind::Native(Native { quick: Some(f), .. }) = heap.objs[f.0].kind
                    {
                        let (first, mark) = (b as usize + 2, heap.temp.len());
                        if let Some(v) = f(heap, r!(b + 1), &regs[first..first + argc]) {
                            heap.temp.truncate(mark);
                            r!(dst) = v;
                            pc += 1;
                            continue;
                        }
                    }
                    self.cur.pc = pc as u32 + 1;
                    let at = base + b as usize;
                    if self.enter_plain(at, argc, dst, 0) {
                        return Some(Pause::Moved);
                    }
                    return self.call_out(at, argc, Value::UNDEFINED, dst);
                }
                Op::New { dst, base: b, argc } => {
                    let at = base + b as usize;
                    let f = r!(b);
                    burn!();
                    if !self.is_constructor(f) {
                        stop!();
                    }
                    self.cur.pc = pc as u32 + 1;
                    return self.call_out(at, argc as usize, f, dst);
                }
                Op::Return { src } => {
                    let mut v = r!(src);
                    if code.is_async || code.is_gen {
                        stop!();
                    }
                    if self.cur.flags & F_CTOR != 0 && !v.is_object() {
                        if code.derived {
                            stop!();
                        }
                        v = this!();
                    }
                    if self.cur.flags & F_RUN != 0 && self.next_turn(v) {
                        return None;
                    }
                    if self.pop_frame() {
                        return Some(Pause::Done(v));
                    }
                    self.stack[self.cur.base + self.last_dst as usize] = v;
                    return Some(Pause::Moved);
                }
                // Listed one by one: with no `_` the jump table needs no range check.
                Op::LoadImport { .. }
                | Op::PushWith { .. }
                | Op::PushVarObj
                | Op::WithHas { .. }
                | Op::WithCheck { .. }
                | Op::HideVarObj { .. }
                | Op::LoadGlobalTypeof { .. }
                | Op::LoadGlobalK { .. }
                | Op::StoreGlobalK { .. }
                | Op::HasGlobal { .. }
                | Op::StoreGlobalStrict { .. }
                | Op::InitGlobalLex { .. }
                | Op::DeclGlobals
                | Op::DefGlobalFn { .. }
                | Op::DeclEvalVar { .. }
                | Op::DeleteName { .. }
                | Op::ThrowConst
                | Op::ThrowError { .. }
                | Op::GetSuper { .. }
                | Op::SetSuper { .. }
                | Op::HasPrivate { .. }
                | Op::DefPrivate { .. }
                | Op::NewPrivate { .. }
                | Op::Delete { .. }
                | Op::DeleteSuper
                                | Op::Exp { .. }
                | Op::CallSpread { .. }
                | Op::NewSpread { .. }
                | Op::SuperCall { .. }
                | Op::SuperCallSpread { .. }
                | Op::InitFields { .. }
                | Op::BindThis { .. }
                | Op::BindThisEnv { .. }
                | Op::CallEval { .. }
                | Op::Ext(..)
                | Op::Throw { .. }
                                | Op::ArrayHole { .. }
                                                | Op::DefElem { .. }
                | Op::DefMethod { .. }
                | Op::SetProto { .. }
                | Op::Data { .. }
                | Op::CopyProps { .. }
                | Op::RestObj { .. }
                | Op::SetHome { .. }
                | Op::SetFnName { .. }
                | Op::ClassCreate { .. }
                | Op::SetFields { .. }
                | Op::RegExp { .. }
                | Op::TemplateObj { .. }
                                | Op::ImportMeta { .. }
                | Op::ImportCall { .. }
                | Op::GetIter { is_async: true, .. }
                                | Op::IterCall { .. }
                | Op::IterUnpack { .. }
                                | Op::IterReturn { .. }
                | Op::CheckObject { .. }
                | Op::IterRest { .. }
                | Op::ForInStart { .. }
                | Op::ForInNext { .. }
                | Op::GenStart
                | Op::Yield { .. }
                | Op::Await { .. }
                | Op::Delegate { .. }
                | Op::YieldRaw { .. }
                | Op::AddResource { .. }
                | Op::DisposeNext { .. }
                | Op::Suppress { .. } => stop!(),
            }
            pc += 1;
        }
    }
}
