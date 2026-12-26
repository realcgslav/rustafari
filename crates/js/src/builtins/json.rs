//! `JSON`.

use super::*;
use crate::code::ErrKind;
use crate::heap::{E, NONE, WEC};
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

// ----- parsing -----

/// A trace of the source for the reviver: a value with its text or its parts.
struct Snap {
    value: Value,
    text: Option<(usize, usize)>,
    parts: Vec<(PropKey, Snap)>,
}
/// A unit of the text: a Latin-1 byte or a UTF-16 unit.
trait Unit: Copy + Into<u32> {
    fn view(s: &[Self]) -> View<'_>;
}
impl Unit for u8 {
    fn view(s: &[u8]) -> View<'_> {
        View::L(s)
    }
}
impl Unit for u16 {
    fn view(s: &[u16]) -> View<'_> {
        View::W(s)
    }
}
struct P<'a, T> {
    s: &'a [T],
    at: usize,
    snaps: bool,
    /// The text comes from a script and [`data_end`] has seen it, so there may be things that JSON doesn't have.
    script: bool,
    /// Values of the objects and arrays being read. The finished one takes its own from the end.
    vals: Vec<Value>,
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
    match s.view() {
        View::L(s) => P { s, at: 0, snaps, script: false, vals: Vec::new() }.whole(vm),
        View::W(s) => P { s, at: 0, snaps, script: false, vals: Vec::new() }.whole(vm),
    }
}

/// Looks for literals that are nothing but data from the one that begins at `at` in a script. Gives its end, or else the
/// first place that is something else.
/// Data is JSON with two things that minifiers write: names without quotes and `!0`, `!1`. What JSON understands
/// differently than scripts do (`__proto__`) isn't data, nor are keys with escapes, which could hide that name.
/// `long` gets the beginnings and ends of the longest finished literals of at least `least` bytes. Those without a single
/// string or number are left out, because `[[], {}]` may also be what an assignment writes to.
pub(crate) fn data_end(s: &[u8], mut at: usize, least: usize, long: &mut Vec<(u32, u32)>) -> Result<usize, usize> {
    const DEEP: usize = 100;
    let peek = |at: usize| s.get(at).copied().unwrap_or(0);
    let space = |mut at: usize| {
        while matches!(peek(at), 9 | 10 | 13 | 32) {
            at += 1;
        }
        at
    };
    // The end of a string and whether it has an escape.
    let string = |from: usize| -> Result<(usize, bool), usize> {
        let (mut at, mut escaped) = (from + 1, false);
        loop {
            match peek(at) {
                b'"' => return Ok((at + 1, escaped)),
                b'\\' => {
                    escaped = true;
                    let digits = if peek(at + 1) == b'u' { 4 } else { 0 };
                    let known = matches!(peek(at + 1), b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' | b'u');
                    if !known || !(0..digits).all(|i| peek(at + 2 + i).is_ascii_hexdigit()) {
                        return Err(at);
                    }
                    at += 2 + digits;
                }
                0..32 => return Err(at),
                _ => at += 1,
            }
        }
    };
    // What is open: true for an object, and where it began.
    let (mut open, mut depth) = ([(false, 0); DEEP], 0);
    let mut last_plain = 0;
    loop {
        at = space(at);
        // A key, unless this is an array.
        if depth > 0 && open[depth - 1].0 && peek(at) != b'}' {
            let from = at;
            let name = if peek(at) == b'"' {
                let (end, escaped) = string(at)?;
                if escaped {
                    return Err(at);
                }
                at = end;
                &s[from + 1..at - 1]
            } else {
                while is_name(peek(at)) {
                    at += 1;
                }
                &s[from..at]
            };
            at = space(at);
            let number = name.first().is_some_and(u8::is_ascii_digit) && s[from] != b'"';
            let whole = !number || name.iter().all(u8::is_ascii_digit) && name.len() < 10 && (name.len() == 1 || name[0] != b'0');
            if name == b"__proto__" || at == from || !whole || peek(at) != b':' {
                return Err(at);
            }
            at = space(at + 1);
        }
        let from = at;
        match peek(at) {
            c @ (b'{' | b'[') => {
                if depth == DEEP {
                    return Err(at);
                }
                open[depth] = (c == b'{', at);
                depth += 1;
                at = space(at + 1);
                if peek(at) != if c == b'{' { b'}' } else { b']' } {
                    continue;
                }
            }
            b'"' => at = string(at)?.0,
            b'!' if matches!(peek(at + 1), b'0' | b'1') => at += 2,
            b'-' | b'0'..=b'9' => {
                let digits = |mut at: usize| {
                    let from = at;
                    while peek(at).is_ascii_digit() {
                        at += 1;
                    }
                    if at > from { Ok(at) } else { Err(at) }
                };
                at += usize::from(peek(at) == b'-');
                let from = at;
                at = digits(at)?;
                if peek(from) == b'0' && at > from + 1 {
                    return Err(at);
                }
                if peek(at) == b'.' {
                    at = digits(at + 1)?;
                }
                if peek(at) | 32 == b'e' {
                    at = digits(at + 1 + usize::from(matches!(peek(at + 1), b'+' | b'-')))?;
                }
            }
            _ => match [&b"true"[..], b"false", b"null"].into_iter().find(|w| s[at..].starts_with(w)) {
                Some(w) => at += w.len(),
                // Also a comma at the end of a list, which the caller reads as code.
                None => return Err(at),
            },
        }
        if !matches!(peek(from), b'{' | b'[') {
            last_plain = from;
        }
        // Whatever this value was the last piece of ends too.
        loop {
            at = space(at);
            match peek(at) {
                b',' if depth > 0 => {
                    at += 1;
                    break;
                }
                c @ (b'}' | b']') if depth > 0 && open[depth - 1].0 == (c == b'}') => {
                    at += 1;
                    depth -= 1;
                    let from = open[depth].1;
                    if at - from >= least && last_plain > from {
                        let inner = long.partition_point(|x| x.0 < from as u32);
                        long.truncate(inner);
                        long.push((from as u32, at as u32));
                    }
                    if depth == 0 {
                        return Ok(at);
                    }
                }
                _ => return Err(at),
            }
        }
    }
}

impl Vm {
    /// The value of a literal for which [`data_end`] gave an end, from the script of the current function.
    pub(crate) fn data_literal(&mut self, start: usize, len: usize) -> JsResult {
        let Kind::Function(c) = &self.heap.objs[self.cur.func.0].kind else { unreachable!() };
        let src = c.tpl.script.src.clone();
        let text = &src[start..start + len];
        let wide;
        let s = if text.is_ascii() {
            View::L(text)
        } else {
            wide = crate::lexer::raw_text(text);
            wide.view()
        };
        let v = match s {
            View::L(s) => P { s, at: 0, snaps: false, script: true, vals: Vec::new() }.whole(self)?.0,
            View::W(s) => P { s, at: 0, snaps: false, script: true, vals: Vec::new() }.whole(self)?.0,
        };
        self.root(v);
        Ok(v)
    }
}
fn is_name(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$')
}
fn plain(c: u32) -> bool {
    c >= 32 && c != 34 && c != 92
}
impl<T: Unit> P<'_, T> {
    fn whole(mut self, vm: &mut Vm) -> JsResult<(Value, Option<Snap>)> {
        self.space();
        let r = self.value(vm)?;
        self.space();
        if self.at < self.s.len() { Err(self.error(vm)) } else { Ok(r) }
    }
    #[inline]
    fn peek(&self) -> u32 {
        self.s.get(self.at).map_or(0, |&c| c.into())
    }
    #[inline]
    fn space(&mut self) {
        while matches!(self.peek(), 9 | 10 | 13 | 32) {
            self.at += 1;
        }
    }
    /// The next character that means something, already skipped if it is `c`.
    #[inline]
    fn eat(&mut self, c: u8) -> bool {
        self.space();
        let found = self.peek() == c as u32;
        self.at += found as usize;
        found
    }
    fn error(&self, vm: &mut Vm) -> Throw {
        let v = T::view(self.s);
        if self.at >= v.len() {
            return vm.error(ErrKind::Syntax, "Unexpected end of JSON input");
        }
        let (c, _) = v.code_point(self.at);
        let c = char::from_u32(c).unwrap_or('\u{FFFD}');
        let n = v.len();
        let text = if n <= 40 {
            format!("\"{}\"", v.to_utf8())
        } else {
            let (a, b) = (self.at.saturating_sub(10), (self.at + 10).min(n));
            let dots = |x: bool| if x { "..." } else { "" };
            format!("{}\"{}\"{}", dots(a > 0), v.slice(a, b).to_utf8(), dots(b < n))
        };
        vm.error(ErrKind::Syntax, &format!("Unexpected token '{c}', {text} is not valid JSON"))
    }
    fn word(&mut self, vm: &mut Vm, w: &str, v: Value) -> JsResult {
        for c in w.bytes() {
            if self.peek() != c as u32 {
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
            b'"' => match self.plain_string() {
                Some(s) => Value::str(vm.heap.str_from(JsStr::from_view(s))),
                None => {
                    let s = self.string(vm)?;
                    vm.string(s)
                }
            },
            b'-' | b'0'..=b'9' => self.number(vm)?,
            b't' => self.word(vm, "true", Value::TRUE)?,
            b'f' => self.word(vm, "false", Value::FALSE)?,
            b'n' => self.word(vm, "null", Value::NULL)?,
            b'!' if self.script => {
                self.at += 2;
                Value::bool(self.s[self.at - 1].into() == b'0' as u32)
            }
            _ => return Err(self.error(vm)),
        };
        let snap = self.snaps.then(|| Snap { value: v, text: Some((start, self.at)), parts: Vec::new() });
        Ok((v, snap))
    }
    /// Checks the time limit. Nothing is collected before the end: the whole result is alive, and a hidden class of
    /// an unfinished object is not held by anything.
    #[inline]
    fn tick(&self, vm: &mut Vm) -> JsResult<()> {
        vm.heap.fuel -= 1;
        if vm.heap.fuel < 0 { vm.check_limits() } else { Ok(()) }
    }
    fn array(&mut self, vm: &mut Vm) -> JsResult<(Value, Option<Snap>)> {
        vm.guard()?;
        self.at += 1;
        let start = self.vals.len();
        let mut parts = Vec::new();
        if !self.eat(b']') {
            loop {
                self.space();
                let (v, s) = self.value(vm)?;
                if let Some(s) = s {
                    parts.push((PropKey::index((self.vals.len() - start) as u32), s));
                }
                self.vals.push(v);
                self.tick(vm)?;
                if self.eat(b',') {
                    continue;
                }
                if self.eat(b']') {
                    break;
                }
                return Err(self.error(vm));
            }
        }
        let items = self.vals[start..].to_vec();
        self.vals.truncate(start);
        let o = Value::obj(vm.new_array(items));
        Ok((o, self.snaps.then_some(Snap { value: o, text: None, parts })))
    }
    fn object(&mut self, vm: &mut Vm) -> JsResult<(Value, Option<Snap>)> {
        vm.guard()?;
        self.at += 1;
        // The object is made at the end, when its fields are known, unless some name does not fit its class.
        let start = self.vals.len();
        let mut shape = vm.realms[vm.realm].object_shape;
        let mut made = None;
        let mut parts: Vec<(PropKey, Snap)> = Vec::new();
        if !self.eat(b'}') {
            loop {
                self.space();
                let bare = self.peek() != b'"' as u32;
                if bare && !self.script {
                    return Err(self.error(vm));
                }
                // Objects of one array have the same fields in the same order, so the next name is known in advance.
                let next = vm.heap.next_field(shape).filter(|(k, _)| self.skip_name(vm.heap.peek(k.str()), bare));
                let k = match next {
                    Some((k, _)) => k,
                    None if bare => {
                        let from = self.at;
                        while u8::try_from(self.peek()).is_ok_and(is_name) {
                            self.at += 1;
                        }
                        let k = vm.heap.intern(T::view(&self.s[from..self.at]));
                        vm.heap.key_of(k)
                    }
                    None => {
                        let k = match self.plain_string() {
                            Some(s) => vm.heap.intern(s),
                            None => {
                                let s = self.string(vm)?;
                                vm.heap.intern(s.view())
                            }
                        };
                        vm.heap.key_of(k)
                    }
                };
                if !self.eat(b':') {
                    return Err(self.error(vm));
                }
                self.space();
                let (v, s) = self.value(vm)?;
                if let Some(s) = s {
                    parts.retain(|p| p.0 != k);
                    parts.push((k, s));
                }
                let field = match (made, next) {
                    (None, Some((_, to))) => Some(to),
                    (None, None) => vm.heap.new_field(shape, k),
                    _ => None,
                };
                match field {
                    Some(to) => {
                        shape = to;
                        self.vals.push(v);
                    }
                    None => {
                        let o = *made.get_or_insert_with(|| self.make(vm, shape, start));
                        vm.create_data_or_throw(o, k, v)?;
                    }
                }
                self.tick(vm)?;
                if self.eat(b',') {
                    continue;
                }
                if self.eat(b'}') {
                    break;
                }
                return Err(self.error(vm));
            }
        }
        let o = Value::obj(made.unwrap_or_else(|| self.make(vm, shape, start)));
        Ok((o, self.snaps.then_some(Snap { value: o, text: None, parts })))
    }
    fn make(&mut self, vm: &mut Vm, shape: u32, start: usize) -> ObjId {
        let slots = Slots::from(&self.vals[start..]);
        self.vals.truncate(start);
        vm.heap.new_obj_shaped(shape, slots, Kind::Ordinary)
    }
    /// Skips a name, quoted or `bare`, if it is `name`, written without escapes.
    #[inline]
    fn skip_name(&mut self, name: View, bare: bool) -> bool {
        let from = self.at + usize::from(!bare);
        let Some(s) = self.s.get(from..from + name.len()) else { return false };
        let same = match name {
            View::L(n) => s.iter().zip(n).all(|(&a, &b)| a.into() == b as u32 && plain(b as u32)),
            View::W(n) => s.iter().zip(n).all(|(&a, &b)| a.into() == b as u32 && plain(b as u32)),
        };
        let ends = |c: u32| if bare { !u8::try_from(c).is_ok_and(is_name) } else { c == 34 };
        if !same || self.s.get(from + name.len()).is_none_or(|&c| !ends(c.into())) {
            return false;
        }
        self.at = from + name.len() + usize::from(!bare);
        true
    }
    /// A string without escapes, which is a piece of the source. Otherwise nothing is skipped.
    #[inline]
    fn plain_string(&mut self) -> Option<View<'_>> {
        let rest = &self.s[self.at + 1..];
        let n = rest.iter().position(|&c| !plain(c.into()))?;
        if rest[n].into() != 34 {
            return None;
        }
        self.at += n + 2;
        Some(T::view(&rest[..n]))
    }
    fn string(&mut self, vm: &mut Vm) -> JsResult<JsStr> {
        self.at += 1;
        let mut b = StrBuf::new();
        loop {
            let Some(&c) = self.s.get(self.at) else {
                return Err(vm.error(ErrKind::Syntax, "Unterminated string in JSON"));
            };
            let c: u32 = c.into();
            if c < 32 {
                return Err(vm.error(ErrKind::Syntax, "Bad control character in string literal in JSON"));
            }
            self.at += 1;
            if c == 34 {
                return Ok(b.finish());
            }
            if c != 92 {
                b.push(c as u16);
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
                        let d = self.s.get(self.at + k).map_or(0, |&c| c.into());
                        let Some(d) = char::from_u32(d).and_then(|c| c.to_digit(16)) else {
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
    /// Skips digits and adds them to `m`, which is right as long as there are few enough of them.
    fn digits(&mut self, m: &mut u64) -> usize {
        let start = self.at;
        while let c @ 48..58 = self.peek() {
            *m = m.wrapping_mul(10).wrapping_add((c - 48) as u64);
            self.at += 1;
        }
        self.at - start
    }
    fn number(&mut self, vm: &mut Vm) -> JsResult {
        let start = self.at;
        let neg = self.peek() == b'-' as u32;
        self.at += neg as usize;
        let zero = self.peek() == b'0' as u32;
        let mut m = 0;
        let n = self.digits(&mut m);
        if n == 0 || zero && n > 1 {
            self.at -= n.saturating_sub(1);
            return Err(self.error(vm));
        }
        let mut frac = 0;
        if self.peek() == b'.' as u32 {
            self.at += 1;
            frac = self.digits(&mut m);
            if frac == 0 {
                return Err(self.error(vm));
            }
        }
        let exp = matches!(self.peek(), 69 | 101);
        if exp {
            self.at += 1;
            if matches!(self.peek(), 43 | 45) {
                self.at += 1;
            }
            if self.digits(&mut 0) == 0 {
                return Err(self.error(vm));
            }
        }
        let f = if !exp && n + frac <= 15 {
            // Both numbers are exact, so their quotient is the right result.
            let f = m as f64 / crate::number::POW10[frac];
            if neg { -f } else { f }
        } else {
            let t: Vec<u8> = self.s[start..self.at].iter().map(|&c| c.into() as u8).collect();
            crate::number::parse_decimal(&t)
        };
        Ok(Value::num(f))
    }
}
fn revive(vm: &mut Vm, holder: ObjId, key: PropKey, f: Value, snap: Option<&Snap>, src: &JsStr) -> JsResult {
    vm.guard()?;
    vm.tick()?;
    let v = vm.get(holder, key)?;
    // The source fits only a value that earlier calls did not change.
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
/// Own enumerable names as keys.
fn enumerable_keys(vm: &mut Vm, o: ObjId) -> JsResult<Vec<PropKey>> {
    let mut out = Vec::new();
    for k in vm.own_keys(o)? {
        if !vm.heap.is_symbol_key(k) && vm.get_own(o, k)?.is_some_and(|p| p.flags & E != 0) {
            out.push(k);
        }
    }
    Ok(out)
}

// ----- writing -----

struct Writer {
    out: StrBuf,
    func: Value,
    list: Option<Vec<PropKey>>,
    gap: JsStr,
    indent: usize,
    stack: Vec<ObjId>,
    /// Names of the objects being written, with the places of their fields.
    keys: Vec<(PropKey, u32)>,
    /// Hidden classes whose objects are known to have no `toJSON`, with the epoch in which that was checked.
    no_method: [(u32, u32); 4],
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
        keys: Vec::new(),
        no_method: [(NONE, 0); 4],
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
    let plain = |c: u32| plain(c) && !(0xD800..0xE000).contains(&c);
    let mut i = 0;
    loop {
        let rest = v.slice(i, v.len());
        let n = match rest {
            View::L(s) => s.iter().position(|&c| !plain(c as u32)),
            View::W(s) => s.iter().position(|&c| !plain(c as u32)),
        };
        let n = n.unwrap_or(rest.len());
        b.push_view(rest.slice(0, n));
        i += n;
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
    /// Whether an object may have `toJSON`. Only plain objects and arrays are looked at.
    fn has_method(&mut self, vm: &Vm, o: ObjId) -> bool {
        let shape = vm.heap.objs[o.0].shape;
        let known = &mut self.no_method[shape as usize % 4];
        if *known == (shape, vm.heap.proto_epoch) {
            return false;
        }
        // The class of a dictionary object can change in place.
        if vm.heap.shapes[shape].dict {
            return true;
        }
        let mut at = Some(o);
        while let Some(o) = at {
            let ob = &vm.heap.objs[o.0];
            if !matches!(ob.kind, Kind::Ordinary | Kind::Array(_)) || vm.heap.find(ob.shape, atoms::to_json).is_some() {
                return true;
            }
            at = vm.heap.proto_of(o).some();
        }
        *known = (shape, vm.heap.proto_epoch);
        false
    }
    /// Writes a value; `false` when it has no form in JSON.
    fn value(&mut self, vm: &mut Vm, holder: ObjId, key: PropKey, mut v: Value) -> JsResult<bool> {
        if v.is_bigint() || v.as_obj().is_some_and(|o| self.has_method(vm, o)) {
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
                self.out.push_view(View::L(crate::number::text(f, &mut [0; 32])));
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
                let v = match &vm.heap.objs[o.0].kind {
                    Kind::Array(a) if let Some(&v) = a.get(i as usize) && !v.is_empty() => v,
                    _ => vm.get(o, k)?,
                };
                if !self.value(vm, o, k, v)? {
                    self.out.push_str("null");
                }
                vm.heap.temp.truncate(mark);
                vm.tick()?;
                i += 1.0;
            }
        } else {
            let start = self.keys.len();
            let ob = &vm.heap.objs[o.0];
            let shape = ob.shape;
            let simple = matches!(ob.kind, Kind::Ordinary) && !vm.heap.shapes[shape].dict;
            if let Some(l) = &self.list {
                self.keys.extend(l.iter().map(|&k| (k, NONE)));
            } else if simple {
                let names = vm.heap.props(o).filter(|p| p.2 & E != 0 && !vm.heap.is_symbol_key(p.1));
                self.keys.extend(names.map(|p| (p.1, p.0)));
            } else {
                self.keys.extend(enumerable_keys(vm, o)?.into_iter().map(|k| (k, NONE)));
            }
            for i in start..self.keys.len() {
                let (k, slot) = self.keys[i];
                let ob = &vm.heap.objs[o.0];
                let v = match ob.slots.get(slot as usize) {
                    // A script called in the meantime could have changed the object.
                    Some(&v) if ob.shape == shape && !v.is_accessor() => v,
                    _ => vm.get(o, k)?,
                };
                let len = self.out.len();
                if any {
                    self.out.push(44);
                }
                self.line();
                match k.as_index() {
                    None => quote(&mut self.out, vm.heap.peek(k.str())),
                    Some(i) => {
                        self.out.push(34);
                        self.out.push_view(View::L(crate::number::text(i as f64, &mut [0; 32])));
                        self.out.push(34);
                    }
                }
                self.out.push(58);
                if !self.gap.is_empty() {
                    self.out.push(32);
                }
                if self.value(vm, o, k, v)? {
                    any = true;
                } else {
                    // A value without a JSON form: its name goes away too.
                    match &mut self.out {
                        StrBuf::L(b) => b.truncate(len),
                        StrBuf::W(u) => u.truncate(len),
                    }
                }
                vm.heap.temp.truncate(mark);
                vm.tick()?;
            }
            self.keys.truncate(start);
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
