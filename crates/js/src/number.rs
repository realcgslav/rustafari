//! Turning numbers into text and back by the rules of ECMAScript.

use crate::string::{JsStr, View, trim};

/// The digits of the shortest form and the exponent `n` (value = 0.digits * 10^n).
fn digits(f: f64) -> (Vec<u8>, i32) {
    split_exp(&format!("{:e}", f.abs()))
}
fn split_exp(s: &str) -> (Vec<u8>, i32) {
    let (m, e) = s.split_once('e').unwrap_or((s, "0"));
    (m.bytes().filter(|&c| c != b'.').collect(), e.parse::<i32>().unwrap_or(0) + 1)
}

/// Powers of ten that floating point holds exactly.
pub const POW10: [f64; 16] = [1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15];

/// The text of a number, written into `buf`.
pub fn text(f: f64, buf: &mut [u8; 32]) -> &[u8] {
    let a = f.abs();
    if a < 1e15 && a as u64 as f64 == a {
        return whole(a as u64, 0, f < 0.0, buf);
    }
    if !(1e-6..1e21).contains(&a) {
        let s = far_to_string(f);
        buf[..s.len()].copy_from_slice(s.as_bytes());
        return &buf[..s.len()];
    }
    // Only one decimal of up to 15 digits leads to a given number, so when a short one does, it is the shortest.
    for places in 1..=6 {
        let r = (a * POW10[places]).round();
        if r >= 1e15 {
            break;
        }
        if r / POW10[places] == a {
            return whole(r as u64, places, f < 0.0, buf);
        }
    }
    use std::io::Write;
    let mut rest = &mut buf[..];
    let _ = write!(rest, "{f}");
    let n = 32 - rest.len();
    &buf[..n]
}
/// `n` with a point before the last `places` digits.
fn whole(mut n: u64, places: usize, neg: bool, buf: &mut [u8; 32]) -> &[u8] {
    let (mut at, mut left) = (32, places);
    loop {
        at -= 1;
        buf[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if left > 0 {
            left -= 1;
            if left == 0 {
                at -= 1;
                buf[at] = b'.';
                if n == 0 {
                    at -= 1;
                    buf[at] = b'0';
                }
            }
        }
        if n == 0 && left == 0 {
            break;
        }
    }
    if neg {
        at -= 1;
        buf[at] = b'-';
    }
    &buf[at..]
}
pub fn to_string(f: f64) -> String {
    text(f, &mut [0; 32]).iter().map(|&c| c as char).collect()
}
/// Numbers outside of the range written without an exponent.
fn far_to_string(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let (d, n) = digits(f);
    let d = String::from_utf8(d).unwrap_or_default();
    format!("{}{}", if f < 0.0 { "-" } else { "" }, with_exp(&d, n - 1))
}
fn with_exp(d: &str, e: i32) -> String {
    let frac = if d.len() > 1 { format!(".{}", &d[1..]) } else { String::new() };
    format!("{}{frac}e{}{}", &d[..1], if e < 0 { '-' } else { '+' }, e.abs())
}

/// Whether the form with `prec` digits after the point is exact and lies halfway between two neighbouring numbers one
/// digit shorter. Rust then rounds to the even one, and ECMAScript up.
fn round_half_up(s: String) -> String {
    let mut b: Vec<u8> = s.into_bytes();
    b.pop();
    let mut i = b.len();
    loop {
        if i == 0 {
            b.insert(0, b'1');
            break;
        }
        i -= 1;
        match b[i] {
            b'9' => b[i] = b'0',
            b'.' => {}
            _ => {
                b[i] += 1;
                break;
            }
        }
    }
    if b.last() == Some(&b'.') {
        b.pop();
    }
    String::from_utf8(b).unwrap_or_default()
}

pub fn to_fixed(f: f64, prec: usize) -> String {
    if f.abs() >= 1e21 || f.is_nan() {
        return to_string(f);
    }
    let a = f.abs();
    let longer = format!("{a:.*}", prec + 1);
    // A binary fraction of k bits has exactly k digits after the point.
    let exact = (a * 2f64.powi(prec as i32 + 1)).fract() == 0.0;
    let r = if exact && longer.ends_with('5') { round_half_up(longer) } else { format!("{a:.prec$}") };
    // The sign stays also when the result is zero: (-0.1).toFixed(0) is "-0".
    if f < 0.0 { format!("-{r}") } else { r }
}
/// `prec` significant digits as a sequence of digits and an exponent.
fn significant(a: f64, prec: usize) -> (Vec<u8>, i32) {
    if a == 0.0 {
        return (vec![b'0'; prec], 1);
    }
    let long = format!("{a:.*e}", prec);
    let (m, e) = long.split_once('e').unwrap_or((&long, "0"));
    let exact = m.ends_with('5') && long.parse() == Ok(a) && {
        // We check the exactness on the full expansion.
        let full = format!("{a:.800e}");
        full.split_once('e').is_some_and(|(x, _)| x[m.len()..].bytes().all(|c| c == b'0'))
    };
    if exact {
        let r = round_half_up(m.to_string());
        let e: i32 = e.parse().unwrap_or(0);
        let (d, extra) = match r.split_once('.') {
            Some((i, _)) => (r.bytes().filter(|&c| c != b'.').collect::<Vec<_>>(), i.len() as i32 - 1),
            None => (r.bytes().collect(), r.len() as i32 - 1),
        };
        return (d[..prec].to_vec(), e + 1 + extra);
    }
    split_exp(&format!("{a:.*e}", prec - 1))
}
pub fn to_exponential(f: f64, prec: Option<usize>) -> String {
    let sign = if f < 0.0 { "-" } else { "" };
    let (d, n) = match prec {
        Some(p) => significant(f.abs(), p + 1),
        None if f == 0.0 => (vec![b'0'], 1),
        None => digits(f),
    };
    format!("{sign}{}", with_exp(&String::from_utf8(d).unwrap_or_default(), n - 1))
}
pub fn to_precision(f: f64, p: usize) -> String {
    let sign = if f < 0.0 { "-" } else { "" };
    let (d, n) = significant(f.abs(), p);
    let d = String::from_utf8(d).unwrap_or_default();
    let e = n - 1;
    if e < -6 || e >= p as i32 {
        return format!("{sign}{}", with_exp(&d, e));
    }
    if n == p as i32 {
        return format!("{sign}{d}");
    }
    if e >= 0 {
        return format!("{sign}{}.{}", &d[..n as usize], &d[n as usize..]);
    }
    format!("{sign}0.{}{d}", "0".repeat(-n as usize))
}

pub fn to_radix(f: f64, radix: u32) -> String {
    let digit = |d: u32| std::char::from_digit(d, radix).unwrap_or('0');
    let mut out = String::new();
    let a = f.abs();
    let mut int = a.trunc();
    let mut frac = a - int;
    let mut ip = Vec::new();
    // Above 2^53 the lower digits are zeros of the binary expansion anyway.
    while int >= 1.0 {
        let r = int % radix as f64;
        ip.push(digit(r as u32));
        int = ((int - r) / radix as f64).trunc();
    }
    if ip.is_empty() {
        ip.push('0');
    }
    if frac > 0.0 {
        // The least number of digits that still point at this number alone.
        let mut delta = 0.5 * (f64::from_bits(a.to_bits() + 1) - a);
        delta = delta.max(f64::MIN_POSITIVE * f64::EPSILON);
        let mut fr = Vec::new();
        loop {
            frac *= radix as f64;
            delta *= radix as f64;
            let d = frac as u32;
            fr.push(d);
            frac -= d as f64;
            if (frac > 0.5 || (frac == 0.5 && d & 1 == 1))
                && frac + delta > 1.0 {
                    // Rounding up with a carry.
                    loop {
                        match fr.pop() {
                            Some(d) if d + 1 < radix => {
                                fr.push(d + 1);
                                break;
                            }
                            Some(_) => {}
                            None => {
                                let mut i = 0;
                                loop {
                                    let Some(c) = ip.get_mut(i) else {
                                        ip.push('1');
                                        break;
                                    };
                                    let v = c.to_digit(radix).unwrap_or(0) + 1;
                                    if v < radix {
                                        *c = digit(v);
                                        break;
                                    }
                                    *c = '0';
                                    i += 1;
                                }
                                break;
                            }
                        }
                    }
                    break;
                }
            if frac < delta {
                break;
            }
        }
        if !fr.is_empty() {
            out.push('.');
            out.extend(fr.into_iter().map(digit));
        }
    }
    let int: String = ip.into_iter().rev().collect();
    format!("{}{int}{out}", if f < 0.0 { "-" } else { "" })
}

/// Digits in a base that is a power of two give a correctly rounded result.
pub fn parse_radix(d: &[u8], radix: u32) -> f64 {
    if radix == 10 {
        return parse_decimal(d);
    }
    let val = |c: u8| (c as char).to_digit(radix).unwrap_or(0);
    if d.len() <= 10 {
        return d.iter().fold(0u64, |a, &c| a * radix as u64 + val(c) as u64) as f64;
    }
    if radix.is_power_of_two()
        && let Some(b) = crate::bigint::BigInt::parse(d, radix)
    {
        return b.to_f64();
    }
    d.iter().fold(0.0, |a, &c| a * radix as f64 + val(c) as f64)
}
pub fn parse_decimal(d: &[u8]) -> f64 {
    std::str::from_utf8(d).ok().and_then(|s| s.parse().ok()).unwrap_or(f64::NAN)
}

/// The length of the longest beginning that is a decimal literal.
fn decimal_prefix(b: &[u8]) -> usize {
    let digits = |i: usize| b[i.min(b.len())..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut i = matches!(b.first(), Some(b'+' | b'-')) as usize;
    if b[i..].starts_with(b"Infinity") {
        return i + 8;
    }
    let int = digits(i);
    i += int;
    let mut frac = 0;
    if b.get(i) == Some(&b'.') {
        frac = digits(i + 1);
        if int + frac > 0 {
            i += 1 + frac;
        }
    }
    if int + frac == 0 {
        return 0;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let s = matches!(b.get(i + 1), Some(b'+' | b'-')) as usize;
        let e = digits(i + 1 + s);
        if e > 0 {
            i += 1 + s + e;
        }
    }
    i
}
fn ascii(v: View) -> Vec<u8> {
    v.iter().map(|c| if c < 128 { c as u8 } else { 0xFF }).collect()
}

/// `Number("...")`.
pub fn from_str(s: View) -> f64 {
    let (a, b) = trim(s, true, true);
    let s = s.slice(a, b);
    if s.is_empty() {
        return 0.0;
    }
    if let View::L(b) = s
        && b.len() < 10
        && b.iter().all(u8::is_ascii_digit)
    {
        return b.iter().fold(0, |a, &c| a * 10 + (c - b'0') as u32) as f64;
    }
    let t = ascii(s);
    let radix = match (t[0], t.get(1).map(|c| c | 32)) {
        (b'0', Some(b'x')) => 16,
        (b'0', Some(b'o')) => 8,
        (b'0', Some(b'b')) => 2,
        _ => 10,
    };
    if radix != 10 {
        let d = &t[2..];
        if d.is_empty() || !d.iter().all(|&c| (c as char).is_digit(radix)) {
            return f64::NAN;
        }
        return parse_radix(d, radix);
    }
    if decimal_prefix(&t) != t.len() {
        return f64::NAN;
    }
    parse_decimal(&t)
}
pub fn parse_float(s: View) -> f64 {
    let (a, b) = trim(s, true, false);
    let t = ascii(s.slice(a, b));
    match decimal_prefix(&t) {
        0 => f64::NAN,
        n => parse_decimal(&t[..n]),
    }
}
pub fn parse_int(s: View, radix: i32) -> f64 {
    // Most often: a few digits, perhaps with a unit behind them.
    if let (View::L(t), 0 | 10) = (s, radix) {
        let n = t.iter().take_while(|c| c.is_ascii_digit()).count();
        if (1..=15).contains(&n) && !(n == 1 && radix == 0 && matches!(t.get(1), Some(b'x' | b'X'))) {
            return t[..n].iter().fold(0, |v, c| v * 10 + (c - b'0') as u64) as f64;
        }
    }
    let (a, b) = trim(s, true, false);
    let t = ascii(s.slice(a, b));
    let mut t = &t[..];
    let neg = t.first() == Some(&b'-');
    if matches!(t.first(), Some(b'+' | b'-')) {
        t = &t[1..];
    }
    let mut radix = radix;
    if radix != 0 && !(2..=36).contains(&radix) {
        return f64::NAN;
    }
    if (radix == 0 || radix == 16) && t.len() >= 2 && t[0] == b'0' && t[1] | 32 == b'x' {
        t = &t[2..];
        radix = 16;
    }
    if radix == 0 {
        radix = 10;
    }
    let n = t.iter().take_while(|&&c| (c as char).is_digit(radix as u32)).count();
    if n == 0 {
        return f64::NAN;
    }
    let r = parse_radix(&t[..n], radix as u32);
    if neg { -r } else { r }
}

pub fn to_js(f: f64) -> JsStr {
    JsStr::latin1(text(f, &mut [0; 32]))
}

/// `ToInt32` for any number.
#[inline]
pub fn to_int32(f: f64) -> i32 {
    let i = f as i32;
    if i as f64 == f {
        return i;
    }
    if !f.is_finite() {
        return 0;
    }
    if f.abs() < 9e18 {
        return f as i64 as i32;
    }
    (f.trunc() % 4294967296.0) as i64 as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zapis_liczb() {
        for (f, s) in [
            (0.1, "0.1"),
            (1e21, "1e+21"),
            (123456789012345680000.0, "123456789012345680000"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (-0.0, "0"),
            (5e-324, "5e-324"),
        ] {
            assert_eq!(to_string(f), s);
        }
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(1.005, 2), "1.00");
        assert_eq!(to_fixed(0.5, 0), "1");
        assert_eq!(to_fixed(9.995, 2), "9.99");
        assert_eq!(to_precision(123.456, 4), "123.5");
        assert_eq!(to_precision(0.00001, 1), "0.00001");
        assert_eq!(to_precision(25.0, 1), "3e+1");
        assert_eq!(to_exponential(12345.0, Some(2)), "1.23e+4");
        assert_eq!(to_exponential(9.5, Some(0)), "1e+1");
        assert_eq!(to_radix(255.0, 16), "ff");
        assert_eq!(to_radix(0.5, 2), "0.1");
        assert_eq!(to_radix(-0.1, 3), "-0.0022002200220022002200220022002201");
        assert_eq!(from_str(View::L(b" 0x1F ")), 31.0);
        assert!(from_str(View::L(b"1_0")).is_nan());
        assert_eq!(parse_int(View::L(b"  -42px"), 0), -42.0);
        assert_eq!(parse_float(View::L(b"3.14.15")), 3.14);
        assert_eq!(to_int32(4294967295.0), -1);
        assert_eq!(to_int32(-1e20), -1661992960);
    }
}
