//! The code that the interpreter runs: operations of 8 bytes on registers.
//!
//! Every function sees its own window of registers: first the parameters, then the other local variables, then the
//! places of the operand stack. A register has 64 bits. **The upper half of a register with an `i32` or `f32` is
//! undefined**, so `i32.wrap_i64` and the reinterpreting operations cost nothing, and many operations serve both widths.

/// One operation. What the fields mean depends on the code; usually `a` is the register of the result.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(C, align(8))]
pub(crate) struct Op {
    pub code: Code,
    /// The number of an operation in a group of rare ones.
    pub x: u8,
    pub a: u16,
    pub b: u16,
    pub c: u16,
}
const _: () = assert!(size_of::<Op>() == 8);

impl Op {
    pub const fn new(code: Code, a: u16, b: u16, c: u16) -> Op {
        Op { code, x: 0, a, b, c }
    }
    /// An operation with a register and 32 bits.
    pub const fn wide(code: Code, a: u16, imm: u32) -> Op {
        Op { code, x: 0, a, b: imm as u16, c: (imm >> 16) as u16 }
    }
    /// A word that only carries 32 bits for the operation before it.
    pub const fn data(imm: u32) -> Op {
        Op::wide(Code::Data, 0, imm)
    }
    pub const fn with(self, x: u8) -> Op {
        Op { x, ..self }
    }
    #[inline(always)]
    pub fn imm(self) -> u32 {
        self.b as u32 | (self.c as u32) << 16
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Code {
    /// Never run: the bits belong to the operation before.
    Data,
    Unreachable,
    /// Jumps to the operation `imm`.
    Br,
    /// The same when the register `a` isn't zero, or is.
    BrIf,
    BrUnless,
    /// Takes the jump number `a` (a register) of the `imm` + 1 that follow, the last one for all greater numbers.
    BrTable,
    /// Returns nothing, one value from the register `a`, or `b` registers from `a` on.
    Ret,
    Ret1,
    RetN,
    /// Calls the function `imm`. Its window begins at the register `a`, where its arguments are.
    Call,
    /// The same for a function from outside.
    CallImport,
    /// Calls the function in the register `b` of the table 0; the next word holds the number of its type.
    CallIndirect,
    /// Copies `b` registers from `a` to the beginning of the window and goes on in the function from the next word.
    TailCall,
    /// Clears `b` registers from `a` on.
    Zero,
    Copy,
    Copy2,
    /// 32 bits with the sign spread to 64.
    Const,
    /// The lower half here, the upper one in the next word.
    Const64,
    /// `a` becomes `b` or `c`, as the register in the next word says.
    Select,
    Select2,
    GlobalGet,
    GlobalSet,
    MemSize,
    /// Everything that needs more than registers and memory. The number `x` is one of [`slow`].
    Slow,

    // Loads: `a` from the address in `b` plus `c`. Stores: `a` to there.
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
    // The same with an offset that doesn't fit; the next word has it.
    FarLoad8S,
    FarLoad8U,
    FarLoad16S,
    FarLoad16U,
    FarLoad32S,
    FarLoad32U,
    FarLoad64,
    FarStore8,
    FarStore16,
    FarStore32,
    FarStore64,

    // Integers of both widths.
    Add,
    Sub,
    Mul,
    And,
    Or,
    Xor,
    // With a constant of 16 bits in `c`.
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
    // The same comparisons of `a` with `b`; when they hold, a jump to the operation `c`.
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

    // Comparisons of floating-point numbers. `x` = 1 turns the result around, which is not the opposite comparison.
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
    /// Rarer operations with one and two operands. `x` is the number that the standard gives them, or, for the
    /// conversions that never trap, the second of the two.
    Num1,
    Num2,
    /// Operations on 128 bits.
    Simd,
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
    pub ops: Box<[Op]>,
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
