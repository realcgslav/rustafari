//! WebAssembly: reading and checking modules, and an interpreter. Without dependencies and without `unsafe`.
//!
//! The crate knows nothing about JavaScript. A [`Module`] is checked bytes; a [`Store`] holds everything that lives:
//! instances, memories, tables, global variables and the stack. A call begins with [`Store::begin`], and
//! [`Store::resume`] runs it until something is needed from outside. A function from outside is an [`Outcome`] and not
//! a call back, so nothing is borrowed while the embedder works, and it may call into the store again.
//!
//! ```
//! use rf_wasm::{Module, Outcome, Store};
//! // (module (func (export "add") (param i32 i32) (result i32) local.get 0 local.get 1 i32.add))
//! let bytes = b"\0asm\x01\0\0\0\x01\x07\x01\x60\x02\x7f\x7f\x01\x7f\x03\x02\x01\0\x07\x07\x01\x03add\0\0\
//!     \x0a\x09\x01\x07\0\x20\0\x20\x01\x6a\x0b";
//! let module = std::sync::Arc::new(Module::new(&bytes[..]).unwrap());
//! let mut store = Store::default();
//! let instance = store.instantiate(module, &[]).unwrap();
//! let add = store.func(instance, 0);
//! let call = store.begin(add, &[2, 3]).unwrap();
//! assert!(matches!(store.resume(1000), Outcome::Done));
//! assert_eq!(store.results(&call), &[5]);
//! store.finish(call);
//! ```
#![forbid(unsafe_code)]

mod code;
mod exec;
mod module;
mod num;
mod probe;
mod simd;
mod store;
mod translate;
mod types;

pub use module::{Export, Import, Item, Module};
pub use store::{Call, Extern, HostCall, LinkError, Marks, NewError, Outcome, Store, Thing, instance_of, number_of};
pub use types::{Error, ExternKind, FuncType, GlobalType, Limits, MAX_PAGES, MAX_TABLE, PAGE, TableType, ValType, slots};

/// The null reference. No value of the embedder may look like this.
pub const NULL: u64 = u64::MAX;

/// Why a program was stopped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trap {
    Unreachable,
    MemoryOutOfBounds,
    TableOutOfBounds,
    DivideByZero,
    /// The smallest integer divided by minus one.
    DivideOverflow,
    /// A conversion of a number that no integer of that size can hold.
    IntegerOverflow,
    NotANumber,
    NullFunction,
    WrongType,
    NullException,
    StackOverflow,
    /// An atomic operation at an address that isn't a multiple of its size.
    Unaligned,
    /// Waiting for another thread, although the memory isn't shared.
    Wait,
    /// A function with more registers than operations can name.
    TooLarge,
}
impl Trap {
    pub fn message(self) -> &'static str {
        match self {
            Trap::Unreachable => "unreachable",
            Trap::MemoryOutOfBounds => "memory access out of bounds",
            Trap::TableOutOfBounds => "table index is out of bounds",
            Trap::DivideByZero => "divide by zero",
            Trap::DivideOverflow => "divide result unrepresentable",
            Trap::IntegerOverflow | Trap::NotANumber => "float unrepresentable in integer range",
            Trap::NullFunction | Trap::WrongType => "null function or function signature mismatch",
            Trap::NullException => "rethrowing null value",
            Trap::StackOverflow => "Maximum call stack size exceeded",
            Trap::Unaligned => "operation does not support unaligned accesses",
            Trap::Wait => "Atomics.wait cannot be called in this context",
            Trap::TooLarge => "function too large",
        }
    }
}
