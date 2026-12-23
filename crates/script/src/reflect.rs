//! Właściwości, które odbijają atrybuty HTML. Zapis: `właściwość[:atrybut][=rodzaj[:domyślna]]`.
//!
//! Rodzaje: brak (napis), `b` (obecność), `i` (liczba), `n` (liczba nieujemna), `u` (adres), `o` (napis albo null),
//! `e:a,b` (jedna z nazw, inaczej pusty napis).

use crate::{
    mutate,
    world::{R, this_element, world},
};
use rf_js::{Args, ObjId, Value, Vm};

pub(crate) fn define(vm: &mut Vm, proto: ObjId, list: &str) {
    for item in list.split_ascii_whitespace() {
        let (names, kind) = item.split_once('=').unwrap_or((item, "s"));
        let (prop, attr) = names.split_once(':').unwrap_or((names, names));
        let (kind, extra) = kind.split_once(':').unwrap_or((kind, ""));
        let data = [vm.string(attr.to_ascii_lowercase()), Value::int(kind.as_bytes()[0] as i32), vm.string(extra)];
        vm.add_accessor_with(proto, prop, get, Some(set), &data);
    }
}

/// Liczba całkowita według reguł HTML: początkowe białe znaki i śmieci po cyfrach są dozwolone.
pub(crate) fn integer(s: &str) -> Option<i64> {
    let s = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0C']);
    let (neg, s) = s.strip_prefix('-').map_or((false, s.strip_prefix('+').unwrap_or(s)), |r| (true, r));
    let end = s.bytes().position(|b| !b.is_ascii_digit()).unwrap_or(s.len());
    let v: i64 = s[..end].parse().ok()?;
    Some(if neg { -v } else { v }).filter(|v| (-2147483648..=2147483647).contains(v))
}

fn get(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let (attr, kind, extra) = parts(vm, &a)?;
    let w = world(vm);
    let v = w.doc(|d| d.attr(n, &attr).map(str::to_owned));
    let default = || integer(&extra).unwrap_or(0);
    Ok(match kind {
        b'b' => v.is_some().into(),
        b'i' => (v.and_then(|v| integer(&v)).unwrap_or_else(default) as f64).into(),
        b'n' => (v.and_then(|v| integer(&v)).filter(|v| *v >= 0).unwrap_or_else(default) as f64).into(),
        b'o' => match v {
            Some(v) => vm.string(v),
            None => Value::NULL,
        },
        b'u' => {
            let Some(v) = v else { return Ok(vm.string("")) };
            let full = w.host.borrow().base().join(v.trim()).map(|u| u.to_string());
            vm.string(full.unwrap_or(v))
        }
        b'e' => {
            let v = v.map(|v| v.to_ascii_lowercase()).filter(|v| extra.split(',').any(|e| e == v));
            vm.string(v.unwrap_or_default())
        }
        _ => vm.string(v.unwrap_or_default()),
    })
}

fn set(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let (attr, kind, _) = parts(vm, &a)?;
    let v = a.at(vm, 0);
    let text = match kind {
        b'b' if !vm.truthy(v) => None,
        b'b' => Some(String::new()),
        b'o' if v.is_null() || v.is_undefined() => None,
        b'i' => Some(vm.to_int32(v)?.to_string()),
        b'n' => Some((vm.to_int32(v)? as u32).to_string()),
        _ => Some(vm.to_text(v)?),
    };
    mutate::set_attr(vm, n, &attr, text.as_deref())?;
    Ok(Value::UNDEFINED)
}

fn parts(vm: &mut Vm, a: &Args) -> R<(String, u8, String)> {
    let (attr, kind, extra) = (vm.captured(a.callee, 0), vm.captured(a.callee, 1), vm.captured(a.callee, 2));
    Ok((vm.to_text(attr)?, kind.as_int().unwrap_or(0) as u8, vm.to_text(extra)?))
}
