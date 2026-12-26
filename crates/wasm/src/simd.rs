//! Operations on 128 bits, which lie in two registers next to each other.
//!
//! They are written lane by lane, and the compiler makes vector instructions out of that.

#![allow(non_camel_case_types)]

use crate::Trap;
use crate::exec::{Context, Handler, Instr, Regs, handler, next};
use crate::num::{max32, max64, min32, min64, round32, round64};
use crate::types::ValType;

/// The highest number of an operation, and one more.
const COUNT: usize = 0x114;

/// What an operation takes after its number.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Value(ValType),
    /// A byte of the code with the number of a lane, which has to be smaller than this.
    Lane(u8),
}
/// An operation that needs nothing but registers. The arguments are in `b`, `c` and `d`.
#[derive(Clone, Copy)]
pub(crate) struct Shape {
    pub args: &'static [Kind],
    pub result: ValType,
}

/// Something that lies in one or two registers, or is the number of a register itself.
trait Operand: Copy {
    const KIND: Kind;
    fn read(regs: &Regs, r: u16) -> Self;
    fn write(self, _: &Regs, _: u16) {}
}
impl Operand for u128 {
    const KIND: Kind = Kind::Value(ValType::V128);
    #[inline(always)]
    fn read(regs: &Regs, r: u16) -> u128 {
        regs[r as usize].get() as u128 | (regs[r.wrapping_add(1) as usize].get() as u128) << 64
    }
    #[inline(always)]
    fn write(self, regs: &Regs, r: u16) {
        regs[r as usize].set(self as u64);
        regs[r.wrapping_add(1) as usize].set((self >> 64) as u64);
    }
}
#[derive(Clone, Copy)]
struct Lane<const N: usize>(usize);
impl<const N: usize> Operand for Lane<N> {
    const KIND: Kind = Kind::Lane(N as u8);
    #[inline(always)]
    fn read(_: &Regs, r: u16) -> Self {
        Lane(r as usize % N)
    }
}
macro_rules! scalars {
    ($($t:ident $v:ident |$from:ident| $e:expr, |$to:ident| $f:expr;)*) => {
        $(impl Operand for $t {
            const KIND: Kind = Kind::Value(ValType::$v);
            #[inline(always)]
            fn read(regs: &Regs, r: u16) -> $t {
                let $from = regs[r as usize].get();
                $e
            }
            #[inline(always)]
            fn write(self, regs: &Regs, r: u16) {
                let $to = self;
                regs[r as usize].set($f);
            }
        })*
    };
}
scalars! {
    u32 I32 |x| x as u32, |x| x as u64;
    i32 I32 |x| x as i32, |x| x as u64;
    u64 I64 |x| x, |x| x;
    f32 F32 |x| f32::from_bits(x as u32), |x| x.to_bits() as u64;
    f64 F64 |x| f64::from_bits(x), |x| x.to_bits();
}
macro_rules! vectors {
    ($($name:ident $t:ident $n:literal)*) => {
        $(type $name = [$t; $n];
        impl Operand for $name {
            const KIND: Kind = Kind::Value(ValType::V128);
            #[inline(always)]
            fn read(regs: &Regs, r: u16) -> $name {
                let b = u128::read(regs, r).to_le_bytes();
                each(|i| $t::from_le_bytes(each(|k| b[i * (16 / $n) + k])))
            }
            #[inline(always)]
            #[allow(clippy::modulo_one)]
            fn write(self, regs: &Regs, r: u16) {
                let b: [u8; 16] = each(|i| self[i / (16 / $n)].to_le_bytes()[i % (16 / $n)]);
                u128::from_le_bytes(b).write(regs, r);
            }
        })*
    };
}
vectors! {
    i8x16 i8 16
    u8x16 u8 16
    i16x8 i16 8
    u16x8 u16 8
    i32x4 i32 4
    u32x4 u32 4
    i64x2 i64 2
    u64x2 u64 2
    f32x4 f32 4
    f64x2 f64 2
}
#[inline(always)]
fn each<T, const N: usize>(f: impl FnMut(usize) -> T) -> [T; N] {
    std::array::from_fn(f)
}
/// Sums of two products of small numbers.
#[inline(always)]
fn pairs(x: i8x16, y: i8x16) -> i16x8 {
    each(|i| (x[2 * i] as i16 * y[2 * i] as i16).wrapping_add(x[2 * i + 1] as i16 * y[2 * i + 1] as i16))
}

macro_rules! numeric {
    ($($n:literal $name:ident($($x:ident: $t:ty),+) -> $r:ty = $e:expr;)*) => {
        mod numeric {
            use super::*;
            $(handler! {
                pub fn $name<'a, 'c>(ip: &'a [Instr], regs: &'a Regs, mem: &'c mut [u8], ctx: &'c mut Context<'a>) {
                    let Some((op, rest)) = ip.split_first() else { return };
                    // What lies on the stack has to be gone before the last call, or that isn't a jump.
                    {
                        let mut fields = [op.b, op.c(), op.d()].into_iter();
                        $(let $x = <$t as Operand>::read(regs, fields.next().unwrap_or(0));)+
                        let r: $r = $e;
                        r.write(regs, op.a);
                    }
                    next!(rest, regs, mem, ctx)
                }
            })*
        }
        static SHAPES: [Option<Shape>; COUNT] = {
            let mut t = [None; COUNT];
            $(t[$n] = Some(Shape { args: &[$(<$t as Operand>::KIND),+], result: kind::<$r>() });)*
            t
        };
        const NUMERIC: [Handler; COUNT] = {
            let mut t = [memory::load as Handler; COUNT];
            $(t[$n] = numeric::$name;)*
            t
        };
    };
}
const fn kind<T: Operand>() -> ValType {
    match T::KIND {
        Kind::Value(t) => t,
        Kind::Lane(_) => ValType::I32,
    }
}

numeric! {
    // Lanes.
    0xE swizzle(x: u8x16, y: u8x16) -> u8x16 = each(|i| x.get(y[i] as usize).copied().unwrap_or(0));
    0xF splat_u8x16(x: u32) -> u8x16 = each(|_| x as u8);
    0x10 splat_u16x8(x: u32) -> u16x8 = each(|_| x as u16);
    0x11 splat_u32x4(x: u32) -> u32x4 = each(|_| x);
    0x12 splat_u64x2(x: u64) -> u64x2 = each(|_| x);
    0x13 splat_f32x4(x: f32) -> f32x4 = each(|_| x);
    0x14 splat_f64x2(x: f64) -> f64x2 = each(|_| x);
    0x15 extract_i8x16(x: i8x16, l: Lane<16>) -> i32 = x[l.0] as i32;
    0x16 extract_u8x16(x: u8x16, l: Lane<16>) -> u32 = x[l.0] as u32;
    0x18 extract_i16x8(x: i16x8, l: Lane<8>) -> i32 = x[l.0] as i32;
    0x19 extract_u16x8(x: u16x8, l: Lane<8>) -> u32 = x[l.0] as u32;
    0x1B extract_u32x4(x: u32x4, l: Lane<4>) -> u32 = x[l.0];
    0x1D extract_u64x2(x: u64x2, l: Lane<2>) -> u64 = x[l.0];
    0x1F extract_f32x4(x: f32x4, l: Lane<4>) -> f32 = x[l.0];
    0x21 extract_f64x2(x: f64x2, l: Lane<2>) -> f64 = x[l.0];
    0x17 replace_u8x16(x: u8x16, v: u32, l: Lane<16>) -> u8x16 = each(|i| if i == l.0 { v as u8 } else { x[i] });
    0x1A replace_u16x8(x: u16x8, v: u32, l: Lane<8>) -> u16x8 = each(|i| if i == l.0 { v as u16 } else { x[i] });
    0x1C replace_u32x4(x: u32x4, v: u32, l: Lane<4>) -> u32x4 = each(|i| if i == l.0 { v } else { x[i] });
    0x1E replace_u64x2(x: u64x2, v: u64, l: Lane<2>) -> u64x2 = each(|i| if i == l.0 { v } else { x[i] });
    0x20 replace_f32x4(x: f32x4, v: f32, l: Lane<4>) -> f32x4 = each(|i| if i == l.0 { v } else { x[i] });
    0x22 replace_f64x2(x: f64x2, v: f64, l: Lane<2>) -> f64x2 = each(|i| if i == l.0 { v } else { x[i] });

    // Comparisons: every bit of a lane is set where they hold.
    0x23 eq_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| -((x[i] == y[i]) as i8));
    0x24 ne_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| -((x[i] != y[i]) as i8));
    0x25 lt_s_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| -((x[i] < y[i]) as i8));
    0x26 lt_u_i8x16(x: u8x16, y: u8x16) -> i8x16 = each(|i| -((x[i] < y[i]) as i8));
    0x27 gt_s_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| -((x[i] > y[i]) as i8));
    0x28 gt_u_i8x16(x: u8x16, y: u8x16) -> i8x16 = each(|i| -((x[i] > y[i]) as i8));
    0x29 le_s_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| -((x[i] <= y[i]) as i8));
    0x2A le_u_i8x16(x: u8x16, y: u8x16) -> i8x16 = each(|i| -((x[i] <= y[i]) as i8));
    0x2B ge_s_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| -((x[i] >= y[i]) as i8));
    0x2C ge_u_i8x16(x: u8x16, y: u8x16) -> i8x16 = each(|i| -((x[i] >= y[i]) as i8));
    0x2D eq_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| -((x[i] == y[i]) as i16));
    0x2E ne_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| -((x[i] != y[i]) as i16));
    0x2F lt_s_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| -((x[i] < y[i]) as i16));
    0x30 lt_u_i16x8(x: u16x8, y: u16x8) -> i16x8 = each(|i| -((x[i] < y[i]) as i16));
    0x31 gt_s_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| -((x[i] > y[i]) as i16));
    0x32 gt_u_i16x8(x: u16x8, y: u16x8) -> i16x8 = each(|i| -((x[i] > y[i]) as i16));
    0x33 le_s_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| -((x[i] <= y[i]) as i16));
    0x34 le_u_i16x8(x: u16x8, y: u16x8) -> i16x8 = each(|i| -((x[i] <= y[i]) as i16));
    0x35 ge_s_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| -((x[i] >= y[i]) as i16));
    0x36 ge_u_i16x8(x: u16x8, y: u16x8) -> i16x8 = each(|i| -((x[i] >= y[i]) as i16));
    0x37 eq_i32x4(x: i32x4, y: i32x4) -> i32x4 = each(|i| -((x[i] == y[i]) as i32));
    0x38 ne_i32x4(x: i32x4, y: i32x4) -> i32x4 = each(|i| -((x[i] != y[i]) as i32));
    0x39 lt_s_i32x4(x: i32x4, y: i32x4) -> i32x4 = each(|i| -((x[i] < y[i]) as i32));
    0x3A lt_u_i32x4(x: u32x4, y: u32x4) -> i32x4 = each(|i| -((x[i] < y[i]) as i32));
    0x3B gt_s_i32x4(x: i32x4, y: i32x4) -> i32x4 = each(|i| -((x[i] > y[i]) as i32));
    0x3C gt_u_i32x4(x: u32x4, y: u32x4) -> i32x4 = each(|i| -((x[i] > y[i]) as i32));
    0x3D le_s_i32x4(x: i32x4, y: i32x4) -> i32x4 = each(|i| -((x[i] <= y[i]) as i32));
    0x3E le_u_i32x4(x: u32x4, y: u32x4) -> i32x4 = each(|i| -((x[i] <= y[i]) as i32));
    0x3F ge_s_i32x4(x: i32x4, y: i32x4) -> i32x4 = each(|i| -((x[i] >= y[i]) as i32));
    0x40 ge_u_i32x4(x: u32x4, y: u32x4) -> i32x4 = each(|i| -((x[i] >= y[i]) as i32));
    0x41 eq_f32x4(x: f32x4, y: f32x4) -> i32x4 = each(|i| -((x[i] == y[i]) as i32));
    0x42 ne_f32x4(x: f32x4, y: f32x4) -> i32x4 = each(|i| -((x[i] != y[i]) as i32));
    0x43 lt_f32x4(x: f32x4, y: f32x4) -> i32x4 = each(|i| -((x[i] < y[i]) as i32));
    0x44 gt_f32x4(x: f32x4, y: f32x4) -> i32x4 = each(|i| -((x[i] > y[i]) as i32));
    0x45 le_f32x4(x: f32x4, y: f32x4) -> i32x4 = each(|i| -((x[i] <= y[i]) as i32));
    0x46 ge_f32x4(x: f32x4, y: f32x4) -> i32x4 = each(|i| -((x[i] >= y[i]) as i32));
    0x47 eq_f64x2(x: f64x2, y: f64x2) -> i64x2 = each(|i| -((x[i] == y[i]) as i64));
    0x48 ne_f64x2(x: f64x2, y: f64x2) -> i64x2 = each(|i| -((x[i] != y[i]) as i64));
    0x49 lt_f64x2(x: f64x2, y: f64x2) -> i64x2 = each(|i| -((x[i] < y[i]) as i64));
    0x4A gt_f64x2(x: f64x2, y: f64x2) -> i64x2 = each(|i| -((x[i] > y[i]) as i64));
    0x4B le_f64x2(x: f64x2, y: f64x2) -> i64x2 = each(|i| -((x[i] <= y[i]) as i64));
    0x4C ge_f64x2(x: f64x2, y: f64x2) -> i64x2 = each(|i| -((x[i] >= y[i]) as i64));
    0xD6 eq_i64x2(x: i64x2, y: i64x2) -> i64x2 = each(|i| -((x[i] == y[i]) as i64));
    0xD7 ne_i64x2(x: i64x2, y: i64x2) -> i64x2 = each(|i| -((x[i] != y[i]) as i64));
    0xD8 lt_s_i64x2(x: i64x2, y: i64x2) -> i64x2 = each(|i| -((x[i] < y[i]) as i64));
    0xD9 gt_s_i64x2(x: i64x2, y: i64x2) -> i64x2 = each(|i| -((x[i] > y[i]) as i64));
    0xDA le_s_i64x2(x: i64x2, y: i64x2) -> i64x2 = each(|i| -((x[i] <= y[i]) as i64));
    0xDB ge_s_i64x2(x: i64x2, y: i64x2) -> i64x2 = each(|i| -((x[i] >= y[i]) as i64));

    // Bits.
    0x4D not(x: u128) -> u128 = !x;
    0x4E and(x: u128, y: u128) -> u128 = x & y;
    0x4F and_not(x: u128, y: u128) -> u128 = x & !y;
    0x50 or(x: u128, y: u128) -> u128 = x | y;
    0x51 xor(x: u128, y: u128) -> u128 = x ^ y;
    0x52 bitselect(x: u128, y: u128, m: u128) -> u128 = (x & m) | (y & !m);
    0x53 any_true(x: u128) -> u32 = (x != 0) as u32;
    0x63 all_true_i8x16(x: i8x16) -> u32 = x.iter().all(|&v| v != 0) as u32;
    0x64 bitmask_i8x16(x: i8x16) -> u32 = x.iter().enumerate().fold(0, |m, (i, &v)| m | ((v < 0) as u32) << i);
    0x83 all_true_i16x8(x: i16x8) -> u32 = x.iter().all(|&v| v != 0) as u32;
    0x84 bitmask_i16x8(x: i16x8) -> u32 = x.iter().enumerate().fold(0, |m, (i, &v)| m | ((v < 0) as u32) << i);
    0xA3 all_true_i32x4(x: i32x4) -> u32 = x.iter().all(|&v| v != 0) as u32;
    0xA4 bitmask_i32x4(x: i32x4) -> u32 = x.iter().enumerate().fold(0, |m, (i, &v)| m | ((v < 0) as u32) << i);
    0xC3 all_true_i64x2(x: i64x2) -> u32 = x.iter().all(|&v| v != 0) as u32;
    0xC4 bitmask_i64x2(x: i64x2) -> u32 = x.iter().enumerate().fold(0, |m, (i, &v)| m | ((v < 0) as u32) << i);

    // Integers.
    0x60 abs_i8x16(x: i8x16) -> i8x16 = each(|i| x[i].wrapping_abs());
    0x61 neg_i8x16(x: i8x16) -> i8x16 = each(|i| x[i].wrapping_neg());
    0x6B shl_i8x16(x: i8x16, n: u32) -> i8x16 = each(|i| x[i].wrapping_shl(n));
    0x6C shr_s_i8x16(x: i8x16, n: u32) -> i8x16 = each(|i| x[i].wrapping_shr(n));
    0x6D shr_u_i8x16(x: u8x16, n: u32) -> u8x16 = each(|i| x[i].wrapping_shr(n));
    0x6E add_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| x[i].wrapping_add(y[i]));
    0x71 sub_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| x[i].wrapping_sub(y[i]));
    0x6F add_sat_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| x[i].saturating_add(y[i]));
    0x70 add_sat_u8x16(x: u8x16, y: u8x16) -> u8x16 = each(|i| x[i].saturating_add(y[i]));
    0x72 sub_sat_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| x[i].saturating_sub(y[i]));
    0x73 sub_sat_u8x16(x: u8x16, y: u8x16) -> u8x16 = each(|i| x[i].saturating_sub(y[i]));
    0x7B avgr_u8x16(x: u8x16, y: u8x16) -> u8x16 = each(|i| (x[i] as u16 + y[i] as u16).div_ceil(2) as u8);
    0x76 min_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| x[i].min(y[i]));
    0x77 min_u8x16(x: u8x16, y: u8x16) -> u8x16 = each(|i| x[i].min(y[i]));
    0x78 max_i8x16(x: i8x16, y: i8x16) -> i8x16 = each(|i| x[i].max(y[i]));
    0x79 max_u8x16(x: u8x16, y: u8x16) -> u8x16 = each(|i| x[i].max(y[i]));
    0x80 abs_i16x8(x: i16x8) -> i16x8 = each(|i| x[i].wrapping_abs());
    0x81 neg_i16x8(x: i16x8) -> i16x8 = each(|i| x[i].wrapping_neg());
    0x8B shl_i16x8(x: i16x8, n: u32) -> i16x8 = each(|i| x[i].wrapping_shl(n));
    0x8C shr_s_i16x8(x: i16x8, n: u32) -> i16x8 = each(|i| x[i].wrapping_shr(n));
    0x8D shr_u_i16x8(x: u16x8, n: u32) -> u16x8 = each(|i| x[i].wrapping_shr(n));
    0x8E add_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| x[i].wrapping_add(y[i]));
    0x91 sub_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| x[i].wrapping_sub(y[i]));
    0x8F add_sat_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| x[i].saturating_add(y[i]));
    0x90 add_sat_u16x8(x: u16x8, y: u16x8) -> u16x8 = each(|i| x[i].saturating_add(y[i]));
    0x92 sub_sat_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| x[i].saturating_sub(y[i]));
    0x93 sub_sat_u16x8(x: u16x8, y: u16x8) -> u16x8 = each(|i| x[i].saturating_sub(y[i]));
    0x9B avgr_u16x8(x: u16x8, y: u16x8) -> u16x8 = each(|i| (x[i] as u32 + y[i] as u32).div_ceil(2) as u16);
    0x95 mul_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| x[i].wrapping_mul(y[i]));
    0x96 min_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| x[i].min(y[i]));
    0x97 min_u16x8(x: u16x8, y: u16x8) -> u16x8 = each(|i| x[i].min(y[i]));
    0x98 max_i16x8(x: i16x8, y: i16x8) -> i16x8 = each(|i| x[i].max(y[i]));
    0x99 max_u16x8(x: u16x8, y: u16x8) -> u16x8 = each(|i| x[i].max(y[i]));
    0xA0 abs_i32x4(x: i32x4) -> i32x4 = each(|i| x[i].wrapping_abs());
    0xA1 neg_i32x4(x: i32x4) -> i32x4 = each(|i| x[i].wrapping_neg());
    0xAB shl_i32x4(x: i32x4, n: u32) -> i32x4 = each(|i| x[i].wrapping_shl(n));
    0xAC shr_s_i32x4(x: i32x4, n: u32) -> i32x4 = each(|i| x[i].wrapping_shr(n));
    0xAD shr_u_i32x4(x: u32x4, n: u32) -> u32x4 = each(|i| x[i].wrapping_shr(n));
    0xAE add_i32x4(x: i32x4, y: i32x4) -> i32x4 = each(|i| x[i].wrapping_add(y[i]));
    0xB1 sub_i32x4(x: i32x4, y: i32x4) -> i32x4 = each(|i| x[i].wrapping_sub(y[i]));
    0xB5 mul_i32x4(x: i32x4, y: i32x4) -> i32x4 = each(|i| x[i].wrapping_mul(y[i]));
    0xB6 min_i32x4(x: i32x4, y: i32x4) -> i32x4 = each(|i| x[i].min(y[i]));
    0xB7 min_u32x4(x: u32x4, y: u32x4) -> u32x4 = each(|i| x[i].min(y[i]));
    0xB8 max_i32x4(x: i32x4, y: i32x4) -> i32x4 = each(|i| x[i].max(y[i]));
    0xB9 max_u32x4(x: u32x4, y: u32x4) -> u32x4 = each(|i| x[i].max(y[i]));
    0xC0 abs_i64x2(x: i64x2) -> i64x2 = each(|i| x[i].wrapping_abs());
    0xC1 neg_i64x2(x: i64x2) -> i64x2 = each(|i| x[i].wrapping_neg());
    0xCB shl_i64x2(x: i64x2, n: u32) -> i64x2 = each(|i| x[i].wrapping_shl(n));
    0xCC shr_s_i64x2(x: i64x2, n: u32) -> i64x2 = each(|i| x[i].wrapping_shr(n));
    0xCD shr_u_i64x2(x: u64x2, n: u32) -> u64x2 = each(|i| x[i].wrapping_shr(n));
    0xCE add_i64x2(x: i64x2, y: i64x2) -> i64x2 = each(|i| x[i].wrapping_add(y[i]));
    0xD1 sub_i64x2(x: i64x2, y: i64x2) -> i64x2 = each(|i| x[i].wrapping_sub(y[i]));
    0xD5 mul_i64x2(x: i64x2, y: i64x2) -> i64x2 = each(|i| x[i].wrapping_mul(y[i]));
    0x62 popcnt(x: u8x16) -> u8x16 = each(|i| x[i].count_ones() as u8);
    0x82 q15_mul(x: i16x8, y: i16x8) -> i16x8 = each(|i| ((x[i] as i32 * y[i] as i32 + 0x4000) >> 15).min(0x7FFF) as i16);
    0xBA dot(x: i16x8, y: i16x8) -> i32x4 = each(|i| (x[2 * i] as i32 * y[2 * i] as i32).wrapping_add(x[2 * i + 1] as i32 * y[2 * i + 1] as i32));

    // Between widths.
    0x65 narrow_s_i16x8(x: i16x8, y: i16x8) -> i8x16 = each(|i| (if i < 8 { x[i] } else { y[i - 8] }).clamp(i8::MIN as i16, i8::MAX as i16) as i8);
    0x66 narrow_u_i16x8(x: i16x8, y: i16x8) -> u8x16 = each(|i| (if i < 8 { x[i] } else { y[i - 8] }).clamp(0, u8::MAX as i16) as u8);
    0x85 narrow_s_i32x4(x: i32x4, y: i32x4) -> i16x8 = each(|i| (if i < 4 { x[i] } else { y[i - 4] }).clamp(i16::MIN as i32, i16::MAX as i32) as i16);
    0x86 narrow_u_i32x4(x: i32x4, y: i32x4) -> u16x8 = each(|i| (if i < 4 { x[i] } else { y[i - 4] }).clamp(0, u16::MAX as i32) as u16);
    0x87 extend_low_i8x16(x: i8x16) -> i16x8 = each(|i| x[i] as i16);
    0x9C extmul_low_i8x16(x: i8x16, y: i8x16) -> i16x8 = each(|i| x[i] as i16 * y[i] as i16);
    0x88 extend_high_i8x16(x: i8x16) -> i16x8 = each(|i| x[i + 8] as i16);
    0x9D extmul_high_i8x16(x: i8x16, y: i8x16) -> i16x8 = each(|i| x[i + 8] as i16 * y[i + 8] as i16);
    0x89 extend_low_u8x16(x: u8x16) -> u16x8 = each(|i| x[i] as u16);
    0x9E extmul_low_u8x16(x: u8x16, y: u8x16) -> u16x8 = each(|i| x[i] as u16 * y[i] as u16);
    0x8A extend_high_u8x16(x: u8x16) -> u16x8 = each(|i| x[i + 8] as u16);
    0x9F extmul_high_u8x16(x: u8x16, y: u8x16) -> u16x8 = each(|i| x[i + 8] as u16 * y[i + 8] as u16);
    0xA7 extend_low_i16x8(x: i16x8) -> i32x4 = each(|i| x[i] as i32);
    0xBC extmul_low_i16x8(x: i16x8, y: i16x8) -> i32x4 = each(|i| x[i] as i32 * y[i] as i32);
    0xA8 extend_high_i16x8(x: i16x8) -> i32x4 = each(|i| x[i + 4] as i32);
    0xBD extmul_high_i16x8(x: i16x8, y: i16x8) -> i32x4 = each(|i| x[i + 4] as i32 * y[i + 4] as i32);
    0xA9 extend_low_u16x8(x: u16x8) -> u32x4 = each(|i| x[i] as u32);
    0xBE extmul_low_u16x8(x: u16x8, y: u16x8) -> u32x4 = each(|i| x[i] as u32 * y[i] as u32);
    0xAA extend_high_u16x8(x: u16x8) -> u32x4 = each(|i| x[i + 4] as u32);
    0xBF extmul_high_u16x8(x: u16x8, y: u16x8) -> u32x4 = each(|i| x[i + 4] as u32 * y[i + 4] as u32);
    0xC7 extend_low_i32x4(x: i32x4) -> i64x2 = each(|i| x[i] as i64);
    0xDC extmul_low_i32x4(x: i32x4, y: i32x4) -> i64x2 = each(|i| x[i] as i64 * y[i] as i64);
    0xC8 extend_high_i32x4(x: i32x4) -> i64x2 = each(|i| x[i + 2] as i64);
    0xDD extmul_high_i32x4(x: i32x4, y: i32x4) -> i64x2 = each(|i| x[i + 2] as i64 * y[i + 2] as i64);
    0xC9 extend_low_u32x4(x: u32x4) -> u64x2 = each(|i| x[i] as u64);
    0xDE extmul_low_u32x4(x: u32x4, y: u32x4) -> u64x2 = each(|i| x[i] as u64 * y[i] as u64);
    0xCA extend_high_u32x4(x: u32x4) -> u64x2 = each(|i| x[i + 2] as u64);
    0xDF extmul_high_u32x4(x: u32x4, y: u32x4) -> u64x2 = each(|i| x[i + 2] as u64 * y[i + 2] as u64);
    0x7C extadd_i8x16(x: i8x16) -> i16x8 = each(|i| x[2 * i] as i16 + x[2 * i + 1] as i16);
    0x7D extadd_u8x16(x: u8x16) -> u16x8 = each(|i| x[2 * i] as u16 + x[2 * i + 1] as u16);
    0x7E extadd_i16x8(x: i16x8) -> i32x4 = each(|i| x[2 * i] as i32 + x[2 * i + 1] as i32);
    0x7F extadd_u16x8(x: u16x8) -> u32x4 = each(|i| x[2 * i] as u32 + x[2 * i + 1] as u32);

    // Floating point.
    0xE0 abs_f32x4(x: f32x4) -> f32x4 = each(|i| x[i].abs());
    0xE1 neg_f32x4(x: f32x4) -> f32x4 = each(|i| -x[i]);
    0xE3 sqrt_f32x4(x: f32x4) -> f32x4 = each(|i| x[i].sqrt());
    0xE4 add_f32x4(x: f32x4, y: f32x4) -> f32x4 = each(|i| x[i] + y[i]);
    0xE5 sub_f32x4(x: f32x4, y: f32x4) -> f32x4 = each(|i| x[i] - y[i]);
    0xE6 mul_f32x4(x: f32x4, y: f32x4) -> f32x4 = each(|i| x[i] * y[i]);
    0xE7 div_f32x4(x: f32x4, y: f32x4) -> f32x4 = each(|i| x[i] / y[i]);
    0xE8 min_f32x4(x: f32x4, y: f32x4) -> f32x4 = each(|i| min32(x[i], y[i]));
    0xE9 max_f32x4(x: f32x4, y: f32x4) -> f32x4 = each(|i| max32(x[i], y[i]));
    0xEA pmin_f32x4(x: f32x4, y: f32x4) -> f32x4 = each(|i| if y[i] < x[i] { y[i] } else { x[i] });
    0xEB pmax_f32x4(x: f32x4, y: f32x4) -> f32x4 = each(|i| if x[i] < y[i] { y[i] } else { x[i] });
    0xEC abs_f64x2(x: f64x2) -> f64x2 = each(|i| x[i].abs());
    0xED neg_f64x2(x: f64x2) -> f64x2 = each(|i| -x[i]);
    0xEF sqrt_f64x2(x: f64x2) -> f64x2 = each(|i| x[i].sqrt());
    0xF0 add_f64x2(x: f64x2, y: f64x2) -> f64x2 = each(|i| x[i] + y[i]);
    0xF1 sub_f64x2(x: f64x2, y: f64x2) -> f64x2 = each(|i| x[i] - y[i]);
    0xF2 mul_f64x2(x: f64x2, y: f64x2) -> f64x2 = each(|i| x[i] * y[i]);
    0xF3 div_f64x2(x: f64x2, y: f64x2) -> f64x2 = each(|i| x[i] / y[i]);
    0xF4 min_f64x2(x: f64x2, y: f64x2) -> f64x2 = each(|i| min64(x[i], y[i]));
    0xF5 max_f64x2(x: f64x2, y: f64x2) -> f64x2 = each(|i| max64(x[i], y[i]));
    0xF6 pmin_f64x2(x: f64x2, y: f64x2) -> f64x2 = each(|i| if y[i] < x[i] { y[i] } else { x[i] });
    0xF7 pmax_f64x2(x: f64x2, y: f64x2) -> f64x2 = each(|i| if x[i] < y[i] { y[i] } else { x[i] });
    0x67 ceil_f32x4(x: f32x4) -> f32x4 = each(|i| round32(0, x[i]));
    0x68 floor_f32x4(x: f32x4) -> f32x4 = each(|i| round32(1, x[i]));
    0x69 trunc_f32x4(x: f32x4) -> f32x4 = each(|i| round32(2, x[i]));
    0x6A nearest_f32x4(x: f32x4) -> f32x4 = each(|i| round32(3, x[i]));
    0x74 ceil_f64x2(x: f64x2) -> f64x2 = each(|i| round64(0, x[i]));
    0x75 floor_f64x2(x: f64x2) -> f64x2 = each(|i| round64(1, x[i]));
    0x7A trunc_f64x2(x: f64x2) -> f64x2 = each(|i| round64(2, x[i]));
    0x94 nearest_f64x2(x: f64x2) -> f64x2 = each(|i| round64(3, x[i]));
    0x5E demote(x: f64x2) -> f32x4 = each(|i| if i < 2 { x[i] as f32 } else { 0.0 });
    0x5F promote(x: f32x4) -> f64x2 = each(|i| x[i] as f64);
    0xF8 trunc_s_f32x4(x: f32x4) -> i32x4 = each(|i| x[i] as i32);
    0xF9 trunc_u_f32x4(x: f32x4) -> u32x4 = each(|i| x[i] as u32);
    0xFC trunc_s_f64x2(x: f64x2) -> i32x4 = each(|i| if i < 2 { x[i] as i32 } else { 0 });
    0xFD trunc_u_f64x2(x: f64x2) -> u32x4 = each(|i| if i < 2 { x[i] as u32 } else { 0 });
    0x101 relaxed_trunc_s_f32x4(x: f32x4) -> i32x4 = each(|i| x[i] as i32);
    0x102 relaxed_trunc_u_f32x4(x: f32x4) -> u32x4 = each(|i| x[i] as u32);
    0x103 relaxed_trunc_s_f64x2(x: f64x2) -> i32x4 = each(|i| if i < 2 { x[i] as i32 } else { 0 });
    0x104 relaxed_trunc_u_f64x2(x: f64x2) -> u32x4 = each(|i| if i < 2 { x[i] as u32 } else { 0 });
    0xFA convert_f32_i32x4(x: i32x4) -> f32x4 = each(|i| x[i] as f32);
    0xFB convert_f32_u32x4(x: u32x4) -> f32x4 = each(|i| x[i] as f32);
    0xFE convert_f64_i32x4(x: i32x4) -> f64x2 = each(|i| x[i] as f64);
    0xFF convert_f64_u32x4(x: u32x4) -> f64x2 = each(|i| x[i] as f64);

    // Relaxed operations, whose results may differ between computers. Here they never do.
    0x100 relaxed_swizzle(x: u8x16, y: u8x16) -> u8x16 = each(|i| x.get(y[i] as usize).copied().unwrap_or(0));
    0x105 madd_f32x4(x: f32x4, y: f32x4, z: f32x4) -> f32x4 = each(|i| x[i] * y[i] + z[i]);
    0x106 nmadd_f32x4(x: f32x4, y: f32x4, z: f32x4) -> f32x4 = each(|i| z[i] - x[i] * y[i]);
    0x107 madd_f64x2(x: f64x2, y: f64x2, z: f64x2) -> f64x2 = each(|i| x[i] * y[i] + z[i]);
    0x108 nmadd_f64x2(x: f64x2, y: f64x2, z: f64x2) -> f64x2 = each(|i| z[i] - x[i] * y[i]);
    0x109 laneselect_i8x16(x: u128, y: u128, m: u128) -> u128 = (x & m) | (y & !m);
    0x10A laneselect_i16x8(x: u128, y: u128, m: u128) -> u128 = (x & m) | (y & !m);
    0x10B laneselect_i32x4(x: u128, y: u128, m: u128) -> u128 = (x & m) | (y & !m);
    0x10C laneselect_i64x2(x: u128, y: u128, m: u128) -> u128 = (x & m) | (y & !m);
    0x10D relaxed_min_f32x4(x: f32x4, y: f32x4) -> f32x4 = each(|i| if y[i] < x[i] { y[i] } else { x[i] });
    0x10E relaxed_max_f32x4(x: f32x4, y: f32x4) -> f32x4 = each(|i| if x[i] < y[i] { y[i] } else { x[i] });
    0x10F relaxed_min_f64x2(x: f64x2, y: f64x2) -> f64x2 = each(|i| if y[i] < x[i] { y[i] } else { x[i] });
    0x110 relaxed_max_f64x2(x: f64x2, y: f64x2) -> f64x2 = each(|i| if x[i] < y[i] { y[i] } else { x[i] });
    0x111 relaxed_q15_mul(x: i16x8, y: i16x8) -> i16x8 = each(|i| ((x[i] as i32 * y[i] as i32 + 0x4000) >> 15).min(0x7FFF) as i16);
    0x112 dot_i7(x: i8x16, y: i8x16) -> i16x8 = pairs(x, y);
    0x113 dot_add_i7(x: i8x16, y: i8x16, z: i32x4) -> i32x4 = {
        let p = pairs(x, y);
        each(|i| z[i].wrapping_add(p[2 * i] as i32 + p[2 * i + 1] as i32))
    };
}

/// The bytes at the address in `b` plus the offset.
#[inline(always)]
fn bytes<const N: usize>(op: &Instr, regs: &Regs, mem: &[u8]) -> Option<[u8; N]> {
    let at = regs[op.b as usize].get() as u32 as usize + op.imm as usize;
    mem.get(at..at + N)?.try_into().ok()
}
#[inline(always)]
fn put(op: &Instr, regs: &Regs, mem: &mut [u8], v: &[u8]) -> Option<()> {
    let at = regs[op.b as usize].get() as u32 as usize + op.imm as usize;
    mem.get_mut(at..at + v.len())?.copy_from_slice(v);
    Some(())
}

macro_rules! memory {
    ($($n:literal $name:ident |$op:ident, $rest:ident, $regs:ident, $mem:ident| $e:expr;)*) => {
        mod memory {
            use super::*;
            $(handler! {
                #[allow(unused_mut, unused_assignments)]
                pub fn $name<'a, 'c>(ip: &'a [Instr], $regs: &'a Regs, $mem: &'c mut [u8], ctx: &'c mut Context<'a>) {
                    let Some(($op, mut $rest)) = ip.split_first() else { return };
                    // `None`: outside of the memory.
                    #[allow(clippy::redundant_closure_call)]
                    let done: Option<()> = (|| Some($e))();
                    if done.is_none() {
                        return ctx.trap($rest, Trap::MemoryOutOfBounds);
                    }
                    next!($rest, $regs, $mem, ctx)
                }
            })*
        }
        static HANDLERS: [Handler; COUNT] = {
            let mut t = NUMERIC;
            $(t[$n] = memory::$name;)*
            t
        };
    };
}
/// The words that follow an operation.
macro_rules! words {
    ($rest:ident, $n:literal) => {{
        let (w, r) = $rest.split_first_chunk::<$n>()?;
        $rest = r;
        w
    }};
}

memory! {
    0x00 load |op, rest, regs, mem| u128::from_le_bytes(bytes(op, regs, mem)?).write(regs, op.a);
    0x01 load_i8x8 |op, rest, regs, mem| {
        let b: [u8; 8] = bytes(op, regs, mem)?;
        let v: i16x8 = each(|i| i8::from_le_bytes(each(|k| b[i + k])) as i16);
        v.write(regs, op.a);
    };
    0x02 load_u8x8 |op, rest, regs, mem| {
        let b: [u8; 8] = bytes(op, regs, mem)?;
        let v: u16x8 = each(|i| u8::from_le_bytes(each(|k| b[i + k])) as u16);
        v.write(regs, op.a);
    };
    0x03 load_i16x4 |op, rest, regs, mem| {
        let b: [u8; 8] = bytes(op, regs, mem)?;
        let v: i32x4 = each(|i| i16::from_le_bytes(each(|k| b[2 * i + k])) as i32);
        v.write(regs, op.a);
    };
    0x04 load_u16x4 |op, rest, regs, mem| {
        let b: [u8; 8] = bytes(op, regs, mem)?;
        let v: u32x4 = each(|i| u16::from_le_bytes(each(|k| b[2 * i + k])) as u32);
        v.write(regs, op.a);
    };
    0x05 load_i32x2 |op, rest, regs, mem| {
        let b: [u8; 8] = bytes(op, regs, mem)?;
        let v: i64x2 = each(|i| i32::from_le_bytes(each(|k| b[4 * i + k])) as i64);
        v.write(regs, op.a);
    };
    0x06 load_u32x2 |op, rest, regs, mem| {
        let b: [u8; 8] = bytes(op, regs, mem)?;
        let v: u64x2 = each(|i| u32::from_le_bytes(each(|k| b[4 * i + k])) as u64);
        v.write(regs, op.a);
    };
    0x07 splat_u8 |op, rest, regs, mem| {
        let x = u8::from_le_bytes(bytes(op, regs, mem)?);
        let v: u8x16 = each(|_| x);
        v.write(regs, op.a);
    };
    0x08 splat_u16 |op, rest, regs, mem| {
        let x = u16::from_le_bytes(bytes(op, regs, mem)?);
        let v: u16x8 = each(|_| x);
        v.write(regs, op.a);
    };
    0x09 splat_u32 |op, rest, regs, mem| {
        let x = u32::from_le_bytes(bytes(op, regs, mem)?);
        let v: u32x4 = each(|_| x);
        v.write(regs, op.a);
    };
    0x0A splat_u64 |op, rest, regs, mem| {
        let x = u64::from_le_bytes(bytes(op, regs, mem)?);
        let v: u64x2 = each(|_| x);
        v.write(regs, op.a);
    };
    0x0B store |op, rest, regs, mem| put(op, regs, mem, &u128::read(regs, op.a).to_le_bytes())?;
    0x0C constant |op, rest, regs, mem| {
        let w = words!(rest, 2);
        (w[0].wide() as u128 | (w[1].wide() as u128) << 64).write(regs, op.a);
    };
    0x0D shuffle |op, rest, regs, mem| {
        let w = words!(rest, 2);
        let l = (w[0].wide() as u128 | (w[1].wide() as u128) << 64).to_le_bytes();
        let (x, y) = (u8x16::read(regs, op.b), u8x16::read(regs, op.c()));
        let v: u8x16 = each(|i| if l[i] < 16 { x[l[i] as usize % 16] } else { y[l[i] as usize % 16] });
        v.write(regs, op.a);
    };
    0x54 load_lane_u8 |op, rest, regs, mem| {
        let [w] = words!(rest, 1);
        let x = u8::from_le_bytes(bytes(op, regs, mem)?);
        let mut v = u8x16::read(regs, w.a);
        v[w.b as usize % 16] = x;
        v.write(regs, op.a);
    };
    0x55 load_lane_u16 |op, rest, regs, mem| {
        let [w] = words!(rest, 1);
        let x = u16::from_le_bytes(bytes(op, regs, mem)?);
        let mut v = u16x8::read(regs, w.a);
        v[w.b as usize % 8] = x;
        v.write(regs, op.a);
    };
    0x56 load_lane_u32 |op, rest, regs, mem| {
        let [w] = words!(rest, 1);
        let x = u32::from_le_bytes(bytes(op, regs, mem)?);
        let mut v = u32x4::read(regs, w.a);
        v[w.b as usize % 4] = x;
        v.write(regs, op.a);
    };
    0x57 load_lane_u64 |op, rest, regs, mem| {
        let [w] = words!(rest, 1);
        let x = u64::from_le_bytes(bytes(op, regs, mem)?);
        let mut v = u64x2::read(regs, w.a);
        v[w.b as usize % 2] = x;
        v.write(regs, op.a);
    };
    0x58 store_lane_u8 |op, rest, regs, mem| {
        let [w] = words!(rest, 1);
        put(op, regs, mem, &u8x16::read(regs, w.a)[w.b as usize % 16].to_le_bytes())?;
    };
    0x59 store_lane_u16 |op, rest, regs, mem| {
        let [w] = words!(rest, 1);
        put(op, regs, mem, &u16x8::read(regs, w.a)[w.b as usize % 8].to_le_bytes())?;
    };
    0x5A store_lane_u32 |op, rest, regs, mem| {
        let [w] = words!(rest, 1);
        put(op, regs, mem, &u32x4::read(regs, w.a)[w.b as usize % 4].to_le_bytes())?;
    };
    0x5B store_lane_u64 |op, rest, regs, mem| {
        let [w] = words!(rest, 1);
        put(op, regs, mem, &u64x2::read(regs, w.a)[w.b as usize % 2].to_le_bytes())?;
    };
    0x5C load32_zero |op, rest, regs, mem| (u32::from_le_bytes(bytes(op, regs, mem)?) as u128).write(regs, op.a);
    0x5D load64_zero |op, rest, regs, mem| (u64::from_le_bytes(bytes(op, regs, mem)?) as u128).write(regs, op.a);
}

pub(crate) fn handler(n: u16) -> Handler {
    HANDLERS[n as usize]
}
/// How many words of data follow an operation.
#[cfg(test)]
pub(crate) fn words(n: u16) -> usize {
    match n {
        0x0C | 0x0D => 2,
        0x54..=0x5B => 1,
        _ => 0,
    }
}
#[cfg(test)]
pub(crate) const ALL: std::ops::Range<u16> = 0..COUNT as u16;
/// The arguments and the result of an operation. `None`: there is no such operation, or it isn't one of numbers only.
pub(crate) fn shape(n: u32) -> Option<&'static Shape> {
    SHAPES.get(n as usize)?.as_ref()
}
