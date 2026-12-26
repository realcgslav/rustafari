//! The interpreter: one small function per operation, each of which ends by calling the one of the next operation.
//!
//! The compiler turns such a last call into a jump, so there is no loop, and the state of the machine stays in the
//! processor's registers: the arguments of these functions are just as many as a call passes there. The language doesn't
//! promise that jump. Builds without optimisation return to a loop after every operation instead (see `TAIL`), and a
//! test runs every operation many times on a small stack.
//!
//! It holds only what needs registers, one memory, one table and the global variables of one instance. For everything
//! else it stops with an [`Exit`], and the [`Store`](crate::Store) does the rest and comes back. So nothing is borrowed
//! while JavaScript runs.

use crate::Trap;
use crate::code::{Code, Op};
use crate::module::Module;
use crate::num::{atomic, no_atomic, no_integer, num1, num2};
use crate::simd;
use crate::store::{Global, Instance, func_of};
use std::cell::Cell;

/// A register is named with 16 bits, so in a window of this size no access needs a check.
pub(crate) const WINDOW: usize = 1 << 16;
pub(crate) type Regs = [Cell<u64>; WINDOW];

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

#[derive(Clone, Copy)]
pub(crate) enum Exit {
    /// The function returned to another instance, or to the outside.
    Return,
    /// The fuel is used up.
    Fuel,
    /// The function has no code yet. The call will be run again.
    Write(u32),
    /// Calls something outside of this instance, with arguments from the register on.
    ///
    /// The last number is the type that the function has to have.
    Invoke(u16, u64, u32),
    Import(u16, u32),
    /// An operation of the group [`Code::Slow`], whose further words are right before the place where it stopped.
    Slow(Instr),
    Trap(Trap),
}

/// An operation: the function that does it, and what it works on. See [`Op`].
#[derive(Clone, Copy)]
pub(crate) struct Instr {
    pub run: Handler,
    pub a: u16,
    pub b: u16,
    /// A register, a constant or the target of a jump.
    pub imm: u32,
}
const _: () = assert!(size_of::<Instr>() == 16);
impl std::fmt::Debug for Instr {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} {} {}", self.a, self.b, self.imm)
    }
}
impl Instr {
    pub fn new(op: &Op) -> Instr {
        let (run, imm) = match op.code {
            Code::Simd => (simd::handler(op.x), op.c),
            code => (HANDLERS[code as usize], op.c | (op.x as u32) << 16),
        };
        Instr { run, a: op.a, b: op.b, imm }
    }
    #[inline(always)]
    pub fn c(&self) -> u16 {
        self.imm as u16
    }
    /// The upper half of the last field: a register, or the number of an operation in its group.
    #[inline(always)]
    pub fn d(&self) -> u16 {
        (self.imm >> 16) as u16
    }
    /// The 64 bits of a word of data.
    #[inline(always)]
    pub fn wide(&self) -> u64 {
        self.imm as u64 | (self.a as u64) << 32 | (self.b as u64) << 48
    }
    #[inline(always)]
    pub fn x(&self) -> u8 {
        self.d() as u8
    }
}

/// What is needed less often than the arguments of the functions.
pub(crate) struct Context<'a> {
    /// The running function.
    pub code: &'a [Instr],
    pub at: Place,
    pub fuel: i32,
    pub depth: usize,
    pub stack: &'a [Cell<u64>],
    pub frames: &'a mut [Place],
    pub module: &'a Module,
    pub inst: &'a Instance,
    pub table: &'a [u64],
    pub globals: &'a mut [Global],
    pub exit: Exit,
    /// The next operation, for builds that return after each.
    pub ip: &'a [Instr],
}

macro_rules! handler {
    ($(#[$m:meta])* $v:vis fn $name:ident<$a:lifetime, $c:lifetime>($($args:tt)*) $body:block) => {
        // The convention of Unix passes six arguments in registers, the one of Windows only four.
        #[cfg(all(windows, target_arch = "x86_64"))]
        #[allow(improper_ctypes_definitions)]
        $(#[$m])* $v extern "sysv64" fn $name<$a, $c>($($args)*) $body
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        $(#[$m])* $v fn $name<$a, $c>($($args)*) $body
    };
}
#[cfg(all(windows, target_arch = "x86_64"))]
#[allow(improper_ctypes_definitions)]
pub(crate) type Handler = for<'a, 'c> extern "sysv64" fn(&'a [Instr], &'a Regs, &'c mut [u8], &'c mut Context<'a>);
#[cfg(not(all(windows, target_arch = "x86_64")))]
pub(crate) type Handler = for<'a, 'c> fn(&'a [Instr], &'a Regs, &'c mut [u8], &'c mut Context<'a>);

pub(crate) use handler;

/// Whether the last call of a function becomes a jump.
pub(crate) const TAIL: bool = !cfg!(debug_assertions);

#[inline(always)]
fn window(stack: &[Cell<u64>], base: usize) -> Option<&Regs> {
    stack.get(base..)?.first_chunk()
}

impl<'a> Context<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(at: Place, fuel: i32, depth: usize, stack: &'a [Cell<u64>], frames: &'a mut [Place], module: &'a Module, inst: &'a Instance, table: &'a [u64], globals: &'a mut [Global]) -> Self {
        Context { code: &[], at, fuel, depth, stack, frames, module, inst, table, globals, exit: Exit::Return, ip: &[] }
    }
    /// Runs until something stops it. Where it is then stands in `at`.
    pub fn run(&mut self, mem: &mut [u8]) -> Exit {
        let Some(code) = self.module.code(self.at.func) else { return Exit::Write(self.at.func) };
        self.code = &code.ops;
        self.ip = self.code.get(self.at.pc as usize..).unwrap_or(&[]);
        // An empty list of operations is the sign that something stopped.
        while let Some(op) = self.ip.first() {
            let Some(regs) = window(self.stack, self.at.base as usize) else { return Exit::Trap(Trap::StackOverflow) };
            (op.run)(std::mem::take(&mut self.ip), regs, mem, self);
        }
        self.exit
    }
    /// Stops. `rest` is what comes after the current operation.
    #[cold]
    #[inline(never)]
    fn stop(&mut self, rest: &[Instr], e: Exit) {
        self.at.pc = (self.code.len() - rest.len()) as u32;
        self.exit = e;
    }
    #[cold]
    #[inline(never)]
    pub fn trap(&mut self, rest: &[Instr], t: Trap) {
        self.stop(rest, Exit::Trap(t));
    }
}

/// Goes on with the next operation.
macro_rules! next {
    ($rest:expr, $regs:expr, $mem:expr, $ctx:expr) => {{
        let rest = $rest;
        if $crate::exec::TAIL && let Some(op) = rest.first() {
            return (op.run)(rest, $regs, $mem, $ctx);
        }
        // The code always ends with something that leaves it, so this happens only without jumps.
        $ctx.ip = rest;
        return;
    }};
}

pub(crate) use next;

macro_rules! operations {
    ($($name:ident |$op:ident, $rest:ident, $regs:ident, $mem:ident, $ctx:ident| $body:block)*) => {
        #[allow(non_snake_case)]
        mod handlers {
            use super::*;
            $(handler! {
                #[allow(unused_mut, unused_variables, unused_assignments, clippy::neg_cmp_op_on_partial_ord)]
                pub fn $name<'a, 'c>(ip: &'a [Instr], mut $regs: &'a Regs, $mem: &'c mut [u8], $ctx: &'c mut Context<'a>) {
                    let Some(($op, mut $rest)) = ip.split_first() else { return };
                    $body
                    #[allow(unreachable_code)]
                    {
                        next!($rest, $regs, $mem, $ctx)
                    }
                }
            })*
        }
        static HANDLERS: [Handler; Code::Simd as usize + 1] = {
            let mut t = [handlers::Unreachable as Handler; Code::Simd as usize + 1];
            $(t[Code::$name as usize] = handlers::$name;)*
            t
        };
    };
}

/// The value of a register, and a new one for it.
macro_rules! r {
    ($regs:ident[$r:expr]) => {
        $regs[$r as usize].get()
    };
}
macro_rules! set {
    ($regs:ident[$r:expr] = $v:expr) => {
        $regs[$r as usize].set($v)
    };
}
macro_rules! f32_of {
    ($regs:ident[$r:expr]) => {
        f32::from_bits(r!($regs[$r]) as u32)
    };
}
macro_rules! f64_of {
    ($regs:ident[$r:expr]) => {
        f64::from_bits(r!($regs[$r]))
    };
}
/// Goes on at another place of the function. Every loop jumps, so counting jumps is enough to notice an endless one.
macro_rules! jump {
    ($to:expr, $rest:ident, $ctx:ident) => {{
        $rest = $ctx.code.get($to as usize..).unwrap_or(&[]);
        $ctx.fuel -= 1;
        if $ctx.fuel < 0 {
            return $ctx.stop($rest, Exit::Fuel);
        }
    }};
}
/// A second word of the operation.
macro_rules! word {
    ($rest:ident) => {{
        let Some((w, r)) = $rest.split_first() else { return };
        $rest = r;
        w
    }};
}
macro_rules! load {
    ($addr:expr, $n:literal, $op:ident, $rest:ident, $regs:ident, $mem:ident, $ctx:ident, |$v:ident| $e:expr) => {{
        let addr: usize = $addr;
        let Some(b) = $mem.get(addr..addr + $n) else { return $ctx.trap($rest, Trap::MemoryOutOfBounds) };
        let $v: [u8; $n] = b.try_into().unwrap_or_default();
        set!($regs[$op.a] = $e as u64);
    }};
}
macro_rules! store {
    ($addr:expr, $n:literal, $v:expr, $rest:ident, $mem:ident, $ctx:ident) => {{
        let addr: usize = $addr;
        let v = $v;
        let Some(b) = $mem.get_mut(addr..addr + $n) else { return $ctx.trap($rest, Trap::MemoryOutOfBounds) };
        b.copy_from_slice(&v.to_le_bytes());
    }};
}
macro_rules! divide {
    ($op:ident, $rest:ident, $regs:ident, $ctx:ident, $t:ident, $u:ident, $e:ident, $overflow:expr) => {{
        let (x, y) = (r!($regs[$op.b]) as $u as $t, r!($regs[$op.c()]) as $u as $t);
        match x.$e(y) {
            Some(v) => set!($regs[$op.a] = v as $u as u64),
            None if y == 0 => return $ctx.trap($rest, Trap::DivideByZero),
            None => $overflow,
        }
    }};
}
/// Enters a function of this instance. Its arguments are where its window begins.
macro_rules! enter {
    ($callee:expr, $f:expr, $shift:expr, $rest:ident, $regs:ident, $ctx:ident) => {{
        $ctx.code = &$callee.ops;
        $rest = $ctx.code;
        $ctx.at.func = $f;
        $ctx.at.base += $shift as u32;
        match window($ctx.stack, $ctx.at.base as usize) {
            Some(w) => $regs = w,
            None => return $ctx.trap($rest, Trap::StackOverflow),
        }
        $ctx.fuel -= 1;
        if $ctx.fuel < 0 {
            return $ctx.stop($rest, Exit::Fuel);
        }
    }};
}
macro_rules! call {
    ($f:expr, $shift:expr, $rest:ident, $regs:ident, $ctx:ident) => {{
        let f: u32 = $f;
        let pc = ($ctx.code.len() - $rest.len()) as u32;
        let Some(callee) = $ctx.module.code(f) else {
            $ctx.at.pc = pc - 1;
            $ctx.exit = Exit::Write(f);
            return;
        };
        let Some(caller) = $ctx.frames.get_mut($ctx.depth) else { return $ctx.trap($rest, Trap::StackOverflow) };
        *caller = Place { pc, ..$ctx.at };
        $ctx.depth += 1;
        enter!(callee, f, $shift, $rest, $regs, $ctx);
    }};
}
macro_rules! ret {
    ($rest:ident, $regs:ident, $ctx:ident) => {{
        $ctx.depth -= 1;
        let Some(&caller) = $ctx.frames.get($ctx.depth) else { return };
        let me = $ctx.at.inst;
        $ctx.at = caller;
        if caller.inst != me {
            $ctx.exit = Exit::Return;
            return;
        }
        match ($ctx.module.code(caller.func), window($ctx.stack, caller.base as usize)) {
            (Some(c), Some(w)) => ($ctx.code, $regs) = (&c.ops, w),
            _ => return $ctx.trap($rest, Trap::StackOverflow),
        }
        $rest = $ctx.code.get(caller.pc as usize..).unwrap_or(&[]);
    }};
}

operations! {
    Unreachable |op, rest, regs, mem, ctx| {
        return ctx.trap(rest, Trap::Unreachable);
    }
    Br |op, rest, regs, mem, ctx| {
        jump!(op.imm, rest, ctx);
    }
    BrTable |op, rest, regs, mem, ctx| {
        let i = (r!(regs[op.a]) as u32).min(op.imm);
        let Some(to) = rest.get(i as usize) else { return };
        jump!(to.imm, rest, ctx);
    }
    Ret |op, rest, regs, mem, ctx| {
        ret!(rest, regs, ctx);
    }
    Ret1 |op, rest, regs, mem, ctx| {
        set!(regs[0] = r!(regs[op.a]));
        ret!(rest, regs, ctx);
    }
    RetN |op, rest, regs, mem, ctx| {
        for i in 0..op.b as usize {
            set!(regs[i] = r!(regs[(op.a as usize + i) % WINDOW]));
        }
        ret!(rest, regs, ctx);
    }
    Call |op, rest, regs, mem, ctx| {
        call!(op.imm, op.a, rest, regs, ctx);
    }
    CallImport |op, rest, regs, mem, ctx| {
        return ctx.stop(rest, Exit::Import(op.a, op.imm));
    }
    CallIndirect |op, rest, regs, mem, ctx| {
        let Some(&target) = ctx.table.get(r!(regs[op.b]) as u32 as usize) else { return ctx.trap(rest, Trap::TableOutOfBounds) };
        let (owner, f) = func_of(target);
        if owner != ctx.at.inst || (f as usize) < ctx.module.func_imports {
            // The type is checked there.
            return ctx.stop(rest, Exit::Invoke(op.a, target, op.imm));
        }
        if ctx.inst.types[ctx.module.funcs[f as usize].ty as usize] != ctx.inst.types[op.imm as usize] {
            return ctx.trap(rest, Trap::WrongType);
        }
        call!(f, op.a,  rest, regs, ctx);
    }
    TailCall |op, rest, regs, mem, ctx| {
        let f = op.imm;
        let Some(callee) = ctx.module.code(f) else {
            ctx.at.pc = (ctx.code.len() - rest.len()) as u32 - 1;
            ctx.exit = Exit::Write(f);
            return;
        };
        for i in 0..op.b as usize {
            set!(regs[i] = r!(regs[(op.a as usize + i) % WINDOW]));
        }
        enter!(callee, f, 0, rest, regs, ctx);
    }
    Zero |op, rest, regs, mem, ctx| {
        for i in 0..op.b as usize {
            set!(regs[(op.a as usize + i) % WINDOW] = 0);
        }
    }
    Copy |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]));
    }
    Copy2 |op, rest, regs, mem, ctx| {
        let v = [r!(regs[op.b]), r!(regs[op.b.wrapping_add(1)])];
        set!(regs[op.a] = v[0]);
        set!(regs[op.a.wrapping_add(1)] = v[1]);
    }
    Const |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = op.imm as i32 as i64 as u64);
    }
    Const64 |op, rest, regs, mem, ctx| {
        let high = word!(rest);
        set!(regs[op.a] = op.imm as u64 | (high.imm as u64) << 32);
    }
    Select |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = if r!(regs[op.d()]) as u32 != 0 { x } else { y });
    }
    Select2 |op, rest, regs, mem, ctx| {
        let from = if r!(regs[op.d()]) as u32 != 0 { op.b } else { op.c() };
        let v = [r!(regs[from]), r!(regs[from.wrapping_add(1)])];
        set!(regs[op.a] = v[0]);
        set!(regs[op.a.wrapping_add(1)] = v[1]);
    }
    GlobalGet |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = ctx.globals[ctx.inst.globals[op.imm as usize] as usize].value[0]);
    }
    GlobalSet |op, rest, regs, mem, ctx| {
        ctx.globals[ctx.inst.globals[op.imm as usize] as usize].value[0] = r!(regs[op.a]);
    }
    MemSize |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = (mem.len() >> 16) as u64);
    }
    Slow |op, rest, regs, mem, ctx| {
        let Some(rest) = rest.get(2..) else { return };
        return ctx.stop(rest, Exit::Slow(*op));
    }

    // Loads and stores.
    Load8S |op, rest, regs, mem, ctx| {
        load!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 1, op, rest, regs, mem, ctx, |b| i8::from_le_bytes(b) as i64);
    }
    Load8U |op, rest, regs, mem, ctx| {
        load!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 1, op, rest, regs, mem, ctx, |b| b[0]);
    }
    Load16S |op, rest, regs, mem, ctx| {
        load!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 2, op, rest, regs, mem, ctx, |b| i16::from_le_bytes(b) as i64);
    }
    Load16U |op, rest, regs, mem, ctx| {
        load!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 2, op, rest, regs, mem, ctx, |b| u16::from_le_bytes(b));
    }
    Load32S |op, rest, regs, mem, ctx| {
        load!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 4, op, rest, regs, mem, ctx, |b| i32::from_le_bytes(b) as i64);
    }
    Load32U |op, rest, regs, mem, ctx| {
        load!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 4, op, rest, regs, mem, ctx, |b| u32::from_le_bytes(b));
    }
    Load64 |op, rest, regs, mem, ctx| {
        load!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 8, op, rest, regs, mem, ctx, |b| u64::from_le_bytes(b));
    }
    Store8 |op, rest, regs, mem, ctx| {
        store!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 1, r!(regs[op.a]) as u8, rest, mem, ctx);
    }
    Store16 |op, rest, regs, mem, ctx| {
        store!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 2, r!(regs[op.a]) as u16, rest, mem, ctx);
    }
    Store32 |op, rest, regs, mem, ctx| {
        store!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 4, r!(regs[op.a]) as u32, rest, mem, ctx);
    }
    Store64 |op, rest, regs, mem, ctx| {
        store!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 8, r!(regs[op.a]) as u64, rest, mem, ctx);
    }
    Store8I |op, rest, regs, mem, ctx| {
        store!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 1, op.a as i16 as u8, rest, mem, ctx);
    }
    Store16I |op, rest, regs, mem, ctx| {
        store!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 2, op.a as i16 as u16, rest, mem, ctx);
    }
    Store32I |op, rest, regs, mem, ctx| {
        store!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 4, op.a as i16 as u32, rest, mem, ctx);
    }
    Store64I |op, rest, regs, mem, ctx| {
        store!(r!(regs[op.b]) as u32 as usize + op.imm as usize, 8, op.a as i16 as u64, rest, mem, ctx);
    }
    Load8SAt |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(r!(regs[op.c()]) as u32) as usize + op.d() as usize;
        load!(at, 1, op, rest, regs, mem, ctx, |b| i8::from_le_bytes(b) as i64);
    }
    Load8UAt |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(r!(regs[op.c()]) as u32) as usize + op.d() as usize;
        load!(at, 1, op, rest, regs, mem, ctx, |b| b[0]);
    }
    Load16SAt |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(r!(regs[op.c()]) as u32) as usize + op.d() as usize;
        load!(at, 2, op, rest, regs, mem, ctx, |b| i16::from_le_bytes(b) as i64);
    }
    Load16UAt |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(r!(regs[op.c()]) as u32) as usize + op.d() as usize;
        load!(at, 2, op, rest, regs, mem, ctx, |b| u16::from_le_bytes(b));
    }
    Load32SAt |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(r!(regs[op.c()]) as u32) as usize + op.d() as usize;
        load!(at, 4, op, rest, regs, mem, ctx, |b| i32::from_le_bytes(b) as i64);
    }
    Load32UAt |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(r!(regs[op.c()]) as u32) as usize + op.d() as usize;
        load!(at, 4, op, rest, regs, mem, ctx, |b| u32::from_le_bytes(b));
    }
    Load64At |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(r!(regs[op.c()]) as u32) as usize + op.d() as usize;
        load!(at, 8, op, rest, regs, mem, ctx, |b| u64::from_le_bytes(b));
    }
    Load8SBy |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(op.c() as i16 as u32) as usize + op.d() as usize;
        load!(at, 1, op, rest, regs, mem, ctx, |b| i8::from_le_bytes(b) as i64);
    }
    Load8UBy |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(op.c() as i16 as u32) as usize + op.d() as usize;
        load!(at, 1, op, rest, regs, mem, ctx, |b| b[0]);
    }
    Load16SBy |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(op.c() as i16 as u32) as usize + op.d() as usize;
        load!(at, 2, op, rest, regs, mem, ctx, |b| i16::from_le_bytes(b) as i64);
    }
    Load16UBy |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(op.c() as i16 as u32) as usize + op.d() as usize;
        load!(at, 2, op, rest, regs, mem, ctx, |b| u16::from_le_bytes(b));
    }
    Load32SBy |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(op.c() as i16 as u32) as usize + op.d() as usize;
        load!(at, 4, op, rest, regs, mem, ctx, |b| i32::from_le_bytes(b) as i64);
    }
    Load32UBy |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(op.c() as i16 as u32) as usize + op.d() as usize;
        load!(at, 4, op, rest, regs, mem, ctx, |b| u32::from_le_bytes(b));
    }
    Load64By |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(op.c() as i16 as u32) as usize + op.d() as usize;
        load!(at, 8, op, rest, regs, mem, ctx, |b| u64::from_le_bytes(b));
    }
    Store8At |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(r!(regs[op.c()]) as u32) as usize + op.d() as usize;
        store!(at, 1, r!(regs[op.a]) as u8, rest, mem, ctx);
    }
    Store16At |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(r!(regs[op.c()]) as u32) as usize + op.d() as usize;
        store!(at, 2, r!(regs[op.a]) as u16, rest, mem, ctx);
    }
    Store32At |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(r!(regs[op.c()]) as u32) as usize + op.d() as usize;
        store!(at, 4, r!(regs[op.a]) as u32, rest, mem, ctx);
    }
    Store64At |op, rest, regs, mem, ctx| {
        let at = (r!(regs[op.b]) as u32).wrapping_add(r!(regs[op.c()]) as u32) as usize + op.d() as usize;
        store!(at, 8, r!(regs[op.a]) as u64, rest, mem, ctx);
    }

    // The low half of the first results doesn't depend on the high halves, so those operations serve `i32` too.
    Add |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = x.wrapping_add(y));
    }
    Sub |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = x.wrapping_sub(y));
    }
    Mul |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = x.wrapping_mul(y));
    }
    And |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = x & y);
    }
    Or |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = x | y);
    }
    Xor |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = x ^ y);
    }
    AddI |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = x.wrapping_add(y));
    }
    MulI |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = x.wrapping_mul(y));
    }
    AndI |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = x & y);
    }
    OrI |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = x | y);
    }
    XorI |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = x ^ y);
    }
    Shl32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, r!(regs[op.c()]) as u32);
        set!(regs[op.a] = x.wrapping_shl(y) as u64);
    }
    ShrS32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, r!(regs[op.c()]) as u32);
        set!(regs[op.a] = (x as i32).wrapping_shr(y) as u32 as u64);
    }
    ShrU32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, r!(regs[op.c()]) as u32);
        set!(regs[op.a] = x.wrapping_shr(y) as u64);
    }
    Rotl32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, r!(regs[op.c()]) as u32);
        set!(regs[op.a] = x.rotate_left(y & 31) as u64);
    }
    Rotr32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, r!(regs[op.c()]) as u32);
        set!(regs[op.a] = x.rotate_right(y & 31) as u64);
    }
    Shl32I |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, op.imm);
        set!(regs[op.a] = x.wrapping_shl(y) as u64);
    }
    ShrS32I |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, op.imm);
        set!(regs[op.a] = (x as i32).wrapping_shr(y) as u32 as u64);
    }
    ShrU32I |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, op.imm);
        set!(regs[op.a] = x.wrapping_shr(y) as u64);
    }
    Rotl32I |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, op.imm);
        set!(regs[op.a] = x.rotate_left(y & 31) as u64);
    }
    Shl64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = x.wrapping_shl(y as u32));
    }
    ShrS64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = (x as i64).wrapping_shr(y as u32) as u64);
    }
    ShrU64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = x.wrapping_shr(y as u32));
    }
    Rotl64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = x.rotate_left(y as u32 & 63));
    }
    Rotr64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = x.rotate_right(y as u32 & 63));
    }
    Shl64I |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = x.wrapping_shl(y as u32));
    }
    ShrS64I |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = (x as i64).wrapping_shr(y as u32) as u64);
    }
    ShrU64I |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = x.wrapping_shr(y as u32));
    }
    Rotl64I |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = x.rotate_left(y as u32 & 63));
    }
    DivS32 |op, rest, regs, mem, ctx| {
        divide!(op, rest, regs, ctx, i32, u32, checked_div, return ctx.trap(rest, Trap::DivideOverflow));
    }
    DivU32 |op, rest, regs, mem, ctx| {
        divide!(op, rest, regs, ctx, u32, u32, checked_div, return ctx.trap(rest, Trap::DivideOverflow));
    }
    RemS32 |op, rest, regs, mem, ctx| {
        divide!(op, rest, regs, ctx, i32, u32, checked_rem, set!(regs[op.a] = 0));
    }
    RemU32 |op, rest, regs, mem, ctx| {
        divide!(op, rest, regs, ctx, u32, u32, checked_rem, set!(regs[op.a] = 0));
    }
    DivS64 |op, rest, regs, mem, ctx| {
        divide!(op, rest, regs, ctx, i64, u64, checked_div, return ctx.trap(rest, Trap::DivideOverflow));
    }
    DivU64 |op, rest, regs, mem, ctx| {
        divide!(op, rest, regs, ctx, u64, u64, checked_div, return ctx.trap(rest, Trap::DivideOverflow));
    }
    RemS64 |op, rest, regs, mem, ctx| {
        divide!(op, rest, regs, ctx, i64, u64, checked_rem, set!(regs[op.a] = 0));
    }
    RemU64 |op, rest, regs, mem, ctx| {
        divide!(op, rest, regs, ctx, u64, u64, checked_rem, set!(regs[op.a] = 0));
    }
    Clz32 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = (r!(regs[op.b]) as u32).leading_zeros() as u64);
    }
    Ctz32 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = (r!(regs[op.b]) as u32).trailing_zeros() as u64);
    }
    Popcnt32 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = (r!(regs[op.b]) as u32).count_ones() as u64);
    }
    Clz64 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]).leading_zeros() as u64);
    }
    Ctz64 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]).trailing_zeros() as u64);
    }
    Popcnt64 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]).count_ones() as u64);
    }
    Ext8S |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]) as i8 as i64 as u64);
    }
    Ext16S |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]) as i16 as i64 as u64);
    }
    Ext32S |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]) as i32 as i64 as u64);
    }
    Ext32U |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]) as u32 as u64);
    }

    // Comparisons.
    Eq32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, r!(regs[op.c()]) as u32);
        set!(regs[op.a] = (x == y) as u64);
    }
    Ne32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, r!(regs[op.c()]) as u32);
        set!(regs[op.a] = (x != y) as u64);
    }
    LtS32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, r!(regs[op.c()]) as u32);
        set!(regs[op.a] = ((x as i32) < y as i32) as u64);
    }
    LtU32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, r!(regs[op.c()]) as u32);
        set!(regs[op.a] = (x < y) as u64);
    }
    LeS32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, r!(regs[op.c()]) as u32);
        set!(regs[op.a] = (x as i32 <= y as i32) as u64);
    }
    LeU32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, r!(regs[op.c()]) as u32);
        set!(regs[op.a] = (x <= y) as u64);
    }
    EqI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, op.imm);
        set!(regs[op.a] = (x == y) as u64);
    }
    NeI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, op.imm);
        set!(regs[op.a] = (x != y) as u64);
    }
    LtSI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, op.imm);
        set!(regs[op.a] = ((x as i32) < y as i32) as u64);
    }
    LtUI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, op.imm);
        set!(regs[op.a] = (x < y) as u64);
    }
    GtSI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, op.imm);
        set!(regs[op.a] = (x as i32 > y as i32) as u64);
    }
    GtUI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]) as u32, op.imm);
        set!(regs[op.a] = (x > y) as u64);
    }
    Eq64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = (x == y) as u64);
    }
    Ne64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = (x != y) as u64);
    }
    LtS64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = ((x as i64) < y as i64) as u64);
    }
    LtU64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = (x < y) as u64);
    }
    LeS64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = (x as i64 <= y as i64) as u64);
    }
    LeU64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), r!(regs[op.c()]));
        set!(regs[op.a] = (x <= y) as u64);
    }
    EqI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = (x == y) as u64);
    }
    NeI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = (x != y) as u64);
    }
    LtSI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = ((x as i64) < y as i64) as u64);
    }
    LtUI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = (x < y) as u64);
    }
    GtSI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = (x as i64 > y as i64) as u64);
    }
    GtUI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.b]), op.imm as i32 as i64 as u64);
        set!(regs[op.a] = (x > y) as u64);
    }
    BrEq32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, r!(regs[op.b]) as u32);
        if x == y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrNe32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, r!(regs[op.b]) as u32);
        if x != y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLtS32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, r!(regs[op.b]) as u32);
        if (x as i32) < y as i32 {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLtU32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, r!(regs[op.b]) as u32);
        if x < y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLeS32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, r!(regs[op.b]) as u32);
        if x as i32 <= y as i32 {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLeU32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, r!(regs[op.b]) as u32);
        if x <= y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrEqI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, op.b as i16 as i32 as u32);
        if x == y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrNeI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, op.b as i16 as i32 as u32);
        if x != y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLtSI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, op.b as i16 as i32 as u32);
        if (x as i32) < y as i32 {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLtUI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, op.b as i16 as i32 as u32);
        if x < y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrGtSI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, op.b as i16 as i32 as u32);
        if x as i32 > y as i32 {
            jump!(op.imm, rest, ctx);
        }
    }
    BrGtUI32 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]) as u32, op.b as i16 as i32 as u32);
        if x > y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrEq64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), r!(regs[op.b]));
        if x == y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrNe64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), r!(regs[op.b]));
        if x != y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLtS64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), r!(regs[op.b]));
        if (x as i64) < y as i64 {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLtU64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), r!(regs[op.b]));
        if x < y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLeS64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), r!(regs[op.b]));
        if x as i64 <= y as i64 {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLeU64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), r!(regs[op.b]));
        if x <= y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrEqI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), op.b as i16 as i64 as u64);
        if x == y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrNeI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), op.b as i16 as i64 as u64);
        if x != y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLtSI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), op.b as i16 as i64 as u64);
        if (x as i64) < y as i64 {
            jump!(op.imm, rest, ctx);
        }
    }
    BrLtUI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), op.b as i16 as i64 as u64);
        if x < y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrGtSI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), op.b as i16 as i64 as u64);
        if x as i64 > y as i64 {
            jump!(op.imm, rest, ctx);
        }
    }
    BrGtUI64 |op, rest, regs, mem, ctx| {
        let (x, y) = (r!(regs[op.a]), op.b as i16 as i64 as u64);
        if x > y {
            jump!(op.imm, rest, ctx);
        }
    }
    EqF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.b]), f32_of!(regs[op.c()]));
        set!(regs[op.a] = ((x == y) as u8 ^ op.x()) as u64);
    }
    BrEqF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.a]), f32_of!(regs[op.b]));
        if x == y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrNotEqF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.a]), f32_of!(regs[op.b]));
        if !(x == y) {
            jump!(op.imm, rest, ctx);
        }
    }
    LtF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.b]), f32_of!(regs[op.c()]));
        set!(regs[op.a] = ((x < y) as u8 ^ op.x()) as u64);
    }
    BrLtF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.a]), f32_of!(regs[op.b]));
        if x < y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrNotLtF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.a]), f32_of!(regs[op.b]));
        if !(x < y) {
            jump!(op.imm, rest, ctx);
        }
    }
    LeF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.b]), f32_of!(regs[op.c()]));
        set!(regs[op.a] = ((x <= y) as u8 ^ op.x()) as u64);
    }
    BrLeF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.a]), f32_of!(regs[op.b]));
        if x <= y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrNotLeF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.a]), f32_of!(regs[op.b]));
        if !(x <= y) {
            jump!(op.imm, rest, ctx);
        }
    }
    EqF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.b]), f64_of!(regs[op.c()]));
        set!(regs[op.a] = ((x == y) as u8 ^ op.x()) as u64);
    }
    BrEqF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.a]), f64_of!(regs[op.b]));
        if x == y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrNotEqF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.a]), f64_of!(regs[op.b]));
        if !(x == y) {
            jump!(op.imm, rest, ctx);
        }
    }
    LtF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.b]), f64_of!(regs[op.c()]));
        set!(regs[op.a] = ((x < y) as u8 ^ op.x()) as u64);
    }
    BrLtF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.a]), f64_of!(regs[op.b]));
        if x < y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrNotLtF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.a]), f64_of!(regs[op.b]));
        if !(x < y) {
            jump!(op.imm, rest, ctx);
        }
    }
    LeF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.b]), f64_of!(regs[op.c()]));
        set!(regs[op.a] = ((x <= y) as u8 ^ op.x()) as u64);
    }
    BrLeF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.a]), f64_of!(regs[op.b]));
        if x <= y {
            jump!(op.imm, rest, ctx);
        }
    }
    BrNotLeF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.a]), f64_of!(regs[op.b]));
        if !(x <= y) {
            jump!(op.imm, rest, ctx);
        }
    }

    // Floating point.
    AddF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.b]), f32_of!(regs[op.c()]));
        set!(regs[op.a] = (x + y).to_bits() as u64);
    }
    SubF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.b]), f32_of!(regs[op.c()]));
        set!(regs[op.a] = (x - y).to_bits() as u64);
    }
    MulF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.b]), f32_of!(regs[op.c()]));
        set!(regs[op.a] = (x * y).to_bits() as u64);
    }
    DivF32 |op, rest, regs, mem, ctx| {
        let (x, y) = (f32_of!(regs[op.b]), f32_of!(regs[op.c()]));
        set!(regs[op.a] = (x / y).to_bits() as u64);
    }
    AddF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.b]), f64_of!(regs[op.c()]));
        set!(regs[op.a] = (x + y).to_bits());
    }
    SubF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.b]), f64_of!(regs[op.c()]));
        set!(regs[op.a] = (x - y).to_bits());
    }
    MulF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.b]), f64_of!(regs[op.c()]));
        set!(regs[op.a] = (x * y).to_bits());
    }
    DivF64 |op, rest, regs, mem, ctx| {
        let (x, y) = (f64_of!(regs[op.b]), f64_of!(regs[op.c()]));
        set!(regs[op.a] = (x / y).to_bits());
    }
    AbsF32 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]) & 0x7FFF_FFFF);
    }
    NegF32 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]) ^ 0x8000_0000);
    }
    SqrtF32 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = f32_of!(regs[op.b]).sqrt().to_bits() as u64);
    }
    AbsF64 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]) & !(1 << 63));
    }
    NegF64 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]) ^ 1 << 63);
    }
    SqrtF64 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = f64_of!(regs[op.b]).sqrt().to_bits());
    }
    // Two operations in one. The integers serve both widths, like those above.
    Add3 |op, rest, regs, mem, ctx| {
        let (x, y, z) = (r!(regs[op.b]), r!(regs[op.c()]), r!(regs[op.d()]));
        set!(regs[op.a] = x.wrapping_add(y).wrapping_add(z));
    }
    Add3I |op, rest, regs, mem, ctx| {
        let (x, y, z) = (r!(regs[op.b]), r!(regs[op.c()]), op.d() as i16 as i64 as u64);
        set!(regs[op.a] = x.wrapping_add(y).wrapping_add(z));
    }
    ShlAdd |op, rest, regs, mem, ctx| {
        let (x, y, z) = (r!(regs[op.b]), r!(regs[op.c()]), op.d() as u32);
        set!(regs[op.a] = x.wrapping_shl(z).wrapping_add(y));
    }
    MulAdd |op, rest, regs, mem, ctx| {
        let (x, y, z) = (r!(regs[op.b]), r!(regs[op.c()]), r!(regs[op.d()]));
        set!(regs[op.a] = x.wrapping_mul(y).wrapping_add(z));
    }
    Xor3 |op, rest, regs, mem, ctx| {
        let (x, y, z) = (r!(regs[op.b]), r!(regs[op.c()]), r!(regs[op.d()]));
        set!(regs[op.a] = x ^ y ^ z);
    }
    MulAddF32 |op, rest, regs, mem, ctx| {
        let (x, y, z) = (f32_of!(regs[op.b]), f32_of!(regs[op.c()]), f32_of!(regs[op.d()]));
        set!(regs[op.a] = (x * y + z).to_bits() as u64);
    }
    MulSubF32 |op, rest, regs, mem, ctx| {
        let (x, y, z) = (f32_of!(regs[op.b]), f32_of!(regs[op.c()]), f32_of!(regs[op.d()]));
        set!(regs[op.a] = (x * y - z).to_bits() as u64);
    }
    SubMulF32 |op, rest, regs, mem, ctx| {
        let (x, y, z) = (f32_of!(regs[op.b]), f32_of!(regs[op.c()]), f32_of!(regs[op.d()]));
        set!(regs[op.a] = (z - x * y).to_bits() as u64);
    }
    MulAddF64 |op, rest, regs, mem, ctx| {
        let (x, y, z) = (f64_of!(regs[op.b]), f64_of!(regs[op.c()]), f64_of!(regs[op.d()]));
        set!(regs[op.a] = (x * y + z).to_bits());
    }
    MulSubF64 |op, rest, regs, mem, ctx| {
        let (x, y, z) = (f64_of!(regs[op.b]), f64_of!(regs[op.c()]), f64_of!(regs[op.d()]));
        set!(regs[op.a] = (x * y - z).to_bits());
    }
    SubMulF64 |op, rest, regs, mem, ctx| {
        let (x, y, z) = (f64_of!(regs[op.b]), f64_of!(regs[op.c()]), f64_of!(regs[op.d()]));
        set!(regs[op.a] = (z - x * y).to_bits());
    }
    CopyCopy |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = r!(regs[op.b]));
        set!(regs[op.c()] = r!(regs[op.d()]));
    }

    Atomic |op, rest, regs, mem, ctx| {
        let w = word!(rest);
        let at = r!(regs[op.b]) as u32 as usize + w.imm as usize;
        match atomic(w.a as u8, mem, at, r!(regs[op.c()]), r!(regs[w.b])) {
            Some(v) => set!(regs[op.a] = v),
            None => return ctx.trap(rest, no_atomic(w.a as u8, mem, at)),
        }
    }
    Num1 |op, rest, regs, mem, ctx| {
        match num1(op.x(), r!(regs[op.b])) {
            Some(v) => set!(regs[op.a] = v),
            None => return ctx.trap(rest, no_integer(op.x(), r!(regs[op.b]))),
        }
    }
    Num2 |op, rest, regs, mem, ctx| {
        set!(regs[op.a] = num2(op.x(), r!(regs[op.b]), r!(regs[op.c()])));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::FuncCode;
    use crate::{Module, Outcome, Store, Trap};
    use std::sync::Arc;

    /// Every operation, tens of thousands of times one after another. If its last call were no jump, every time would
    /// leave something on the stack, which is much too small for that.
    #[test]
    fn every_operation_ends_with_a_jump() {
        const TIMES: usize = 40_000;
        if !TAIL {
            return;
        }
        // A memory, a global variable and a function that does nothing.
        const BYTES: &[u8] = b"\0asm\x01\0\0\0\x01\x04\x01\x60\0\0\x03\x02\x01\0\x05\x03\x01\0\x10\x06\x06\x01\x7E\x01\x42\0\x0B\x0A\x04\x01\x02\0\x0B";
        use Code::*;
        // These leave the function, stop, or can't come one after another.
        let not = [Data, Unreachable, BrTable, Ret, Ret1, RetN, Call, CallImport, CallIndirect, TailCall, Slow, Simd].map(|c| c as usize);
        let plain = (0..HANDLERS.len()).filter(|c| !not.contains(c)).map(|c| {
            // The numbers of registers, of the global variable, or of the next operation.
            let imm: fn(usize) -> u32 = if [GlobalGet as usize, GlobalSet as usize].contains(&c) { |_| 0 } else { |_| 2 | 4 << 16 };
            let jump = (Br as usize..BrTable as usize).contains(&c) || (BrEq32 as usize..=BrNotLeF64 as usize).contains(&c) && !(EqF32 as usize..=LeF64 as usize).contains(&c);
            (format!("operation {c}"), HANDLERS[c], (c == Const64 as usize || c == Atomic as usize) as usize, if jump { |next| next as u32 } else { imm })
        });
        let wide = simd::ALL.map(|n| (format!("operation 0x{n:x} on 128 bits"), simd::handler(n), simd::words(n), (|_| 2 | 4 << 16) as fn(usize) -> u32));
        for (name, run, words, imm) in plain.chain(wide) {
            let mut ops = Vec::new();
            for _ in 0..TIMES {
                ops.push(Instr { run, a: 8, b: 0, imm: imm(ops.len() + 1) });
                ops.extend(std::iter::repeat_n(Instr { run: HANDLERS[0], a: 0, b: 0, imm: 0 }, words));
            }
            ops.push(Instr { run: HANDLERS[Unreachable as usize], a: 0, b: 0, imm: 0 });
            let done = std::thread::Builder::new().stack_size(128 << 10).spawn(move || {
                let module = Arc::new(Module::new(BYTES).unwrap());
                let code = FuncCode { ops: ops.into(), regs: 16, catches: Box::default() };
                assert!(module.funcs[0].code.set(Some(Box::new(code))).is_ok());
                let mut store = Store::default();
                let inst = store.instantiate(module, &[]).unwrap();
                let call = store.begin(store.func(inst, 0), &[0, 1, 1, 1, 1]).unwrap();
                let end = store.resume(i32::MAX);
                store.finish(call);
                matches!(end, Outcome::Trap(Trap::Unreachable))
            });
            assert!(done.unwrap().join().unwrap(), "{name}");
        }
    }
}
