//! Funkcje i stałe obiektu globalnego.

use super::*;
use crate::code::ErrKind;
use crate::string::{JsStr, StrBuf, push_code_point};

pub(crate) fn init(vm: &mut Vm) {
    let g = vm.global();
    vm.constant_prop(g, "undefined", Value::UNDEFINED);
    vm.constant_prop(g, "NaN", Value::num(f64::NAN));
    vm.constant_prop(g, "Infinity", Value::num(f64::INFINITY));
    let eval = vm.method(g, &("eval", 1, |vm, a| vm.indirect_eval(a.at(vm, 0))));
    vm.set_intr(I::Eval, eval);
    vm.methods(
        g,
        &[
            ("isNaN", 1, |vm, a| Ok(vm.to_number(a.at(vm, 0))?.is_nan().into())),
            ("isFinite", 1, |vm, a| Ok(vm.to_number(a.at(vm, 0))?.is_finite().into())),
            ("decodeURI", 1, |vm, a| decode(vm, a, b";/?:@&=+$,#")),
            ("decodeURIComponent", 1, |vm, a| decode(vm, a, b"")),
            ("encodeURI", 1, |vm, a| encode(vm, a, b";/?:@&=+$,#-_.!~*'()")),
            ("encodeURIComponent", 1, |vm, a| encode(vm, a, b"-_.!~*'()")),
            ("escape", 1, escape),
            ("unescape", 1, unescape),
        ],
    );
}

const HEX: &[u8] = b"0123456789ABCDEF";

fn encode(vm: &mut Vm, a: Args, keep: &[u8]) -> JsResult {
    let s = vm.to_js(a.at(vm, 0))?;
    let v = s.view();
    let mut out = Vec::with_capacity(v.len());
    for c in v.code_points() {
        if c < 128 && ((c as u8).is_ascii_alphanumeric() || keep.contains(&(c as u8))) {
            out.push(c as u8);
            continue;
        }
        let Some(ch) = char::from_u32(c) else { return Err(vm.error(ErrKind::Uri, "URI malformed")) };
        for b in ch.encode_utf8(&mut [0; 4]).bytes() {
            out.extend([b'%', HEX[(b >> 4) as usize], HEX[(b & 15) as usize]]);
        }
    }
    Ok(vm.string(JsStr::latin1(&out)))
}

fn hex(v: crate::string::View, i: usize, n: usize) -> Option<u32> {
    if i + n > v.len() {
        return None;
    }
    (i..i + n).try_fold(0, |r, k| Some(r * 16 + char::from_u32(v.at(k) as u32)?.to_digit(16)?))
}

fn decode(vm: &mut Vm, a: Args, reserved: &[u8]) -> JsResult {
    let s = vm.to_js(a.at(vm, 0))?;
    let v = s.view();
    let mut out = StrBuf::new();
    let mut i = 0;
    while i < v.len() {
        if v.at(i) != b'%' as u16 {
            out.push(v.at(i));
            i += 1;
            continue;
        }
        let start = i;
        let mut buf = [0u8; 4];
        let mut n = 0;
        let mut len = 1;
        while n < len {
            let byte = if i < v.len() && v.at(i) == b'%' as u16 { hex(v, i + 1, 2) } else { None };
            let Some(b) = byte else { return Err(vm.error(ErrKind::Uri, "URI malformed")) };
            if n == 0 {
                len = match b {
                    0..0x80 => 1,
                    0xC2..0xE0 => 2,
                    0xE0..0xF0 => 3,
                    0xF0..0xF5 => 4,
                    _ => return Err(vm.error(ErrKind::Uri, "URI malformed")),
                };
            }
            buf[n] = b as u8;
            n += 1;
            i += 3;
        }
        let Some(c) = std::str::from_utf8(&buf[..len]).ok().and_then(|s| s.chars().next()) else {
            return Err(vm.error(ErrKind::Uri, "URI malformed"));
        };
        if len == 1 && reserved.contains(&(c as u8)) {
            out.push_view(v.slice(start, i));
        } else {
            out.push_cp(c as u32);
        }
    }
    Ok(vm.string(out.finish()))
}

fn escape(vm: &mut Vm, a: Args) -> JsResult {
    let s = vm.to_js(a.at(vm, 0))?;
    let mut out = String::new();
    for c in s.view().iter() {
        match c {
            c if c < 128 && ((c as u8).is_ascii_alphanumeric() || b"@*_+-./".contains(&(c as u8))) => {
                out.push(c as u8 as char)
            }
            c if c < 256 => out += &format!("%{c:02X}"),
            c => out += &format!("%u{c:04X}"),
        }
    }
    Ok(vm.string(out))
}
fn unescape(vm: &mut Vm, a: Args) -> JsResult {
    let s = vm.to_js(a.at(vm, 0))?;
    let v = s.view();
    let mut out = Vec::new();
    let mut i = 0;
    while i < v.len() {
        if v.at(i) == b'%' as u16 {
            if i + 1 < v.len()
                && v.at(i + 1) == b'u' as u16
                && let Some(c) = hex(v, i + 2, 4)
            {
                out.push(c as u16);
                i += 6;
                continue;
            }
            if let Some(c) = hex(v, i + 1, 2) {
                push_code_point(&mut out, c);
                i += 3;
                continue;
            }
        }
        out.push(v.at(i));
        i += 1;
    }
    Ok(vm.string(JsStr::wide(&out)))
}
