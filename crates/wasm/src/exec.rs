//! The loop that runs the code.
//!
//! It holds only what needs registers, one memory, one table and the global variables of one instance. For everything
//! else it stops with an [`Exit`], and the [`Store`](crate::Store) does the rest and comes back. That keeps the state of
//! the loop in the processor's registers, and nothing is borrowed while JavaScript runs.

use crate::Trap;
use crate::code::{Code, Op};
use crate::module::Module;
use crate::num::{num1, num2};
use crate::store::{Global, Instance, func_of};

/// A register is named with 16 bits, so in a window of this size no access needs a check.
pub(crate) const WINDOW: usize = 1 << 16;

/// Where the interpreter is. The same description, for callers, forms the stack of calls.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Place {
    /// The number of the instance, or [`NOBODY`].
    pub inst: u32,
    pub func: u32,
    pub pc: u32,
    /// The first register of the function.
    pub base: u32,
}
/// In place of an instance: here ends what was called from outside.
pub(crate) const NOBODY: u32 = u32::MAX;

pub(crate) enum Exit {
    /// The function returned to another instance, or to the outside.
    Return,
    /// The fuel is used up.
    Fuel,
    /// The function has no code yet. The call will be run again.
    Write(u32),
    /// Calls something outside of this instance, with arguments from the register on.
    Invoke(u16, u64),
    Import(u16, u32),
    /// An operation of the group [`Code::Slow`], whose further words are right before the place where the loop stopped.
    Slow(Op),
    Trap(Trap),
}

pub(crate) struct Parts<'a> {
    pub module: &'a Module,
    pub inst: &'a Instance,
    pub mem: &'a mut [u8],
    pub table: &'a [u64],
    pub globals: &'a mut [Global],
    pub stack: &'a mut [u64],
    pub frames: &'a mut [Place],
    pub depth: &'a mut usize,
    pub fuel: &'a mut i32,
}

#[inline(always)]
fn window(stack: &mut [u64], base: usize) -> Option<&mut [u64; WINDOW]> {
    stack.get_mut(base..)?.first_chunk_mut()
}

pub(crate) fn run(p: Parts, at: &mut Place) -> Exit {
    let Parts { module, inst, mem, table, globals, stack, frames, depth, fuel: fuel_left } = p;
    let me = at.inst;
    let Some(code) = module.code(at.func) else { return Exit::Write(at.func) };
    let mut code: &[Op] = &code.ops;
    let mut func = at.func;
    let mut pc = at.pc as usize;
    let mut base = at.base as usize;
    let mut fuel = *fuel_left;
    let Some(mut regs) = window(stack, base) else { return Exit::Trap(Trap::StackOverflow) };

    macro_rules! exit {
        ($e:expr) => {{
            *at = Place { inst: me, func, pc: pc as u32, base: base as u32 };
            *fuel_left = fuel;
            return $e;
        }};
    }
    macro_rules! r {
        ($r:expr) => {
            regs[$r as usize]
        };
    }
    macro_rules! jump {
        ($by:expr) => {{
            pc = pc.wrapping_add_signed($by as isize);
            // Every loop jumps back, so counting jumps is enough to notice an endless one.
            fuel -= 1;
            if fuel < 0 {
                exit!(Exit::Fuel);
            }
        }};
    }
    /// The result of an operation on one or two registers.
    macro_rules! set {
        ($op:ident, $v:expr) => {
            r!($op.a) = $v
        };
    }
    macro_rules! int32 {
        ($op:ident, |$x:ident, $y:ident| $e:expr) => {{
            let ($x, $y) = (r!($op.b) as u32, r!($op.c) as u32);
            r!($op.a) = $e as u32 as u64;
        }};
    }
    macro_rules! int64 {
        ($op:ident, |$x:ident, $y:ident| $e:expr) => {{
            let ($x, $y) = (r!($op.b), r!($op.c));
            r!($op.a) = $e as u64;
        }};
    }
    macro_rules! imm32 {
        ($op:ident, |$x:ident, $y:ident| $e:expr) => {{
            let ($x, $y) = (r!($op.b) as u32, $op.c as i16 as i32 as u32);
            r!($op.a) = $e as u32 as u64;
        }};
    }
    macro_rules! imm64 {
        ($op:ident, |$x:ident, $y:ident| $e:expr) => {{
            let ($x, $y) = (r!($op.b), $op.c as i16 as i64 as u64);
            r!($op.a) = $e as u64;
        }};
    }
    macro_rules! br32 {
        ($op:ident, |$x:ident, $y:ident| $e:expr) => {{
            let ($x, $y) = (r!($op.a) as u32, r!($op.b) as u32);
            if $e {
                jump!($op.c as i16);
            }
        }};
    }
    macro_rules! br64 {
        ($op:ident, |$x:ident, $y:ident| $e:expr) => {{
            let ($x, $y) = (r!($op.a), r!($op.b));
            if $e {
                jump!($op.c as i16);
            }
        }};
    }
    macro_rules! bri32 {
        ($op:ident, |$x:ident, $y:ident| $e:expr) => {{
            let ($x, $y) = (r!($op.a) as u32, $op.b as i16 as i32 as u32);
            if $e {
                jump!($op.c as i16);
            }
        }};
    }
    macro_rules! bri64 {
        ($op:ident, |$x:ident, $y:ident| $e:expr) => {{
            let ($x, $y) = (r!($op.a), $op.b as i16 as i64 as u64);
            if $e {
                jump!($op.c as i16);
            }
        }};
    }
    macro_rules! f32s {
        ($a:expr, $b:expr) => {
            (f32::from_bits(r!($a) as u32), f32::from_bits(r!($b) as u32))
        };
    }
    macro_rules! f64s {
        ($a:expr, $b:expr) => {
            (f64::from_bits(r!($a)), f64::from_bits(r!($b)))
        };
    }
    macro_rules! float32 {
        ($op:ident, |$x:ident, $y:ident| $e:expr) => {{
            let ($x, $y) = f32s!($op.b, $op.c);
            r!($op.a) = ($e).to_bits() as u64;
        }};
    }
    macro_rules! float64 {
        ($op:ident, |$x:ident, $y:ident| $e:expr) => {{
            let ($x, $y) = f64s!($op.b, $op.c);
            r!($op.a) = ($e).to_bits();
        }};
    }
    macro_rules! load {
        ($op:ident, $addr:expr, $n:literal, |$v:ident| $e:expr) => {{
            let addr: usize = $addr;
            let Some(b) = mem.get(addr..addr + $n) else { exit!(Exit::Trap(Trap::MemoryOutOfBounds)) };
            let $v: [u8; $n] = b.try_into().expect("as long as asked for");
            r!($op.a) = $e as u64;
        }};
    }
    macro_rules! store {
        ($op:ident, $addr:expr, $n:literal, $t:ty) => {{
            let addr: usize = $addr;
            let v = r!($op.a) as $t;
            let Some(b) = mem.get_mut(addr..addr + $n) else { exit!(Exit::Trap(Trap::MemoryOutOfBounds)) };
            b.copy_from_slice(&v.to_le_bytes());
        }};
    }
    macro_rules! addr {
        ($op:ident) => {
            r!($op.b) as u32 as usize + $op.c as usize
        };
    }
    macro_rules! divide {
        ($op:ident, $t:ident, $u:ident, $e:ident, $overflow:expr) => {{
            let (x, y) = (r!($op.b) as $u as $t, r!($op.c) as $u as $t);
            match x.$e(y) {
                Some(v) => r!($op.a) = v as $u as u64,
                None if y == 0 => exit!(Exit::Trap(Trap::DivideByZero)),
                None => $overflow,
            }
        }};
    }
    /// Enters a function of this instance. Its arguments are where its window begins.
    macro_rules! enter {
        ($f:expr, $shift:expr) => {{
            let f: u32 = $f;
            let Some(callee) = module.code(f) else { exit!(Exit::Write(f)) };
            code = &callee.ops;
            func = f;
            pc = 0;
            base += $shift as usize;
            match window(stack, base) {
                Some(w) => regs = w,
                None => exit!(Exit::Trap(Trap::StackOverflow)),
            }
            fuel -= 1;
            if fuel < 0 {
                exit!(Exit::Fuel);
            }
        }};
    }
    macro_rules! call {
        ($f:expr, $shift:expr, $words:expr) => {{
            let f: u32 = $f;
            if module.code(f).is_none() {
                pc -= $words;
                exit!(Exit::Write(f));
            }
            let Some(caller) = frames.get_mut(*depth) else { exit!(Exit::Trap(Trap::StackOverflow)) };
            *caller = Place { inst: me, func, pc: pc as u32, base: base as u32 };
            *depth += 1;
            enter!(f, $shift);
        }};
    }
    macro_rules! ret {
        () => {{
            *depth -= 1;
            let caller = frames[*depth];
            if caller.inst != me {
                *at = caller;
                *fuel_left = fuel;
                return Exit::Return;
            }
            func = caller.func;
            pc = caller.pc as usize;
            base = caller.base as usize;
            match (module.code(func), window(stack, base)) {
                (Some(c), Some(w)) => (code, regs) = (&c.ops, w),
                _ => exit!(Exit::Trap(Trap::StackOverflow)),
            }
        }};
    }

    loop {
        // The code always ends with something that leaves it, so this never fails.
        let Some(&op) = code.get(pc) else { exit!(Exit::Trap(Trap::Unreachable)) };
        pc += 1;
        match op.code {
            Code::Data | Code::Unreachable => exit!(Exit::Trap(Trap::Unreachable)),
            Code::Br => jump!(op.imm() as i32),
            Code::BrTable => {
                let i = (r!(op.a) as u32).min(op.imm());
                pc += i as usize;
            }
            Code::Ret => ret!(),
            Code::Ret1 => {
                regs[0] = r!(op.a);
                ret!()
            }
            Code::RetN => {
                regs.copy_within(op.a as usize..op.a as usize + op.b as usize, 0);
                ret!()
            }
            Code::Call => call!(op.imm(), op.a, 1),
            Code::CallImport => exit!(Exit::Import(op.a, op.imm())),
            Code::CallIndirect => {
                let Some(&target) = table.get(r!(op.b) as u32 as usize) else { exit!(Exit::Trap(Trap::TableOutOfBounds)) };
                let Some(&want) = code.get(pc) else { exit!(Exit::Trap(Trap::Unreachable)) };
                pc += 1;
                let (owner, f) = func_of(target);
                if owner != me || (f as usize) < module.func_imports {
                    if target == crate::NULL {
                        exit!(Exit::Trap(Trap::NullFunction));
                    }
                    // The type is checked there, and it stands in the word that was just read.
                    exit!(Exit::Invoke(op.a, target));
                }
                if inst.types[module.funcs[f as usize].ty as usize] != inst.types[want.imm() as usize] {
                    exit!(Exit::Trap(Trap::WrongType));
                }
                call!(f, op.a, 2);
            }
            Code::TailCall => {
                let Some(&f) = code.get(pc) else { exit!(Exit::Trap(Trap::Unreachable)) };
                if module.code(f.imm()).is_none() {
                    pc -= 1;
                    exit!(Exit::Write(f.imm()));
                }
                regs.copy_within(op.a as usize..op.a as usize + op.b as usize, 0);
                enter!(f.imm(), 0);
            }
            Code::Zero => regs[op.a as usize..op.a as usize + op.b as usize].fill(0),
            Code::Copy => set!(op, r!(op.b)),
            Code::Copy2 => {
                let v = [r!(op.b), regs[op.b as usize + 1]];
                r!(op.a) = v[0];
                regs[op.a as usize + 1] = v[1];
            }
            Code::Const => set!(op, op.imm() as i32 as i64 as u64),
            Code::Const64 => {
                let Some(high) = code.get(pc) else { exit!(Exit::Trap(Trap::Unreachable)) };
                pc += 1;
                set!(op, op.imm() as u64 | (high.imm() as u64) << 32);
            }
            Code::Select => {
                let Some(cond) = code.get(pc) else { exit!(Exit::Trap(Trap::Unreachable)) };
                pc += 1;
                let (x, y) = (r!(op.b), r!(op.c));
                set!(op, if r!(cond.b) as u32 != 0 { x } else { y });
            }
            Code::Select2 => {
                let Some(cond) = code.get(pc) else { exit!(Exit::Trap(Trap::Unreachable)) };
                pc += 1;
                let from = if r!(cond.b) as u32 != 0 { op.b } else { op.c };
                let v = [r!(from), regs[from as usize + 1]];
                r!(op.a) = v[0];
                regs[op.a as usize + 1] = v[1];
            }
            Code::GlobalGet => set!(op, globals[inst.globals[op.imm() as usize] as usize].value[0]),
            Code::GlobalSet => globals[inst.globals[op.imm() as usize] as usize].value[0] = r!(op.a),
            Code::MemSize => set!(op, (mem.len() >> 16) as u64),
            Code::Slow => {
                pc += 2;
                exit!(Exit::Slow(op));
            }

            Code::Load8S => load!(op, addr!(op), 1, |b| i8::from_le_bytes(b) as i64),
            Code::Load8U => load!(op, addr!(op), 1, |b| b[0]),
            Code::Load16S => load!(op, addr!(op), 2, |b| i16::from_le_bytes(b) as i64),
            Code::Load16U => load!(op, addr!(op), 2, |b| u16::from_le_bytes(b)),
            Code::Load32S => load!(op, addr!(op), 4, |b| i32::from_le_bytes(b) as i64),
            Code::Load32U => load!(op, addr!(op), 4, |b| u32::from_le_bytes(b)),
            Code::Load64 => load!(op, addr!(op), 8, |b| u64::from_le_bytes(b)),
            Code::Store8 => store!(op, addr!(op), 1, u8),
            Code::Store16 => store!(op, addr!(op), 2, u16),
            Code::Store32 => store!(op, addr!(op), 4, u32),
            Code::Store64 => store!(op, addr!(op), 8, u64),
            Code::Far => {
                let Some(offset) = code.get(pc) else { exit!(Exit::Trap(Trap::Unreachable)) };
                pc += 1;
                let addr = r!(op.b) as u32 as usize + offset.imm() as usize;
                const S8: u8 = Code::Load8S as u8;
                const U8: u8 = Code::Load8U as u8;
                const S16: u8 = Code::Load16S as u8;
                const U16: u8 = Code::Load16U as u8;
                const S32: u8 = Code::Load32S as u8;
                const U32: u8 = Code::Load32U as u8;
                const U64: u8 = Code::Load64 as u8;
                const TO8: u8 = Code::Store8 as u8;
                const TO16: u8 = Code::Store16 as u8;
                const TO32: u8 = Code::Store32 as u8;
                match op.x {
                    S8 => load!(op, addr, 1, |b| i8::from_le_bytes(b) as i64),
                    U8 => load!(op, addr, 1, |b| b[0]),
                    S16 => load!(op, addr, 2, |b| i16::from_le_bytes(b) as i64),
                    U16 => load!(op, addr, 2, |b| u16::from_le_bytes(b)),
                    S32 => load!(op, addr, 4, |b| i32::from_le_bytes(b) as i64),
                    U32 => load!(op, addr, 4, |b| u32::from_le_bytes(b)),
                    U64 => load!(op, addr, 8, |b| u64::from_le_bytes(b)),
                    TO8 => store!(op, addr, 1, u8),
                    TO16 => store!(op, addr, 2, u16),
                    TO32 => store!(op, addr, 4, u32),
                    _ => store!(op, addr, 8, u64),
                }
            }

            // The low half of these results doesn't depend on the high halves, so they serve `i32` too.
            Code::Add => int64!(op, |x, y| x.wrapping_add(y)),
            Code::Sub => int64!(op, |x, y| x.wrapping_sub(y)),
            Code::Mul => int64!(op, |x, y| x.wrapping_mul(y)),
            Code::And => int64!(op, |x, y| x & y),
            Code::Or => int64!(op, |x, y| x | y),
            Code::Xor => int64!(op, |x, y| x ^ y),
            Code::AddI => imm64!(op, |x, y| x.wrapping_add(y)),
            Code::MulI => imm64!(op, |x, y| x.wrapping_mul(y)),
            Code::AndI => imm64!(op, |x, y| x & y),
            Code::OrI => imm64!(op, |x, y| x | y),
            Code::XorI => imm64!(op, |x, y| x ^ y),
            Code::Shl32 => int32!(op, |x, y| x.wrapping_shl(y)),
            Code::ShrS32 => int32!(op, |x, y| (x as i32).wrapping_shr(y)),
            Code::ShrU32 => int32!(op, |x, y| x.wrapping_shr(y)),
            Code::Rotl32 => int32!(op, |x, y| x.rotate_left(y & 31)),
            Code::Rotr32 => int32!(op, |x, y| x.rotate_right(y & 31)),
            Code::Shl32I => imm32!(op, |x, y| x.wrapping_shl(y)),
            Code::ShrS32I => imm32!(op, |x, y| (x as i32).wrapping_shr(y)),
            Code::ShrU32I => imm32!(op, |x, y| x.wrapping_shr(y)),
            Code::Rotl32I => imm32!(op, |x, y| x.rotate_left(y & 31)),
            Code::Shl64 => int64!(op, |x, y| x.wrapping_shl(y as u32)),
            Code::ShrS64 => int64!(op, |x, y| (x as i64).wrapping_shr(y as u32)),
            Code::ShrU64 => int64!(op, |x, y| x.wrapping_shr(y as u32)),
            Code::Rotl64 => int64!(op, |x, y| x.rotate_left(y as u32 & 63)),
            Code::Rotr64 => int64!(op, |x, y| x.rotate_right(y as u32 & 63)),
            Code::Shl64I => imm64!(op, |x, y| x.wrapping_shl(y as u32)),
            Code::ShrS64I => imm64!(op, |x, y| (x as i64).wrapping_shr(y as u32)),
            Code::ShrU64I => imm64!(op, |x, y| x.wrapping_shr(y as u32)),
            Code::Rotl64I => imm64!(op, |x, y| x.rotate_left(y as u32 & 63)),
            Code::DivS32 => divide!(op, i32, u32, checked_div, exit!(Exit::Trap(Trap::DivideOverflow))),
            Code::DivU32 => divide!(op, u32, u32, checked_div, exit!(Exit::Trap(Trap::DivideOverflow))),
            Code::RemS32 => divide!(op, i32, u32, checked_rem, r!(op.a) = 0),
            Code::RemU32 => divide!(op, u32, u32, checked_rem, r!(op.a) = 0),
            Code::DivS64 => divide!(op, i64, u64, checked_div, exit!(Exit::Trap(Trap::DivideOverflow))),
            Code::DivU64 => divide!(op, u64, u64, checked_div, exit!(Exit::Trap(Trap::DivideOverflow))),
            Code::RemS64 => divide!(op, i64, u64, checked_rem, r!(op.a) = 0),
            Code::RemU64 => divide!(op, u64, u64, checked_rem, r!(op.a) = 0),
            Code::Clz32 => set!(op, (r!(op.b) as u32).leading_zeros() as u64),
            Code::Ctz32 => set!(op, (r!(op.b) as u32).trailing_zeros() as u64),
            Code::Popcnt32 => set!(op, (r!(op.b) as u32).count_ones() as u64),
            Code::Clz64 => set!(op, r!(op.b).leading_zeros() as u64),
            Code::Ctz64 => set!(op, r!(op.b).trailing_zeros() as u64),
            Code::Popcnt64 => set!(op, r!(op.b).count_ones() as u64),
            Code::Ext8S => set!(op, r!(op.b) as i8 as i64 as u64),
            Code::Ext16S => set!(op, r!(op.b) as i16 as i64 as u64),
            Code::Ext32S => set!(op, r!(op.b) as i32 as i64 as u64),
            Code::Ext32U => set!(op, r!(op.b) as u32 as u64),

            Code::Eq32 => int32!(op, |x, y| x == y),
            Code::Ne32 => int32!(op, |x, y| x != y),
            Code::LtS32 => int32!(op, |x, y| (x as i32) < y as i32),
            Code::LtU32 => int32!(op, |x, y| x < y),
            Code::LeS32 => int32!(op, |x, y| x as i32 <= y as i32),
            Code::LeU32 => int32!(op, |x, y| x <= y),
            Code::Eq64 => int64!(op, |x, y| x == y),
            Code::Ne64 => int64!(op, |x, y| x != y),
            Code::LtS64 => int64!(op, |x, y| (x as i64) < y as i64),
            Code::LtU64 => int64!(op, |x, y| x < y),
            Code::LeS64 => int64!(op, |x, y| x as i64 <= y as i64),
            Code::LeU64 => int64!(op, |x, y| x <= y),
            Code::EqI32 => imm32!(op, |x, y| x == y),
            Code::NeI32 => imm32!(op, |x, y| x != y),
            Code::LtSI32 => imm32!(op, |x, y| (x as i32) < y as i32),
            Code::LtUI32 => imm32!(op, |x, y| x < y),
            Code::GtSI32 => imm32!(op, |x, y| x as i32 > y as i32),
            Code::GtUI32 => imm32!(op, |x, y| x > y),
            Code::EqI64 => imm64!(op, |x, y| x == y),
            Code::NeI64 => imm64!(op, |x, y| x != y),
            Code::LtSI64 => imm64!(op, |x, y| (x as i64) < y as i64),
            Code::LtUI64 => imm64!(op, |x, y| x < y),
            Code::GtSI64 => imm64!(op, |x, y| x as i64 > y as i64),
            Code::GtUI64 => imm64!(op, |x, y| x > y),
            Code::BrEq32 => br32!(op, |x, y| x == y),
            Code::BrNe32 => br32!(op, |x, y| x != y),
            Code::BrLtS32 => br32!(op, |x, y| (x as i32) < y as i32),
            Code::BrLtU32 => br32!(op, |x, y| x < y),
            Code::BrLeS32 => br32!(op, |x, y| x as i32 <= y as i32),
            Code::BrLeU32 => br32!(op, |x, y| x <= y),
            Code::BrEq64 => br64!(op, |x, y| x == y),
            Code::BrNe64 => br64!(op, |x, y| x != y),
            Code::BrLtS64 => br64!(op, |x, y| (x as i64) < y as i64),
            Code::BrLtU64 => br64!(op, |x, y| x < y),
            Code::BrLeS64 => br64!(op, |x, y| x as i64 <= y as i64),
            Code::BrLeU64 => br64!(op, |x, y| x <= y),
            Code::BrEqI32 => bri32!(op, |x, y| x == y),
            Code::BrNeI32 => bri32!(op, |x, y| x != y),
            Code::BrLtSI32 => bri32!(op, |x, y| (x as i32) < y as i32),
            Code::BrLtUI32 => bri32!(op, |x, y| x < y),
            Code::BrGtSI32 => bri32!(op, |x, y| x as i32 > y as i32),
            Code::BrGtUI32 => bri32!(op, |x, y| x > y),
            Code::BrEqI64 => bri64!(op, |x, y| x == y),
            Code::BrNeI64 => bri64!(op, |x, y| x != y),
            Code::BrLtSI64 => bri64!(op, |x, y| (x as i64) < y as i64),
            Code::BrLtUI64 => bri64!(op, |x, y| x < y),
            Code::BrGtSI64 => bri64!(op, |x, y| x as i64 > y as i64),
            Code::BrGtUI64 => bri64!(op, |x, y| x > y),

            Code::EqF32 => {
                let (x, y) = f32s!(op.b, op.c);
                set!(op, ((x == y) as u8 ^ op.x) as u64);
            }
            Code::LtF32 => {
                let (x, y) = f32s!(op.b, op.c);
                set!(op, ((x < y) as u8 ^ op.x) as u64);
            }
            Code::LeF32 => {
                let (x, y) = f32s!(op.b, op.c);
                set!(op, ((x <= y) as u8 ^ op.x) as u64);
            }
            Code::EqF64 => {
                let (x, y) = f64s!(op.b, op.c);
                set!(op, ((x == y) as u8 ^ op.x) as u64);
            }
            Code::LtF64 => {
                let (x, y) = f64s!(op.b, op.c);
                set!(op, ((x < y) as u8 ^ op.x) as u64);
            }
            Code::LeF64 => {
                let (x, y) = f64s!(op.b, op.c);
                set!(op, ((x <= y) as u8 ^ op.x) as u64);
            }
            Code::BrEqF32 => {
                let (x, y) = f32s!(op.a, op.b);
                if (x == y) as u8 != op.x {
                    jump!(op.c as i16);
                }
            }
            Code::BrLtF32 => {
                let (x, y) = f32s!(op.a, op.b);
                if (x < y) as u8 != op.x {
                    jump!(op.c as i16);
                }
            }
            Code::BrLeF32 => {
                let (x, y) = f32s!(op.a, op.b);
                if (x <= y) as u8 != op.x {
                    jump!(op.c as i16);
                }
            }
            Code::BrEqF64 => {
                let (x, y) = f64s!(op.a, op.b);
                if (x == y) as u8 != op.x {
                    jump!(op.c as i16);
                }
            }
            Code::BrLtF64 => {
                let (x, y) = f64s!(op.a, op.b);
                if (x < y) as u8 != op.x {
                    jump!(op.c as i16);
                }
            }
            Code::BrLeF64 => {
                let (x, y) = f64s!(op.a, op.b);
                if (x <= y) as u8 != op.x {
                    jump!(op.c as i16);
                }
            }
            Code::AddF32 => float32!(op, |x, y| x + y),
            Code::SubF32 => float32!(op, |x, y| x - y),
            Code::MulF32 => float32!(op, |x, y| x * y),
            Code::DivF32 => float32!(op, |x, y| x / y),
            Code::AddF64 => float64!(op, |x, y| x + y),
            Code::SubF64 => float64!(op, |x, y| x - y),
            Code::MulF64 => float64!(op, |x, y| x * y),
            Code::DivF64 => float64!(op, |x, y| x / y),
            Code::AbsF32 => set!(op, r!(op.b) & 0x7FFF_FFFF),
            Code::NegF32 => set!(op, r!(op.b) ^ 0x8000_0000),
            Code::SqrtF32 => set!(op, f32::from_bits(r!(op.b) as u32).sqrt().to_bits() as u64),
            Code::AbsF64 => set!(op, r!(op.b) & !(1 << 63)),
            Code::NegF64 => set!(op, r!(op.b) ^ 1 << 63),
            Code::SqrtF64 => set!(op, f64::from_bits(r!(op.b)).sqrt().to_bits()),
            Code::Num1 => match num1(op.x, r!(op.b)) {
                Ok(v) => set!(op, v),
                Err(t) => exit!(Exit::Trap(t)),
            },
            Code::Num2 => set!(op, num2(op.x, r!(op.b), r!(op.c))),
            Code::Simd => exit!(Exit::Trap(Trap::Unreachable)),
        }
    }
}
