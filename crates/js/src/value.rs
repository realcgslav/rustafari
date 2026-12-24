//! A JavaScript value in 64 bits.
//!
//! Floating-point numbers are stored as they are, the other types in the unused space of NaN. Objects, strings,
//! symbols and BigInts are 32-bit numbers of places in the heap, so a value is `Copy` and holds no pointer.
//! A stale number may point at another object, but never at foreign memory.

use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Value(u64);

const SHIFT: u32 = 48;
const SPECIAL: u64 = 0xFFF9;
const STR: u64 = 0xFFFA;
const SYM: u64 = 0xFFFB;
const BIG: u64 = 0xFFFC;
const OBJ: u64 = 0xFFFD;
const ACC: u64 = 0xFFFE;
/// All ones, so one comparison recognises an integer and `a & b` two of them.
const INT: u64 = 0xFFFF;

/// The number of an object in the heap.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct ObjId(pub u32);
/// The number of a string in the heap.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct StrId(pub u32);

impl ObjId {
    pub const NONE: ObjId = ObjId(u32::MAX);
    pub fn is_none(self) -> bool {
        self == Self::NONE
    }
    pub fn some(self) -> Option<ObjId> {
        (self != Self::NONE).then_some(self)
    }
}

impl Value {
    pub const UNDEFINED: Value = Value(SPECIAL << SHIFT);
    pub const NULL: Value = Value(SPECIAL << SHIFT | 1);
    pub const FALSE: Value = Value(SPECIAL << SHIFT | 2);
    pub const TRUE: Value = Value(SPECIAL << SHIFT | 3);
    /// No value: a hole in an array or a variable before initialisation. Never leaks to the code of a page.
    pub const EMPTY: Value = Value(SPECIAL << SHIFT | 4);
    pub const ZERO: Value = Value(INT << SHIFT);

    #[inline(always)]
    pub const fn int(i: i32) -> Value {
        Value(INT << SHIFT | i as u32 as u64)
    }
    /// A number in the cheapest form: integers in the range of i32 as `int`.
    #[inline(always)]
    pub fn num(f: f64) -> Value {
        let i = f as i32;
        if i as f64 == f && (i != 0 || f.is_sign_positive()) {
            return Value::int(i);
        }
        Value::double(f)
    }
    /// The result of arithmetic on values. Unlike `num` it leaves whole numbers as floating point. A NaN needs no
    /// care: the processor only passes on the harmless one it got or makes its own, which is harmless too.
    #[inline(always)]
    pub(crate) fn float(f: f64) -> Value {
        Value(f.to_bits())
    }
    #[inline(always)]
    fn double(f: f64) -> Value {
        // Every NaN is written the same way: a foreign payload (say from a typed array) could pass for another type.
        if f.is_nan() { Value(0x7FF8 << SHIFT) } else { Value(f.to_bits()) }
    }
    #[inline(always)]
    pub const fn bool(b: bool) -> Value {
        if b { Value::TRUE } else { Value::FALSE }
    }
    #[inline(always)]
    pub const fn obj(o: ObjId) -> Value {
        Value(OBJ << SHIFT | o.0 as u64)
    }
    /// `document.all`: an object that pretends to be `undefined` in conditions, `typeof` and `== null`. It isn't tagged
    /// as an object, so ordinary code pays nothing for it, and only reading a property looks at what is inside.
    /// Whoever makes it keeps the object alive.
    pub const fn ghost(o: ObjId) -> Value {
        Value(SPECIAL << SHIFT | 1 << 32 | o.0 as u64)
    }
    pub fn as_ghost(self) -> Option<ObjId> {
        (self.0 >> 32 == SPECIAL << (SHIFT - 32) | 1).then_some(ObjId(self.0 as u32))
    }
    pub(crate) fn obj_or_null(o: ObjId) -> Value {
        if o.is_none() { Value::NULL } else { Value::obj(o) }
    }
    #[inline(always)]
    pub const fn str(s: StrId) -> Value {
        Value(STR << SHIFT | s.0 as u64)
    }
    pub(crate) const fn sym(s: u32) -> Value {
        Value(SYM << SHIFT | s as u64)
    }
    pub(crate) const fn big(b: u32) -> Value {
        Value(BIG << SHIFT | b as u64)
    }
    /// A pair of getter/setter held in a field of an object (the number of an object `Kind::Accessor`).
    pub(crate) const fn accessor(o: ObjId) -> Value {
        Value(ACC << SHIFT | o.0 as u64)
    }

    /// The bits must come from `bits` or be zero.
    pub(crate) fn from_bits(x: u64) -> Value {
        Value(x)
    }
    pub(crate) fn bits(self) -> u64 {
        self.0
    }
    #[inline(always)]
    fn tag(self) -> u64 {
        self.0 >> SHIFT
    }
    #[inline(always)]
    pub fn is_double(self) -> bool {
        self.0 < SPECIAL << SHIFT
    }
    #[inline(always)]
    pub fn is_int(self) -> bool {
        self.0 >= INT << SHIFT
    }
    #[inline(always)]
    pub fn is_number(self) -> bool {
        // Integers wrap around to zero.
        self.0.wrapping_add(1 << SHIFT) < STR << SHIFT
    }
    #[inline(always)]
    pub fn is_object(self) -> bool {
        self.tag() == OBJ
    }
    #[inline(always)]
    pub fn is_string(self) -> bool {
        self.tag() == STR
    }
    pub fn is_symbol(self) -> bool {
        self.tag() == SYM
    }
    pub fn is_bigint(self) -> bool {
        self.tag() == BIG
    }
    #[inline(always)]
    pub(crate) fn is_accessor(self) -> bool {
        self.tag() == ACC
    }
    pub fn is_bool(self) -> bool {
        self == Value::TRUE || self == Value::FALSE
    }
    #[inline(always)]
    pub fn is_undefined(self) -> bool {
        self == Value::UNDEFINED
    }
    #[inline(always)]
    pub fn is_null(self) -> bool {
        self == Value::NULL
    }
    #[inline(always)]
    pub fn is_nullish(self) -> bool {
        self.0 | 1 == Value::NULL.0
    }
    #[inline(always)]
    pub(crate) fn is_empty(self) -> bool {
        self == Value::EMPTY
    }

    #[inline(always)]
    pub fn as_int(self) -> Option<i32> {
        if self.is_int() { Some(self.0 as i32) } else { None }
    }
    /// Two integers at once, which is the most common operand pair.
    #[inline(always)]
    pub(crate) fn ints(self, o: Value) -> Option<(i32, i32)> {
        if Value(self.0 & o.0).is_int() { Some((self.0 as i32, o.0 as i32)) } else { None }
    }
    /// Two numbers of any kind.
    #[inline(always)]
    pub(crate) fn nums(self, o: Value) -> Option<(f64, f64)> {
        Some((self.as_num()?, o.as_num()?))
    }
    /// The numeric value without converting other types.
    #[inline(always)]
    pub fn as_num(self) -> Option<f64> {
        if self.is_int() {
            Some(self.0 as i32 as f64)
        } else if self.is_double() {
            Some(f64::from_bits(self.0))
        } else {
            None
        }
    }
    #[inline(always)]
    pub fn as_obj(self) -> Option<ObjId> {
        if self.is_object() { Some(ObjId(self.0 as u32)) } else { None }
    }
    #[inline(always)]
    pub fn as_str(self) -> Option<StrId> {
        if self.is_string() { Some(StrId(self.0 as u32)) } else { None }
    }
    pub(crate) fn as_sym(self) -> Option<u32> {
        self.is_symbol().then_some(self.0 as u32)
    }
    pub(crate) fn as_big(self) -> Option<u32> {
        self.is_bigint().then_some(self.0 as u32)
    }
    pub(crate) fn as_accessor(self) -> Option<ObjId> {
        self.is_accessor().then_some(ObjId(self.0 as u32))
    }
    /// A hole seen by the code of a page is `undefined`.
    #[inline(always)]
    pub(crate) fn or_undefined(self) -> Value {
        if self.is_empty() { Value::UNDEFINED } else { self }
    }
}

impl From<ObjId> for Value {
    fn from(o: ObjId) -> Value {
        Value::obj(o)
    }
}
impl From<StrId> for Value {
    fn from(s: StrId) -> Value {
        Value::str(s)
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::bool(b)
    }
}
impl From<f64> for Value {
    fn from(f: f64) -> Value {
        Value::num(f)
    }
}
impl From<i32> for Value {
    fn from(i: i32) -> Value {
        Value::int(i)
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if let Some(n) = self.as_num() {
            return write!(f, "{n}");
        }
        let id = self.0 as u32;
        match self.tag() {
            STR => write!(f, "napis#{id}"),
            SYM => write!(f, "symbol#{id}"),
            BIG => write!(f, "bigint#{id}"),
            OBJ => write!(f, "obiekt#{id}"),
            ACC => write!(f, "akcesor#{id}"),
            _ => f.write_str(["undefined", "null", "false", "true", "<brak>"][(id as usize).min(4)]),
        }
    }
}

/// A property key: an index (bit 31), a string from the table of unique ones, or a symbol. Strings and symbols share
/// one space of numbers, so comparing is a single `==`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PropKey(pub(crate) u32);

const INDEX_BIT: u32 = 1 << 31;

impl PropKey {
    pub(crate) const NONE: PropKey = PropKey(INDEX_BIT - 1);
    /// The index of an array. Greater than 2^31-1 are ordinary strings.
    #[inline(always)]
    pub fn index(i: u32) -> PropKey {
        debug_assert!(i < INDEX_BIT);
        PropKey(i | INDEX_BIT)
    }
    #[inline(always)]
    pub fn as_index(self) -> Option<u32> {
        if self.0 & INDEX_BIT != 0 { Some(self.0 & !INDEX_BIT) } else { None }
    }
    #[inline(always)]
    pub(crate) fn as_atom(self) -> Option<u32> {
        if self.0 & INDEX_BIT == 0 { Some(self.0) } else { None }
    }
    pub(crate) const MAX_INDEX: u32 = INDEX_BIT - 1;
}
