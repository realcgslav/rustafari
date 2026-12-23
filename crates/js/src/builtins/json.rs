//! `JSON`.

use super::*;
use crate::code::ErrKind;
use crate::heap::{E, WEC};
use crate::string::{JsStr, StrBuf, View};

pub(crate) fn init(vm: &mut Vm) {
    let j = vm.namespace_obj("JSON");
    vm.methods(
        j,
        &[
            ("parse", 2, parse),
            ("stringify", 3, stringify),
            ("rawJSON", 1, |vm, a| {
                let s = vm.to_str(a.at(vm, 0))?;
                let text = vm.heap.str(s);
                let v = text.view();
                let edge = |c: u16| matches!(c, 9 | 10 | 13 | 32);
                let bad = v.is_empty() || edge(v.at(0)) || edge(v.at(v.len() - 1)) || matches!(v.at(0), 91 | 123);
                if bad {
                    return Err(vm.error(ErrKind::Syntax, "Invalid value for JSON.rawJSON"));
                }
                parse_text(vm, &text, false)?;
                let o = vm.heap.new_obj(ObjId::NONE, Kind::RawJson);
                vm.heap.add_prop(o, atoms::json_raw, s.into(), E);
                vm.prevent_extensions(o)?;
                Ok(o.into())
            }),
            ("isRawJSON", 1, |vm, a| {
                let raw = a.at(vm, 0).as_obj().is_some_and(|o| matches!(vm.heap.objs[o.0].kind, Kind::RawJson));
                Ok(raw.into())
            }),
        ],
    );
}

// ----- odczyt -----

/// Ślad źródła dla funkcji ożywiającej: wartość i jej tekst albo części.
struct Snap {
    value: Value,
    text: Option<(usize, usize)>,
    parts: Vec<(PropKey, Snap)>,
}
struct P<'a> {
    v: View<'a>,
    at: usize,
    snaps: bool,
}

fn parse(vm: &mut Vm, a: Args) -> JsResult {
    let s = vm.to_js(a.at(vm, 0))?;
    let f = a.at(vm, 1);
    let func = vm.is_callable(f);
    let (v, snap) = parse_text(vm, &s, func)?;
    if !func {
        return Ok(v);
    }
    vm.root(v);
    let root = vm.new_object();
    vm.heap.add_prop(root, atoms::empty, v, WEC);
    revive(vm, root, atoms::empty, f, snap.as_ref(), &s)
}
fn parse_text(vm: &mut Vm, s: &JsStr, snaps: bool) -> JsResult<(Value, Option<Snap>)> {
    let mut p = P { v: s.view(), at: 0, snaps };
    p.space();
    // Części złożonej wartości trzyma dopiero gotowy obiekt, więc przez cały
    // odczyt żyje w dzienniku wszystko, co powstało.
    let r = p.value(vm)?;
    p.space();
    if p.at < p.v.len() {
        return Err(p.error(vm));
    }
    Ok(r)
}
impl P<'_> {
    fn space(&mut self) {
        while self.at < self.v.len() && matches!(self.v.at(self.at), 9 | 10 | 13 | 32) {
            self.at += 1;
        }
    }
    fn peek(&self) -> u16 {
        if self.at < self.v.len() { self.v.at(self.at) } else { 0 }
    }
    fn error(&self, vm: &mut Vm) -> Throw {
        if self.at >= self.v.len() {
            return vm.error(ErrKind::Syntax, "Unexpected end of JSON input");
        }
        let (c, _) = self.v.code_point(self.at);
        let c = char::from_u32(c).unwrap_or('\u{FFFD}');
        let n = self.v.len();
        let text = if n <= 40 {
            format!("\"{}\"", self.v.to_utf8())
        } else {
            let (a, b) = (self.at.saturating_sub(10), (self.at + 10).min(n));
            let dots = |x: bool| if x { "..." } else { "" };
            format!("{}\"{}\"{}", dots(a > 0), self.v.slice(a, b).to_utf8(), dots(b < n))
        };
        vm.error(ErrKind::Syntax, &format!("Unexpected token '{c}', {text} is not valid JSON"))
    }
    fn word(&mut self, vm: &mut Vm, w: &str, v: Value) -> JsResult {
        for c in w.bytes() {
            if self.peek() != c as u16 {
                return Err(self.error(vm));
            }
            self.at += 1;
        }
        Ok(v)
    }
    fn value(&mut self, vm: &mut Vm) -> JsResult<(Value, Option<Snap>)> {
        let start = self.at;
        let v = match u8::try_from(self.peek()).unwrap_or(0) {
            b'{' => return self.object(vm),
            b'[' => return self.array(vm),
            b'"' => {
                let s = self.string(vm)?;
                vm.string(s)
            }
            b'-' | b'0'..=b'9' => self.number(vm)?,
            b't' => self.word(vm, "true", Value::TRUE)?,
            b'f' => self.word(vm, "false", Value::FALSE)?,
            b'n' => self.word(vm, "null", Value::NULL)?,
            _ => return Err(self.error(vm)),
        };
        let snap = self.snaps.then(|| Snap { value: v, text: Some((start, self.at)), parts: Vec::new() });
        Ok((v, snap))
    }
    fn array(&mut self, vm: &mut Vm) -> JsResult<(Value, Option<Snap>)> {
        vm.guard()?;
        self.at += 1;
        let mut items = Vec::new();
        let mut parts = Vec::new();
        self.space();
        if self.peek() != b']' as u16 {
            loop {
                self.space();
                let (v, s) = self.value(vm)?;
                if let Some(s) = s {
                    parts.push((PropKey::index(items.len() as u32), s));
                }
                items.push(v);
                vm.tick()?;
                self.space();
                match self.peek() {
                    44 => self.at += 1,
                    93 => break,
                    _ => return Err(self.error(vm)),
                }
            }
        }
        self.at += 1;
        vm.heap.charge(items.len() * 8);
        let o = Value::obj(vm.new_array(items));
        Ok((o, self.snaps.then_some(Snap { value: o, text: None, parts })))
    }
    fn object(&mut self, vm: &mut Vm) -> JsResult<(Value, Option<Snap>)> {
        vm.guard()?;
        self.at += 1;
        let o = vm.new_object();
        let mut parts: Vec<(PropKey, Snap)> = Vec::new();
        self.space();
        if self.peek() != b'}' as u16 {
            loop {
                self.space();
                if self.peek() != b'"' as u16 {
                    return Err(self.error(vm));
                }
                let k = self.string(vm)?;
                let k = vm.heap.intern(k.view());
                let k = vm.heap.key_of(k);
                self.space();
                if self.peek() != b':' as u16 {
                    return Err(self.error(vm));
                }
                self.at += 1;
                self.space();
                let (v, s) = self.value(vm)?;
                if let Some(s) = s {
                    parts.retain(|p| p.0 != k);
                    parts.push((k, s));
                }
                if k.as_index().is_none() && vm.heap.find(vm.heap.objs[o.0].shape, k).is_none() {
                    vm.heap.add_prop(o, k, v, WEC);
                } else {
                    vm.create_data_or_throw(o, k, v)?;
                }
                vm.tick()?;
                self.space();
                match self.peek() {
                    44 => self.at += 1,
                    125 => break,
                    _ => return Err(self.error(vm)),
                }
            }
        }
        self.at += 1;
        Ok((o.into(), self.snaps.then_some(Snap { value: o.into(), text: None, parts })))
    }
    fn string(&mut self, vm: &mut Vm) -> JsResult<JsStr> {
        self.at += 1;
        let start = self.at;
        let v = self.v;
        // Zwykle nie ma ucieczek i wystarczy jeden wycinek.
        while self.at < v.len() && !matches!(v.at(self.at), 0..32 | 34 | 92) {
            self.at += 1;
        }
        if self.peek() == 34 && self.at < v.len() {
            self.at += 1;
            return Ok(JsStr::from_view(v.slice(start, self.at - 1)));
        }
        let mut b = StrBuf::new();
        b.push_view(v.slice(start, self.at));
        loop {
            if self.at >= v.len() {
                return Err(vm.error(ErrKind::Syntax, "Unterminated string in JSON"));
            }
            let c = v.at(self.at);
            if c < 32 {
                return Err(vm.error(ErrKind::Syntax, "Bad control character in string literal in JSON"));
            }
            self.at += 1;
            if c == 34 {
                return Ok(b.finish());
            }
            if c != 92 {
                b.push(c);
                continue;
            }
            let e = u8::try_from(self.peek()).unwrap_or(0);
            let x = match e {
                b'"' | b'\\' | b'/' => e as u16,
                b'b' => 8,
                b'f' => 12,
                b'n' => 10,
                b'r' => 13,
                b't' => 9,
                b'u' => {
                    let mut x = 0;
                    for k in 1..5 {
                        let d = if self.at + k < v.len() { v.at(self.at + k) } else { 0 };
                        let Some(d) = char::from_u32(d as u32).and_then(|c| c.to_digit(16)) else {
                            return Err(vm.error(ErrKind::Syntax, "Bad Unicode escape in JSON"));
                        };
                        x = x * 16 + d as u16;
                    }
                    self.at += 4;
                    x
                }
                _ => return Err(vm.error(ErrKind::Syntax, "Bad escaped character in JSON")),
            };
            self.at += 1;
            b.push(x);
        }
    }
    fn digits(&mut self) -> usize {
        let start = self.at;
        while (48..58).contains(&self.peek()) {
            self.at += 1;
        }
        self.at - start
    }
    fn number(&mut self, vm: &mut Vm) -> JsResult {
        let start = self.at;
        if self.peek() == b'-' as u16 {
            self.at += 1;
        }
        let zero = self.peek() == b'0' as u16;
        let n = self.digits();
        if n == 0 || zero && n > 1 {
            self.at -= n.saturating_sub(1);
            return Err(self.error(vm));
        }
        let mut whole = true;
        if self.peek() == b'.' as u16 {
            self.at += 1;
            whole = false;
            if self.digits() == 0 {
                return Err(self.error(vm));
            }
        }
        if matches!(self.peek(), 69 | 101) {
            self.at += 1;
            whole = false;
            if matches!(self.peek(), 43 | 45) {
                self.at += 1;
            }
            if self.digits() == 0 {
                return Err(self.error(vm));
            }
        }
        let t = self.v.slice(start, self.at);
        if whole && t.len() < 10 {
            let neg = t.at(0) == b'-' as u16;
            let i = t.iter().skip(neg as usize).fold(0, |a, c| a * 10 + (c - 48) as i32);
            return Ok(if neg && i == 0 { Value::num(-0.0) } else { Value::int(if neg { -i } else { i }) });
        }
        let b: Vec<u8> = t.iter().map(|c| c as u8).collect();
        Ok(Value::num(crate::number::parse_decimal(&b)))
    }
}
fn revive(vm: &mut Vm, holder: ObjId, key: PropKey, f: Value, snap: Option<&Snap>, src: &JsStr) -> JsResult {
    vm.guard()?;
    vm.tick()?;
    let v = vm.get(holder, key)?;
    // Źródło pasuje tylko do wartości, której wcześniejsze wywołania nie zmieniły.
    let snap = snap.filter(|s| s.value == v);
    let ctx = vm.new_object();
    if let Some(o) = v.as_obj() {
        let part = |k: PropKey, i: Option<usize>| {
            let parts = &snap?.parts;
            match i {
                Some(i) => parts.get(i).map(|p| &p.1),
                None => parts.iter().find(|p| p.0 == k).map(|p| &p.1),
            }
        };
        let keys = if vm.is_array(v)? {
            let n = vm.length_of(o)?;
            let mut i = 0.0;
            while i < n {
                let k = vm.num_key(i);
                step(vm, o, k, f, part(k, Some(i as usize)), src)?;
                i += 1.0;
            }
            Vec::new()
        } else {
            enumerable_keys(vm, o)?
        };
        for k in keys {
            step(vm, o, k, f, part(k, None), src)?;
        }
    } else if let Some((a, b)) = snap.and_then(|s| s.text) {
        let t = vm.string(src.slice(a, b));
        vm.heap.add_prop(ctx, atoms::source, t, WEC);
    }
    let k = vm.heap.key_value(key);
    vm.call(f, holder.into(), &[k, v, ctx.into()])
}
fn step(vm: &mut Vm, o: ObjId, k: PropKey, f: Value, snap: Option<&Snap>, src: &JsStr) -> JsResult<()> {
    let r = revive(vm, o, k, f, snap, src)?;
    if r.is_undefined() {
        vm.delete(o, k)?;
    } else {
        vm.create_data(o, k, r)?;
    }
    Ok(())
}
/// Własne wyliczalne nazwy tekstowe jako klucze.
fn enumerable_keys(vm: &mut Vm, o: ObjId) -> JsResult<Vec<PropKey>> {
    let ob = &vm.heap.objs[o.0];
    if matches!(ob.kind, Kind::Ordinary) && !vm.heap.shapes[ob.shape].dict {
        let keep = |p: (u32, PropKey, u8)| (p.2 & E != 0 && !vm.heap.is_symbol_key(p.1)).then_some(p.1);
        return Ok(vm.heap.props(o).filter_map(keep).collect());
    }
    let mut out = Vec::new();
    for k in vm.own_keys(o)? {
        if !vm.heap.is_symbol_key(k) && vm.get_own(o, k)?.is_some_and(|p| p.flags & E != 0) {
            out.push(k);
        }
    }
    Ok(out)
}

// ----- zapis -----

struct Writer {
    out: StrBuf,
    func: Value,
    list: Option<Vec<PropKey>>,
    gap: JsStr,
    indent: usize,
    stack: Vec<ObjId>,
}
fn stringify(vm: &mut Vm, a: Args) -> JsResult {
    let (v, rep, mut space) = (a.at(vm, 0), a.at(vm, 1), a.at(vm, 2));
    let mut w = Writer {
        out: StrBuf::new(),
        func: Value::UNDEFINED,
        list: None,
        gap: JsStr::empty(),
        indent: 0,
        stack: Vec::new(),
    };
    if vm.is_callable(rep) {
        w.func = rep;
    } else if let Some(ro) = rep.as_obj()
        && vm.is_array(rep)?
    {
        let mut list = Vec::new();
        let n = vm.length_of(ro)?;
        let mut i = 0.0;
        while i < n {
            let k = vm.num_key(i);
            let x = vm.get(ro, k)?;
            let boxed = match x.as_obj().map(|o| &vm.heap.objs[o.0].kind) {
                Some(Kind::Primitive(p)) => p.is_string() || p.is_number(),
                _ => false,
            };
            if x.is_string() || x.is_number() || boxed {
                let s = vm.to_str(x)?;
                vm.root(s.into());
                let k = vm.heap.key_of(s);
                if !list.contains(&k) {
                    list.push(k);
                }
            }
            i += 1.0;
            vm.tick()?;
        }
        w.list = Some(list);
    }
    if let Some(Kind::Primitive(p)) = space.as_obj().map(|o| &vm.heap.objs[o.0].kind) {
        if p.is_number() {
            space = Value::num(vm.to_number(space)?);
        } else if p.is_string() {
            space = vm.to_str(space)?.into();
        }
    }
    if space.is_number() {
        let n = vm.to_integer(space)?.clamp(0.0, 10.0);
        w.gap = JsStr::latin1(&b" ".repeat(n as usize));
    } else if let Some(s) = space.as_str() {
        let s = vm.heap.str(s);
        w.gap = s.slice(0, s.len().min(10));
    }
    let mut holder = ObjId::NONE;
    if !w.func.is_undefined() {
        holder = vm.new_object();
        vm.heap.add_prop(holder, atoms::empty, v, WEC);
    }
    if w.value(vm, holder, atoms::empty, v)? { vm.string_buf(w.out) } else { Ok(Value::UNDEFINED) }
}
pub(crate) fn quote(b: &mut StrBuf, v: View) {
    b.push(34);
    let plain = |c: u16| c >= 32 && c != 34 && c != 92 && !(0xD800..0xE000).contains(&c);
    let mut i = 0;
    while i < v.len() {
        let start = i;
        while i < v.len() && plain(v.at(i)) {
            i += 1;
        }
        b.push_view(v.slice(start, i));
        if i >= v.len() {
            break;
        }
        let (c, n) = v.code_point(i);
        i += n;
        match c {
            8 => b.push_str("\\b"),
            9 => b.push_str("\\t"),
            10 => b.push_str("\\n"),
            12 => b.push_str("\\f"),
            13 => b.push_str("\\r"),
            34 => b.push_str("\\\""),
            92 => b.push_str("\\\\"),
            c if c > 0xFFFF => b.push_cp(c),
            c => b.push_str(&format!("\\u{c:04x}")),
        }
    }
    b.push(34);
}
impl Writer {
    fn line(&mut self) {
        if !self.gap.is_empty() {
            self.out.push(10);
            for _ in 0..self.indent {
                self.out.push_view(self.gap.view());
            }
        }
    }
    /// Zapisuje wartość; `false`, gdy nie ma ona postaci JSON.
    fn value(&mut self, vm: &mut Vm, holder: ObjId, key: PropKey, mut v: Value) -> JsResult<bool> {
        if v.is_object() || v.is_bigint() {
            let f = vm.get_v(v, atoms::to_json)?;
            if vm.is_callable(f) {
                let k = vm.heap.key_value(key);
                v = vm.call(f, v, &[k])?;
            }
        }
        if !self.func.is_undefined() {
            let k = vm.heap.key_value(key);
            v = vm.call(self.func, holder.into(), &[k, v])?;
        }
        if let Some(o) = v.as_obj() {
            match &vm.heap.objs[o.0].kind {
                Kind::Primitive(p) if p.is_number() => v = Value::num(vm.to_number(v)?),
                Kind::Primitive(p) if p.is_string() => v = vm.to_str(v)?.into(),
                Kind::Primitive(p) if !p.is_symbol() => v = *p,
                Kind::RawJson => {
                    let s = vm.get(o, atoms::json_raw)?;
                    let s = vm.to_js(s)?;
                    self.out.push_view(s.view());
                    return Ok(true);
                }
                _ if vm.is_callable(v) => return Ok(false),
                _ => {
                    self.object(vm, o)?;
                    return Ok(true);
                }
            }
        }
        if let Some(s) = v.as_str() {
            quote(&mut self.out, vm.heap.flat(s));
        } else if let Some(f) = v.as_num() {
            if f.is_finite() {
                let s = vm.to_str(v)?;
                self.out.push_view(vm.heap.flat(s));
            } else {
                self.out.push_str("null");
            }
        } else if v.is_null() {
            self.out.push_str("null");
        } else if v.is_bool() {
            self.out.push_str(if v == Value::TRUE { "true" } else { "false" });
        } else if v.is_bigint() {
            return Err(vm.type_error("Do not know how to serialize a BigInt"));
        } else {
            return Ok(false);
        }
        Ok(true)
    }
    fn object(&mut self, vm: &mut Vm, o: ObjId) -> JsResult<()> {
        vm.guard()?;
        if self.stack.contains(&o) {
            return Err(vm.type_error("Converting circular structure to JSON"));
        }
        if self.out.len() > crate::string::MAX_LEN {
            return Err(vm.range_error("Invalid string length"));
        }
        self.stack.push(o);
        self.indent += 1;
        let mark = vm.heap.temp.len();
        let mut any = false;
        let array = vm.is_array(o.into())?;
        self.out.push(if array { 91 } else { 123 });
        if array {
            let n = vm.length_of(o)?;
            let mut i = 0.0;
            while i < n {
                if any {
                    self.out.push(44);
                }
                any = true;
                self.line();
                let k = vm.num_key(i);
                let v = vm.get(o, k)?;
                if !self.value(vm, o, k, v)? {
                    self.out.push_str("null");
                }
                vm.heap.temp.truncate(mark);
                vm.tick()?;
                i += 1.0;
            }
        } else {
            let keys = match &self.list {
                Some(l) => l.clone(),
                None => enumerable_keys(vm, o)?,
            };
            for k in keys {
                let v = vm.get(o, k)?;
                let len = self.out.len();
                if any {
                    self.out.push(44);
                }
                self.line();
                let name = vm.heap.key_value(k);
                if let Some(s) = name.as_str() {
                    quote(&mut self.out, vm.heap.flat(s));
                }
                self.out.push(58);
                if !self.gap.is_empty() {
                    self.out.push(32);
                }
                if self.value(vm, o, k, v)? {
                    any = true;
                } else {
                    // Wartość bez postaci JSON: cofamy także nazwę.
                    match &mut self.out {
                        StrBuf::L(b) => b.truncate(len),
                        StrBuf::W(u) => u.truncate(len),
                    }
                }
                vm.heap.temp.truncate(mark);
                vm.tick()?;
            }
        }
        self.indent -= 1;
        self.stack.pop();
        if any {
            self.line();
        }
        self.out.push(if array { 93 } else { 125 });
        Ok(())
    }
}
