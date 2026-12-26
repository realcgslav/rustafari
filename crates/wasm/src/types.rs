//! Types of values, functions, memories and tables, and limits every module has to keep.

/// The type of a value.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ValType {
    I32,
    I64,
    F32,
    F64,
    V128,
    Func,
    Extern,
    Exn,
}

impl ValType {
    /// How many registers of 64 bits it takes.
    #[inline]
    pub fn slots(self) -> u32 {
        if self == ValType::V128 { 2 } else { 1 }
    }
    pub fn is_ref(self) -> bool {
        matches!(self, ValType::Func | ValType::Extern | ValType::Exn)
    }
    pub(crate) fn from_byte(b: u8) -> Option<ValType> {
        Some(match b {
            0x7F => ValType::I32,
            0x7E => ValType::I64,
            0x7D => ValType::F32,
            0x7C => ValType::F64,
            0x7B => ValType::V128,
            0x70 => ValType::Func,
            0x6F => ValType::Extern,
            0x69 => ValType::Exn,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            ValType::I32 => "i32",
            ValType::I64 => "i64",
            ValType::F32 => "f32",
            ValType::F64 => "f64",
            ValType::V128 => "v128",
            ValType::Func => "funcref",
            ValType::Extern => "externref",
            ValType::Exn => "exnref",
        }
    }
    /// The type alone as a list, for blocks with one result.
    pub(crate) fn alone(self) -> &'static [ValType] {
        match self {
            ValType::I32 => &[ValType::I32],
            ValType::I64 => &[ValType::I64],
            ValType::F32 => &[ValType::F32],
            ValType::F64 => &[ValType::F64],
            ValType::V128 => &[ValType::V128],
            ValType::Func => &[ValType::Func],
            ValType::Extern => &[ValType::Extern],
            ValType::Exn => &[ValType::Exn],
        }
    }
}

/// Registers that a list of values takes.
pub fn slots(types: &[ValType]) -> u32 {
    types.iter().map(|t| t.slots()).sum()
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub struct FuncType {
    pub params: Box<[ValType]>,
    pub results: Box<[ValType]>,
}

/// The size of a memory (in pages) or a table (in elements).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Limits {
    pub min: u32,
    pub max: Option<u32>,
}
impl Limits {
    /// Whether something with the limits `self`, now `size` large, can be imported where `want` is asked for.
    pub fn fits(&self, size: u32, want: &Limits) -> bool {
        size >= want.min && want.max.is_none_or(|w| self.max.is_some_and(|m| m <= w))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TableType {
    pub elem: ValType,
    pub limits: Limits,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GlobalType {
    pub ty: ValType,
    pub mutable: bool,
}

/// What a module imports or exports, with the number of its type or its place in the module.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExternKind {
    Func,
    Table,
    Memory,
    Global,
    Tag,
}

pub const PAGE: usize = 1 << 16;
/// The most pages a memory of 32 bits has.
pub const MAX_PAGES: u32 = 1 << 16;
/// The most elements a table can have. The JavaScript interface prescribes these numbers.
pub const MAX_TABLE: u32 = 10_000_000;
pub(crate) const MAX_TYPES: u32 = 1_000_000;
pub(crate) const MAX_FUNCS: u32 = 1_000_000;
pub(crate) const MAX_IMPORTS: u32 = 1_000_000;
pub(crate) const MAX_EXPORTS: u32 = 1_000_000;
pub(crate) const MAX_GLOBALS: u32 = 1_000_000;
pub(crate) const MAX_SEGMENTS: u32 = 100_000;
pub(crate) const MAX_TABLES: u32 = 100_000;
pub(crate) const MAX_LOCALS: u64 = 50_000;
pub(crate) const MAX_PARAMS: u32 = 1_000;
pub(crate) const MAX_BODY: usize = 7_654_321;

/// Reads the bytes of a module.
#[derive(Clone)]
pub(crate) struct Reader<'a> {
    pub bytes: &'a [u8],
    pub at: usize,
    pub end: usize,
}

/// Why a module is wrong, and where.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Error {
    pub message: String,
    pub offset: usize,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} @+{}", self.message, self.offset)
    }
}
pub(crate) type Res<T> = Result<T, Error>;

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8], at: usize, end: usize) -> Reader<'a> {
        Reader { bytes, at, end }
    }
    #[cold]
    pub fn fail<T>(&self, message: impl Into<String>) -> Res<T> {
        Err(Error { message: message.into(), offset: self.at })
    }
    pub fn is_done(&self) -> bool {
        self.at >= self.end
    }
    #[inline]
    pub fn byte(&mut self) -> Res<u8> {
        if self.at < self.end
            && let Some(&b) = self.bytes.get(self.at)
        {
            self.at += 1;
            return Ok(b);
        }
        self.fail("unexpected end")
    }
    pub fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        if n > self.end - self.at {
            return self.fail("unexpected end");
        }
        self.at += n;
        Ok(&self.bytes[self.at - n..self.at])
    }
    pub fn array<const N: usize>(&mut self) -> Res<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }
    #[inline]
    pub fn u32(&mut self) -> Res<u32> {
        let b = self.byte()?;
        if b < 0x80 {
            return Ok(b as u32);
        }
        let (mut x, mut shift) = ((b & 0x7F) as u32, 7);
        loop {
            let b = self.byte()?;
            if shift == 28 && b > 0x0F {
                self.at -= 1;
                return self.fail(if b & 0x80 != 0 { "integer representation too long" } else { "integer too large" });
            }
            x |= ((b & 0x7F) as u32) << shift;
            if b < 0x80 {
                return Ok(x);
            }
            shift += 7;
        }
    }
    /// A signed number of `bits` bits.
    #[inline]
    fn signed(&mut self, bits: u32) -> Res<i64> {
        let (mut x, mut shift) = (0i64, 0);
        loop {
            let b = self.byte()?;
            x |= ((b & 0x7F) as i64) << shift;
            shift += 7;
            if shift >= bits {
                // The unused bits of the last byte have to repeat the sign.
                let used = bits + 7 - shift;
                let rest = ((b << 1) as i8) >> used;
                if b & 0x80 != 0 || (rest != 0 && rest != -1) {
                    self.at -= 1;
                    return self.fail(if b & 0x80 != 0 { "integer representation too long" } else { "integer too large" });
                }
            }
            if b < 0x80 {
                return Ok(if shift < 64 { x << (64 - shift) >> (64 - shift) } else { x });
            }
        }
    }
    pub fn i32(&mut self) -> Res<i32> {
        Ok(self.signed(32)? as i32)
    }
    pub fn i64(&mut self) -> Res<i64> {
        self.signed(64)
    }
    /// The type of a block: a number of a type (not negative) or a type of one value.
    pub fn i33(&mut self) -> Res<i64> {
        self.signed(33)
    }
    pub fn name(&mut self) -> Res<&'a str> {
        let n = self.u32()? as usize;
        let at = self.at;
        let b = self.take(n)?;
        std::str::from_utf8(b).or_else(|_| Err(Error { message: "malformed UTF-8 encoding".into(), offset: at }))
    }
    pub fn val_type(&mut self) -> Res<ValType> {
        let b = self.byte()?;
        ValType::from_byte(b).map_or_else(
            || {
                self.at -= 1;
                self.fail(format!("invalid value type 0x{b:x}"))
            },
            Ok,
        )
    }
    pub fn ref_type(&mut self) -> Res<ValType> {
        let t = self.val_type()?;
        if t.is_ref() {
            return Ok(t);
        }
        self.at -= 1;
        self.fail("malformed reference type")
    }
    /// A length of a list, at most `max`. Each element takes a byte or more, so memory for a list can be reserved.
    pub fn count(&mut self, max: u32, what: &str) -> Res<u32> {
        let at = self.at;
        let n = self.u32()?;
        if n > max {
            return Err(Error { message: format!("{what} count of {n} exceeds internal limit of {max}"), offset: at });
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_variable_length() {
        let r = |b: &'static [u8]| Reader::new(b, 0, b.len());
        assert_eq!(r(&[0xE5, 0x8E, 0x26]).u32(), Ok(624485));
        assert_eq!(r(&[0xFF, 0xFF, 0xFF, 0xFF, 0x0F]).u32(), Ok(u32::MAX));
        assert!(r(&[0xFF, 0xFF, 0xFF, 0xFF, 0x1F]).u32().is_err());
        assert!(r(&[0x80, 0x80, 0x80, 0x80, 0x80, 0]).u32().is_err());
        assert_eq!(r(&[0x7F]).i32(), Ok(-1));
        assert_eq!(r(&[0xC0, 0xBB, 0x78]).i32(), Ok(-123456));
        assert_eq!(r(&[0x80, 0x80, 0x80, 0x80, 0x78]).i32(), Ok(i32::MIN));
        assert!(r(&[0x80, 0x80, 0x80, 0x80, 0x70]).i32().is_err());
        assert_eq!(r(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x7F]).i64(), Ok(i64::MIN));
        assert_eq!(r(&[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0]).i64(), Ok(i64::MAX));
        assert!(r(&[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 1]).i64().is_err());
    }
}
