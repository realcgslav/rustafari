//! The operations of the interpreter, as the translator writes them. They work on registers.
//!
//! Every function sees its own window of registers: first the parameters, then the other local variables, then the
//! places of the operand stack. A register has 64 bits. **The upper half of a register with an `i32` or `f32` is
//! undefined**, so `i32.wrap_i64` and the reinterpreting operations cost nothing, and many operations serve both widths.

use crate::exec::Instr;

/// One operation. What the fields mean depends on the code; usually `a` is the register of the result.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Op {
    pub code: Code,
    /// The number of an operation in a group of rare ones. It lies in the upper half of `c`, but not for
    /// [`Code::Simd`], where every number has a function.
    pub x: u16,
    pub a: u16,
    pub b: u16,
    pub c: u32,
}

impl Op {
    pub fn new(code: Code, a: u16, b: u16, c: impl Into<u32>) -> Op {
        Op { code, x: 0, a, b, c: c.into() }
    }
    /// A word that only carries 32 bits for the operation before it.
    pub fn data(imm: u32) -> Op {
        Op::new(Code::Data, 0, 0, imm)
    }
    /// The same with 64 bits.
    pub fn wide_data(v: u64) -> Op {
        Op::new(Code::Data, (v >> 32) as u16, (v >> 48) as u16, v as u32)
    }
    pub fn with(self, x: impl Into<u16>) -> Op {
        Op { x: x.into(), ..self }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u16)]
pub(crate) enum Code {
    /// Never run: the bits belong to the operation before.
    Data,
    Unreachable,
    /// Goes back to the loop. See `probe.rs`.
    Yield,
    /// Stops and says how deep the stack is.
    Mark,
    /// Jumps to the operation `c`.
    Br,
    /// Takes the jump number `a` (a register) of the `c` + 1 that follow, the last one for all greater numbers.
    BrTable,
    /// Returns nothing, one value from the register `a`, or `b` registers from `a` on.
    Ret,
    Ret1,
    RetN,
    /// Calls the function `c`. Its window begins at the register `a`, where its arguments are.
    Call,
    /// The same for a function from outside.
    CallImport,
    /// Calls the function in the register `b` of the table 0, which has to have the type `c`.
    CallIndirect,
    /// Copies `b` registers from `a` to the beginning of the window and goes on in the function `c`.
    TailCall,
    /// Clears `b` registers from `a` on.
    Zero,
    Copy,
    Copy2,
    /// 32 bits with the sign spread to 64.
    Const,
    /// The lower half here, the upper one in the next word.
    Const64,
    /// `a` becomes `b` or `c`, as the register in the upper half of `c` says.
    Select,
    Select2,
    GlobalGet,
    GlobalSet,
    MemSize,
    /// Everything that needs more than registers and memory. The number `x` is one of [`slow`].
    Slow,

    // Loads: `a` from the address in `b` plus `c`. Stores: `a` to there, or `a` itself as a constant.
    Load8S,
    Load8U,
    Load16S,
    Load16U,
    Load32S,
    Load32U,
    Load64,
    Store8,
    Store16,
    Store32,
    Store64,
    // Loads and stores whose address is a sum, which has 32 bits: of `b` and `c`, or of `b` and the constant `c`. To
    // that comes the offset `d`, the upper half of the last field.
    Load8SAt,
    Load8UAt,
    Load16SAt,
    Load16UAt,
    Load32SAt,
    Load32UAt,
    Load64At,
    Load8SBy,
    Load8UBy,
    Load16SBy,
    Load16UBy,
    Load32SBy,
    Load32UBy,
    Load64By,
    Store8At,
    Store16At,
    Store32At,
    Store64At,
    Store8I,
    Store16I,
    Store32I,
    Store64I,

    // Integers of both widths.
    Add,
    Sub,
    Mul,
    And,
    Or,
    Xor,
    // With a constant in `c`.
    AddI,
    MulI,
    AndI,
    OrI,
    XorI,
    Shl32,
    ShrS32,
    ShrU32,
    Rotl32,
    Rotr32,
    Shl32I,
    ShrS32I,
    ShrU32I,
    Rotl32I,
    Shl64,
    ShrS64,
    ShrU64,
    Rotl64,
    Rotr64,
    Shl64I,
    ShrS64I,
    ShrU64I,
    Rotl64I,
    DivS32,
    DivU32,
    RemS32,
    RemU32,
    DivS64,
    DivU64,
    RemS64,
    RemU64,
    Clz32,
    Ctz32,
    Popcnt32,
    Clz64,
    Ctz64,
    Popcnt64,
    Ext8S,
    Ext16S,
    Ext32S,
    Ext32U,

    // `a` becomes the result of comparing `b` with `c`.
    Eq32,
    Ne32,
    LtS32,
    LtU32,
    LeS32,
    LeU32,
    Eq64,
    Ne64,
    LtS64,
    LtU64,
    LeS64,
    LeU64,
    EqI32,
    NeI32,
    LtSI32,
    LtUI32,
    GtSI32,
    GtUI32,
    EqI64,
    NeI64,
    LtSI64,
    LtUI64,
    GtSI64,
    GtUI64,
    // The same comparisons of `a` with `b`, or with `b` as a constant; when they hold, a jump to the operation `c`.
    BrEq32,
    BrNe32,
    BrLtS32,
    BrLtU32,
    BrLeS32,
    BrLeU32,
    BrEq64,
    BrNe64,
    BrLtS64,
    BrLtU64,
    BrLeS64,
    BrLeU64,
    BrEqI32,
    BrNeI32,
    BrLtSI32,
    BrLtUI32,
    BrGtSI32,
    BrGtUI32,
    BrEqI64,
    BrNeI64,
    BrLtSI64,
    BrLtUI64,
    BrGtSI64,
    BrGtUI64,

    // Comparisons of floating-point numbers. `x` = 1 and `Not` turn the result around, which is not the opposite comparison.
    EqF32,
    LtF32,
    LeF32,
    EqF64,
    LtF64,
    LeF64,
    BrEqF32,
    BrLtF32,
    BrLeF32,
    BrEqF64,
    BrLtF64,
    BrLeF64,
    BrNotEqF32,
    BrNotLtF32,
    BrNotLeF32,
    BrNotEqF64,
    BrNotLtF64,
    BrNotLeF64,
    AddF32,
    SubF32,
    MulF32,
    DivF32,
    AddF64,
    SubF64,
    MulF64,
    DivF64,
    AbsF32,
    NegF32,
    SqrtF32,
    AbsF64,
    NegF64,
    SqrtF64,
    // Two operations in one, where compilers write them after each other often: `(b + c) + d`, with `d` as a register or a
    // constant, `(b << d) + c`, `b * c + d`, `(b ^ c) ^ d`, and for floating point also `b * c - d` and `d - b * c`.
    Add3,
    Add3I,
    ShlAdd,
    MulAdd,
    Xor3,
    MulAddF32,
    MulSubF32,
    SubMulF32,
    MulAddF64,
    MulSubF64,
    SubMulF64,
    /// `a` becomes `b`, and then `c` becomes `d`.
    CopyCopy,
    /// Rarer operations with one and two operands. `x` is the number that the standard gives them, or, for the
    /// conversions that never trap, the second of the two.
    Num1,
    Num2,
    /// Atomic operations, which are ordinary ones here, because no memory is shared between threads. `a` is the
    /// result, `b` the address and `c` the operand. The next word has the number of the operation in `a`, a second
    /// operand in `b`, and the offset.
    Atomic,
    /// Operations on 128 bits. `x` is the number that the standard gives them. See `simd.rs`.
    Simd,
}

impl Code {
    /// Whether the last field is the place of an operation of the same function.
    pub fn is_jump(self) -> bool {
        use Code::*;
        let c = self as u16;
        [(Br, Br), (BrEq32, BrGtUI64), (BrEqF32, BrNotLeF64)].iter().any(|r| (r.0 as u16..=r.1 as u16).contains(&c))
    }
}

/// Numbers of the operations of [`Code::Slow`]. Two words with 32 bits each follow.
pub(crate) mod slow {
    pub const MEM_GROW: u8 = 0;
    pub const MEM_FILL: u8 = 1;
    pub const MEM_COPY: u8 = 2;
    pub const MEM_INIT: u8 = 3;
    pub const DATA_DROP: u8 = 4;
    pub const TABLE_GET: u8 = 5;
    pub const TABLE_SET: u8 = 6;
    pub const TABLE_SIZE: u8 = 7;
    pub const TABLE_GROW: u8 = 8;
    pub const TABLE_FILL: u8 = 9;
    pub const TABLE_COPY: u8 = 10;
    pub const TABLE_INIT: u8 = 11;
    pub const ELEM_DROP: u8 = 12;
    pub const REF_FUNC: u8 = 13;
    /// Calls through another table than the first: the type and the table follow.
    pub const CALL_INDIRECT: u8 = 14;
    /// Tail calls whose target is known only now, or comes from outside. `c` registers of arguments from `a` on.
    pub const TAIL_IMPORT: u8 = 15;
    pub const TAIL_INDIRECT: u8 = 16;
    pub const THROW: u8 = 17;
    pub const THROW_REF: u8 = 18;
    pub const RETHROW: u8 = 19;
    pub const GLOBAL_GET2: u8 = 20;
    pub const GLOBAL_SET2: u8 = 21;
}

/// A place where exceptions are caught: thrown by an operation in `from..to`, they go on at `target`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Catch {
    pub from: u32,
    pub to: u32,
    pub target: u32,
    /// The tag that it catches, [`Catch::ALL`], or [`Catch::DELEGATE`]: the search goes on as if thrown at `target`.
    pub tag: u32,
    /// Where the values of the exception go, and where the exception itself, if somebody wants it.
    pub dst: u16,
    pub exn: Option<u16>,
}

impl Catch {
    pub const ALL: u32 = u32::MAX;
    pub const DELEGATE: u32 = u32::MAX - 1;
}

/// A translated function.
#[derive(Debug)]
pub(crate) struct FuncCode {
    pub ops: Box<[Instr]>,
    /// How many registers it has.
    pub regs: u32,
    /// The inner ones come first.
    pub catches: Box<[Catch]>,
}
impl FuncCode {
    pub fn bytes(&self) -> usize {
        size_of_val(&*self.ops) + size_of_val(&*self.catches)
    }
}
