//! Whether the last call of every operation really is a jump.
//!
//! If one weren't, each time it runs would leave something on the stack, and a long loop would end the program. The
//! language promises nothing here, so before the first function gets its code every operation runs twice, and an
//! operation behind it says how deep the stack is. That takes some tens of microseconds, once in the life of the
//! program. If the depth ever differs, [`spread`] puts a [`Code::Yield`] before every operation, which returns to the
//! loop: slower, but the stack never grows.

use crate::code::{Catch, Code, FuncCode, Op};
use crate::exec::{CODES, Exit, Instr};
use crate::simd;
use crate::{Module, Store, Trap};
use std::sync::{Arc, OnceLock};

/// A memory of 16 pages, a table with the function 1, a global variable, and three functions that do nothing.
const BYTES: &[u8] = b"\0asm\x01\0\0\0\x01\x04\x01\x60\0\0\x03\x04\x03\0\0\0\x04\x04\x01\x70\0\x01\x05\x03\x01\0\x10\x06\x06\x01\x7E\x01\x42\0\x0B\
    \x09\x07\x01\0\x41\0\x0B\x01\x01\x0A\x0A\x03\x02\0\x0B\x02\0\x0B\x02\0\x0B";
/// The first registers: a zero or an address, and ones.
const FIRST: [[u64; 5]; 2] = [[0, 1, 1, 1, 1], [8, 0, 1, 0, 1]];

/// The operations that can go on with the next one. For those on 128 bits also their numbers.
fn all() -> impl Iterator<Item = (Code, u16)> {
    use Code::*;
    let stops = [Data, Unreachable, Yield, Mark, Ret, Ret1, RetN, CallImport, TailCall, Slow, Simd];
    CODES.iter().filter(move |c| !stops.contains(c)).map(|&c| (c, 0)).chain(simd::ALL.map(|n| (Simd, n)))
}
/// An operation with its words of data, to stand at the end of `ops`.
fn sample(ops: &mut Vec<Op>, (code, n): (Code, u16)) {
    use Code::*;
    let next = ops.len() as u32 + 1;
    // The result, a zero or an address, and ones.
    let op = Op::new(code, 8, 0, 2u32 | 4 << 16).with(n);
    match code {
        _ if code.is_jump() => ops.push(Op { c: next, ..op }),
        BrTable => ops.extend([Op::new(code, 1, 0, 0u32), Op::data(next + 1), Op::data(next + 1)]),
        GlobalGet | GlobalSet => ops.push(Op { c: 0, ..op }),
        CallIndirect => ops.push(Op::new(code, 16, 5, 0u32)),
        Call => ops.push(Op::new(code, 16, 0, 1u32)),
        _ => {
            ops.push(op);
            let words = if code == Simd { simd::words(n) } else { matches!(code, Const64 | Atomic) as usize };
            ops.extend(std::iter::repeat_n(Op::data(0), words));
        }
    }
}
fn plain(code: Code) -> Op {
    Op::new(code, 0, 0, 0u32)
}

/// Runs a function that may call another, which does `callee`, and that a third. Gives the depths of the stack at the
/// marks, and why it stopped.
fn run(ops: &[Op], callee: Op, first: [u64; 5]) -> (Vec<usize>, Exit) {
    let module = Arc::new(Module::new(BYTES).expect("a valid module"));
    for (f, ops) in [ops, &[callee], &[plain(Code::Ret)]].into_iter().enumerate() {
        let code = FuncCode { ops: ops.iter().map(Instr::new).collect(), regs: 32, catches: Box::default() };
        let _ = module.funcs[f].code.set(Some(Box::new(code)));
    }
    let mut store = Store::default();
    let inst = store.instantiate(module, &[]).expect("nothing to go wrong");
    let mut marks = Vec::new();
    let Ok(call) = store.begin(store.func(inst, 0), &first) else { return (marks, Exit::Return) };
    let end = loop {
        match store.step(&mut { i32::MAX }) {
            Exit::Mark(at) => marks.push(at),
            e => break e,
        }
    };
    store.finish(call);
    (marks, end)
}

/// Whether every operation ends with a jump in this build.
pub(crate) fn jumps() -> bool {
    static JUMPS: OnceLock<bool> = OnceLock::new();
    *JUMPS.get_or_init(|| {
        let mut ops = vec![plain(Code::Mark)];
        for s in all() {
            sample(&mut ops, s);
            ops.push(plain(Code::Mark));
        }
        ops.push(plain(Code::Unreachable));
        let level = |(marks, end): (Vec<usize>, Exit), want: usize| matches!(end, Exit::Trap(Trap::Unreachable)) && marks.len() == want && marks.iter().all(|m| *m == marks[0]);
        let call = [plain(Code::Mark), Op::new(Code::Call, 16, 0, 1u32), plain(Code::Mark), plain(Code::Unreachable)];
        let returns = [plain(Code::Ret), plain(Code::Ret1), plain(Code::RetN), Op::new(Code::TailCall, 0, 0, 2u32)];
        FIRST.iter().all(|&f| level(run(&ops, returns[0], f), all().count() + 1)) && returns.iter().all(|&r| level(run(&call, r, FIRST[0]), 2))
    })
}

/// The same function with a [`Code::Yield`] before every operation. What leads to an operation then leads to that.
pub(crate) fn spread(ops: &mut Vec<Op>, catches: &mut [Catch]) {
    let mut place = Vec::with_capacity(ops.len() + 1);
    let mut n = 0;
    for o in &*ops {
        place.push(n);
        n += 1 + (o.code != Code::Data) as u32;
    }
    place.push(n);
    let mut out = Vec::with_capacity(n as usize);
    let mut targets = 0;
    for &o in &*ops {
        if o.code != Code::Data {
            out.push(plain(Code::Yield));
        }
        let to = o.code.is_jump() || targets > 0;
        out.push(if to { Op { c: place[o.c as usize], ..o } } else { o });
        targets = if o.code == Code::BrTable { o.c + 1 } else { targets.saturating_sub(1) };
    }
    *ops = out;
    for c in catches {
        for p in [&mut c.from, &mut c.to, &mut c.target] {
            *p = place[*p as usize];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The probe looks once at each operation. This is what it stands for: tens of thousands of times on a small stack.
    #[test]
    fn operations_leave_nothing_on_the_stack() {
        if !jumps() {
            return;
        }
        for s in all() {
            let done = std::thread::Builder::new().stack_size(128 << 10).spawn(move || {
                let mut ops = Vec::new();
                (0..40_000).for_each(|_| sample(&mut ops, s));
                ops.push(plain(Code::Unreachable));
                matches!(run(&ops, plain(Code::Ret), FIRST[0]).1, Exit::Trap(Trap::Unreachable))
            });
            assert!(done.unwrap().join().unwrap(), "{s:?}");
        }
    }
    #[test]
    fn the_probe_sees_calls_that_are_no_jumps() {
        // Without optimisation there are none.
        assert_eq!(jumps(), !cfg!(debug_assertions));
    }
}
