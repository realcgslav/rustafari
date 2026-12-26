//! One walk over the body of a function: it checks the types and, when asked for, writes the code for the interpreter.
//!
//! A module is checked as a whole when it is compiled, because the standard wants errors at that moment, and a function
//! gets its code at its first call. Both are the same walk, so there is one place that knows the operations.
//!
//! The operand stack exists only here. A value on it is a local variable, a constant, or something calculated, which
//! lies in the register that belongs to its place on the stack. So `local.get` and constants write no code, and the
//! operation that consumes them reads the variable directly. When a variable changes while its old value still waits on
//! the stack, that value moves to its own register first. At every place where paths meet, values are in their own registers.

use crate::code::{Catch, Code, FuncCode, Op, slow};
use crate::exec::Instr;
use crate::module::Module;
use crate::num::atomic_size;
use crate::probe;
use crate::simd::{self, Kind as Field};
use crate::types::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Loc {
    /// In the register `slot` of the value.
    Own,
    Local(u16),
    Const(u64),
}
#[derive(Clone, Copy, Debug)]
struct Val {
    /// `None` after an unconditional jump, where the standard allows any type.
    ty: Option<ValType>,
    slot: u32,
    loc: Loc,
}
impl Val {
    fn slots(&self) -> u32 {
        self.ty.map_or(1, |t| t.slots())
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Func,
    Block,
    Loop,
    If,
    Else,
    TryTable,
    /// The older form of exceptions, which many programs still have.
    Try,
    Catch,
    CatchAll,
}

struct Frame<'m> {
    kind: Kind,
    params: &'m [ValType],
    results: &'m [ValType],
    /// The height of the stack below the parameters, in values and in registers.
    height: usize,
    slot: u32,
    /// Where the stack of the block begins. One further than `slot` in a `catch`, which keeps its exception there.
    inner: u32,
    /// Behind an unconditional jump.
    dead: bool,
    /// Whether the block itself can be reached.
    entered: bool,
    start: u32,
    /// Jumps to the end of the block that wait for its address.
    exits: Vec<u32>,
    /// The jump of an `if` to its `else`.
    otherwise: Option<u32>,
    /// What a `try_table` catches: the tag, the label and whether it wants the exception itself.
    catches: Vec<(u32, u32, bool)>,
}

/// A comparison that was just written, so that a jump can take it over.
#[derive(Clone, Copy)]
enum Test {
    /// The kind counts from `Eq32`, or for a constant from `EqI32`.
    Int { wide: bool, kind: u8, b: u16, c: Operand },
    Float { wide: bool, kind: u8, not: bool, b: u16, c: u16 },
}
#[derive(Clone, Copy)]
enum Operand {
    Reg(u16),
    Imm(i32),
}
const EQ: u8 = 0;
const NE: u8 = 1;
const LTS: u8 = 2;
const LTU: u8 = 3;
/// With a register: less or equal. With a constant: greater.
const LES: u8 = 4;
const LEU: u8 = 5;
const GTS: u8 = 4;
const GTU: u8 = 5;

impl Test {
    fn negated(self) -> Option<Test> {
        Some(match self {
            Test::Float { wide, kind, not, b, c } => Test::Float { wide, kind, not: !not, b, c },
            Test::Int { wide, kind, b, c: Operand::Reg(c) } => {
                let (kind, b, c) = match kind {
                    EQ => (NE, b, c),
                    NE => (EQ, b, c),
                    // not (b < c) is c <= b.
                    LTS => (LES, c, b),
                    LTU => (LEU, c, b),
                    LES => (LTS, c, b),
                    _ => (LTU, c, b),
                };
                Test::Int { wide, kind, b, c: Operand::Reg(c) }
            }
            Test::Int { wide, kind, b, c: Operand::Imm(c) } => {
                let (kind, c) = match kind {
                    EQ => (NE, c),
                    NE => (EQ, c),
                    // not (b < c) is b > c - 1, as long as nothing is below c.
                    LTS => (GTS, c.checked_sub(1)?),
                    LTU if c != 0 => (GTU, c.checked_sub(1)?),
                    GTS => (LTS, c.checked_add(1)?),
                    GTU if c != -1 => (LTU, c.checked_add(1)?),
                    _ => return None,
                };
                Test::Int { wide, kind, b, c: Operand::Imm(c) }
            }
        })
    }
    /// The operation that writes the answer to a register.
    fn set(self, dst: u16) -> Op {
        use Code::*;
        match self {
            Test::Int { wide, kind, b, c } => {
                let (table, c) = match (c, wide) {
                    (Operand::Reg(c), false) => ([Eq32, Ne32, LtS32, LtU32, LeS32, LeU32], c as u32),
                    (Operand::Reg(c), true) => ([Eq64, Ne64, LtS64, LtU64, LeS64, LeU64], c as u32),
                    (Operand::Imm(c), false) => ([EqI32, NeI32, LtSI32, LtUI32, GtSI32, GtUI32], c as u32),
                    (Operand::Imm(c), true) => ([EqI64, NeI64, LtSI64, LtUI64, GtSI64, GtUI64], c as u32),
                };
                Op::new(table[kind as usize], dst, b, c)
            }
            Test::Float { wide, kind, not, b, c } => {
                let table = if wide { [EqF64, LtF64, LeF64] } else { [EqF32, LtF32, LeF32] };
                Op::new(table[kind as usize], dst, b, c).with(not as u8)
            }
        }
    }
    /// The jump taken when the answer is yes.
    fn jump(self) -> Op {
        use Code::*;
        match self {
            Test::Int { wide, kind, b, c } => {
                let (table, c) = match (c, wide) {
                    (Operand::Reg(c), false) => ([BrEq32, BrNe32, BrLtS32, BrLtU32, BrLeS32, BrLeU32], c),
                    (Operand::Reg(c), true) => ([BrEq64, BrNe64, BrLtS64, BrLtU64, BrLeS64, BrLeU64], c),
                    (Operand::Imm(c), false) => ([BrEqI32, BrNeI32, BrLtSI32, BrLtUI32, BrGtSI32, BrGtUI32], c as u16),
                    (Operand::Imm(c), true) => ([BrEqI64, BrNeI64, BrLtSI64, BrLtUI64, BrGtSI64, BrGtUI64], c as u16),
                };
                Op::new(table[kind as usize], b, c, 0u32)
            }
            Test::Float { wide, kind, not, b, c } => {
                let table = match (wide, not) {
                    (false, false) => [BrEqF32, BrLtF32, BrLeF32],
                    (false, true) => [BrNotEqF32, BrNotLtF32, BrNotLeF32],
                    (true, false) => [BrEqF64, BrLtF64, BrLeF64],
                    (true, true) => [BrNotEqF64, BrNotLtF64, BrNotLeF64],
                };
                Op::new(table[kind as usize], b, c, 0u32)
            }
        }
    }
}

/// The last operation written, as long as nothing can jump behind it. Its result is in the register `a`.
#[derive(Clone, Copy)]
struct Last {
    at: usize,
    test: Option<Test>,
}

/// Lists that every walk needs, kept for the next one.
#[derive(Default)]
pub(crate) struct Room {
    locals: Vec<ValType>,
    vals: Vec<Val>,
}

struct Walk<'m, const WRITE: bool> {
    m: &'m Module,
    r: Reader<'m>,
    locals: Vec<ValType>,
    /// The register of each local variable.
    places: Vec<u16>,
    vals: Vec<Val>,
    frames: Vec<Frame<'m>>,
    /// Whether the code being read can be reached. What can't isn't written.
    live: bool,
    ops: Vec<Op>,
    catches: Vec<Catch>,
    last: Option<Last>,
    /// The place behind a [`Code::Copy`] that another one can join.
    copied: u32,
    /// No value below this height is a local variable.
    settled: usize,
    /// The highest register used.
    highest: u32,
    /// The function has more registers than 16 bits can name.
    too_big: bool,
}

/// Checks a function.
pub(crate) fn check(m: &Module, f: u32, room: &mut Room) -> Res<()> {
    let mut w = Walk::<false>::new(m, f, room);
    let out = w.run(f);
    (room.locals, room.vals) = (w.locals, w.vals);
    out
}

/// The code of a function that has been checked. `None`: it needs more registers than an operation can name.
pub(crate) fn translate(m: &Module, f: u32) -> Option<FuncCode> {
    let mut w = Walk::<true>::new(m, f, &mut Room::default());
    w.run(f).ok()?;
    if !probe::jumps() {
        probe::spread(&mut w.ops, &mut w.catches);
    }
    (!w.too_big).then(|| FuncCode { ops: w.ops.iter().map(Instr::new).collect(), regs: w.highest + 2, catches: w.catches.into() })
}

const I32: ValType = ValType::I32;
const I64: ValType = ValType::I64;
const F32: ValType = ValType::F32;
const F64: ValType = ValType::F64;
const V128: ValType = ValType::V128;

/// The types of a numeric operation from 0x45 to 0xC4: of both operands, of the result, and how many operands there are.
fn numeric(op: u8) -> Option<(ValType, ValType, u8)> {
    Some(match op {
        0x45 => (I32, I32, 1),
        0x46..=0x4F => (I32, I32, 2),
        0x50 => (I64, I32, 1),
        0x51..=0x5A => (I64, I32, 2),
        0x5B..=0x60 => (F32, I32, 2),
        0x61..=0x66 => (F64, I32, 2),
        0x67..=0x69 | 0xC0 | 0xC1 => (I32, I32, 1),
        0x6A..=0x78 => (I32, I32, 2),
        0x79..=0x7B | 0xC2..=0xC4 => (I64, I64, 1),
        0x7C..=0x8A => (I64, I64, 2),
        0x8B..=0x91 => (F32, F32, 1),
        0x92..=0x98 => (F32, F32, 2),
        0x99..=0x9F => (F64, F64, 1),
        0xA0..=0xA6 => (F64, F64, 2),
        0xA7 => (I64, I32, 1),
        0xA8 | 0xA9 | 0xBC => (F32, I32, 1),
        0xAA | 0xAB => (F64, I32, 1),
        0xAC | 0xAD => (I32, I64, 1),
        0xAE | 0xAF => (F32, I64, 1),
        0xB0 | 0xB1 | 0xBD => (F64, I64, 1),
        0xB2 | 0xB3 | 0xBE => (I32, F32, 1),
        0xB4 | 0xB5 => (I64, F32, 1),
        0xB6 => (F64, F32, 1),
        0xB7 | 0xB8 => (I32, F64, 1),
        0xB9 | 0xBA | 0xBF => (I64, F64, 1),
        0xBB => (F32, F64, 1),
        _ => return None,
    })
}

/// The type of a load or a store from 0x28 to 0x3E, its size as a power of two, and the operation.
fn access(op: u8) -> (ValType, u32, Code) {
    use Code::*;
    match op {
        0x28 => (I32, 2, Load32U),
        0x29 => (I64, 3, Load64),
        0x2A => (F32, 2, Load32U),
        0x2B => (F64, 3, Load64),
        0x2C => (I32, 0, Load8S),
        0x2D => (I32, 0, Load8U),
        0x2E => (I32, 1, Load16S),
        0x2F => (I32, 1, Load16U),
        0x30 => (I64, 0, Load8S),
        0x31 => (I64, 0, Load8U),
        0x32 => (I64, 1, Load16S),
        0x33 => (I64, 1, Load16U),
        0x34 => (I64, 2, Load32S),
        0x35 => (I64, 2, Load32U),
        0x36 => (I32, 2, Store32),
        0x37 => (I64, 3, Store64),
        0x38 => (F32, 2, Store32),
        0x39 => (F64, 3, Store64),
        0x3A => (I32, 0, Store8),
        0x3B => (I32, 1, Store16),
        0x3C => (I64, 0, Store8),
        0x3D => (I64, 1, Store16),
        _ => (I64, 2, Store32),
    }
}

fn halves(v: [u8; 16]) -> [u64; 2] {
    let v = u128::from_le_bytes(v);
    [v as u64, (v >> 64) as u64]
}

/// The same load or store at the sum of two registers.
fn at_sum(code: Code) -> Option<Code> {
    use Code::*;
    Some(match code {
        Load8S => Load8SAt,
        Load8U => Load8UAt,
        Load16S => Load16SAt,
        Load16U => Load16UAt,
        Load32S => Load32SAt,
        Load32U => Load32UAt,
        Load64 => Load64At,
        Store8 => Store8At,
        Store16 => Store16At,
        Store32 => Store32At,
        Store64 => Store64At,
        _ => return None,
    })
}
/// The same load at the sum of a register and a constant.
fn by_sum(code: Code) -> Option<Code> {
    use Code::*;
    Some(match code {
        Load8S => Load8SBy,
        Load8U => Load8UBy,
        Load16S => Load16SBy,
        Load16U => Load16UBy,
        Load32S => Load32SBy,
        Load32U => Load32UBy,
        Load64 => Load64By,
        _ => return None,
    })
}
/// The same store of a constant.
fn constant_store(code: Code) -> Code {
    match code {
        Code::Store8 => Code::Store8I,
        Code::Store16 => Code::Store16I,
        Code::Store32 => Code::Store32I,
        _ => Code::Store64I,
    }
}

/// A constant of 32 bits with the same value, if there is one.
fn small(wide: bool, c: u64) -> Option<i32> {
    let v = if wide { c as i64 } else { c as i32 as i64 };
    v.try_into().ok()
}

impl<'m, const WRITE: bool> Walk<'m, WRITE> {
    fn new(m: &'m Module, f: u32, room: &mut Room) -> Self {
        let body = m.funcs[f as usize].body();
        Walk {
            m,
            r: Reader::new(&m.bytes, body.start, body.end),
            locals: std::mem::take(&mut room.locals),
            places: Vec::new(),
            vals: std::mem::take(&mut room.vals),
            frames: Vec::new(),
            live: true,
            ops: Vec::new(),
            catches: Vec::new(),
            last: None,
            copied: 0,
            settled: 0,
            highest: 0,
            too_big: false,
        }
    }

    fn run(&mut self, f: u32) -> Res<()> {
        let m = self.m;
        let ty = &m.types[m.funcs[f as usize].ty as usize];
        self.locals.clear();
        self.vals.clear();
        self.locals.extend_from_slice(&ty.params);
        let groups = self.r.u32()?;
        let mut total = 0;
        for _ in 0..groups {
            let n = self.r.u32()?;
            total += n as u64;
            if total > MAX_LOCALS {
                return self.r.fail("too many locals");
            }
            let t = self.r.val_type()?;
            self.locals.resize(self.locals.len() + n as usize, t);
        }
        let mut slot = 0;
        if WRITE {
            let params = slots(&ty.params);
            slot = slots(&self.locals);
            self.highest = slot;
            let mut at = 0;
            for t in &self.locals {
                self.places.push(at as u16);
                at += t.slots();
            }
            if slot > 60_000 {
                self.too_big = true;
                return Ok(());
            }
            match slot - params {
                0 => {}
                1 => self.op(Op::new(Code::Const, params as u16, 0, 0u32)),
                n => self.op(Op::new(Code::Zero, params as u16, n as u16, 0u32)),
            }
            // References begin as null, which isn't zero.
            for (i, t) in self.locals.iter().enumerate().skip(ty.params.len()) {
                if t.is_ref() {
                    self.ops.push(Op::new(Code::Const, self.places[i], 0, u32::MAX));
                }
            }
        }
        self.push_frame(Kind::Func, &[], &ty.results, slot);
        while !self.frames.is_empty() {
            let op = self.r.byte()?;
            self.step(op)?;
        }
        if !self.r.is_done() {
            return self.r.fail("operators remaining after end of function");
        }
        Ok(())
    }

    // ----- writing -----

    fn here(&self) -> u32 {
        self.ops.len() as u32
    }
    #[inline]
    fn op(&mut self, op: Op) {
        if WRITE && self.live {
            self.ops.push(op);
            self.last = None;
        }
    }
    /// An operation whose result goes to the register of a new value.
    fn result(&mut self, ty: ValType, mut op: Op) {
        let v = self.push(ty);
        if WRITE && self.live {
            op.a = self.name(v.slot);
            self.last = Some(Last { at: self.ops.len(), test: None });
            self.ops.push(op);
        }
    }
    fn result_test(&mut self, test: Test) {
        let v = self.push(I32);
        if WRITE && self.live {
            let dst = self.name(v.slot);
            self.last = Some(Last { at: self.ops.len(), test: Some(test) });
            self.ops.push(test.set(dst));
        }
    }
    /// The number of a register, which has 16 bits.
    fn name(&mut self, slot: u32) -> u16 {
        // Room is left for values of a call.
        self.too_big |= slot > 65_000;
        self.highest = self.highest.max(slot);
        slot as u16
    }
    fn write_const(&mut self, dst: u16, c: u64) {
        self.op(if c as i64 == c as i32 as i64 { Op::new(Code::Const, dst, 0, c as u32) } else { Op::new(Code::Const64, dst, 0, c as u32) });
        if c as i64 != c as i32 as i64 {
            self.op(Op::data((c >> 32) as u32));
        }
    }
    /// The register in which the value can be read.
    fn reg(&mut self, v: Val) -> u16 {
        if !WRITE || !self.live {
            return 0;
        }
        match v.loc {
            Loc::Own => self.name(v.slot),
            Loc::Local(l) => l,
            Loc::Const(c) => {
                let dst = self.name(v.slot);
                self.write_const(dst, c);
                dst
            }
        }
    }
    /// Copies a value to the register `dst`.
    fn copy(&mut self, v: Val, dst: u32) {
        if !WRITE || !self.live {
            return;
        }
        let dst = self.name(dst);
        let code = if v.slots() == 2 { Code::Copy2 } else { Code::Copy };
        match v.loc {
            Loc::Own if v.slot == dst as u32 => {}
            Loc::Local(l) if l == dst => {}
            Loc::Own | Loc::Local(_) => {
                let src = if let Loc::Local(l) = v.loc { l } else { self.name(v.slot) };
                if code == Code::Copy
                    && self.copied == self.here()
                    && let Some(o) = self.ops.last_mut()
                {
                    *o = Op::new(Code::CopyCopy, o.a, o.b, dst as u32 | (src as u32) << 16);
                    self.barrier();
                    return;
                }
                self.op(Op::new(code, dst, src, 0u32));
                if code == Code::Copy {
                    self.copied = self.here();
                }
            }
            Loc::Const(c) => self.write_const(dst, c),
        }
    }
    /// Moves values to their own registers, all of them or only those that are the given local variable.
    fn settle(&mut self, only: Option<u16>) {
        if !WRITE || !self.live {
            return;
        }
        // Scanning a high stack at every assignment would take quadratic time, so then all of it is moved.
        let only = only.filter(|_| self.vals.len() - self.settled < 32);
        for i in self.settled..self.vals.len() {
            let v = self.vals[i];
            if let Loc::Local(l) = v.loc
                && only.is_none_or(|o| o == l)
            {
                self.copy(v, v.slot);
                self.vals[i].loc = Loc::Own;
            }
        }
        if only.is_none() {
            self.settled = self.vals.len();
        }
    }
    /// Does something before the last operation, which has read its operands already as far as the values on the stack go.
    fn before_last(&mut self, f: impl FnOnce(&mut Self)) {
        let Some(last) = self.last else { return f(self) };
        let mut held = [Op::data(0); 3];
        let n = self.ops.len() - last.at;
        held[..n].copy_from_slice(&self.ops[last.at..]);
        self.ops.truncate(last.at);
        self.last = None;
        f(self);
        self.last = Some(Last { at: self.ops.len(), ..last });
        self.ops.extend_from_slice(&held[..n]);
    }
    /// Something may jump here, so the next operation can't be joined with the one before.
    fn barrier(&mut self) {
        self.last = None;
        self.copied = 0;
    }
    /// Whether the value was made by the last operation.
    fn is_fresh(&self, v: Val) -> bool {
        WRITE && self.live && v.loc == Loc::Own && self.last.is_some_and(|l| self.ops[l.at].a as u32 == v.slot)
    }
    fn assign(&mut self, local: usize, v: Val) {
        if !WRITE || !self.live {
            return;
        }
        let dst = self.places[local];
        if v.loc == Loc::Local(dst) {
            return;
        }
        if self.is_fresh(v) {
            // The operation can write to the variable directly.
            self.before_last(|w| w.settle(Some(dst)));
            if let Some(l) = self.last.take() {
                self.ops[l.at].a = dst;
            }
            return;
        }
        self.settle(Some(dst));
        self.copy(v, dst as u32);
    }

    // ----- jumps -----

    /// The place that jumps from now on lead to.
    fn bind(&mut self, jump: u32) {
        let target = self.here();
        self.aim(jump, target);
        self.barrier();
    }
    fn aim(&mut self, jump: u32, target: u32) {
        self.ops[jump as usize].c = target;
    }
    /// A jump taken when the value is (`yes`) or isn't something else than zero. The caller gives it a target.
    fn jump_if(&mut self, v: Val, yes: bool) -> u32 {
        if !WRITE || !self.live {
            return 0;
        }
        let test = match self.last {
            Some(Last { at, test: Some(t) }) if self.is_fresh(v) => (if yes { Some(t) } else { t.negated() }).inspect(|_| self.ops.truncate(at)),
            _ => None,
        };
        let test = match test {
            // A jump has room for only 16 bits of the constant. Registers above the condition are free.
            Some(Test::Int { wide, kind, b, c: Operand::Imm(c) }) if i16::try_from(c).is_err() => {
                let r = self.name(v.slot + 1);
                self.write_const(r, c as i64 as u64);
                match kind {
                    GTS => Some(Test::Int { wide, kind: LTS, b: r, c: Operand::Reg(b) }),
                    GTU => Some(Test::Int { wide, kind: LTU, b: r, c: Operand::Reg(b) }),
                    _ => Some(Test::Int { wide, kind, b, c: Operand::Reg(r) }),
                }
            }
            t => t,
        };
        let test = test.unwrap_or_else(|| {
            let b = self.reg(v);
            Test::Int { wide: false, kind: if yes { NE } else { EQ }, b, c: Operand::Imm(0) }
        });
        self.op(test.jump());
        self.here() - 1
    }

    /// The frame that a jump to `depth` leads to, as an index.
    fn label(&mut self, depth: u32) -> Res<usize> {
        match (self.frames.len()).checked_sub(depth as usize + 1) {
            Some(i) => Ok(i),
            None => self.r.fail(format!("invalid branch depth: {depth}")),
        }
    }
    fn label_types(&self, i: usize) -> &'m [ValType] {
        let f = &self.frames[i];
        if f.kind == Kind::Loop { f.params } else { f.results }
    }
    /// Whether the values of a jump to the frame `i` are already where it wants them.
    fn in_place(&self, i: usize, n: usize) -> bool {
        n == 0 || {
            let f = &self.frames[i];
            let v = &self.vals[self.vals.len() - n..];
            i != 0 && v.iter().all(|v| v.loc == Loc::Own) && v[0].slot == f.slot
        }
    }
    /// Jumps to the frame `i` with the last `n` values.
    fn jump(&mut self, i: usize, n: usize) {
        if !WRITE || !self.live {
            return;
        }
        if i == 0 {
            return self.leave(n);
        }
        let mut at = self.frames[i].slot;
        for k in self.vals.len() - n..self.vals.len() {
            let v = self.vals[k];
            self.copy(v, at);
            at += v.slots();
        }
        let jump = self.here();
        self.op(Op::new(Code::Br, 0, 0, 0u32));
        self.connect(i, jump);
    }
    /// Gives a jump its target, now or when the block ends.
    fn connect(&mut self, i: usize, jump: u32) {
        if !WRITE || !self.live {
            return;
        }
        let f = &mut self.frames[i];
        if f.kind == Kind::Loop {
            let start = f.start;
            self.aim(jump, start);
        } else {
            f.exits.push(jump);
        }
    }
    /// Returns from the function with the last `n` values.
    fn leave(&mut self, n: usize) {
        if !WRITE || !self.live {
            return;
        }
        let from = self.vals.len() - n;
        match self.vals[from..] {
            [] => self.op(Op::new(Code::Ret, 0, 0, 0u32)),
            [v] if v.slots() == 1 => {
                let r = self.reg(v);
                self.op(Op::new(Code::Ret1, r, 0, 0u32));
            }
            _ => {
                let (a, b) = self.gather(from);
                self.op(Op::new(Code::RetN, a, b, 0u32));
            }
        }
    }
    /// Moves the values from the index `from` on to their own registers, which follow each other. Gives the first one
    /// and their number.
    fn gather(&mut self, from: usize) -> (u16, u16) {
        if !WRITE || !self.live {
            return (0, 0);
        }
        let first = self.vals.get(from).map_or_else(|| self.next_slot(), |v| v.slot);
        for i in from..self.vals.len() {
            let v = self.vals[i];
            self.copy(v, v.slot);
            self.vals[i].loc = Loc::Own;
        }
        (self.name(first), (self.next_slot() - first) as u16)
    }

    // ----- the operand stack -----

    fn frame(&mut self) -> &mut Frame<'m> {
        self.frames.last_mut().expect("the function has not ended")
    }
    fn next_slot(&self) -> u32 {
        let (height, inner) = self.frames.last().map_or((0, 0), |f| (f.height, f.inner));
        match self.vals.last() {
            Some(v) if self.vals.len() > height => v.slot + v.slots(),
            _ => inner,
        }
    }
    #[inline]
    fn push(&mut self, ty: ValType) -> Val {
        self.push_loc(Some(ty), Loc::Own)
    }
    #[inline]
    fn push_loc(&mut self, ty: Option<ValType>, loc: Loc) -> Val {
        let v = Val { ty, slot: if WRITE { self.next_slot() } else { 0 }, loc };
        self.vals.push(v);
        v
    }
    #[inline]
    fn pop_any(&mut self) -> Res<Val> {
        let f = self.frames.last().expect("the function has not ended");
        if self.vals.len() == f.height {
            if f.dead {
                return Ok(Val { ty: None, slot: f.inner, loc: Loc::Own });
            }
            return self.r.fail("type mismatch: not enough arguments on the stack");
        }
        let v = self.vals.pop().expect("higher than the frame");
        if WRITE {
            self.settled = self.settled.min(self.vals.len());
        }
        Ok(v)
    }
    #[inline]
    fn pop(&mut self, ty: ValType) -> Res<Val> {
        let v = self.pop_any()?;
        if v.ty.is_some_and(|t| t != ty) {
            return self.r.fail(format!("type mismatch: expected type {}, found {}", ty.name(), v.ty.map_or("", |t| t.name())));
        }
        Ok(v)
    }
    fn pop_all(&mut self, types: &[ValType]) -> Res<()> {
        for &t in types.iter().rev() {
            self.pop(t)?;
        }
        Ok(())
    }
    fn push_all(&mut self, types: &[ValType]) {
        for &t in types {
            self.push(t);
        }
    }
    /// Checks the types on top of the stack and leaves them there. In dead code the missing ones appear.
    fn top(&mut self, types: &[ValType]) -> Res<()> {
        let n = types.len();
        let height = self.frame().height;
        if self.vals.len() >= height + n {
            let from = self.vals.len() - n;
            for (i, &t) in types.iter().enumerate() {
                match &mut self.vals[from + i].ty {
                    Some(v) if *v != t => return self.r.fail(format!("type mismatch: expected type {}, found {}", t.name(), v.name())),
                    v => *v = Some(t),
                }
            }
            return Ok(());
        }
        self.pop_all(types)?;
        self.push_all(types);
        Ok(())
    }

    fn push_frame(&mut self, kind: Kind, params: &'m [ValType], results: &'m [ValType], slot: u32) {
        let (height, start) = (self.vals.len(), self.here());
        self.frames.push(Frame {
            kind,
            params,
            results,
            height,
            slot,
            inner: slot,
            dead: false,
            entered: self.live,
            start,
            exits: Vec::new(),
            otherwise: None,
            catches: Vec::new(),
        });
        self.push_all(params);
    }
    /// A block begins. Its parameters have been checked and are still on the stack.
    fn enter(&mut self, kind: Kind, params: &'m [ValType], results: &'m [ValType]) -> Res<()> {
        self.top(params)?;
        let from = self.vals.len() - params.len();
        let slot = if WRITE { self.vals.get(from).map_or_else(|| self.next_slot(), |v| v.slot) } else { 0 };
        self.vals.truncate(from);
        self.settled = self.settled.min(from);
        self.push_frame(kind, params, results, slot);
        Ok(())
    }
    /// Moves all that a block may not find changed to its own registers.
    fn prepare(&mut self, params: usize) {
        self.settle(None);
        self.gather(self.vals.len().saturating_sub(params));
    }
    fn unreachable(&mut self) {
        let f = self.frame();
        f.dead = true;
        let height = f.height;
        self.vals.truncate(height);
        self.settled = self.settled.min(height);
        self.live = false;
        self.barrier();
    }

    fn block_type(&mut self) -> Res<(&'m [ValType], &'m [ValType])> {
        let at = self.r.at;
        let t = self.r.i33()?;
        if t >= 0 {
            return match self.m.types.get(t as usize) {
                Some(t) => Ok((&t.params, &t.results)),
                None => self.r.fail(format!("block type index {t} is not a signature definition")),
            };
        }
        self.r.at = at;
        if self.r.byte()? == 0x40 {
            return Ok((&[], &[]));
        }
        self.r.at = at;
        Ok((&[], self.r.val_type()?.alone()))
    }

    fn end(&mut self) -> Res<()> {
        let f = self.frame();
        let (results, height, kind) = (f.results, f.height, f.kind);
        self.top(results)?;
        if self.vals.len() != height + results.len() {
            return self.r.fail(format!("expected {} elements on the stack for fallthru, found {}", results.len(), self.vals.len() - height));
        }
        if kind == Kind::If && self.frames.last().is_some_and(|f| f.params != f.results) {
            return self.r.fail("type error in fallthru: if without else has to give what it takes");
        }
        if kind == Kind::Func {
            // Jumps to the end return where they are, so only the last value gets here.
            self.leave(results.len());
            self.frames.pop();
            return Ok(());
        }
        let ends_live = self.live;
        let from = height;
        let meets = self.frames.last().is_some_and(|f| !f.exits.is_empty() || f.otherwise.is_some() || !f.catches.is_empty() || f.inner != f.slot);
        if WRITE && meets {
            self.place_results(results.len());
        }
        let f = self.frames.pop().expect("checked above");
        if WRITE && !f.catches.is_empty() && f.entered {
            self.write_catches(&f, ends_live);
        }
        self.live = f.entered && (ends_live || !f.exits.is_empty() || f.otherwise.is_some());
        if WRITE && meets && f.entered {
            for j in f.exits.iter().copied().chain(f.otherwise) {
                self.bind(j);
            }
            self.barrier();
        }
        if !ends_live || meets {
            // The results as those behind the block see them.
            self.vals.truncate(from);
            self.settled = self.settled.min(from);
            let mut slot = f.slot;
            for &ty in results {
                self.vals.push(Val { ty: Some(ty), slot, loc: Loc::Own });
                slot += ty.slots();
            }
        }
        Ok(())
    }
    /// Moves the last values to where the current block has its results.
    fn place_results(&mut self, n: usize) {
        if !self.live {
            return;
        }
        let mut at = self.frame().slot;
        for k in self.vals.len() - n..self.vals.len() {
            let v = self.vals[k];
            self.copy(v, at);
            at += v.slots();
        }
    }
    /// The ways out of a `try_table` for exceptions: each brings the values to its label.
    fn write_catches(&mut self, f: &Frame<'m>, falls: bool) {
        let end = self.here();
        self.live = falls;
        let over = self.here();
        self.op(Op::new(Code::Br, 0, 0, 0u32));
        self.live = true;
        let height = self.vals.len();
        for &(tag, depth, with_ref) in &f.catches {
            let types = self.tag_types(tag);
            let target = self.here();
            let exn = with_ref.then_some((f.slot + slots(types)) as u16);
            self.catches.push(Catch { from: f.start, to: end, target, tag, dst: f.slot as u16, exn });
            self.vals.truncate(f.height);
            let mut slot = f.slot;
            for &ty in types.iter().chain(with_ref.then_some(&ValType::Exn)) {
                self.vals.push(Val { ty: Some(ty), slot, loc: Loc::Own });
                slot += ty.slots();
            }
            let i = self.frames.len() - 1 - depth as usize;
            self.jump(i, self.vals.len() - f.height);
        }
        // The values behind the block come from `end`, which knows them.
        self.vals.truncate(f.height);
        self.vals.resize(height, Val { ty: None, slot: 0, loc: Loc::Own });
        if falls {
            self.bind(over);
        }
        self.barrier();
    }

    // ----- operations -----

    fn step(&mut self, op: u8) -> Res<()> {
        match op {
            0x00 => {
                self.op(Op::new(Code::Unreachable, 0, 0, 0u32));
                self.unreachable();
            }
            0x01 => {}
            0x02 => {
                let (p, r) = self.block_type()?;
                self.top(p)?;
                self.prepare(p.len());
                self.enter(Kind::Block, p, r)?;
            }
            0x03 => {
                let (p, r) = self.block_type()?;
                self.top(p)?;
                self.prepare(p.len());
                self.barrier();
                self.enter(Kind::Loop, p, r)?;
            }
            0x04 => {
                let (p, r) = self.block_type()?;
                let cond = self.pop(I32)?;
                self.top(p)?;
                let jump = if self.is_fresh(cond) {
                    self.before_last(|w| w.prepare(p.len()));
                    self.jump_if(cond, false)
                } else {
                    // The condition may be a constant or a variable; its own register is above all others.
                    self.prepare(p.len());
                    self.jump_if(cond, false)
                };
                self.enter(Kind::If, p, r)?;
                self.frame().otherwise = Some(jump);
            }
            0x05 => {
                let f = self.frame();
                if f.kind != Kind::If {
                    return self.r.fail("else does not match an if");
                }
                self.end_part(Kind::Else)?;
                let f = self.frames.last_mut().expect("just checked");
                let (jump, params, slot) = (f.otherwise.take(), f.params, f.slot);
                if self.live
                    && WRITE
                    && let Some(j) = jump
                {
                    self.bind(j);
                }
                let mut slot = slot;
                for &ty in params {
                    self.vals.push(Val { ty: Some(ty), slot, loc: Loc::Own });
                    slot += ty.slots();
                }
            }
            0x06 => {
                let (p, r) = self.block_type()?;
                self.top(p)?;
                self.prepare(p.len());
                // A place that belongs to the outer block only, for `delegate`.
                self.op(Op::new(Code::Br, 0, 0, self.here() + 1));
                self.enter(Kind::Try, p, r)?;
            }
            0x07 | 0x19 => {
                let f = self.frame();
                if !matches!(f.kind, Kind::Try | Kind::Catch) {
                    return self.r.fail("catch does not match a try");
                }
                let (tag, kind) = if op == 0x07 { (self.tag()?, Kind::Catch) } else { (Catch::ALL, Kind::CatchAll) };
                self.catch(tag, kind)?;
            }
            0x08 => {
                let tag = self.tag()?;
                let types = self.tag_types(tag);
                self.top(types)?;
                let (a, _) = self.gather(self.vals.len() - types.len());
                self.slow(slow::THROW, [a, 0, 0], tag, 0);
                self.unreachable();
            }
            0x09 => {
                let depth = self.r.u32()?;
                let i = self.label(depth)?;
                if !matches!(self.frames[i].kind, Kind::Catch | Kind::CatchAll) {
                    return self.r.fail("rethrow not targeting catch or catch-all");
                }
                let a = self.frames[i].slot as u16;
                self.slow(slow::RETHROW, [a, 0, 0], 0, 0);
                self.unreachable();
            }
            0x0A => {
                let v = self.pop(ValType::Exn)?;
                let a = self.reg(v);
                self.slow(slow::THROW_REF, [a, 0, 0], 0, 0);
                self.unreachable();
            }
            0x0B => self.end()?,
            0x0C => {
                let depth = self.r.u32()?;
                let i = self.label(depth)?;
                let types = self.label_types(i);
                self.top(types)?;
                self.jump(i, types.len());
                self.unreachable();
            }
            0x0D => {
                let depth = self.r.u32()?;
                let i = self.label(depth)?;
                let cond = self.pop(I32)?;
                let types = self.label_types(i);
                self.top(types)?;
                self.branch_if(cond, i, types.len());
            }
            0x0E => self.table_branch()?,
            0x0F => {
                let types = self.label_types(0);
                self.top(types)?;
                self.leave(types.len());
                self.unreachable();
            }
            0x10 => {
                let f = self.r.u32()?;
                let Some(ty) = self.m.func_type(f) else { return self.r.fail(format!("function index #{f} is out of bounds")) };
                self.top(&ty.params)?;
                let from = self.vals.len() - ty.params.len();
                let (a, _) = self.gather(from);
                self.pop_all(&ty.params)?;
                self.op(Op::new(if (f as usize) < self.m.func_imports { Code::CallImport } else { Code::Call }, a, 0, f));
                self.push_all(&ty.results);
            }
            0x11 | 0x13 => {
                let (t, ty) = self.type_index()?;
                let table = self.table()?;
                if self.m.tables[table as usize].elem != ValType::Func {
                    return self.r.fail("call_indirect: immediate table is not of function type");
                }
                let index = self.pop(I32)?;
                self.top(&ty.params)?;
                let from = self.vals.len() - ty.params.len();
                let b = self.reg(index);
                let (a, n) = self.gather(from);
                self.pop_all(&ty.params)?;
                if op == 0x13 {
                    self.tail_types(&ty.results)?;
                    self.slow(slow::TAIL_INDIRECT, [a, b, n], t, table);
                    self.unreachable();
                    return Ok(());
                }
                if table == 0 {
                    self.op(Op::new(Code::CallIndirect, a, b, t));
                } else {
                    self.slow(slow::CALL_INDIRECT, [a, b, 0], t, table);
                }
                self.push_all(&ty.results);
            }
            0x12 => {
                let f = self.r.u32()?;
                let Some(ty) = self.m.func_type(f) else { return self.r.fail(format!("function index #{f} is out of bounds")) };
                self.top(&ty.params)?;
                let from = self.vals.len() - ty.params.len();
                let (a, n) = self.gather(from);
                self.pop_all(&ty.params)?;
                self.tail_types(&ty.results)?;
                if (f as usize) < self.m.func_imports {
                    self.slow(slow::TAIL_IMPORT, [a, 0, n], f, 0);
                } else {
                    self.op(Op::new(Code::TailCall, a, n, f));
                }
                self.unreachable();
            }
            0x18 => self.delegate()?,
            0x1A => {
                self.pop_any()?;
            }
            0x1B | 0x1C => self.select(op == 0x1C)?,
            0x1F => self.try_table()?,
            0x20 => {
                let i = self.local()?;
                let ty = self.locals[i];
                let loc = if WRITE { Loc::Local(self.places[i]) } else { Loc::Own };
                self.push_loc(Some(ty), loc);
            }
            0x21 => {
                let i = self.local()?;
                let v = self.pop(self.locals[i])?;
                self.assign(i, v);
            }
            0x22 => {
                let i = self.local()?;
                let ty = self.locals[i];
                let v = self.pop(ty)?;
                self.assign(i, v);
                let loc = if WRITE { Loc::Local(self.places[i]) } else { Loc::Own };
                self.push_loc(Some(ty), loc);
            }
            0x23 => {
                let (i, g) = self.global()?;
                if g.ty == V128 {
                    let a = self.next_slot();
                    let a = self.name(a);
                    self.slow(slow::GLOBAL_GET2, [a, 0, 0], i, 0);
                    self.push(V128);
                } else {
                    self.result(g.ty, Op::new(Code::GlobalGet, 0, 0, i));
                }
            }
            0x24 => {
                let (i, g) = self.global()?;
                if !g.mutable {
                    return self.r.fail(format!("immutable global #{i} cannot be assigned"));
                }
                let v = self.pop(g.ty)?;
                let a = self.reg(v);
                if g.ty == V128 {
                    self.slow(slow::GLOBAL_SET2, [a, 0, 0], i, 0);
                } else {
                    self.op(Op::new(Code::GlobalSet, a, 0, i));
                }
            }
            0x25 => {
                let t = self.table()?;
                let i = self.pop(I32)?;
                let b = self.reg(i);
                self.slow_result(self.m.tables[t as usize].elem, slow::TABLE_GET, [b, 0], t, 0);
            }
            0x26 => {
                let t = self.table()?;
                let v = self.pop(self.m.tables[t as usize].elem)?;
                let i = self.pop(I32)?;
                let (b, c) = (self.reg(i), self.reg(v));
                self.slow(slow::TABLE_SET, [0, b, c], t, 0);
            }
            0x28..=0x3E => {
                let (ty, size, code) = access(op);
                let offset = self.memarg(size)?;
                if op < 0x36 {
                    let addr = self.pop(I32)?;
                    let load = self.sum_address(code, addr, offset).unwrap_or_else(|| {
                        let b = self.reg(addr);
                        Op::new(code, 0, b, offset)
                    });
                    self.result(ty, load);
                } else {
                    let v = self.pop(ty)?;
                    let addr = self.pop(I32)?;
                    if let Loc::Local(a) = v.loc
                        && let Some(store) = self.sum_address(code, addr, offset)
                    {
                        self.op(Op { a, ..store });
                        return Ok(());
                    }
                    let b = self.reg(addr);
                    let wide = matches!(ty, I64 | F64);
                    if let Loc::Const(c) = v.loc
                        && let Some(c) = small(wide, c).and_then(|c| i16::try_from(c).ok())
                    {
                        self.op(Op::new(constant_store(code), c as u16, b, offset));
                    } else {
                        let a = self.reg(v);
                        self.op(Op::new(code, a, b, offset));
                    }
                }
            }
            0x3F => {
                self.memory()?;
                self.result(I32, Op::new(Code::MemSize, 0, 0, 0u32));
            }
            0x40 => {
                self.memory()?;
                let v = self.pop(I32)?;
                let b = self.reg(v);
                self.slow_result(I32, slow::MEM_GROW, [b, 0], 0, 0);
            }
            0x41 => {
                let c = self.r.i32()?;
                self.push_loc(Some(I32), Loc::Const(c as i64 as u64));
            }
            0x42 => {
                let c = self.r.i64()?;
                self.push_loc(Some(I64), Loc::Const(c as u64));
            }
            0x43 => {
                let c = i32::from_le_bytes(self.r.array()?);
                self.push_loc(Some(F32), Loc::Const(c as i64 as u64));
            }
            0x44 => {
                let c = u64::from_le_bytes(self.r.array()?);
                self.push_loc(Some(F64), Loc::Const(c));
            }
            0xD0 => {
                let t = self.r.ref_type()?;
                self.push_loc(Some(t), Loc::Const(crate::NULL));
            }
            0xD1 => {
                let v = self.pop_any()?;
                if v.ty.is_some_and(|t| !t.is_ref()) {
                    return self.r.fail("ref.is_null: expected a reference");
                }
                let b = self.reg(v);
                self.result_test(Test::Int { wide: true, kind: EQ, b, c: Operand::Imm(-1) });
            }
            0xD2 => {
                let f = self.r.u32()?;
                if f as usize >= self.m.func_count() {
                    return self.r.fail(format!("function index #{f} is out of bounds"));
                }
                if !self.m.is_declared(f) {
                    return self.r.fail(format!("undeclared reference to function #{f}"));
                }
                self.slow_result(ValType::Func, slow::REF_FUNC, [0, 0], f, 0);
            }
            0xFC => self.prefixed()?,
            0xFD => self.simd()?,
            0xFE => self.atomic()?,
            _ => match numeric(op) {
                Some((of, to, n)) => {
                    let c = if n == 2 { Some(self.pop(of)?) } else { None };
                    let b = self.pop(of)?;
                    if !WRITE || !self.live {
                        self.push(to);
                    } else if let Some(c) = c {
                        self.binary(op, to, b, c);
                    } else {
                        self.unary(op, to, b);
                    }
                }
                None => {
                    self.r.at -= 1;
                    return self.r.fail(format!("invalid opcode 0x{op:x}"));
                }
            },
        }
        Ok(())
    }

    fn slow(&mut self, x: u8, [a, b, c]: [u16; 3], i: u32, j: u32) {
        self.op(Op::new(Code::Slow, a, b, c).with(x));
        self.op(Op::data(i));
        self.op(Op::data(j));
    }
    fn slow_result(&mut self, ty: ValType, x: u8, [b, c]: [u16; 2], i: u32, j: u32) {
        self.result(ty, Op::new(Code::Slow, 0, b, c).with(x));
        self.trail(i);
        self.trail(j);
    }
    /// A further word of the last operation.
    fn trail(&mut self, imm: u32) {
        if WRITE && self.live {
            self.ops.push(Op::data(imm));
        }
    }

    fn trail_op<const N: usize>(&mut self, words: [Op; N]) {
        if WRITE && self.live {
            self.ops.extend(words);
        }
    }

    fn local(&mut self) -> Res<usize> {
        let i = self.r.u32()? as usize;
        if i >= self.locals.len() {
            return self.r.fail(format!("invalid local index: {i}"));
        }
        Ok(i)
    }
    fn global(&mut self) -> Res<(u32, GlobalType)> {
        let i = self.r.u32()?;
        match self.m.globals.get(i as usize) {
            Some(g) => Ok((i, g.0)),
            None => self.r.fail(format!("invalid global index: {i}")),
        }
    }
    fn table(&mut self) -> Res<u32> {
        let i = self.r.u32()?;
        if i as usize >= self.m.tables.len() {
            return self.r.fail(format!("table index {i} is out of bounds"));
        }
        Ok(i)
    }
    fn tag(&mut self) -> Res<u32> {
        let i = self.r.u32()?;
        if i as usize >= self.m.tags.len() {
            return self.r.fail(format!("invalid tag index: {i}"));
        }
        Ok(i)
    }
    /// The values that an exception with this tag carries.
    fn tag_types(&self, tag: u32) -> &'m [ValType] {
        if tag == Catch::ALL { &[] } else { &self.m.types[self.m.tags[tag as usize] as usize].params }
    }
    fn type_index(&mut self) -> Res<(u32, &'m FuncType)> {
        let i = self.r.u32()?;
        match self.m.types.get(i as usize) {
            Some(t) => Ok((i, t)),
            None => self.r.fail(format!("type index {i} is not a signature definition")),
        }
    }
    fn memory(&mut self) -> Res<()> {
        let at = self.r.at;
        if self.r.byte()? != 0 {
            self.r.at = at;
            let i = self.r.u32()?;
            return self.r.fail(format!("memory index {i} is out of bounds"));
        }
        if self.m.memories.is_empty() {
            return self.r.fail("memory instruction with no memory");
        }
        Ok(())
    }
    /// The offset of a load or a store. The alignment is only a promise and nobody has to keep it.
    fn memarg(&mut self, size: u32) -> Res<u32> {
        let align = self.r.u32()?;
        if align > size {
            return self.r.fail(format!("invalid alignment: expected maximum alignment {size}, actual alignment {align}"));
        }
        self.offset()
    }
    fn offset(&mut self) -> Res<u32> {
        let offset = self.r.u32()?;
        if self.m.memories.is_empty() {
            return self.r.fail("memory instruction with no memory");
        }
        Ok(offset)
    }

    /// Takes back the operation that made a value, to write one that does its work too.
    fn take_back(&mut self, v: Val, codes: &[Code]) -> Option<Op> {
        if !self.is_fresh(v) || !codes.contains(&self.ops.last()?.code) {
            return None;
        }
        self.last = None;
        self.ops.pop()
    }
    /// A load or a store at an address that was just added up.
    fn sum_address(&mut self, code: Code, addr: Val, offset: u32) -> Option<Op> {
        let d = (u16::try_from(offset).ok()? as u32) << 16;
        let at = at_sum(code)?;
        let near = self.ops.last().is_some_and(|o| i16::try_from(o.c as i32).is_ok());
        let by = by_sum(code).filter(|_| near);
        let sum = self.take_back(addr, if by.is_some() { &[Code::Add, Code::AddI] } else { &[Code::Add] })?;
        let code = if sum.code == Code::Add { at } else { by? };
        Some(Op::new(code, 0, sum.b, sum.c & 0xFFFF | d))
    }
    /// An addition or the like whose one operand was just calculated: both in one operation.
    fn joined(&mut self, op: u8, l: Val, r: Val) -> Option<Op> {
        use Code::*;
        // The other operand has to be in a register already.
        let other = |v: Val| match v.loc {
            Loc::Own => Some(v.slot as u16),
            Loc::Local(l) => Some(l),
            Loc::Const(_) => None,
        };
        let (fresh, z, left) = if self.is_fresh(r) { (r, other(l)?, false) } else { (l, other(r)?, true) };
        let codes: &[Code] = match op {
            0x6A | 0x7C => &[Add, AddI, Mul, Shl32I, Shl64I],
            0x73 | 0x85 => &[Xor],
            0x92 | 0x93 => &[MulF32],
            0xA0 | 0xA1 => &[MulF64],
            _ => return None,
        };
        if self.ops.last().is_some_and(|o| o.code == AddI && i16::try_from(o.c as i32).is_err()) {
            return None;
        }
        let o = self.take_back(fresh, codes)?;
        let (b, c) = (o.b, o.c);
        let three = |code, c: u32, d: u32| Some(Op::new(code, 0, b, c & 0xFFFF | d << 16));
        match (o.code, op) {
            (Add, _) => three(Add3, c, z as u32),
            (AddI, _) => three(Add3I, z as u32, c),
            (Mul, _) => three(MulAdd, c, z as u32),
            (Shl32I | Shl64I, _) => three(ShlAdd, z as u32, c),
            (Xor, _) => three(Xor3, c, z as u32),
            (MulF32, 0x92) => three(MulAddF32, c, z as u32),
            (MulF64, 0xA0) => three(MulAddF64, c, z as u32),
            (MulF32, _) => three(if left { MulSubF32 } else { SubMulF32 }, c, z as u32),
            _ => three(if left { MulSubF64 } else { SubMulF64 }, c, z as u32),
        }
    }

    fn unary(&mut self, op: u8, to: ValType, v: Val) {
        use Code::*;
        // Only the type changes: the upper half of an `i32` means nothing.
        if matches!(op, 0xA7 | 0xBC..=0xBF) {
            self.vals.push(Val { ty: Some(to), ..v });
            return;
        }
        if let 0x45 | 0x50 = op {
            if self.is_fresh(v)
                && let Some(Last { at, test: Some(t) }) = self.last
                && let Some(t) = t.negated()
            {
                self.ops.truncate(at);
                return self.result_test(t);
            }
            let b = self.reg(v);
            return self.result_test(Test::Int { wide: op == 0x50, kind: EQ, b, c: Operand::Imm(0) });
        }
        let b = self.reg(v);
        let code = match op {
            0x67 => Clz32,
            0x68 => Ctz32,
            0x69 => Popcnt32,
            0x79 => Clz64,
            0x7A => Ctz64,
            0x7B => Popcnt64,
            0x8B => AbsF32,
            0x8C => NegF32,
            0x91 => SqrtF32,
            0x99 => AbsF64,
            0x9A => NegF64,
            0x9F => SqrtF64,
            0xAC | 0xC4 => Ext32S,
            0xAD => Ext32U,
            0xC0 | 0xC2 => Ext8S,
            0xC1 | 0xC3 => Ext16S,
            _ => Num1,
        };
        self.result(to, Op::new(code, 0, b, 0u32).with(if code == Num1 { op } else { 0 }));
    }

    fn binary(&mut self, op: u8, to: ValType, mut l: Val, mut r: Val) {
        use Code::*;
        match op {
            0x46..=0x4F | 0x51..=0x5A => {
                let wide = op > 0x4F;
                return self.compare(wide, op - if wide { 0x51 } else { 0x46 }, l, r);
            }
            0x5B..=0x66 => {
                let wide = op > 0x60;
                // eq ne lt gt le ge
                let (kind, not, swap) = [(0, false, false), (0, true, false), (1, false, false), (1, false, true), (2, false, false), (2, false, true)]
                    [(op - if wide { 0x61 } else { 0x5B }) as usize];
                let (b, c) = (self.reg(l), self.reg(r));
                let (b, c) = if swap { (c, b) } else { (b, c) };
                return self.result_test(Test::Float { wide, kind, not, b, c });
            }
            _ => {}
        }
        let wide = matches!(op, 0x7C..=0x8A);
        let num = if wide { op - 0x7C + 0x6A } else { op };
        // A constant goes to the right, where many operations can hold it.
        if matches!(num, 0x6A | 0x6C | 0x71..=0x73) && matches!(l.loc, Loc::Const(_)) {
            // Its own register is the one of the left value, and the other may live in the right one.
            (l, r) = (r, l);
        }
        if let Loc::Const(c) = r.loc {
            let bits = if wide { 63 } else { 31 };
            let shift = (c & bits) as u32;
            let fits = small(wide, c);
            let with = match num {
                0x6A => fits.map(|c| (AddI, c as u32)),
                0x6B => fits.and_then(i32::checked_neg).map(|c| (AddI, c as u32)),
                0x6C => fits.map(|c| (MulI, c as u32)),
                0x71 => fits.map(|c| (AndI, c as u32)),
                0x72 => fits.map(|c| (OrI, c as u32)),
                0x73 => fits.map(|c| (XorI, c as u32)),
                0x74 => Some((if wide { Shl64I } else { Shl32I }, shift)),
                0x75 => Some((if wide { ShrS64I } else { ShrS32I }, shift)),
                0x76 => Some((if wide { ShrU64I } else { ShrU32I }, shift)),
                0x77 => Some((if wide { Rotl64I } else { Rotl32I }, shift)),
                0x78 => Some((if wide { Rotl64I } else { Rotl32I }, shift.wrapping_neg() & bits as u32)),
                _ => None,
            };
            if let Some((AddI, c)) = with
                && i16::try_from(c as i32).is_ok()
                && let Some(o) = self.take_back(l, &[Add])
            {
                return self.result(to, Op::new(Add3I, 0, o.b, o.c & 0xFFFF | c << 16));
            }
            if let Some((code, c)) = with {
                let b = self.reg(l);
                return self.result(to, Op::new(code, 0, b, c));
            }
        }
        if let Some(o) = self.joined(op, l, r) {
            return self.result(to, o);
        }
        let (b, c) = (self.reg(l), self.reg(r));
        let code = match (num, wide) {
            (0x6A, _) => Add,
            (0x6B, _) => Sub,
            (0x6C, _) => Mul,
            (0x71, _) => And,
            (0x72, _) => Or,
            (0x73, _) => Xor,
            (0x6D..=0x70 | 0x74..=0x78, false) => [DivS32, DivU32, RemS32, RemU32, Data, Data, Data, Shl32, ShrS32, ShrU32, Rotl32, Rotr32][num as usize - 0x6D],
            (0x6D..=0x70 | 0x74..=0x78, true) => [DivS64, DivU64, RemS64, RemU64, Data, Data, Data, Shl64, ShrS64, ShrU64, Rotl64, Rotr64][num as usize - 0x6D],
            (0x92..=0x95, _) => [AddF32, SubF32, MulF32, DivF32][op as usize - 0x92],
            (0xA0..=0xA3, _) => [AddF64, SubF64, MulF64, DivF64][op as usize - 0xA0],
            _ => Num2,
        };
        self.result(to, Op::new(code, 0, b, c).with(if code == Num2 { op } else { 0 }));
    }

    /// `kind` in the order of the standard: eq ne lt_s lt_u gt_s gt_u le_s le_u ge_s ge_u.
    fn compare(&mut self, wide: bool, mut kind: u8, mut l: Val, mut r: Val) {
        const SWAPPED: [u8; 10] = [0, 1, 4, 5, 2, 3, 8, 9, 6, 7];
        if matches!(l.loc, Loc::Const(_)) {
            (l, r, kind) = (r, l, SWAPPED[kind as usize]);
        }
        if let Loc::Const(c) = r.loc
            && let Some(c) = small(wide, c)
        {
            let with = match kind {
                0..=3 => Some((kind, c)),
                4 => Some((GTS, c)),
                5 => Some((GTU, c)),
                6 => c.checked_add(1).map(|c| (LTS, c)),
                7 if c != -1 => c.checked_add(1).map(|c| (LTU, c)),
                8 => c.checked_sub(1).map(|c| (GTS, c)),
                9 if c != 0 => c.checked_sub(1).map(|c| (GTU, c)),
                _ => None,
            };
            if let Some((kind, c)) = with {
                let b = self.reg(l);
                return self.result_test(Test::Int { wide, kind, b, c: Operand::Imm(c) });
            }
        }
        let (b, c) = (self.reg(l), self.reg(r));
        let (kind, b, c) = match kind {
            0..=3 => (kind, b, c),
            4 => (LTS, c, b),
            5 => (LTU, c, b),
            6 => (LES, b, c),
            7 => (LEU, b, c),
            8 => (LES, c, b),
            _ => (LEU, c, b),
        };
        self.result_test(Test::Int { wide, kind, b, c: Operand::Reg(c) });
    }

    fn select(&mut self, typed: bool) -> Res<()> {
        let mut want = None;
        if typed {
            if self.r.u32()? != 1 {
                return self.r.fail("invalid result arity: select takes one type");
            }
            want = Some(self.r.val_type()?);
        }
        let cond = self.pop(I32)?;
        let r = self.pop_any()?;
        let l = self.pop_any()?;
        let ty = want.or(l.ty).or(r.ty);
        for t in [l.ty, r.ty].into_iter().flatten() {
            if Some(t) != ty {
                return self.r.fail("type mismatch: select with values of two types");
            }
            if !typed && t.is_ref() {
                return self.r.fail("select without type is restricted to number and simd types");
            }
        }
        let (b, c, d) = (self.reg(l), self.reg(r), self.reg(cond));
        match ty {
            Some(t) => {
                self.result(t, Op::new(if t == V128 { Code::Select2 } else { Code::Select }, 0, b, c as u32 | (d as u32) << 16));
            }
            None => {
                self.push_loc(None, Loc::Own);
            }
        }
        Ok(())
    }

    fn branch_if(&mut self, cond: Val, i: usize, n: usize) {
        if !WRITE || !self.live {
            return;
        }
        if self.in_place(i, n) && i != 0 {
            let jump = self.jump_if(cond, true);
            return self.connect(i, jump);
        }
        let over = self.jump_if(cond, false);
        // The values stay where they are for the other way, and constants are written there once more.
        let (vals, settled) = (self.vals[self.vals.len() - n..].to_vec(), self.settled);
        self.jump(i, n);
        let from = self.vals.len() - n;
        self.vals[from..].copy_from_slice(&vals);
        self.settled = settled;
        self.bind(over);
    }
    fn table_branch(&mut self) -> Res<()> {
        let n = self.r.count(MAX_BODY as u32, "br_table")?;
        let index = self.pop(I32)?;
        let mut targets = Vec::new();
        for _ in 0..n {
            targets.push(self.r.u32()?);
        }
        let last = self.r.u32()?;
        targets.push(last);
        let i = self.label(last)?;
        let arity = self.label_types(i).len();
        for &t in &targets {
            let i = self.label(t)?;
            let types = self.label_types(i);
            if types.len() != arity {
                return self.r.fail("br_table: label arity inconsistent");
            }
            // In dead code each target may want other types, so nothing is remembered about them.
            let before = self.vals.len();
            self.top_loose(types)?;
            debug_assert!(before == self.vals.len());
        }
        if WRITE && self.live {
            let a = self.reg(index);
            // The table comes after the values have been moved, and the ways that need more than a jump behind it.
            self.op(Op::new(Code::BrTable, a, 0, n));
            let table = self.here();
            for _ in &targets {
                self.op(Op::data(0));
            }
            let mut done: Vec<(u32, u32)> = Vec::new();
            for (k, &t) in targets.iter().enumerate() {
                let i = self.frames.len() - 1 - t as usize;
                let word = table + k as u32;
                if self.in_place(i, arity) && i != 0 {
                    self.connect(i, word);
                } else if let Some(d) = done.iter().find(|d| d.0 == t) {
                    self.aim(word, d.1);
                } else {
                    let at = self.here();
                    if done.len() < 64 {
                        done.push((t, at));
                    }
                    self.aim(word, at);
                    let vals = self.vals.clone();
                    self.jump(i, arity);
                    self.vals = vals;
                }
            }
        }
        self.unreachable();
        Ok(())
    }
    /// Like `top`, but the stack stays as it was.
    fn top_loose(&mut self, types: &[ValType]) -> Res<()> {
        let f = self.frames.last().expect("the function has not ended");
        let have = self.vals.len() - f.height;
        if have < types.len() && !f.dead {
            return self.r.fail("type mismatch: not enough arguments on the stack for br_table");
        }
        for (&t, v) in types.iter().rev().zip(self.vals[f.height..].iter().rev()) {
            if v.ty.is_some_and(|v| v != t) {
                return self.r.fail(format!("type mismatch: br_table expected type {}", t.name()));
            }
        }
        Ok(())
    }
    /// The callee returns in place of this function, so it has to give the same types.
    fn tail_types(&mut self, results: &[ValType]) -> Res<()> {
        if *results != *self.label_types(0) {
            return self.r.fail("type mismatch: tail call with other results");
        }
        Ok(())
    }

    // ----- exceptions -----

    /// Ends one part of a block and leaves an empty stack for the next one, of the given kind.
    fn end_part(&mut self, next: Kind) -> Res<()> {
        let f = self.frame();
        let (results, height) = (f.results, f.height);
        self.top(results)?;
        if self.vals.len() != height + results.len() {
            return self.r.fail(format!("expected {} elements on the stack for fallthru, found {}", results.len(), self.vals.len() - height));
        }
        if WRITE && self.live {
            self.place_results(results.len());
            let jump = self.here();
            self.op(Op::new(Code::Br, 0, 0, 0u32));
            self.frame().exits.push(jump);
        }
        self.vals.truncate(height);
        self.settled = self.settled.min(height);
        let f = self.frame();
        f.dead = false;
        f.kind = next;
        self.live = f.entered;
        self.barrier();
        Ok(())
    }
    fn catch(&mut self, tag: u32, kind: Kind) -> Res<()> {
        let to = self.here();
        let first = self.frame().kind == Kind::Try;
        self.end_part(kind)?;
        let types = self.tag_types(tag);
        let target = self.here();
        let f = self.frame();
        // The exception stays below the values, for `rethrow`.
        f.inner = f.slot + 1;
        let (from, slot) = (f.start, f.slot);
        if WRITE && self.live {
            let to = if first { to } else { self.catches.iter().rev().find(|c| c.from == from).map_or(to, |c| c.to) };
            let dst = self.name(slot);
            self.catches.push(Catch { from, to, target, tag, dst: dst + 1, exn: Some(dst) });
        }
        self.push_all(types);
        Ok(())
    }
    fn delegate(&mut self) -> Res<()> {
        if self.frame().kind != Kind::Try {
            return self.r.fail("delegate does not match a try");
        }
        let depth = self.r.u32()?;
        // The label counts from outside of the `try`.
        let i = match self.frames.len().checked_sub(depth as usize + 2) {
            Some(i) => i,
            None => return self.r.fail(format!("invalid branch depth: {depth}")),
        };
        if WRITE && self.frame().entered {
            let (from, to) = (self.frame().start, self.here());
            // What is thrown in a `catch` isn't caught by its own `try`, which begins one operation later.
            let target = self.frames[i].start - matches!(self.frames[i].kind, Kind::Catch | Kind::CatchAll) as u32;
            self.catches.push(Catch { from, to, target, tag: Catch::DELEGATE, dst: 0, exn: None });
        }
        self.end()
    }
    fn try_table(&mut self) -> Res<()> {
        let (p, r) = self.block_type()?;
        self.top(p)?;
        let n = self.r.count(MAX_BODY as u32, "catch")?;
        let mut catches = Vec::new();
        for _ in 0..n {
            let kind = self.r.byte()?;
            if kind > 3 {
                return self.r.fail(format!("invalid catch kind 0x{kind:x}"));
            }
            let tag = if kind < 2 { self.tag()? } else { Catch::ALL };
            let depth = self.r.u32()?;
            let i = self.label(depth)?;
            let with_ref = kind & 1 == 1;
            let types = self.tag_types(tag);
            let want = self.label_types(i);
            if !types.iter().chain(with_ref.then_some(&ValType::Exn)).eq(want) {
                return self.r.fail("type mismatch: catch with other types than its label");
            }
            catches.push((tag, depth, with_ref));
        }
        self.prepare(p.len());
        self.barrier();
        self.enter(Kind::TryTable, p, r)?;
        self.frame().catches = catches;
        Ok(())
    }

    // ----- operations with a prefix -----

    fn prefixed(&mut self) -> Res<()> {
        let sub = self.r.u32()?;
        match sub {
            0..=7 => {
                let of = if sub & 2 == 0 { F32 } else { F64 };
                let v = self.pop(of)?;
                let b = self.reg(v);
                self.result(if sub < 4 { I32 } else { I64 }, Op::new(Code::Num1, 0, b, 0u32).with(sub as u8));
            }
            8 => {
                let seg = self.data_segment()?;
                self.memory()?;
                self.slow3(slow::MEM_INIT, I32, seg, 0)?;
            }
            9 => {
                let seg = self.data_segment()?;
                self.slow(slow::DATA_DROP, [0; 3], seg, 0);
            }
            10 => {
                self.memory()?;
                self.memory()?;
                self.slow3(slow::MEM_COPY, I32, 0, 0)?;
            }
            11 => {
                self.memory()?;
                self.slow3(slow::MEM_FILL, I32, 0, 0)?;
            }
            12 => {
                let seg = self.elem_segment()?;
                let table = self.table()?;
                if self.m.elems[seg as usize].ty != self.m.tables[table as usize].elem {
                    return self.r.fail("type mismatch: table.init with other elements");
                }
                self.slow3(slow::TABLE_INIT, I32, seg, table)?;
            }
            13 => {
                let seg = self.elem_segment()?;
                self.slow(slow::ELEM_DROP, [0; 3], seg, 0);
            }
            14 => {
                let to = self.table()?;
                let from = self.table()?;
                if self.m.tables[to as usize].elem != self.m.tables[from as usize].elem {
                    return self.r.fail("type mismatch: table.copy with other elements");
                }
                self.slow3(slow::TABLE_COPY, I32, to, from)?;
            }
            15 => {
                let t = self.table()?;
                let n = self.pop(I32)?;
                let v = self.pop(self.m.tables[t as usize].elem)?;
                let (b, c) = (self.reg(n), self.reg(v));
                self.slow_result(I32, slow::TABLE_GROW, [b, c], t, 0);
            }
            16 => {
                let t = self.table()?;
                self.slow_result(I32, slow::TABLE_SIZE, [0, 0], t, 0);
            }
            17 => {
                let t = self.table()?;
                self.slow3(slow::TABLE_FILL, self.m.tables[t as usize].elem, t, 0)?;
            }
            _ => return self.r.fail(format!("invalid numeric opcode 0xfc{sub:x}")),
        }
        Ok(())
    }
    /// An operation with three operands, the second of the type `mid`, and no result.
    fn slow3(&mut self, x: u8, mid: ValType, i: u32, j: u32) -> Res<()> {
        let c = self.pop(I32)?;
        let b = self.pop(mid)?;
        let a = self.pop(I32)?;
        let r = [self.reg(a), self.reg(b), self.reg(c)];
        self.slow(x, r, i, j);
        Ok(())
    }
    fn data_segment(&mut self) -> Res<u32> {
        let i = self.r.u32()?;
        match self.m.data_count {
            None => self.r.fail("data count section required"),
            Some(n) if i >= n => self.r.fail(format!("invalid data segment index: {i}")),
            _ => Ok(i),
        }
    }
    fn elem_segment(&mut self) -> Res<u32> {
        let i = self.r.u32()?;
        if i as usize >= self.m.elems.len() {
            return self.r.fail(format!("invalid element segment index: {i}"));
        }
        Ok(i)
    }

    fn atomic(&mut self) -> Res<()> {
        let n = self.r.u32()?;
        if n == 3 {
            // A fence between threads.
            return if self.r.byte()? == 0 { Ok(()) } else { self.r.fail("invalid atomic operand") };
        }
        if !matches!(n, 0..=2 | 0x10..=0x4E) {
            return self.r.fail(format!("invalid atomic opcode 0xfe{n:02x}"));
        }
        let (bytes, wide) = atomic_size(n as u8);
        let size = bytes.trailing_zeros();
        let align = self.r.u32()?;
        if align != size {
            return self.r.fail(format!("invalid alignment for atomic operation: expected alignment is {size}, actual alignment is {align}"));
        }
        let offset = self.offset()?;
        let ty = if wide { I64 } else { I32 };
        // What it takes above the address, and what it gives.
        let (second, first, out) = match n {
            0 => (None, Some(I32), Some(I32)),
            1 | 2 => (Some(I64), Some(ty), Some(I32)),
            0x10..=0x16 => (None, None, Some(ty)),
            0x17..=0x1D => (None, Some(ty), None),
            0x48.. => (Some(ty), Some(ty), Some(ty)),
            _ => (None, Some(ty), Some(ty)),
        };
        let mut take = |t: Option<ValType>| -> Res<u16> {
            let Some(t) = t else { return Ok(0) };
            let v = self.pop(t)?;
            Ok(self.reg(v))
        };
        let (y, x, b) = (take(second)?, take(first)?, take(Some(I32))?);
        let op = Op::new(Code::Atomic, 0, b, x);
        match out {
            Some(t) => self.result(t, op),
            None => {
                // The old value goes where the address was, which is free now.
                let slot = self.next_slot();
                let a = self.name(slot);
                self.op(Op { a, ..op });
            }
        }
        self.trail_op([Op::new(Code::Data, n as u16, y, offset)]);
        Ok(())
    }

    fn simd(&mut self) -> Res<()> {
        let n = self.r.u32()?;
        let op = |b, c: u32| Op::new(Code::Simd, 0, b, c).with(n as u16);
        // The logarithm of the number of bytes read or written.
        let size = match n {
            0x00 | 0x0B => 4,
            0x01..=0x06 | 0x0A | 0x5D => 3,
            0x07..=0x09 => n - 7,
            0x54..=0x5B => n % 4,
            _ => 2,
        };
        match n {
            0x00..=0x0A | 0x5C | 0x5D => {
                let offset = self.memarg(size)?;
                let addr = self.pop(I32)?;
                let b = self.reg(addr);
                self.result(V128, op(b, offset));
            }
            0x0B => {
                let offset = self.memarg(size)?;
                let v = self.pop(V128)?;
                let addr = self.pop(I32)?;
                let (a, b) = (self.reg(v), self.reg(addr));
                self.op(Op { a, ..op(b, offset) });
            }
            0x0C => {
                let v: [u8; 16] = self.r.array()?;
                self.result(V128, op(0, 0));
                self.trail_op(halves(v).map(Op::wide_data));
            }
            0x0D => {
                let lanes: [u8; 16] = self.r.array()?;
                if lanes.iter().any(|&l| l >= 32) {
                    return self.r.fail("invalid lane index");
                }
                let y = self.pop(V128)?;
                let x = self.pop(V128)?;
                let (b, c) = (self.reg(x), self.reg(y));
                self.result(V128, op(b, c as u32));
                self.trail_op(halves(lanes).map(Op::wide_data));
            }
            0x54..=0x5B => {
                let offset = self.memarg(size)?;
                let lane = self.lane(16 >> size)?;
                let v = self.pop(V128)?;
                let addr = self.pop(I32)?;
                let (a, b) = (self.reg(v), self.reg(addr));
                if n < 0x58 {
                    self.result(V128, op(b, offset));
                } else {
                    self.op(op(b, offset));
                }
                self.trail_op([Op::new(Code::Data, a, lane, 0u32)]);
            }
            _ => {
                let Some(shape) = simd::shape(n) else { return self.r.fail(format!("invalid numeric opcode 0xfd{n:02x}")) };
                let mut fields = [0; 3];
                for (f, k) in fields.iter_mut().zip(shape.args) {
                    if let Field::Lane(n) = *k {
                        *f = self.lane(n)?;
                    }
                }
                for (f, k) in fields.iter_mut().zip(shape.args).rev() {
                    if let Field::Value(t) = *k {
                        let v = self.pop(t)?;
                        *f = self.reg(v);
                    }
                }
                self.result(shape.result, op(fields[0], fields[1] as u32 | (fields[2] as u32) << 16));
            }
        }
        Ok(())
    }
    fn lane(&mut self, count: u8) -> Res<u16> {
        let l = self.r.byte()?;
        if l >= count { self.r.fail("invalid lane index") } else { Ok(l as u16) }
    }
}
