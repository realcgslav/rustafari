//! Właściwości, które odbijają atrybuty HTML. Zapis: `właściwość[:atrybut][=rodzaj[:domyślna]]`.
//!
//! Rodzaje: brak (napis), `z` (napis, null daje pusty), `o` (napis albo null), `u` (adres), `b` (obecność),
//! `i` (liczba), `n` (liczba nieujemna), `f` (liczba dodatnia), `m` (jak `n`, ale zapis ujemnej to błąd),
//! `p` (jak `f`, ale zapis zera to błąd), `U` (jak `u`, a bez wartości adres strony),
//! `c:domyślna,min,max` (liczba przycięta do zakresu), `e:a,b` (jedna z nazw) i `x:a,b` (jedna z nazw albo null).
//! W liście nazw `^a` to wartość bez atrybutu, `!a` przy nieznanej nazwie, `*a` przy pustym atrybucie; bez nich pusty napis.
//! Własności `aria…` to zawsze `o` z atrybutem `aria-…`.

use crate::{
    mutate,
    world::{R, dom_err, this_element, world},
};
use rf_js::{Args, ObjId, Value, Vm};

pub(crate) fn define(vm: &mut Vm, proto: ObjId, list: &str) {
    for item in list.split_ascii_whitespace() {
        let (names, kind) = item.split_once('=').unwrap_or((item, "s"));
        let (prop, attr) = names.split_once(':').unwrap_or((names, names));
        let (mut kind, extra) = kind.split_once(':').unwrap_or((kind, ""));
        let mut attr = attr.to_ascii_lowercase();
        if let Some(rest) = attr.strip_prefix("aria") {
            (kind, attr) = ("o", format!("aria-{rest}"));
        }
        let data = [vm.string(attr), Value::int(kind.as_bytes()[0] as i32), vm.string(extra)];
        vm.add_accessor_with(proto, prop, get, Some(set), &data);
    }
}

/// Liczba całkowita według reguł HTML: początkowe białe znaki i śmieci po cyfrach są dozwolone.
pub(crate) fn integer(s: &str) -> Option<i64> {
    digits(s).filter(|v| (-2147483648..=2147483647).contains(v))
}

fn digits(s: &str) -> Option<i64> {
    let s = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0C']);
    let (neg, s) = s.strip_prefix('-').map_or((false, s.strip_prefix('+').unwrap_or(s)), |r| (true, r));
    let end = s.bytes().position(|b| !b.is_ascii_digit()).unwrap_or(s.len());
    let v = if end == 0 { return None } else { s[..end].parse::<i64>().unwrap_or(i64::MAX) };
    Some(if neg { -v } else { v })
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
        b'n' | b'm' => (v.and_then(|v| integer(&v)).filter(|v| *v >= 0).unwrap_or_else(default) as f64).into(),
        b'f' | b'p' => (v.and_then(|v| integer(&v)).filter(|v| *v > 0).unwrap_or_else(default) as f64).into(),
        b'c' => {
            let mut range = extra.split(',').map(|v| v.parse::<i64>().unwrap_or(0));
            let (own, min, max) = (range.next().unwrap_or(0), range.next().unwrap_or(0), range.next().unwrap_or(0));
            let v = v.map_or(own, |v| digits(&v).filter(|v| *v >= 0).map_or(own, |v| v.clamp(min, max)));
            (v as f64).into()
        }
        b'o' => match v {
            Some(v) => vm.string(v),
            None => Value::NULL,
        },
        b'U' if v.as_ref().is_none_or(|v| v.is_empty()) => {
            let url = w.host.borrow().url().to_string();
            vm.string(url)
        }
        b'u' | b'U' => {
            let Some(v) = v else { return Ok(vm.string("")) };
            let full = w.host.borrow().base().join(&v).map(|u| u.to_string());
            vm.string(full.unwrap_or(v))
        }
        b'e' | b'x' => {
            let special = |mark: char| extra.split(',').find_map(|e| e.strip_prefix(mark));
            let known = match v.map(|v| v.to_ascii_lowercase()) {
                None => special('^').or((kind == b'e').then_some("")),
                Some(v) => extra.split(',').find(|e| *e == v && !v.is_empty()).or_else(|| special('*').filter(|_| v.is_empty())).or(special('!')).or(Some("")),
            };
            known.map_or(Value::NULL, |v| vm.string(v))
        }
        _ => vm.string(v.unwrap_or_default()),
    })
}

fn set(vm: &mut Vm, a: Args) -> R {
    let n = this_element(vm, &a)?;
    let (attr, kind, extra) = parts(vm, &a)?;
    let v = a.at(vm, 0);
    let text = match kind {
        b'b' if !vm.truthy(v) => None,
        b'b' => Some(String::new()),
        b'o' | b'x' if v.is_null() || v.is_undefined() => None,
        b'z' if v.is_null() => Some(String::new()),
        b'i' => Some(vm.to_int32(v)?.to_string()),
        b'm' => {
            let v = vm.to_int32(v)?;
            if v < 0 {
                return Err(dom_err(vm, "IndexSizeError", &format!("The value provided ({v}) is not positive or 0.")));
            }
            Some(v.to_string())
        }
        b'n' | b'f' | b'c' | b'p' => {
            let v = vm.to_int32(v)?;
            if v == 0 && kind == b'p' {
                return Err(dom_err(vm, "IndexSizeError", "The value provided is 0, which is an invalid size."));
            }
            let own = extra.split(',').next().unwrap_or_default();
            Some(if v < 0 || v == 0 && kind == b'f' { if own.is_empty() { "0".into() } else { own.to_owned() } } else { v.to_string() })
        }
        _ => Some(vm.to_text(v)?),
    };
    mutate::set_attr(vm, n, &attr, text.as_deref())?;
    Ok(Value::UNDEFINED)
}

fn parts(vm: &mut Vm, a: &Args) -> R<(String, u8, String)> {
    let (attr, kind, extra) = (vm.captured(a.callee, 0), vm.captured(a.callee, 1), vm.captured(a.callee, 2));
    Ok((vm.to_text(attr)?, kind.as_int().unwrap_or(0) as u8, vm.to_text(extra)?))
}
