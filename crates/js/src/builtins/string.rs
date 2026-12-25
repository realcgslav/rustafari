//! `String`.

use super::*;
use crate::value::StrId;
use crate::heap::{Heap, StrData};
use crate::string::{JsStr, MAX_LEN, StrBuf, View, trim};

pub(crate) fn init(vm: &mut Vm) {
    let p = vm.intr(I::ObjectProto);
    let p = vm.heap.new_obj(p, Kind::Primitive(Value::str(atoms::empty.str())));
    vm.set_intr(I::StringProto, p);
    let c = vm.ctor("String", 1, construct, p);
    vm.methods(
        c,
        &[
            ("fromCharCode", 1, |vm, a| {
                if a.len() == 1 {
                    let c = vm.to_int32(a.at(vm, 0))? as u16;
                    return Ok(vm.heap.char_str(c).into());
                }
                let mut b = StrBuf::new();
                for i in 0..a.len() {
                    b.push(vm.to_int32(a.at(vm, i))? as u16);
                }
                vm.string_buf(b)
            }),
            ("fromCodePoint", 1, |vm, a| {
                let mut b = StrBuf::new();
                for i in 0..a.len() {
                    let v = a.at(vm, i);
                    let f = vm.to_number(v)?;
                    if !(0.0..=1114111.0).contains(&f) || f != f.trunc() {
                        let t = vm.brief(v);
                        return Err(vm.range_error(&format!("Invalid code point {t}")));
                    }
                    b.push_cp(f as u32);
                }
                vm.string_buf(b)
            }),
            ("raw", 1, |vm, a| {
                let o = vm.to_object(a.at(vm, 0))?;
                let raw = vm.get(o, atoms::raw)?;
                let raw = vm.to_object(raw)?;
                let n = vm.length_of(raw)?;
                let mut b = StrBuf::new();
                let mut i = 0;
                while (i as f64) < n {
                    let k = vm.num_key(i as f64);
                    let v = vm.get(raw, k)?;
                    b.push_view(vm.to_js(v)?.view());
                    if i + 1 < a.len() && ((i + 1) as f64) < n {
                        b.push_view(vm.to_js(a.at(vm, i + 1))?.view());
                    }
                    too_long(vm, b.len())?;
                    i += 1;
                    vm.tick()?;
                }
                vm.string_buf(b)
            }),
        ],
    );
    vm.methods(
        p,
        &[
            ("at", 1, |vm, a| {
                let s = this(vm, a, "at")?;
                let i = vm.to_integer(a.at(vm, 0))?;
                let i = if i < 0.0 { s.len() as f64 + i } else { i };
                Ok(unit(vm, &s, i).unwrap_or(Value::UNDEFINED))
            }),
            ("charAt", 1, |vm, a| {
                let s = this(vm, a, "charAt")?;
                let i = vm.to_integer(a.at(vm, 0))?;
                Ok(unit(vm, &s, i).unwrap_or(Value::str(atoms::empty.str())))
            }),
            ("charCodeAt", 1, |vm, a| {
                let s = this(vm, a, "charCodeAt")?;
                let i = vm.to_integer(a.at(vm, 0))?;
                let ok = i >= 0.0 && i < s.len() as f64;
                Ok(Value::num(if ok { s.at(i as usize) as f64 } else { f64::NAN }))
            }),
            ("codePointAt", 1, |vm, a| {
                let s = this(vm, a, "codePointAt")?;
                let i = vm.to_integer(a.at(vm, 0))?;
                let ok = i >= 0.0 && i < s.len() as f64;
                Ok(if ok { Value::int(s.view().code_point(i as usize).0 as i32) } else { Value::UNDEFINED })
            }),
            ("concat", 1, |vm, a| {
                let s = this(vm, a, "concat")?;
                let mut s = vm.heap.str_from(s);
                for i in 0..a.len() {
                    let t = vm.to_str(a.at(vm, i))?;
                    s = vm.concat(s, t)?;
                }
                Ok(s.into())
            }),
            ("endsWith", 1, |vm, a| affix(vm, a, "endsWith")),
            ("includes", 1, |vm, a| affix(vm, a, "includes")),
            ("indexOf", 1, |vm, a| {
                let s = this(vm, a, "indexOf")?;
                let t = vm.to_js(a.at(vm, 0))?;
                let from = vm.to_integer(a.at(vm, 1))?.clamp(0.0, s.len() as f64);
                Ok(Value::int(s.view().find(t.view(), from as usize).map_or(-1, |i| i as i32)))
            }),
            ("isWellFormed", 0, |vm, a| {
                let s = this(vm, a, "isWellFormed")?;
                Ok(s.view().code_points().all(|c| !(0xD800..0xE000).contains(&c)).into())
            }),
            ("lastIndexOf", 1, |vm, a| {
                let s = this(vm, a, "lastIndexOf")?;
                let t = vm.to_js(a.at(vm, 0))?;
                let f = vm.to_number(a.at(vm, 1))?;
                let from = if f.is_nan() { f64::INFINITY } else { f.trunc() };
                let from = from.clamp(0.0, s.len() as f64) as usize;
                Ok(Value::int(s.view().rfind(t.view(), from).map_or(-1, |i| i as i32)))
            }),
            ("localeCompare", 1, |vm, a| {
                let s = this(vm, a, "localeCompare")?;
                let t = vm.to_js(a.at(vm, 0))?;
                let c = intl::collator(vm, a.at(vm, 1), a.at(vm, 2))?;
                Ok(Value::int(c.compare(s.view(), t.view()) as i32))
            }),
            ("match", 1, |vm, a| by_symbol(vm, a, "match", atoms::sym_match)),
            ("matchAll", 1, |vm, a| by_symbol(vm, a, "matchAll", atoms::sym_match_all)),
            ("normalize", 0, |vm, a| {
                let s = this(vm, a, "normalize")?;
                let f = a.at(vm, 0);
                let f = if f.is_undefined() { "NFC".into() } else { vm.to_text(f)? };
                let (compose, compat) = match f.as_str() {
                    "NFC" => (true, false),
                    "NFD" => (false, false),
                    "NFKC" => (true, true),
                    "NFKD" => (false, true),
                    _ => return Err(vm.range_error("The normalization form should be one of NFC, NFD, NFKC, NFKD.")),
                };
                let ascii = matches!(s.view(), View::L(b) if b.is_ascii());
                let r = if ascii { s } else { JsStr::wide(&crate::unicode::normalize(s.view(), compose, compat)) };
                Ok(vm.string(r))
            }),
            ("padEnd", 1, |vm, a| pad(vm, a, "padEnd")),
            ("padStart", 1, |vm, a| pad(vm, a, "padStart")),
            ("repeat", 1, |vm, a| {
                let s = this(vm, a, "repeat")?;
                let v = a.at(vm, 0);
                let n = vm.to_integer(v)?;
                if n < 0.0 || n.is_infinite() {
                    let t = vm.brief(v);
                    return Err(vm.range_error(&format!("Invalid count value: {t}")));
                }
                if s.is_empty() {
                    return Ok(Value::str(atoms::empty.str()));
                }
                if s.len() as f64 * n > MAX_LEN as f64 {
                    return Err(vm.range_error("Invalid string length"));
                }
                Ok(match s.view() {
                    View::L(b) => vm.string(JsStr::latin1(&b.repeat(n as usize))),
                    View::W(u) => vm.string(JsStr::wide(&u.repeat(n as usize))),
                })
            }),
            ("replace", 2, |vm, a| replace(vm, a, false)),
            ("replaceAll", 2, |vm, a| replace(vm, a, true)),
            ("search", 1, |vm, a| by_symbol(vm, a, "search", atoms::sym_search)),
            ("slice", 2, |vm, a| {
                let s = this(vm, a, "slice")?;
                let n = s.len() as f64;
                let from = vm.relative(a.at(vm, 0), n, 0.0)?;
                let to = vm.relative(a.at(vm, 1), n, n)?;
                Ok(sub(vm, &s, from, to))
            }),
            ("split", 2, split),
            ("substr", 2, |vm, a| {
                let s = this(vm, a, "substr")?;
                let n = s.len() as f64;
                let from = vm.relative(a.at(vm, 0), n, 0.0)?;
                let l = a.at(vm, 1);
                let l = if l.is_undefined() { n } else { vm.to_integer(l)? };
                Ok(sub(vm, &s, from, (from + l.clamp(0.0, n)).min(n)))
            }),
            ("substring", 2, |vm, a| {
                let s = this(vm, a, "substring")?;
                let n = s.len() as f64;
                let x = vm.to_integer(a.at(vm, 0))?.clamp(0.0, n);
                let y = a.at(vm, 1);
                let y = if y.is_undefined() { n } else { vm.to_integer(y)?.clamp(0.0, n) };
                Ok(sub(vm, &s, x.min(y), x.max(y)))
            }),
            ("startsWith", 1, |vm, a| affix(vm, a, "startsWith")),
            ("toString", 0, value_of),
            ("toWellFormed", 0, |vm, a| {
                let s = this(vm, a, "toWellFormed")?;
                let mut b = StrBuf::new();
                s.view().code_points().for_each(|c| b.push_cp(if (0xD800..0xE000).contains(&c) { 0xFFFD } else { c }));
                vm.string_buf(b)
            }),
            ("trim", 0, |vm, a| trimmed(vm, a, "trim", true, true)),
            ("toLocaleLowerCase", 0, |vm, a| locale_case(vm, a, false)),
            ("toLocaleUpperCase", 0, |vm, a| locale_case(vm, a, true)),
            ("toLowerCase", 0, |vm, a| {
                let s = this(vm, a, "toLowerCase")?;
                Ok(vm.string(lower(&s)))
            }),
            ("toUpperCase", 0, |vm, a| {
                let s = this(vm, a, "toUpperCase")?;
                Ok(vm.string(upper(&s)))
            }),
            ("valueOf", 0, value_of),
            ("@@iterator", 0, |vm, a| {
                let s = this(vm, a, "[Symbol.iterator]")?;
                let s = vm.heap.str_from(s);
                let p = vm.intr(I::StringIteratorProto);
                Ok(vm.heap.new_obj(p, Kind::Iter(Box::new(IterState::Str { s, pos: 0 }))).into())
            }),
            // Dawne metody HTML.
            ("anchor", 1, |vm, a| html(vm, a, "anchor", "a", "name")),
            ("big", 0, |vm, a| html(vm, a, "big", "big", "")),
            ("blink", 0, |vm, a| html(vm, a, "blink", "blink", "")),
            ("bold", 0, |vm, a| html(vm, a, "bold", "b", "")),
            ("fixed", 0, |vm, a| html(vm, a, "fixed", "tt", "")),
            ("fontcolor", 1, |vm, a| html(vm, a, "fontcolor", "font", "color")),
            ("fontsize", 1, |vm, a| html(vm, a, "fontsize", "font", "size")),
            ("italics", 0, |vm, a| html(vm, a, "italics", "i", "")),
            ("link", 1, |vm, a| html(vm, a, "link", "a", "href")),
            ("small", 0, |vm, a| html(vm, a, "small", "small", "")),
            ("strike", 0, |vm, a| html(vm, a, "strike", "strike", "")),
            ("sub", 0, |vm, a| html(vm, a, "sub", "sub", "")),
            ("sup", 0, |vm, a| html(vm, a, "sup", "sup", "")),
        ],
    );
    vm.quicken(
        p,
        &[
            ("at", |h, this, a| unit_at(h, this, a)?.map(|c| h.char_str(c).into())),
            ("charAt", |h, this, a| Some(unit_at(h, this, a)?.map_or(atoms::empty.str(), |c| h.char_str(c)).into())),
            ("charCodeAt", |h, this, a| Some(unit_at(h, this, a)?.map_or(Value::num(f64::NAN), |c| Value::int(c as i32)))),
            ("endsWith", |h, this, a| sought(h, this, a).map(|(s, t)| affixed(s, t, "endsWith", None).into())),
            ("includes", |h, this, a| sought(h, this, a).map(|(s, t)| s.find(t, 0).is_some().into())),
            ("indexOf", |h, this, a| sought(h, this, a).map(|(s, t)| Value::int(s.find(t, 0).map_or(-1, |i| i as i32)))),
            ("slice", quick_part),
            ("startsWith", |h, this, a| sought(h, this, a).map(|(s, t)| affixed(s, t, "startsWith", None).into())),
            ("substring", quick_part),
            ("toString", |_, this, _| this.is_string().then_some(this)),
            ("valueOf", |_, this, _| this.is_string().then_some(this)),
        ],
    );
    // Old names point to the same function.
    for (name, old, f) in [
        ("trimStart", "trimLeft", (|vm, a| trimmed(vm, a, "trimStart", true, false)) as NativeFn),
        ("trimEnd", "trimRight", |vm, a| trimmed(vm, a, "trimEnd", false, true)),
    ] {
        let f = vm.method(p, &(name, 0, f));
        let k = vm.heap.key(old);
        vm.heap.add_prop(p, k, f.into(), WC);
    }
}

fn too_long(vm: &mut Vm, n: usize) -> JsResult<()> {
    if n > MAX_LEN { Err(vm.range_error("Invalid string length")) } else { Ok(()) }
}
fn this(vm: &mut Vm, a: Args, name: &str) -> JsResult<JsStr> {
    if let Some(s) = a.this.as_str() {
        return Ok(vm.heap.str(s));
    }
    coercible(vm, a, name)?;
    vm.to_js(a.this)
}
fn coercible(vm: &mut Vm, a: Args, name: &str) -> JsResult<()> {
    if a.this.is_nullish() {
        return Err(vm.type_error(&format!("String.prototype.{name} called on null or undefined")));
    }
    Ok(())
}
fn construct(vm: &mut Vm, a: Args) -> JsResult {
    let v = a.at(vm, 0);
    let s = if a.is_empty() {
        atoms::empty.str()
    } else if v.is_symbol() && !a.is_new() {
        let t = vm.brief(v);
        return Ok(vm.string(t));
    } else {
        vm.to_str(v)?
    };
    if !a.is_new() {
        return Ok(s.into());
    }
    let p = vm.proto_from_ctor(a.new_target, I::StringProto)?;
    Ok(vm.heap.new_obj(p, Kind::Primitive(s.into())).into())
}
fn value_of(vm: &mut Vm, a: Args) -> JsResult {
    if a.this.is_string() {
        return Ok(a.this);
    }
    match a.this.as_obj().map(|o| &vm.heap.objs[o.0].kind) {
        Some(Kind::Primitive(v)) if v.is_string() => Ok(*v),
        _ => Err(vm.type_error("String.prototype.toString requires that 'this' be a String")),
    }
}
fn unit(vm: &mut Vm, s: &JsStr, i: f64) -> Option<Value> {
    (i >= 0.0 && i < s.len() as f64).then(|| vm.heap.char_str(s.at(i as usize)).into())
}
fn sub(vm: &mut Vm, s: &JsStr, from: f64, to: f64) -> Value {
    if from >= to {
        return Value::str(atoms::empty.str());
    }
    if to - from == 1.0 {
        return vm.heap.char_str(s.at(from as usize)).into();
    }
    vm.string(s.slice(from as usize, to as usize))
}
/// Both texts of a search from the default place.
#[inline(always)]
fn sought<'a>(h: &'a mut Heap, this: Value, a: &[Value]) -> Option<(View<'a>, View<'a>)> {
    let &[t] = a else { return None };
    let (s, t) = (this.as_str()?, t.as_str()?);
    if !matches!((&h.strs[s.0].data, &h.strs[t.0].data), (StrData::Flat(_), StrData::Flat(_))) {
        flatten_both(h, s, t);
    }
    Some((h.peek(s), h.peek(t)))
}
#[cold]
#[inline(never)]
fn flatten_both(h: &mut Heap, s: StrId, t: StrId) {
    h.flat(s);
    h.flat(t);
}
/// The unit that a whole number points at. `Some(None)`: outside of the text.
fn unit_at(h: &mut Heap, this: Value, a: &[Value]) -> Option<Option<u16>> {
    let (s, i) = (this.as_str()?, a.first()?.as_int()?);
    let s = h.flat(s);
    Some(((i as usize) < s.len()).then(|| s.at(i as usize)))
}
/// `slice` and `substring` between two places in the right order.
fn quick_part(h: &mut Heap, this: Value, a: &[Value]) -> Option<Value> {
    let (s, from) = (this.as_str()?, a.first()?.as_int()?);
    let n = h.str_len(s) as i32;
    let to = a.get(1).map_or(Some(n), |v| v.as_int())?.min(n);
    if from < 0 || to <= from {
        return None;
    }
    let part = h.str(s).slice(from as usize, to as usize);
    Some(h.str_from(part).into())
}
fn affix(vm: &mut Vm, a: Args, name: &str) -> JsResult {
    let s = this(vm, a, name)?;
    let v = a.at(vm, 0);
    if vm.is_regexp(v)? {
        return Err(vm.type_error(&format!("First argument to String.prototype.{name} must not be a regular expression")));
    }
    let t = vm.to_js(v)?;
    let pos = a.at(vm, 1);
    let pos = if pos.is_undefined() { None } else { Some(vm.to_integer(pos)?.clamp(0.0, s.len() as f64) as usize) };
    Ok(affixed(s.view(), t.view(), name, pos).into())
}
fn affixed(s: View, t: View, name: &str, pos: Option<usize>) -> bool {
    let pos = pos.unwrap_or(if name == "endsWith" { s.len() } else { 0 });
    match name {
        "includes" => s.find(t, pos).is_some(),
        "startsWith" => pos + t.len() <= s.len() && s.slice(pos, pos + t.len()).eq(t),
        _ => t.len() <= pos && s.slice(pos - t.len(), pos).eq(t),
    }
}
fn pad(vm: &mut Vm, a: Args, name: &str) -> JsResult {
    let s = this(vm, a, name)?;
    let n = vm.to_length(a.at(vm, 0))?;
    if n <= s.len() as f64 {
        return Ok(vm.string(s));
    }
    let f = a.at(vm, 1);
    let f = if f.is_undefined() { " ".into() } else { vm.to_js(f)? };
    if f.is_empty() {
        return Ok(vm.string(s));
    }
    if n > MAX_LEN as f64 {
        return Err(vm.range_error("Invalid string length"));
    }
    let mut b = StrBuf::new();
    if name == "padEnd" {
        b.push_view(s.view());
    }
    let mut left = n as usize - s.len();
    while left > 0 {
        let k = left.min(f.len());
        b.push_view(f.view().slice(0, k));
        left -= k;
    }
    if name == "padStart" {
        b.push_view(s.view());
    }
    vm.string_buf(b)
}
fn trimmed(vm: &mut Vm, a: Args, name: &str, start: bool, end: bool) -> JsResult {
    let s = this(vm, a, name)?;
    let (x, y) = trim(s.view(), start, end);
    Ok(vm.string(s.slice(x, y)))
}
fn html(vm: &mut Vm, a: Args, name: &str, tag: &str, attr: &str) -> JsResult {
    let s = this(vm, a, name)?;
    let mut b = StrBuf::new();
    b.push_str("<");
    b.push_str(tag);
    if !attr.is_empty() {
        let v = vm.to_js(a.at(vm, 0))?;
        b.push_str(&format!(" {attr}=\""));
        for c in v.view().iter() {
            if c == b'"' as u16 { b.push_str("&quot;") } else { b.push(c) }
        }
        b.push_str("\"");
    }
    b.push_str(">");
    b.push_view(s.view());
    b.push_str(&format!("</{tag}>"));
    vm.string_buf(b)
}

// ----- letter case -----

/// Converts a whole by characters, leaving lone halves of pairs unchanged.
fn by_chars(s: View, f: impl Fn(&str) -> String) -> JsStr {
    let mut b = StrBuf::new();
    let mut part = String::new();
    for c in s.code_points() {
        match char::from_u32(c) {
            Some(c) => part.push(c),
            None => {
                b.push_str(&f(&part));
                part.clear();
                b.push(c as u16);
            }
        }
    }
    b.push_str(&f(&part));
    b.finish()
}
pub(crate) fn lower(s: &JsStr) -> JsStr {
    if let View::L(b) = s.view() {
        if !b.iter().any(|c| c.is_ascii_uppercase() || (0xC0..0xDF).contains(c)) {
            return s.clone();
        }
        let low = |c: u8| if c.is_ascii_uppercase() || (0xC0..0xDF).contains(&c) && c != 0xD7 { c + 32 } else { c };
        return JsStr::latin1(&b.iter().map(|&c| low(c)).collect::<Vec<u8>>());
    }
    lower_units(s).unwrap_or_else(|| by_chars(s.view(), str::to_lowercase))
}
/// Pages do this with the whole of their text, so every unit goes straight to its place. `None` when a letter needs more than that:
/// half of a pair, a sigma, whose small form depends on its neighbours, or one that becomes two.
fn lower_units(s: &JsStr) -> Option<JsStr> {
    let View::W(units) = s.view() else { return None };
    let low = |&u: &u16| {
        if u < 0x80 {
            return Some((u as u8).to_ascii_lowercase() as u16);
        }
        let mut small = char::from_u32(u as u32).filter(|&c| c != 'Σ')?.to_lowercase();
        let one = small.next()?;
        small.next().is_none().then_some(one as u16)
    };
    let out: Vec<u16> = units.iter().map(low).collect::<Option<_>>()?;
    Some(if out == units { s.clone() } else { JsStr::wide(&out) })
}
pub(crate) fn upper(s: &JsStr) -> JsStr {
    if let View::L(b) = s.view()
        && b.is_ascii()
    {
        return if b.iter().any(u8::is_ascii_lowercase) { JsStr::latin1(&b.to_ascii_uppercase()) } else { s.clone() };
    }
    by_chars(s.view(), str::to_uppercase)
}
/// Case in the languages that `SpecialCasing.txt` singles out: Turkish and Azeri have `i` with and without a dot,
/// Lithuanian keeps the dot under other marks.
fn special_case(t: &str, lang: &str, up: bool) -> String {
    const DOT: char = '\u{307}';
    let class = |c: char| crate::unicode::combining_class(c as u32);
    let soft = |c: char| match c as u32 {
        0x69 | 0x6A | 0x12F | 0x249 | 0x268 | 0x29D | 0x2B2 | 0x3F3 | 0x456 | 0x458 | 0x1D62 | 0x1D96 | 0x1DA4 | 0x1DA8
        | 0x1E2D | 0x1ECB | 0x2071 | 0x2148 | 0x2149 | 0x2C7C => true,
        // Mathematical alphabets of 52 letters.
        c => (0x1D422..0x1D694).contains(&c) && (c - 0x1D422) % 52 < 2,
    };
    let chars: Vec<char> = t.chars().collect();
    let mut out = String::with_capacity(t.len());
    // The letter that marks which don't stand above it belong to.
    let mut letter = ' ';
    for (i, &c) in chars.iter().enumerate() {
        // The first of the following marks that stands above or is no mark.
        let next = chars[i + 1..].iter().copied().find(|&c| matches!(class(c), 0 | 230)).unwrap_or(' ');
        let changed = match (lang, up, c) {
            ("lt", true, DOT) if soft(letter) => "",
            ("lt", false, 'I') if class(next) != 0 => "i\u{307}",
            ("lt", false, 'J') if class(next) != 0 => "j\u{307}",
            ("lt", false, '\u{12E}') if class(next) != 0 => "\u{12F}\u{307}",
            ("lt", false, 'Ì') => "i\u{307}\u{300}",
            ("lt", false, 'Í') => "i\u{307}\u{301}",
            ("lt", false, 'Ĩ') => "i\u{307}\u{303}",
            ("lt", ..) => "\0",
            (_, true, 'i') => "İ",
            (_, false, 'İ') => "i",
            (_, false, 'I') => if next == DOT { "i" } else { "ı" },
            (_, false, DOT) if letter == 'I' => "",
            _ => "\0",
        };
        // Everything else goes through the usual conversion in one piece, for the Greek final sigma.
        if changed == "\0" { out.push(c) } else { out.push_str(changed) }
        if matches!(class(c), 0 | 230) {
            letter = c;
        }
    }
    if up { out.to_uppercase() } else { out.to_lowercase() }
}
fn locale_case(vm: &mut Vm, a: Args, up: bool) -> JsResult {
    let s = this(vm, a, if up { "toLocaleUpperCase" } else { "toLocaleLowerCase" })?;
    let lang = intl::requested_language(vm, a.at(vm, 0))?;
    if matches!(lang.as_str(), "tr" | "az" | "lt") {
        let r = by_chars(s.view(), |t| special_case(t, &lang, up));
        return Ok(vm.string(r));
    }
    Ok(vm.string(if up { upper(&s) } else { lower(&s) }))
}

// ----- working with regular expressions -----

/// The method of a symbol from an object passed as the pattern.
fn pattern_method(vm: &mut Vm, v: Value, sym: PropKey) -> JsResult<Option<Value>> {
    match v.as_obj() {
        Some(o) => vm.get_method(o, sym),
        None => Ok(None),
    }
}
fn need_global(vm: &mut Vm, v: Value, name: &str) -> JsResult<()> {
    if vm.is_regexp(v)? {
        let f = vm.get_v(v, atoms::flags)?;
        if f.is_nullish() {
            return Err(vm.type_error("RegExp flags cannot be null or undefined"));
        }
        if !vm.to_text(f)?.contains('g') {
            return Err(vm.type_error(&format!("String.prototype.{name} called with a non-global RegExp argument")));
        }
    }
    Ok(())
}
fn by_symbol(vm: &mut Vm, a: Args, name: &str, sym: PropKey) -> JsResult {
    coercible(vm, a, name)?;
    let v = a.at(vm, 0);
    if v.is_object() && sym == atoms::sym_match_all {
        need_global(vm, v, name)?;
    }
    if let Some(m) = pattern_method(vm, v, sym)? {
        return vm.call(m, v, &[a.this]);
    }
    let s = vm.to_str(a.this)?;
    let flags = if sym == atoms::sym_match_all { "g" } else { "" };
    let rx = vm.regexp_create(v, flags)?;
    let m = vm.get(rx, sym)?;
    vm.call(m, rx.into(), &[s.into()])
}
fn split(vm: &mut Vm, a: Args) -> JsResult {
    coercible(vm, a, "split")?;
    let (sep, lim) = (a.at(vm, 0), a.at(vm, 1));
    if let Some(m) = pattern_method(vm, sep, atoms::sym_split)? {
        return vm.call(m, sep, &[a.this, lim]);
    }
    let s = vm.to_js(a.this)?;
    let lim = if lim.is_undefined() { u32::MAX } else { vm.to_int32(lim)? as u32 } as usize;
    let r = vm.to_js(sep)?;
    if lim == 0 {
        return Ok(vm.new_array(Vec::new()).into());
    }
    if sep.is_undefined() {
        let s = vm.string(s);
        return Ok(vm.new_array(vec![s]).into());
    }
    let v = s.view();
    let mut out = Vec::new();
    if r.is_empty() {
        for c in v.iter().take(lim) {
            out.push(vm.heap.char_str(c).into());
            vm.tick()?;
        }
        return Ok(vm.new_array(out).into());
    }
    let mut at = 0;
    while let Some(i) = v.find(r.view(), at) {
        out.push(vm.string(s.slice(at, i)));
        if out.len() == lim {
            return Ok(vm.new_array(out).into());
        }
        at = i + r.len();
        vm.tick()?;
    }
    out.push(vm.string(s.slice(at, s.len())));
    Ok(vm.new_array(out).into())
}
fn replace(vm: &mut Vm, a: Args, all: bool) -> JsResult {
    let name = if all { "replaceAll" } else { "replace" };
    coercible(vm, a, name)?;
    let (pat, mut rep) = (a.at(vm, 0), a.at(vm, 1));
    if all && pat.is_object() {
        need_global(vm, pat, name)?;
    }
    if let Some(m) = pattern_method(vm, pat, atoms::sym_replace)? {
        return vm.call(m, pat, &[a.this, rep]);
    }
    let sid = vm.to_str(a.this)?;
    let s = vm.heap.str(sid);
    let p = vm.to_js(pat)?;
    let func = vm.is_callable(rep);
    if !func {
        rep = vm.to_str(rep)?.into();
    }
    let v = s.view();
    let mut b = StrBuf::new();
    let mut end = 0;
    let mut at = v.find(p.view(), 0);
    while let Some(i) = at {
        b.push_view(v.slice(end, i));
        if func {
            let m = vm.string(p.clone());
            let r = vm.call(rep, Value::UNDEFINED, &[m, Value::int(i as i32), sid.into()])?;
            b.push_view(vm.to_js(r)?.view());
        } else if let Some(r) = rep.as_str() {
            let r = vm.heap.str(r);
            substitute(vm, &mut b, r.view(), v, i, i + p.len(), &[], None)?;
        }
        end = i + p.len();
        too_long(vm, b.len())?;
        vm.tick()?;
        let next = i + p.len().max(1);
        at = if all && next <= v.len() { v.find(p.view(), next) } else { None };
    }
    if end == 0 && b.len() == 0 {
        return Ok(sid.into());
    }
    b.push_view(v.slice(end, v.len()));
    vm.string_buf(b)
}
/// Expands `$1`, `$&`, `$<name>` in the replacement text.
#[allow(clippy::too_many_arguments)]
pub(crate) fn substitute(
    vm: &mut Vm,
    out: &mut StrBuf,
    t: View,
    s: View,
    start: usize,
    end: usize,
    caps: &[Option<JsStr>],
    groups: Option<ObjId>,
) -> JsResult<()> {
    let mut i = 0;
    let digit = |i: usize| (i < t.len() && (48..58).contains(&t.at(i))).then(|| t.at(i) as usize - 48);
    while i < t.len() {
        let c = t.at(i);
        if c != b'$' as u16 || i + 1 >= t.len() {
            out.push(c);
            i += 1;
            continue;
        }
        let d = t.at(i + 1);
        match u8::try_from(d).unwrap_or(0) {
            b'$' => out.push(d),
            b'&' => out.push_view(s.slice(start, end)),
            b'`' => out.push_view(s.slice(0, start)),
            b'\'' => out.push_view(s.slice(end.min(s.len()), s.len())),
            b'0'..=b'9' => {
                let one = digit(i + 1).unwrap_or(0);
                let two = digit(i + 2).map(|x| one * 10 + x).filter(|n| (1..=caps.len()).contains(n));
                let (n, w) = match two {
                    Some(n) => (n, 2),
                    None => (one, 1),
                };
                if (1..=caps.len()).contains(&n) {
                    if let Some(c) = &caps[n - 1] {
                        out.push_view(c.view());
                    }
                    i += w - 1;
                } else {
                    out.push(c);
                    out.push(d);
                }
            }
            b'<' if groups.is_some() => {
                let close = (i + 2..t.len()).find(|&k| t.at(k) == b'>' as u16);
                if let (Some(k), Some(g)) = (close, groups) {
                    let name = vm.heap.str_from(JsStr::from_view(t.slice(i + 2, k)));
                    let key = vm.heap.key_of(name);
                    let v = vm.get(g, key)?;
                    if !v.is_undefined() {
                        out.push_view(vm.to_js(v)?.view());
                    }
                    i = k + 1;
                    continue;
                }
                out.push(c);
                i += 1;
                continue;
            }
            _ => {
                out.push(c);
                i += 1;
                continue;
            }
        }
        i += 2;
    }
    Ok(())
}
