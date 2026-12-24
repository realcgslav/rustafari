//! A short loop for the most common simple operations.
//!
//! The compiler can't keep the state of the huge main loop in CPU registers, so merely moving on to the next
//! operation costs more there than adding two numbers. This loop holds only what can't throw,
//! plus plain calls between script functions. Everything else, including rare variants of the same operations,
//! is left to the main loop.

use crate::code::{Cond, Ic, Op, R};
use crate::heap::{Heap, NONE, WEC};
use crate::interp::{F_CTOR, Frame, LEX, Realm, Vm, lit};
use crate::object::{Kind, Obj};
use crate::value::Value;
use std::cell::Cell;

/// The result of a comparison that needs no conversion and no reading of strings.
#[inline(always)]
fn compare(op: Cond, a: Value, b: Value) -> Option<bool> {
    if let (Some(x), Some(y)) = (a.as_int(), b.as_int()) {
        return Some(op.holds(&x, &y));
    }
    if let (Some(x), Some(y)) = (a.as_num(), b.as_num()) {
        return Some(op.holds(&x, &y));
    }
    let same = match op {
        Cond::StrictEq | Cond::StrictNe if a == b => true,
        // Different string or bigint ids can stand for equal values.
        Cond::StrictEq | Cond::StrictNe if !(a.is_string() && b.is_string() || a.is_bigint() && b.is_bigint()) => false,
        Cond::Eq | Cond::Ne if a.is_nullish() && b.is_nullish() => true,
        _ => return None,
    };
    Some(same == matches!(op, Cond::StrictEq | Cond::Eq))
}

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

impl Heap {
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
        } else if c.epoch == self.proto_epoch {
            self.objs[c.holder.0].slots[c.slot as usize]
        } else {
            Value::EMPTY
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

/// Why the fast loop stopped.
pub(crate) enum Pause {
    /// The next operation belongs to the main loop.
    Stuck,
    /// The same, and another frame may be current now.
    Moved,
    /// The function called from Rust returned.
    Done(Value),
}

impl Vm {
    /// Runs simple operations from where the current frame stands, up to the first one it can't handle, and leaves
    /// the state from before that one.
    #[inline(never)]
    pub(crate) fn sprint(&mut self, mark: usize) -> Pause {
        let mut moved = false;
        loop {
            match self.sprint_frame(mark) {
                None => {}
                Some(Pause::Moved) => moved = true,
                Some(Pause::Stuck) if moved => return Pause::Moved,
                Some(p) => return p,
            }
        }
    }
    /// Operations that create something or change the environment. None of them can throw or collect memory.
    #[inline(never)]
    fn create(&mut self, op: Op) {
        let base = self.cur.base;
        let from = |first: R| base + first as usize;
        let (dst, o) = match op {
            Op::PushEnv { n, undef } => {
                let mut vars = vec![Value::EMPTY; n as usize].into_boxed_slice();
                vars[..undef as usize].fill(Value::UNDEFINED);
                self.cur.env = self.heap.new_env(self.cur.env, vars);
                self.cur.envs += 1;
                return;
            }
            Op::PopEnv { n } => {
                self.cur.env = self.heap.env_above(self.cur.env, n);
                self.cur.envs -= n;
                return;
            }
            Op::CopyEnv => {
                let e = &self.heap.envs[self.cur.env];
                let (parent, vars) = (e.parent, e.vars.clone());
                self.cur.env = self.heap.new_env(parent, vars);
                return;
            }
            Op::NewObject { dst } => {
                let shape = self.realms[self.realm].object_shape;
                (dst, self.heap.new_obj_shaped(shape, Vec::new(), Kind::Ordinary))
            }
            Op::ObjLit { dst, first, lit } => {
                let l = &self.cur.code.lits[lit as usize];
                if l.shape.get() == NONE {
                    let mut s = self.realms[self.realm].object_shape;
                    for &k in &l.keys {
                        s = self.heap.shape_add(s, k, WEC);
                    }
                    l.shape.set(s);
                }
                let slots = self.stack[from(first)..][..l.keys.len()].to_vec();
                (dst, self.heap.new_obj_shaped(l.shape.get(), slots, Kind::Ordinary))
            }
            Op::NewArray { dst, first, n } => {
                let items = self.stack[from(first)..][..n as usize].to_vec();
                (dst, self.new_array(items))
            }
            Op::Closure { dst, f } => {
                let t = self.cur.code.funcs[f as usize].clone();
                (dst, self.new_closure(t))
            }
            _ => unreachable!(),
        };
        self.stack[from(dst)] = Value::obj(o);
    }
    /// Runs the current frame. `None`: the same frame goes on, but its environment may have changed.
    #[inline(always)]
    fn sprint_frame(&mut self, mark: usize) -> Option<Pause> {
        let Frame { env, base, .. } = self.cur;
        let code = &*self.cur.code;
        let mut pc = self.cur.pc as usize;
        let heap = &mut self.heap;
        // `this` sits right before the registers.
        let (this, regs) = self.stack[base - 1..base + code.nregs as usize].split_first_mut().unwrap();
        let ops = &code.ops[..];
        macro_rules! stop {
            () => {{
                self.cur.pc = pc as u32;
                return Some(Pause::Stuck);
            }};
        }
        macro_rules! r {
            ($i:expr) => {
                regs[$i as usize]
            };
        }
        // Integer arithmetic that falls back to floating point on overflow.
        macro_rules! arith {
            ($dst:expr, $a:expr, $b:expr, $int:ident, $f:tt) => {{
                let (a, b): (Value, Value) = ($a, $b);
                r!($dst) = if let (Some(x), Some(y)) = (a.as_int(), b.as_int())
                    && let Some(v) = x.$int(y)
                {
                    Value::int(v)
                } else if let (Some(x), Some(y)) = (a.as_num(), b.as_num()) {
                    Value::num(x $f y)
                } else {
                    stop!();
                }
            }};
        }
        macro_rules! bits {
            ($dst:expr, $a:expr, $b:expr, $f:expr) => {{
                let (Some(x), Some(y)) = (r!($a).as_int(), r!($b).as_int()) else { stop!() };
                r!($dst) = $f(x, y);
            }};
        }
        macro_rules! jump_if {
            ($cond:expr, $to:expr) => {
                if $cond {
                    pc = $to as usize;
                    continue;
                }
            };
        }
        // The place where scripts can be interrupted and memory collected.
        macro_rules! burn {
            () => {{
                if heap.fuel <= 0 {
                    stop!();
                }
                heap.fuel -= 1;
                heap.temp.truncate(mark);
            }};
        }
        loop {
            match ops[pc] {
                Op::LoadInt { dst, v } => r!(dst) = Value::int(v),
                Op::LoadConst { dst, k } => r!(dst) = code.consts[k as usize],
                Op::Load { dst, v } => r!(dst) = lit(v),
                Op::Move { dst, src } => r!(dst) = r!(src),
                Op::LoadThis { dst } => {
                    if this.is_empty() {
                        stop!();
                    }
                    r!(dst) = *this;
                }
                Op::LoadCallee { dst } => r!(dst) = Value::obj(self.cur.func),
                Op::LoadNewTarget { dst } => r!(dst) = self.cur.new_target,
                Op::CheckInit { src } => {
                    if r!(src).is_empty() {
                        stop!();
                    }
                }
                Op::LoadGlobal { dst, ic } => {
                    let v = self.realms[self.realm].recall(heap, code.ics[ic as usize].get());
                    if v.is_empty() {
                        stop!();
                    }
                    r!(dst) = v;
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
                    let v = heap.recall(r!(obj), &code.ics[ic as usize]);
                    if v.is_empty() || v.is_accessor() {
                        stop!();
                    }
                    r!(dst) = v;
                }
                Op::SetProp { obj, val, ic } => {
                    let Some(o) = r!(obj).as_obj() else { stop!() };
                    let (c, ob) = (code.ics[ic as usize].get(), &mut heap.objs[o.0]);
                    if ob.shape != c.shape {
                        stop!();
                    } else if c.next == NONE {
                        ob.slots[c.slot as usize] = r!(val);
                    } else if c.epoch == heap.proto_epoch && ob.flags & (Obj::IS_PROTO | Obj::LAZY) == 0 {
                        ob.slots.push(r!(val));
                        ob.shape = c.next;
                        heap.charge(8);
                    } else {
                        stop!();
                    }
                }
                Op::GetLength { dst, obj, .. } => {
                    let v = r!(obj);
                    r!(dst) = if let Some(o) = v.as_obj()
                        && let Kind::Array(a) = &heap.objs[o.0].kind
                    {
                        Value::int(a.len() as i32)
                    } else if let Some(s) = v.as_str() {
                        Value::int(heap.str_len(s) as i32)
                    } else {
                        stop!();
                    }
                }
                Op::GetElem { dst, obj, key } => {
                    let (Some(o), Some(i)) = (r!(obj).as_obj(), r!(key).as_int()) else { stop!() };
                    r!(dst) = match &heap.objs[o.0].kind {
                        Kind::Array(a) if let Some(&v) = a.get(i as usize) && !v.is_empty() => v,
                        Kind::Typed(t) if let Some(v) = heap.typed_fast(t, i as usize) => v,
                        _ => stop!(),
                    };
                }
                Op::SetElem { obj, key, val } => {
                    let (Some(o), Some(i)) = (r!(obj).as_obj(), r!(key).as_int()) else { stop!() };
                    let (i, v) = (i as usize, r!(val));
                    let ob = &mut heap.objs[o.0];
                    if let Kind::Array(a) = &mut ob.kind {
                        let n = a.len();
                        match a.get_mut(i) {
                            Some(x) if !x.is_empty() => *x = v,
                            None if i == n
                                && ob.flags & (Obj::EXTENSIBLE | Obj::LEN_RO) == Obj::EXTENSIBLE
                                && ob.shape == self.realms[self.realm].array_shape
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
                Op::Add { dst, a, b } => arith!(dst, r!(a), r!(b), checked_add, +),
                Op::Sub { dst, a, b } => arith!(dst, r!(a), r!(b), checked_sub, -),
                Op::AddI { dst, a, i } => arith!(dst, r!(a), Value::int(i as i32), checked_add, +),
                Op::SubI { dst, a, i } => arith!(dst, r!(a), Value::int(i as i32), checked_sub, -),
                Op::Inc { dst, src } => arith!(dst, r!(src), Value::int(1), checked_add, +),
                Op::Dec { dst, src } => arith!(dst, r!(src), Value::int(1), checked_sub, -),
                Op::Mul { dst, a, b } => {
                    let (a, b) = (r!(a), r!(b));
                    r!(dst) = if let (Some(x), Some(y)) = (a.as_int(), b.as_int())
                        && let Some(v) = x.checked_mul(y)
                        // Zero may need a minus sign.
                        && v != 0
                    {
                        Value::int(v)
                    } else if let (Some(x), Some(y)) = (a.as_num(), b.as_num()) {
                        Value::num(x * y)
                    } else {
                        stop!();
                    }
                }
                Op::Div { dst, a, b } => {
                    let (Some(x), Some(y)) = (r!(a).as_num(), r!(b).as_num()) else { stop!() };
                    r!(dst) = Value::num(x / y);
                }
                Op::Mod { dst, a, b } => match (r!(a).as_int(), r!(b).as_int()) {
                    (Some(x), Some(y)) if x >= 0 && y > 0 => r!(dst) = Value::int(x % y),
                    _ => stop!(),
                },
                Op::BitAnd { dst, a, b } => bits!(dst, a, b, |x, y| Value::int(x & y)),
                Op::BitOr { dst, a, b } => bits!(dst, a, b, |x, y| Value::int(x | y)),
                Op::BitXor { dst, a, b } => bits!(dst, a, b, |x, y| Value::int(x ^ y)),
                Op::Shl { dst, a, b } => bits!(dst, a, b, |x: i32, y: i32| Value::int(x.wrapping_shl(y as u32))),
                Op::Sar { dst, a, b } => bits!(dst, a, b, |x: i32, y: i32| Value::int(x.wrapping_shr(y as u32))),
                Op::Shr { dst, a, b } => bits!(dst, a, b, |x: i32, y: i32| Value::num((x as u32).wrapping_shr(y as u32) as f64)),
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
                Op::Cmp { op, dst, a, b } => {
                    let Some(v) = compare(op, r!(a), r!(b)) else { stop!() };
                    r!(dst) = Value::bool(v);
                }
                Op::Not { dst, src } => r!(dst) = Value::bool(!heap.truthy(r!(src))),
                Op::CmpJump { op, when, a, b } => {
                    let Some(v) = compare(op, r!(a), r!(b)) else { stop!() };
                    // A jump follows the comparison: either run it or skip it.
                    pc = match ops[pc + 1] {
                        Op::Jump { to } if v == when => to as usize,
                        _ => pc + 2,
                    };
                    continue;
                }
                Op::Jump { to } => jump_if!(true, to),
                Op::JumpIf { c, to } => jump_if!(heap.truthy(r!(c)), to),
                Op::JumpIfNot { c, to } => jump_if!(!heap.truthy(r!(c)), to),
                Op::JumpNullish { c, to } => jump_if!(r!(c).is_nullish(), to),
                Op::JumpNotNullish { c, to } => jump_if!(!r!(c).is_nullish(), to),
                Op::JumpUndef { c, to } => jump_if!(r!(c).is_undefined(), to),
                Op::JumpNotUndef { c, to } => jump_if!(!r!(c).is_undefined(), to),
                Op::LoopHead => burn!(),
                op @ (Op::PushEnv { .. }
                | Op::PopEnv { .. }
                | Op::CopyEnv
                | Op::NewObject { .. }
                | Op::ObjLit { .. }
                | Op::NewArray { .. }
                | Op::Closure { .. }) => {
                    self.cur.pc = pc as u32 + 1;
                    self.create(op);
                    return None;
                }
                Op::Call { dst, base: b, argc } => {
                    burn!();
                    self.cur.pc = pc as u32 + 1;
                    if !self.enter_plain(base + b as usize, argc as usize, dst, 0) {
                        stop!();
                    }
                    return Some(Pause::Moved);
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
                        v = *this;
                    }
                    if self.pop_frame() {
                        return Some(Pause::Done(v));
                    }
                    self.stack[self.cur.base + self.last_dst as usize] = v;
                    return Some(Pause::Moved);
                }
                _ => stop!(),
            }
            pc += 1;
        }
    }
}
