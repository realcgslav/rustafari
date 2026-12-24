//! `Number`, `Boolean`, `BigInt` i `Math`.

use super::*;
use crate::bigint::BigInt;
use crate::number as num;

pub(crate) fn init(vm: &mut Vm) {
    let g = vm.global();
    let pf = vm.method(g, &("parseFloat", 1, |vm, a| {
        let v = a.at(vm, 0);
        if v.is_int() {
            return Ok(v);
        }
        let s = vm.to_js(v)?;
        Ok(Value::num(num::parse_float(s.view())))
    }));
    let pi = vm.method(g, &("parseInt", 2, |vm, a| {
        let (v, r) = (a.at(vm, 0), a.at(vm, 1));
        if v.is_int() && r.is_undefined() {
            return Ok(v);
        }
        let s = vm.to_js(v)?;
        let r = vm.to_int32(r)?;
        Ok(Value::num(num::parse_int(s.view(), r)))
    }));

    let op = vm.intr(I::ObjectProto);
    let p = vm.heap.new_obj(op, Kind::Primitive(Value::ZERO));
    vm.set_intr(I::NumberProto, p);
    let c = vm.ctor(
        "Number",
        1,
        |vm, a| {
            let mut n = Value::ZERO;
            if !a.is_empty() {
                n = vm.to_numeric(a.at(vm, 0))?;
                if let Some(b) = n.as_big() {
                    n = Value::num(vm.heap.bigs[b].to_f64());
                }
            }
            wrap(vm, a, n, I::NumberProto)
        },
        p,
    );
    for (n, v) in [
        ("MAX_VALUE", f64::MAX),
        ("MIN_VALUE", 5e-324),
        ("NaN", f64::NAN),
        ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
        ("POSITIVE_INFINITY", f64::INFINITY),
        ("MAX_SAFE_INTEGER", 9007199254740991.0),
        ("MIN_SAFE_INTEGER", -9007199254740991.0),
        ("EPSILON", f64::EPSILON),
    ] {
        vm.constant_prop(c, n, Value::num(v));
    }
    vm.methods(
        c,
        &[
            ("isFinite", 1, |vm, a| Ok(a.at(vm, 0).as_num().is_some_and(|f| f.is_finite()).into())),
            ("isInteger", 1, |vm, a| Ok(a.at(vm, 0).as_num().is_some_and(is_integer).into())),
            ("isNaN", 1, |vm, a| Ok(a.at(vm, 0).as_num().is_some_and(|f| f.is_nan()).into())),
            ("isSafeInteger", 1, |vm, a| {
                Ok(a.at(vm, 0).as_num().is_some_and(|f| is_integer(f) && f.abs() <= 9007199254740991.0).into())
            }),
        ],
    );
    for (n, f) in [("parseFloat", pf), ("parseInt", pi)] {
        vm.define_value(c, n, f.into(), false);
    }
    vm.methods(
        p,
        &[
            ("toExponential", 1, |vm, a| {
                let f = this_num(vm, a, "toExponential")?;
                let v = a.at(vm, 0);
                let d = vm.to_integer(v)?;
                if !f.is_finite() {
                    return Ok(vm.string(num::to_js(f)));
                }
                if !(0.0..=100.0).contains(&d) {
                    return Err(vm.range_error("toExponential() argument must be between 0 and 100"));
                }
                Ok(vm.string(num::to_exponential(f, (!v.is_undefined()).then_some(d as usize))))
            }),
            ("toFixed", 1, |vm, a| {
                let f = this_num(vm, a, "toFixed")?;
                let d = vm.to_integer(a.at(vm, 0))?;
                if !(0.0..=100.0).contains(&d) {
                    return Err(vm.range_error("toFixed() digits argument must be between 0 and 100"));
                }
                Ok(vm.string(num::to_fixed(f, d as usize)))
            }),
            ("toPrecision", 1, |vm, a| {
                let f = this_num(vm, a, "toPrecision")?;
                let v = a.at(vm, 0);
                if v.is_undefined() {
                    return Ok(vm.string(num::to_js(f)));
                }
                let d = vm.to_integer(v)?;
                if !f.is_finite() {
                    return Ok(vm.string(num::to_js(f)));
                }
                if !(1.0..=100.0).contains(&d) {
                    return Err(vm.range_error("toPrecision() argument must be between 1 and 100"));
                }
                Ok(vm.string(num::to_precision(f, d as usize)))
            }),
            ("toString", 1, |vm, a| {
                let f = this_num(vm, a, "toString")?;
                let r = radix(vm, a.at(vm, 0))?;
                if r == 10 || !f.is_finite() {
                    return Ok(vm.to_str(Value::num(f))?.into());
                }
                Ok(vm.string(num::to_radix(f, r)))
            }),
            ("valueOf", 0, |vm, a| Ok(Value::num(this_num(vm, a, "valueOf")?))),
            ("toLocaleString", 0, |vm, a| {
                let f = this_num(vm, a, "toLocaleString")?;
                intl::format_number(vm, Value::num(f), a.at(vm, 0), a.at(vm, 1))
            }),
        ],
    );
    vm.quicken(p, &[("toString", |h, this, a| if a.is_empty() { Some(h.int_str(this.as_int()?).into()) } else { None })]);

    let p = vm.heap.new_obj(op, Kind::Primitive(Value::FALSE));
    vm.set_intr(I::BooleanProto, p);
    vm.ctor("Boolean", 1, |vm, a| {
        let b = Value::bool(vm.truthy(a.at(vm, 0)));
        wrap(vm, a, b, I::BooleanProto)
    }, p);
    vm.methods(
        p,
        &[
            ("toString", 0, |vm, a| {
                let b = this_bool(vm, a, "toString")?;
                Ok(vm.to_str(b)?.into())
            }),
            ("valueOf", 0, |vm, a| this_bool(vm, a, "valueOf")),
        ],
    );

    let p = vm.proto(I::BigIntProto, I::ObjectProto);
    let c = vm.ctor(
        "BigInt",
        1,
        |vm, a| {
            if a.is_new() {
                return Err(vm.type_error("BigInt is not a constructor"));
            }
            let v = vm.to_primitive(a.at(vm, 0), crate::ops::Hint::Number)?;
            if let Some(f) = v.as_num() {
                if !is_integer(f) {
                    let t = vm.brief(v);
                    return Err(vm.range_error(&format!(
                        "The number {t} cannot be converted to a BigInt because it is not an integer"
                    )));
                }
                return Ok(vm.heap.new_big(BigInt::from_f64(f)));
            }
            let b = vm.to_big(v)?;
            Ok(vm.heap.new_big(b))
        },
        p,
    );
    vm.methods(
        c,
        &[
            ("asUintN", 2, |vm, a| as_n(vm, a, false)),
            ("asIntN", 2, |vm, a| as_n(vm, a, true)),
        ],
    );
    vm.methods(
        p,
        &[
            ("toLocaleString", 0, |vm, a| {
                let b = this_big(vm, a, "toLocaleString")?;
                intl::format_number(vm, b, a.at(vm, 0), a.at(vm, 1))
            }),
            ("toString", 0, |vm, a| {
                let b = this_big(vm, a, "toString")?;
                let r = radix(vm, a.at(vm, 0))?;
                let s = b.as_big().map(|b| vm.heap.bigs[b].to_string_radix(r)).unwrap_or_default();
                Ok(vm.string(s))
            }),
            ("valueOf", 0, |vm, a| this_big(vm, a, "valueOf")),
        ],
    );
    vm.tag(p, "BigInt");
    math(vm);
}

fn is_integer(f: f64) -> bool {
    f.is_finite() && f == f.trunc()
}
fn wrap(vm: &mut Vm, a: Args, v: Value, proto: I) -> JsResult {
    if !a.is_new() {
        return Ok(v);
    }
    let p = vm.proto_from_ctor(a.new_target, proto)?;
    Ok(vm.heap.new_obj(p, Kind::Primitive(v)).into())
}
/// Wartość prosta w `this`, także opakowana w obiekt.
fn this_prim(vm: &mut Vm, a: Args, ok: fn(Value) -> bool, class: &str, name: &str) -> JsResult {
    if ok(a.this) {
        return Ok(a.this);
    }
    match a.this.as_obj().map(|o| &vm.heap.objs[o.0].kind) {
        Some(Kind::Primitive(v)) if ok(*v) => Ok(*v),
        _ => Err(vm.type_error(&format!("{class}.prototype.{name} requires that 'this' be a {class}"))),
    }
}
fn this_num(vm: &mut Vm, a: Args, name: &str) -> JsResult<f64> {
    Ok(this_prim(vm, a, Value::is_number, "Number", name)?.as_num().unwrap_or(f64::NAN))
}
fn this_bool(vm: &mut Vm, a: Args, name: &str) -> JsResult {
    this_prim(vm, a, Value::is_bool, "Boolean", name)
}
fn this_big(vm: &mut Vm, a: Args, name: &str) -> JsResult {
    this_prim(vm, a, Value::is_bigint, "BigInt", name)
}
fn radix(vm: &mut Vm, v: Value) -> JsResult<u32> {
    let r = if v.is_undefined() { 10.0 } else { vm.to_integer(v)? };
    if !(2.0..=36.0).contains(&r) {
        return Err(vm.range_error("toString() radix must be between 2 and 36"));
    }
    Ok(r as u32)
}
fn as_n(vm: &mut Vm, a: Args, signed: bool) -> JsResult {
    let bits = vm.to_index(a.at(vm, 0))?;
    let b = vm.to_big(a.at(vm, 1))?;
    vm.big_result(b.wrap(bits as u64, signed))
}

// ----- Math -----

macro_rules! unary {
    ($vm:expr, $m:expr, $($name:literal $f:expr),* $(,)?) => {
        $vm.methods($m, &[$(($name, 1, |vm: &mut Vm, a: Args| {
            let f: fn(f64) -> f64 = $f;
            let x = vm.to_number(a.at(vm, 0))?;
            Ok(Value::num(f(x)))
        })),*]);
        $vm.quicken($m, &[$(($name, |_, _, a| {
            let f: fn(f64) -> f64 = $f;
            Some(Value::num(f(a.first()?.as_num()?)))
        })),*]);
    };
}

fn math(vm: &mut Vm) {
    use std::f64::consts as k;
    let m = vm.namespace_obj("Math");
    for (n, v) in [
        ("E", k::E),
        ("LN10", k::LN_10),
        ("LN2", k::LN_2),
        ("LOG10E", k::LOG10_E),
        ("LOG2E", k::LOG2_E),
        ("PI", k::PI),
        ("SQRT1_2", k::FRAC_1_SQRT_2),
        ("SQRT2", k::SQRT_2),
    ] {
        vm.constant_prop(m, n, Value::num(v));
    }
    unary!(
        vm, m,
            "abs" f64::abs, "acos" f64::acos, "acosh" f64::acosh, "asin" f64::asin, "asinh" asinh, "atan" f64::atan,
            "atanh" f64::atanh, "cbrt" f64::cbrt, "ceil" f64::ceil, "cos" f64::cos, "cosh" f64::cosh, "exp" f64::exp,
            "expm1" f64::exp_m1, "floor" f64::floor, "fround" |x| x as f32 as f64, "log" f64::ln,
            "log1p" f64::ln_1p, "log10" f64::log10, "log2" f64::log2, "sin" f64::sin, "sinh" f64::sinh,
            "sqrt" f64::sqrt, "tan" f64::tan, "tanh" f64::tanh, "trunc" f64::trunc, "round" round,
            "sign" |x| if x == 0.0 || x.is_nan() { x } else { x.signum() },
            "f16round" |x| typed::f16_to_f64(typed::f64_to_f16(x)),
    );
    vm.methods(
        m,
        &[
            ("atan2", 2, |vm, a| {
                let y = vm.to_number(a.at(vm, 0))?;
                let x = vm.to_number(a.at(vm, 1))?;
                Ok(Value::num(y.atan2(x)))
            }),
            ("clz32", 1, |vm, a| Ok(Value::int((vm.to_int32(a.at(vm, 0))? as u32).leading_zeros() as i32))),
            ("hypot", 2, |vm, a| {
                let mut v = Vec::with_capacity(a.len());
                for i in 0..a.len() {
                    v.push(vm.to_number(a.at(vm, i))?.abs());
                }
                if v.iter().any(|x| x.is_infinite()) {
                    return Ok(Value::num(f64::INFINITY));
                }
                let max = v.iter().fold(0.0, |m: f64, &x| if x.is_nan() || m.is_nan() { f64::NAN } else { m.max(x) });
                if max == 0.0 || max.is_nan() {
                    return Ok(Value::num(max));
                }
                // Skalowanie chroni przed przepełnieniem, a poprawka przed utratą cyfr.
                let (mut s, mut c) = (0.0, 0.0);
                for x in v {
                    let y = (x / max) * (x / max) - c;
                    let t: f64 = s + y;
                    c = (t - s) - y;
                    s = t;
                }
                Ok(Value::num(s.sqrt() * max))
            }),
            ("imul", 2, |vm, a| {
                let x = vm.to_int32(a.at(vm, 0))?;
                let y = vm.to_int32(a.at(vm, 1))?;
                Ok(Value::int(x.wrapping_mul(y)))
            }),
            ("max", 2, |vm, a| extreme(vm, a, true)),
            ("min", 2, |vm, a| extreme(vm, a, false)),
            ("pow", 2, |vm, a| {
                let x = vm.to_number(a.at(vm, 0))?;
                let y = vm.to_number(a.at(vm, 1))?;
                Ok(Value::num(crate::ops::pow(x, y)))
            }),
            ("random", 0, |vm, _| {
                // xorshift64*: szybki, a do losowania w grafice wystarczy.
                let mut x = vm.rng;
                x ^= x >> 12;
                x ^= x << 25;
                x ^= x >> 27;
                vm.rng = x;
                let r = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
                Ok(Value::num((r >> 11) as f64 / (1u64 << 53) as f64))
            }),
            ("sumPrecise", 1, sum_precise),
        ],
    );
    vm.quicken(m, &[("max", |_, _, a| quick_extreme(a, true)), ("min", |_, _, a| quick_extreme(a, false))]);
}
fn asinh(x: f64) -> f64 {
    if x == 0.0 || !x.is_finite() { x } else { x.asinh() }
}
fn round(x: f64) -> f64 {
    // Połówki idą w stronę plus nieskończoności, a wynik zachowuje znak zera.
    if !x.is_finite() || x == 0.0 || x.abs() >= 4503599627370496.0 {
        return x;
    }
    let f = x.floor();
    let r = if x - f >= 0.5 { f + 1.0 } else { f };
    if r == 0.0 && x < 0.0 { -0.0 } else { r }
}
fn quick_extreme(a: &[Value], max: bool) -> Option<Value> {
    let &[x, y] = a else { return None };
    if let Some((x, y)) = x.ints(y) {
        return Some(Value::int(if max { x.max(y) } else { x.min(y) }));
    }
    let (x, y) = x.nums(y)?;
    // Equal ones may be zeros of different signs.
    if x < y {
        Some(Value::num(if max { y } else { x }))
    } else if x > y {
        Some(Value::num(if max { x } else { y }))
    } else {
        None
    }
}
fn extreme(vm: &mut Vm, a: Args, max: bool) -> JsResult {
    let mut r = if max { f64::NEG_INFINITY } else { f64::INFINITY };
    for i in 0..a.len() {
        let x = vm.to_number(a.at(vm, i))?;
        let better = if max { x > r } else { x < r };
        let signed_zero = x == 0.0 && r == 0.0 && x.is_sign_negative() != max;
        if x.is_nan() || better && !r.is_nan() || signed_zero {
            r = x;
        }
    }
    Ok(Value::num(r))
}
/// Dokładna suma: liczby są wielokrotnościami 2^-1074, więc dodajemy je jako
/// BigInt i zaokrąglamy tylko raz.
fn sum_precise(vm: &mut Vm, a: Args) -> JsResult {
    let mut sum = BigInt::zero();
    let (mut pos, mut neg, mut nan, mut plus) = (false, false, false, false);
    let src = a.at(vm, 0);
    if src.is_nullish() {
        let t = vm.brief(src);
        return Err(vm.type_error(&format!("{t} is not iterable")));
    }
    vm.for_each(src, |vm, v| {
        let Some(f) = v.as_num() else {
            let t = vm.brief(v);
            return Err(vm.type_error(&format!("{t} is not a number")));
        };
        if !f.is_finite() {
            nan |= f.is_nan();
            pos |= f == f64::INFINITY;
            neg |= f == f64::NEG_INFINITY;
            return Ok(());
        }
        plus |= f != 0.0 || f.is_sign_positive();
        if f != 0.0 {
            let bits = f.to_bits();
            let e = (bits >> 52 & 0x7FF) as i64;
            let m = (bits & ((1 << 52) - 1)) as i64 | if e > 0 { 1 << 52 } else { 0 };
            let m = BigInt::from_i64(if f < 0.0 { -m } else { m });
            let x = m.shl(&BigInt::from_i64((e - 1).max(0))).and_then(|x| sum.add(&x));
            if let Ok(x) = x {
                sum = x;
            }
        }
        Ok(())
    })?;
    if nan || pos && neg {
        return Ok(Value::num(f64::NAN));
    }
    if pos || neg {
        return Ok(Value::num(if pos { f64::INFINITY } else { f64::NEG_INFINITY }));
    }
    if sum.is_zero() {
        return Ok(Value::num(if plus { 0.0 } else { -0.0 }));
    }
    let neg = sum.is_neg();
    let abs = if neg { sum.negate() } else { sum };
    let bits = abs.bits() as i64;
    const TINY: f64 = 5e-324;
    if bits <= 53 {
        let r = abs.to_f64() * TINY;
        return Ok(Value::num(if neg { -r } else { r }));
    }
    // 64 najstarsze bity z bitem „coś jeszcze było niżej”.
    let shift = (bits - 64).max(0);
    let top = abs.shl(&BigInt::from_i64(-shift)).unwrap_or_else(|_| BigInt::zero());
    let exact = top.shl(&BigInt::from_i64(shift)).is_ok_and(|b| b.cmp(&abs).is_eq());
    let m = top.to_u64_wrap() | !exact as u64;
    let mut r = m as f64;
    let mut e = shift - 1074;
    while e > 1000 {
        r *= 2f64.powi(1000);
        e -= 1000;
    }
    r = if e < -1000 { r * 2f64.powi(-1000) * 2f64.powi((e + 1000) as i32) } else { r * 2f64.powi(e as i32) };
    Ok(Value::num(if neg { -r } else { r }))
}
