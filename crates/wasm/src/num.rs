//! Numeric operations that don't have a place of their own in the interpreter's loop.

use crate::Trap;

/// The smaller number: NaN when one of them is NaN, and -0 is smaller than +0. Rust's `min` promises neither.
macro_rules! min_max {
    ($min:ident, $max:ident, $f:ident) => {
        pub fn $min(a: $f, b: $f) -> $f {
            if a < b {
                a
            } else if b < a {
                b
            } else if a == b {
                $f::from_bits(a.to_bits() | b.to_bits())
            } else {
                a + b
            }
        }
        pub fn $max(a: $f, b: $f) -> $f {
            if a > b {
                a
            } else if b > a {
                b
            } else if a == b {
                $f::from_bits(a.to_bits() & b.to_bits())
            } else {
                a + b
            }
        }
    };
}
min_max!(min32, max32, f32);
min_max!(min64, max64, f64);

/// Rounding has to turn a signalling NaN into a quiet one, which adding nothing does.
macro_rules! round {
    ($name:ident, $f:ident) => {
        pub fn $name(how: u8, x: $f) -> $f {
            let y = match how {
                0 => x.ceil(),
                1 => x.floor(),
                2 => x.trunc(),
                _ => x.round_ties_even(),
            };
            if y.is_nan() { x + x } else { y }
        }
    };
}
round!(round32, f32);
round!(round64, f64);

/// Conversions to integers that give nothing when the result doesn't fit. Numbers strictly between `lo` and `hi` do.
macro_rules! whole {
    ($x:expr, $t:ty, $lo:expr, $hi:expr) => {{
        let x = $x as f64;
        // Written so that NaN stops here too.
        if !(x > $lo && x < $hi) {
            return None;
        }
        x as $t as u64
    }};
}

/// Why a conversion of `v` gave nothing.
#[cold]
pub fn no_integer(op: u8, v: u64) -> Trap {
    let nan = if matches!(op, 0xA8 | 0xA9 | 0xAE | 0xAF) { f32::from_bits(v as u32).is_nan() } else { f64::from_bits(v).is_nan() };
    if nan { Trap::NotANumber } else { Trap::IntegerOverflow }
}

/// `None`: a conversion to an integer that can't be done. (An `Option` comes back in registers, and a `Result` with the
/// reason would come on the stack, after which the interpreter couldn't jump to the next operation.)
pub fn num1(op: u8, v: u64) -> Option<u64> {
    let f = f32::from_bits(v as u32);
    let d = f64::from_bits(v);
    // The nearest numbers of 64 bits below the ranges of 64-bit integers.
    const UNDER: f64 = -9223372036854777856.0;
    const TWO63: f64 = 9223372036854775808.0;
    const TWO64: f64 = 18446744073709551616.0;
    Some(match op {
        // Saturating conversions: exactly what `as` does.
        0 => f as i32 as u64,
        1 => f as u32 as u64,
        2 => d as i32 as u64,
        3 => d as u32 as u64,
        4 => f as i64 as u64,
        5 => f as u64,
        6 => d as i64 as u64,
        7 => d as u64,
        0x8D..=0x90 => round32(op - 0x8D, f).to_bits() as u64,
        0x9B..=0x9E => round64(op - 0x9B, d).to_bits(),
        0xA8 => whole!(f, i32, -2147483649.0, 2147483648.0),
        0xA9 => whole!(f, u32, -1.0, 4294967296.0),
        0xAA => whole!(d, i32, -2147483649.0, 2147483648.0),
        0xAB => whole!(d, u32, -1.0, 4294967296.0),
        0xAE => whole!(f, i64, UNDER, TWO63),
        0xAF => whole!(f, u64, -1.0, TWO64),
        0xB0 => whole!(d, i64, UNDER, TWO63),
        0xB1 => whole!(d, u64, -1.0, TWO64),
        0xB2 => (v as i32 as f32).to_bits() as u64,
        0xB3 => (v as u32 as f32).to_bits() as u64,
        0xB4 => (v as i64 as f32).to_bits() as u64,
        0xB5 => (v as f32).to_bits() as u64,
        0xB6 => (d as f32).to_bits() as u64,
        0xB7 => (v as i32 as f64).to_bits(),
        0xB8 => (v as u32 as f64).to_bits(),
        0xB9 => (v as i64 as f64).to_bits(),
        0xBA => (v as f64).to_bits(),
        _ => (f as f64).to_bits(),
    })
}

pub fn num2(op: u8, a: u64, b: u64) -> u64 {
    let (f, g) = (f32::from_bits(a as u32), f32::from_bits(b as u32));
    let (d, e) = (f64::from_bits(a), f64::from_bits(b));
    match op {
        0x96 => min32(f, g).to_bits() as u64,
        0x97 => max32(f, g).to_bits() as u64,
        0x98 => (a & 0x7FFF_FFFF) | (b & 0x8000_0000),
        0xA4 => min64(d, e).to_bits(),
        0xA5 => max64(d, e).to_bits(),
        _ => (a & !(1 << 63)) | (b & 1 << 63),
    }
}

/// How many bytes an atomic operation works on, and whether its values have 64 bits.
pub fn atomic_size(op: u8) -> (usize, bool) {
    match op {
        0 | 1 => (4, false),
        2 => (8, true),
        _ => ([4, 8, 1, 2, 1, 2, 4][(op as usize - 0x10) % 7], [false, true, false, false, true, true, true][(op as usize - 0x10) % 7]),
    }
}
/// An atomic operation on a memory that only one thread sees. `None`: see [`no_atomic`].
pub fn atomic(op: u8, mem: &mut [u8], at: usize, v: u64, other: u64) -> Option<u64> {
    let (n, _) = atomic_size(op);
    let place = mem.get_mut(at..at + n)?;
    // Waiting would never end: nobody else can wake us up.
    if !at.is_multiple_of(n) || op == 1 || op == 2 {
        return None;
    }
    let mut b = [0; 8];
    b[..n].copy_from_slice(place);
    let old = u64::from_le_bytes(b);
    let new = match (op.max(9) - 9) / 7 {
        // Nobody waits here, so nobody is woken up. Then loads.
        0 => return Some(0),
        1 => return Some(old),
        2 => v,
        3 => old.wrapping_add(v),
        4 => old.wrapping_sub(v),
        5 => old & v,
        6 => old | v,
        7 => old ^ v,
        8 => v,
        // Here `v` is what is expected, of which only as many bytes count.
        _ if old == v & (u64::MAX >> (64 - 8 * n)) => other,
        _ => return Some(old),
    };
    place.copy_from_slice(&new.to_le_bytes()[..n]);
    Some(old)
}
/// Why an atomic operation gave nothing.
#[cold]
pub fn no_atomic(op: u8, mem: &[u8], at: usize) -> Trap {
    let (n, _) = atomic_size(op);
    if at + n > mem.len() {
        Trap::MemoryOutOfBounds
    } else if !at.is_multiple_of(n) {
        Trap::Unaligned
    } else {
        Trap::Wait
    }
}
