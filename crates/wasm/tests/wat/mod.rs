//! The text form of WebAssembly, as far as tests need it: it turns `.wat` into bytes. It checks little, because the
//! official tests of the text form are not what is being tested here.
#![allow(dead_code)]

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Sx {
    List(Vec<Sx>),
    Atom(String),
    Str(Vec<u8>),
}
use Sx::{Atom, List};

pub type Res<T> = Result<T, String>;

impl Sx {
    pub fn atom(&self) -> &str {
        if let Atom(a) = self { a } else { "" }
    }
    pub fn list(&self) -> &[Sx] {
        if let List(l) = self { l } else { &[] }
    }
    /// The first word of a list.
    pub fn head(&self) -> &str {
        self.list().first().map_or("", |a| a.atom())
    }
    pub fn text(&self) -> String {
        if let Sx::Str(s) = self { String::from_utf8_lossy(s).into_owned() } else { String::new() }
    }
    fn is_id(&self) -> bool {
        self.atom().starts_with('$')
    }
}

/// Reads all expressions of a file.
pub fn read(src: &str) -> Res<Vec<Sx>> {
    let b = src.as_bytes();
    let (mut i, mut stack, mut cur) = (0, Vec::new(), Vec::new());
    while i < b.len() {
        match b[i] {
            b' ' | b'\n' | b'\r' | b'\t' => i += 1,
            b';' if b.get(i + 1) == Some(&b';') => {
                while i < b.len() && !matches!(b[i], b'\n' | b'\r') {
                    i += 1;
                }
            }
            b'(' if b.get(i + 1) == Some(&b';') => {
                let mut depth = 1;
                i += 2;
                while depth > 0 {
                    match b.get(i..i + 2) {
                        Some(b"(;") => (depth, i) = (depth + 1, i + 2),
                        Some(b";)") => (depth, i) = (depth - 1, i + 2),
                        Some(_) => i += 1,
                        None => return Err("open comment".into()),
                    }
                }
            }
            b'(' => {
                stack.push(std::mem::take(&mut cur));
                i += 1;
            }
            b')' => {
                let l = List(cur);
                cur = stack.pop().ok_or("too many )")?;
                cur.push(l);
                i += 1;
            }
            b'"' => {
                let (s, n) = string(&b[i + 1..])?;
                cur.push(Sx::Str(s));
                i += n + 1;
            }
            _ => {
                let start = i;
                while i < b.len() && !matches!(b[i], b' ' | b'\n' | b'\r' | b'\t' | b'(' | b')' | b'"' | b';') {
                    i += 1;
                }
                if i == start {
                    return Err(format!("unexpected character at {i}"));
                }
                // An identifier in quotes.
                if &b[start..i] == b"$" && b.get(i) == Some(&b'"') {
                    let (s, n) = string(&b[i + 1..])?;
                    cur.push(Atom(format!("${}", String::from_utf8_lossy(&s))));
                    i += n + 1;
                } else {
                    cur.push(Atom(src[start..i].into()));
                }
            }
        }
    }
    if stack.is_empty() { Ok(cur) } else { Err("open (".into()) }
}
fn string(b: &[u8]) -> Res<(Vec<u8>, usize)> {
    let (mut out, mut i) = (Vec::new(), 0);
    let hex = |c: u8| (c as char).to_digit(16);
    loop {
        match *b.get(i).ok_or("open string")? {
            b'"' => return Ok((out, i + 1)),
            b'\\' => {
                let c = *b.get(i + 1).ok_or("open string")?;
                i += 2;
                match c {
                    b'n' => out.push(b'\n'),
                    b't' => out.push(b'\t'),
                    b'r' => out.push(b'\r'),
                    b'u' => {
                        let end = b[i..].iter().position(|&c| c == b'}').ok_or("\\u")? + i;
                        let n = u32::from_str_radix(std::str::from_utf8(&b[i + 1..end]).unwrap(), 16).map_err(|e| e.to_string())?;
                        out.extend(char::from_u32(n).ok_or("\\u")?.to_string().bytes());
                        i = end + 1;
                    }
                    _ => match (hex(c), b.get(i).and_then(|&c| hex(c))) {
                        (Some(x), Some(y)) => {
                            out.push((x * 16 + y) as u8);
                            i += 1;
                        }
                        _ => out.push(c),
                    },
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
}

// ----- numbers -----

pub fn int(s: &str) -> Res<i128> {
    let s = s.replace('_', "");
    let (neg, t) = match s.strip_prefix('-') {
        Some(t) => (true, t),
        None => (false, s.strip_prefix('+').unwrap_or(&s)),
    };
    let v = match t.strip_prefix("0x").or(t.strip_prefix("0X")) {
        Some(h) => i128::from_str_radix(h, 16),
        None => t.parse(),
    };
    v.map(|v| if neg { -v } else { v }).map_err(|_| format!("not a number: {s}"))
}
/// The bits of a floating-point number with `m` bits of mantissa and `e` of exponent.
fn float(s: &str, m: u32, e: u32) -> Res<u64> {
    let s = s.replace('_', "");
    let (neg, t) = match s.strip_prefix('-') {
        Some(t) => (1u64, t),
        None => (0, s.strip_prefix('+').unwrap_or(&s)),
    };
    let top = ((1u64 << e) - 1) << m;
    let bits = if t == "inf" {
        top
    } else if t == "nan" || t == "nan:canonical" || t == "nan:arithmetic" {
        top | 1 << (m - 1)
    } else if let Some(p) = t.strip_prefix("nan:0x") {
        top | u64::from_str_radix(p, 16).map_err(|e| e.to_string())?
    } else if let Some(h) = t.strip_prefix("0x") {
        hex_float(h, m, e)?
    } else if m == 23 {
        t.parse::<f32>().map_err(|_| format!("not a number: {s}"))?.to_bits() as u64
    } else {
        t.parse::<f64>().map_err(|_| format!("not a number: {s}"))?.to_bits()
    };
    Ok(neg << (m + e) | bits)
}
fn hex_float(h: &str, m: u32, e: u32) -> Res<u64> {
    let (digits, exp) = h.split_once(['p', 'P']).unwrap_or((h, "0"));
    let mut exp: i32 = exp.parse().map_err(|_| "exponent")?;
    let (mut x, mut sticky, mut point) = (0u128, false, false);
    for c in digits.chars() {
        if c == '.' {
            point = true;
            continue;
        }
        let d = c.to_digit(16).ok_or("hex digit")? as u128;
        if x >> 120 == 0 {
            x = x << 4 | d;
            exp -= if point { 4 } else { 0 };
        } else {
            sticky |= d != 0;
            exp += if point { 0 } else { 4 };
        }
    }
    if x == 0 {
        return Ok(0);
    }
    let bias = (1i32 << (e - 1)) - 1;
    let high = 127 - x.leading_zeros() as i32;
    // The exponent of the last bit that is kept.
    let last = (exp + high - m as i32).max(1 - bias - m as i32);
    let shift = last - exp;
    let mut q = if shift <= 0 {
        x << -shift
    } else if shift > 127 {
        0
    } else {
        let (q, rest, half) = (x >> shift, x & ((1 << shift) - 1), 1u128 << (shift - 1));
        q + (rest > half || rest == half && (sticky || q & 1 == 1)) as u128
    };
    let mut at = last;
    if q >> (m + 1) != 0 {
        q >>= 1;
        at += 1;
    }
    if q >> m == 0 {
        return Ok(q as u64);
    }
    let biased = at + m as i32 + bias;
    if biased >= (1 << e) - 1 {
        return Ok(((1u64 << e) - 1) << m);
    }
    Ok((biased as u64) << m | (q as u64 & ((1 << m) - 1)))
}
pub fn f32_bits(s: &str) -> Res<u32> {
    float(s, 23, 8).map(|b| b as u32)
}
pub fn f64_bits(s: &str) -> Res<u64> {
    float(s, 52, 11)
}
/// The bytes of a constant of 128 bits: the shape and its numbers.
pub fn v128(l: &[Sx]) -> Res<([u8; 16], usize)> {
    let mut out = Vec::new();
    let shape = l.first().ok_or("shape")?.atom();
    let n: usize = shape.split_once('x').and_then(|p| p.1.parse().ok()).ok_or("shape")?;
    for x in l.get(1..=n).ok_or("too few numbers in v128.const")? {
        let a = x.atom();
        match shape {
            "i8x16" => out.push(int(a)? as u8),
            "i16x8" => out.extend((int(a)? as u16).to_le_bytes()),
            "i32x4" => out.extend((int(a)? as u32).to_le_bytes()),
            "i64x2" => out.extend((int(a)? as u64).to_le_bytes()),
            "f32x4" => out.extend(f32_bits(a)?.to_le_bytes()),
            _ => out.extend(f64_bits(a)?.to_le_bytes()),
        }
    }
    Ok((out.try_into().map_err(|_| "shape")?, n + 1))
}

// ----- bytes -----

pub fn uleb(out: &mut Vec<u8>, mut x: u64) {
    while x >= 0x80 {
        out.push(x as u8 | 0x80);
        x >>= 7;
    }
    out.push(x as u8);
}
fn sleb(out: &mut Vec<u8>, mut x: i64) {
    loop {
        let b = x as u8 & 0x7F;
        x >>= 7;
        if x == 0 && b & 0x40 == 0 || x == -1 && b & 0x40 != 0 {
            return out.push(b);
        }
        out.push(b | 0x80);
    }
}
fn bytes(out: &mut Vec<u8>, b: &[u8]) {
    uleb(out, b.len() as u64);
    out.extend(b);
}

// ----- modules -----

type Sig = (Vec<u8>, Vec<u8>);

#[derive(Default)]
struct Names {
    map: HashMap<String, u32>,
    n: u32,
}
impl Names {
    fn add(&mut self, id: Option<&str>) -> u32 {
        if let Some(id) = id {
            self.map.insert(id.into(), self.n);
        }
        self.n += 1;
        self.n - 1
    }
    fn get(&self, s: &Sx) -> Res<u32> {
        let a = s.atom();
        if a.starts_with('$') { self.map.get(a).copied().ok_or(format!("unknown name {a}")) } else { int(a).map(|i| i as u32) }
    }
}

#[derive(Default)]
struct Mod {
    types: Vec<Sig>,
    type_names: Names,
    funcs: Names,
    tables: Names,
    memories: Names,
    globals: Names,
    tags: Names,
    elems: Names,
    datas: Names,
    out: [Vec<Vec<u8>>; 14],
    start: Option<u32>,
    uses_data: bool,
}

fn val_type(s: &Sx) -> Res<u8> {
    Ok(match (s.atom(), s.head()) {
        ("i32", _) => 0x7F,
        ("i64", _) => 0x7E,
        ("f32", _) => 0x7D,
        ("f64", _) => 0x7C,
        ("v128", _) => 0x7B,
        ("funcref", _) => 0x70,
        ("externref", _) => 0x6F,
        ("exnref", _) => 0x69,
        (_, "ref") if s.list().len() == 3 && s.list()[1].atom() == "null" => heap_type(&s.list()[2])?,
        _ => return Err(format!("unknown type {s:?}")),
    })
}
fn heap_type(s: &Sx) -> Res<u8> {
    Ok(match s.atom() {
        "func" => 0x70,
        "extern" => 0x6F,
        "exn" => 0x69,
        t => return Err(format!("unknown heap type {t}")),
    })
}

/// The bytes of a module, given as a list that begins with `module`.
pub fn module(m: &Sx) -> Res<Vec<u8>> {
    let mut l = &m.list()[1..];
    while l.first().is_some_and(|s| s.is_id() || s.atom() == "definition" || s.atom() == "instance") {
        l = &l[1..];
    }
    if l.first().is_some_and(|s| s.atom() == "binary") {
        return Ok(l[1..].iter().flat_map(|s| if let Sx::Str(b) = s { b.clone() } else { Vec::new() }).collect());
    }
    if l.first().is_some_and(|s| s.atom() == "quote") {
        let src: Vec<u8> = l[1..].iter().flat_map(|s| if let Sx::Str(b) = s { [&b[..], b" "].concat() } else { Vec::new() }).collect();
        let src = String::from_utf8(src).map_err(|_| "malformed UTF-8")?;
        let mut parts = read(&src)?;
        if parts.len() == 1 && parts[0].head() == "module" {
            return module(&parts[0]);
        }
        parts.insert(0, Atom("module".into()));
        return module(&List(parts));
    }
    let mut w = Mod::default();
    // Names first, because everything may be used before it is written. Types too.
    for f in l {
        let id = f.list().get(1).filter(|s| s.is_id()).map(|s| s.atom());
        match f.head() {
            "type" => {
                w.type_names.add(id);
            }
            "rec" => return Err("recursive types".into()),
            "import" => {
                let d = &f.list()[3];
                let id = d.list().get(1).filter(|s| s.is_id()).map(|s| s.atom());
                w.space(d.head())?.add(id);
            }
            "func" | "table" | "memory" | "global" | "tag" => {
                w.space(f.head())?.add(id);
                if f.head() != "func" && f.list().iter().any(|s| matches!(s.head(), "elem")) {
                    w.elems.add(None);
                }
                if f.head() == "memory" && f.list().iter().any(|s| s.head() == "data") {
                    w.datas.add(None);
                }
            }
            "elem" => {
                w.elems.add(id);
            }
            "data" => {
                w.datas.add(id);
            }
            _ => {}
        }
    }
    for f in l.iter().filter(|f| f.head() == "type") {
        let ty = f.list().iter().find(|s| s.head() == "func").ok_or("only function types are known")?;
        let sig = w.sig(&ty.list()[1..], &mut Vec::new())?.0;
        w.types.push(sig);
    }
    let mut counts = HashMap::new();
    for f in l {
        w.field(f, &mut counts)?;
    }
    Ok(w.finish())
}

impl Mod {
    fn space(&mut self, kind: &str) -> Res<&mut Names> {
        Ok(match kind {
            "func" => &mut self.funcs,
            "table" => &mut self.tables,
            "memory" => &mut self.memories,
            "global" => &mut self.globals,
            "tag" => &mut self.tags,
            k => return Err(format!("unknown field {k}")),
        })
    }
    /// Reads `(param ..)*(result ..)*`, with the names of the parameters. Gives the type and how many lists it took.
    fn sig(&self, l: &[Sx], names: &mut Vec<Option<String>>) -> Res<(Sig, usize)> {
        let (mut params, mut results, mut n) = (Vec::new(), Vec::new(), 0);
        for s in l {
            match s.head() {
                "param" if results.is_empty() => {
                    let p = &s.list()[1..];
                    if p.first().is_some_and(|s| s.is_id()) {
                        names.push(Some(p[0].atom().into()));
                        params.push(val_type(p.get(1).ok_or("param without type")?)?);
                    } else {
                        for t in p {
                            names.push(None);
                            params.push(val_type(t)?);
                        }
                    }
                }
                "result" => {
                    for t in &s.list()[1..] {
                        results.push(val_type(t)?);
                    }
                }
                _ => break,
            }
            n += 1;
        }
        Ok(((params, results), n))
    }
    /// `(type x)? (param ..)* (result ..)*`: the number of the type and how many lists it took.
    fn type_use(&mut self, l: &[Sx], names: &mut Vec<Option<String>>) -> Res<(u32, usize)> {
        if l.first().is_some_and(|s| s.head() == "type") {
            let t = self.type_names.get(l[0].list().get(1).ok_or("type")?)?;
            let (sig, n) = self.sig(&l[1..], names)?;
            if n > 0 && self.types.get(t as usize).is_some_and(|t| *t != sig) {
                return Err("inline function type".into());
            }
            if n == 0 {
                let k = self.types.get(t as usize).map_or(0, |t| t.0.len());
                names.resize(k, None);
            }
            return Ok((t, n + 1));
        }
        let (sig, n) = self.sig(l, names)?;
        Ok((self.type_of(sig), n))
    }
    fn type_of(&mut self, sig: Sig) -> u32 {
        match self.types.iter().position(|t| *t == sig) {
            Some(i) => i as u32,
            None => {
                self.types.push(sig);
                self.types.len() as u32 - 1
            }
        }
    }
    fn limits(&self, l: &[Sx], out: &mut Vec<u8>) -> Res<usize> {
        let n = l.iter().take_while(|s| s.atom().starts_with(|c: char| c.is_ascii_digit())).count();
        let v: Vec<u64> = l[..n].iter().map(|s| int(s.atom()).map(|i| i as u64)).collect::<Res<_>>()?;
        match v[..] {
            [min] => {
                out.push(0);
                uleb(out, min);
            }
            [min, max] => {
                out.push(1);
                uleb(out, min);
                uleb(out, max);
            }
            _ => return Err("limits".into()),
        }
        Ok(n)
    }
    fn global_type(&self, s: &Sx) -> Res<[u8; 2]> {
        if s.head() == "mut" { Ok([val_type(&s.list()[1])?, 1]) } else { Ok([val_type(s)?, 0]) }
    }
    fn expr(&mut self, l: &[Sx]) -> Res<Vec<u8>> {
        let mut out = Vec::new();
        Body { m: self, locals: Names::default(), labels: Vec::new(), out: &mut out }.seq(l)?;
        out.push(0x0B);
        Ok(out)
    }
    /// An offset: `(offset ..)` or one instruction.
    fn offset(&mut self, s: &Sx) -> Res<Vec<u8>> {
        if s.head() == "offset" { self.expr(&s.list()[1..]) } else { self.expr(std::slice::from_ref(s)) }
    }

    fn field(&mut self, f: &Sx, counts: &mut HashMap<&'static str, u32>) -> Res<()> {
        let l = f.list();
        let mut next = |k: &'static str| {
            let c = counts.entry(k).or_insert(0);
            *c += 1;
            *c - 1
        };
        let kinds = ["func", "table", "memory", "global", "tag"];
        match f.head() {
            "type" => {}
            "import" => {
                let d = &l[3];
                let kind = kinds.iter().position(|k| *k == d.head()).ok_or("import")?;
                next(kinds[kind]);
                let (Sx::Str(a), Sx::Str(b)) = (&l[1], &l[2]) else { return Err("import".into()) };
                let rest = &d.list()[1 + d.list().get(1).is_some_and(|s| s.is_id()) as usize..];
                self.import(a, b, kind, rest)?;
            }
            "export" => {
                let Sx::Str(name) = &l[1] else { return Err("export".into()) };
                let kind = kinds.iter().position(|k| *k == l[2].head()).ok_or("export")?;
                let i = self.space(kinds[kind])?.get(&l[2].list()[1])?;
                self.export(name, kind, i);
            }
            "start" => self.start = Some(self.funcs.get(&l[1])?),
            "elem" => {
                next("elem");
                let mut l = &l[1 + l.get(1).is_some_and(|s| s.is_id()) as usize..];
                let mut e = Vec::new();
                if l.first().is_some_and(|s| s.atom() == "declare") {
                    self.items(3, None, &l[1..], &mut e)?;
                } else {
                    let mut table = 0;
                    let mut named = false;
                    if l.first().is_some_and(|s| s.head() == "table") {
                        table = self.tables.get(&l[0].list()[1])?;
                        named = true;
                        l = &l[1..];
                    } else if l.len() > 1 && !matches!(l[0].atom(), "" | "func") && !l[0].is_id() && val_type(&l[0]).is_err() {
                        table = int(l[0].atom())? as u32;
                        l = &l[1..];
                    }
                    let offset = l.first().is_some_and(|s| !s.head().is_empty() && val_type(s).is_err() && s.head() != "item");
                    if offset {
                        let at = self.offset(&l[0])?;
                        self.items(if named || table != 0 { 2 } else { 0 }, Some((table, at)), &l[1..], &mut e)?;
                    } else {
                        self.items(1, None, l, &mut e)?;
                    }
                }
                self.out[9].push(e);
            }
            "data" => {
                next("data");
                let mut l = &l[1 + l.get(1).is_some_and(|s| s.is_id()) as usize..];
                let mut d = Vec::new();
                let mut memory = 0;
                if l.first().is_some_and(|s| s.head() == "memory") {
                    memory = self.memories.get(&l[0].list()[1])?;
                    l = &l[1..];
                }
                if let Some(at @ List(_)) = l.first() {
                    let at = self.offset(at)?;
                    d.push(if memory != 0 { 2 } else { 0 });
                    if memory != 0 {
                        uleb(&mut d, memory as u64);
                    }
                    d.extend(at);
                    l = &l[1..];
                } else {
                    d.push(1);
                }
                bytes(&mut d, &strings(l));
                self.out[11].push(d);
            }
            k => {
                let kind = kinds.iter().position(|x| *x == k).ok_or(format!("unknown field {k}"))?;
                let index = next(kinds[kind]);
                let mut l = &l[1 + l.get(1).is_some_and(|s| s.is_id()) as usize..];
                while l.first().is_some_and(|s| s.head() == "export") {
                    let Sx::Str(name) = &l[0].list()[1] else { return Err("export".into()) };
                    self.export(name, kind, index);
                    l = &l[1..];
                }
                if l.first().is_some_and(|s| s.head() == "import") {
                    let i = l[0].list();
                    let (Sx::Str(a), Sx::Str(b)) = (&i[1], &i[2]) else { return Err("import".into()) };
                    return self.import(a, b, kind, &l[1..]);
                }
                match kind {
                    0 => self.func(l)?,
                    1 => self.table(l, index)?,
                    2 => {
                        if let Some(d) = l.iter().find(|s| s.head() == "data") {
                            let b = strings(&d.list()[1..]);
                            let pages = (b.len() as u64).div_ceil(65536);
                            let mut m = vec![1];
                            uleb(&mut m, pages);
                            uleb(&mut m, pages);
                            self.out[5].push(m);
                            let mut d = vec![0, 0x41, 0, 0x0B];
                            bytes(&mut d, &b);
                            self.out[11].push(d);
                        } else {
                            let mut m = Vec::new();
                            self.limits(l, &mut m)?;
                            self.out[5].push(m);
                        }
                    }
                    3 => {
                        let mut g = self.global_type(l.first().ok_or("global")?)?.to_vec();
                        g.extend(self.expr(&l[1..])?);
                        self.out[6].push(g);
                    }
                    _ => {
                        let t = self.type_use(l, &mut Vec::new())?.0;
                        let mut g = vec![0];
                        uleb(&mut g, t as u64);
                        self.out[13].push(g);
                    }
                }
            }
        }
        Ok(())
    }
    fn export(&mut self, name: &[u8], kind: usize, i: u32) {
        let mut e = Vec::new();
        bytes(&mut e, name);
        e.push(kind as u8);
        uleb(&mut e, i as u64);
        self.out[7].push(e);
    }
    fn import(&mut self, a: &[u8], b: &[u8], kind: usize, l: &[Sx]) -> Res<()> {
        let mut i = Vec::new();
        bytes(&mut i, a);
        bytes(&mut i, b);
        i.push(kind as u8);
        match kind {
            0 => uleb(&mut i, self.type_use(l, &mut Vec::new())?.0 as u64),
            1 => {
                let mut lim = Vec::new();
                let n = self.limits(l, &mut lim)?;
                i.push(val_type(l.get(n).ok_or("table type")?)?);
                i.extend(lim);
            }
            2 => {
                self.limits(l, &mut i)?;
            }
            3 => i.extend(self.global_type(l.first().ok_or("global")?)?),
            _ => {
                i.push(0);
                uleb(&mut i, self.type_use(l, &mut Vec::new())?.0 as u64);
            }
        }
        self.out[2].push(i);
        Ok(())
    }
    fn table(&mut self, l: &[Sx], index: u32) -> Res<()> {
        let mut t = Vec::new();
        if let Ok(ty) = val_type(&l[0]) {
            // The elements are given with the table.
            let items = &l[1].list()[1..];
            t.push(ty);
            t.push(1);
            uleb(&mut t, items.len() as u64);
            uleb(&mut t, items.len() as u64);
            self.out[4].push(t);
            let mut e = Vec::new();
            let mut at = vec![0x41, 0, 0x0B];
            at.truncate(3);
            let exprs = items.first().is_some_and(|s| !s.list().is_empty());
            if exprs {
                let mut all = vec![l[0].clone()];
                all.extend(items.iter().cloned());
                self.items(2, Some((index, at)), &all, &mut e)?;
            } else {
                let mut all = vec![Atom("func".into())];
                all.extend(items.iter().cloned());
                self.items(2, Some((index, at)), &all, &mut e)?;
            }
            self.out[9].push(e);
            return Ok(());
        }
        let mut lim = Vec::new();
        let n = self.limits(l, &mut lim)?;
        let ty = val_type(l.get(n).ok_or("table type")?)?;
        if l.len() > n + 1 {
            t.extend([0x40, 0]);
        }
        t.push(ty);
        t.extend(lim);
        if l.len() > n + 1 {
            t.extend(self.expr(&l[n + 1..])?);
        }
        self.out[4].push(t);
        Ok(())
    }
    /// The rest of an element segment. `mode`: 0 active, 1 passive, 2 active with a table, 3 declared.
    fn items(&mut self, mode: u8, active: Option<(u32, Vec<u8>)>, l: &[Sx], out: &mut Vec<u8>) -> Res<()> {
        let ty = l.first().and_then(|s| val_type(s).ok());
        let short = mode == 0 && ty.is_none_or(|t| t == 0x70);
        out.push(if short { 0 } else if mode == 0 { 2 } else { mode } | if ty.is_some() { 4 } else { 0 });
        if let Some((t, at)) = active {
            if !short {
                uleb(out, t as u64);
            }
            out.extend(at);
        }
        let l = if ty.is_some() || l.first().is_some_and(|s| s.atom() == "func") { &l[1..] } else { l };
        if !short {
            out.push(ty.unwrap_or(0));
        }
        uleb(out, l.len() as u64);
        for s in l {
            if ty.is_none() {
                uleb(out, self.funcs.get(s)? as u64);
            } else if s.head() == "item" {
                out.extend(self.expr(&s.list()[1..])?);
            } else {
                out.extend(self.expr(std::slice::from_ref(s))?);
            }
        }
        Ok(())
    }
    fn func(&mut self, l: &[Sx]) -> Res<()> {
        let mut names = Vec::new();
        let (t, n) = self.type_use(l, &mut names)?;
        let mut f = Vec::new();
        uleb(&mut f, t as u64);
        self.out[3].push(f);
        let mut locals = Names::default();
        for n in &names {
            locals.add(n.as_deref());
        }
        let mut l = &l[n..];
        let mut types = Vec::new();
        while l.first().is_some_and(|s| s.head() == "local") {
            let p = &l[0].list()[1..];
            if p.first().is_some_and(|s| s.is_id()) {
                locals.add(Some(p[0].atom()));
                types.push(val_type(&p[1])?);
            } else {
                for t in p {
                    locals.add(None);
                    types.push(val_type(t)?);
                }
            }
            l = &l[1..];
        }
        let mut b = Vec::new();
        uleb(&mut b, types.len() as u64);
        for t in types {
            b.extend([1, t]);
        }
        Body { m: self, locals, labels: vec![None], out: &mut b }.seq(l)?;
        b.push(0x0B);
        let mut body = Vec::new();
        bytes(&mut body, &b);
        self.out[10].push(body);
        Ok(())
    }
    fn finish(mut self) -> Vec<u8> {
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        self.out[1] = self
            .types
            .iter()
            .map(|(p, r)| {
                let mut t = vec![0x60];
                bytes(&mut t, p);
                bytes(&mut t, r);
                t
            })
            .collect();
        for id in [1, 2, 3, 4, 5, 13, 6, 7, 8, 9, 12, 10, 11] {
            let mut s = Vec::new();
            match id {
                8 => {
                    let Some(f) = self.start else { continue };
                    uleb(&mut s, f as u64);
                }
                12 => {
                    if !self.uses_data {
                        continue;
                    }
                    uleb(&mut s, self.out[11].len() as u64);
                }
                _ => {
                    if self.out[id].is_empty() {
                        continue;
                    }
                    uleb(&mut s, self.out[id].len() as u64);
                    self.out[id].iter().for_each(|x| s.extend(x));
                }
            }
            out.push(id as u8);
            bytes(&mut out, &s);
        }
        out
    }
}
fn strings(l: &[Sx]) -> Vec<u8> {
    l.iter().flat_map(|s| if let Sx::Str(b) = s { b.clone() } else { Vec::new() }).collect()
}

// ----- instructions -----

struct Body<'a> {
    m: &'a mut Mod,
    locals: Names,
    labels: Vec<Option<String>>,
    out: &'a mut Vec<u8>,
}

impl Body<'_> {
    fn seq(&mut self, l: &[Sx]) -> Res<()> {
        let mut i = 0;
        while i < l.len() {
            match &l[i] {
                List(_) => {
                    self.folded(&l[i])?;
                    i += 1;
                }
                Atom(a) => i += 1 + self.plain(a, &l[i + 1..])?,
                Sx::Str(_) => return Err("unexpected string".into()),
            }
        }
        Ok(())
    }
    fn label(&self, s: &Sx) -> Res<u64> {
        let a = s.atom();
        if a.starts_with('$') {
            let at = self.labels.iter().rev().position(|l| l.as_deref() == Some(a));
            return at.map(|i| i as u64).ok_or(format!("unknown label {a}"));
        }
        int(a).map(|i| i as u64)
    }
    /// A label's name and the type of a block. Gives how much of the list it took.
    fn block_type(&mut self, l: &[Sx]) -> Res<usize> {
        let named = l.first().is_some_and(|s| s.is_id());
        self.labels.push(named.then(|| l[0].atom().into()));
        let l = &l[named as usize..];
        if l.first().is_some_and(|s| s.head() == "type") {
            let (t, n) = self.m.type_use(l, &mut Vec::new())?;
            sleb(self.out, t as i64);
            return Ok(n + named as usize);
        }
        let (sig, n) = self.m.sig(l, &mut Vec::new())?;
        match (&sig.0[..], &sig.1[..]) {
            ([], []) => self.out.push(0x40),
            ([], [t]) => self.out.push(*t),
            _ => {
                let t = self.m.type_of(sig);
                sleb(self.out, t as i64);
            }
        }
        Ok(n + named as usize)
    }
    fn catches(&mut self, l: &[Sx]) -> Res<usize> {
        let kinds = ["catch", "catch_ref", "catch_all", "catch_all_ref"];
        let n = l.iter().take_while(|s| kinds.contains(&s.head())).count();
        uleb(self.out, n as u64);
        for c in &l[..n] {
            let k = kinds.iter().position(|k| *k == c.head()).unwrap();
            self.out.push(k as u8);
            let c = &c.list()[1..];
            // The labels count from outside of the block.
            let own = self.labels.pop();
            if k < 2 {
                uleb(self.out, self.m.tags.get(&c[0])? as u64);
            }
            let to = self.label(&c[c.len() - 1]);
            self.labels.extend(own);
            uleb(self.out, to?);
        }
        Ok(n)
    }
    fn folded(&mut self, s: &Sx) -> Res<()> {
        let l = &s.list()[1..];
        match s.head() {
            "block" | "loop" | "try_table" => {
                self.out.push([0x02, 0x03, 0x1F][["block", "loop", "try_table"].iter().position(|k| *k == s.head()).unwrap()]);
                let mut n = self.block_type(l)?;
                if s.head() == "try_table" {
                    n += self.catches(&l[n..])?;
                }
                self.seq(&l[n..])?;
                self.labels.pop();
                self.out.push(0x0B);
            }
            "if" => {
                // The condition is written before the block, but its label is not visible there.
                let then = l.iter().position(|s| s.head() == "then").ok_or("if without then")?;
                let first = l[..then].iter().position(|s| !s.is_id() && !matches!(s.head(), "type" | "param" | "result")).unwrap_or(then);
                self.seq(&l[first..then])?;
                self.out.push(0x04);
                self.block_type(&l[..first])?;
                self.seq(&l[then].list()[1..])?;
                if let Some(e) = l.get(then + 1).filter(|e| e.list().len() > 1) {
                    self.out.push(0x05);
                    self.seq(&e.list()[1..])?;
                }
                self.labels.pop();
                self.out.push(0x0B);
            }
            "try" => {
                self.out.push(0x06);
                let n = self.block_type(l)?;
                let mut open = true;
                for part in &l[n..] {
                    let p = &part.list()[1..];
                    match part.head() {
                        "do" => self.seq(p)?,
                        "catch" => {
                            self.out.push(0x07);
                            uleb(self.out, self.m.tags.get(&p[0])? as u64);
                            self.seq(&p[1..])?;
                        }
                        "catch_all" => {
                            self.out.push(0x19);
                            self.seq(p)?;
                        }
                        "delegate" => {
                            let own = self.labels.pop();
                            let to = self.label(&p[0])?;
                            self.labels.extend(own);
                            self.out.push(0x18);
                            uleb(self.out, to);
                            open = false;
                        }
                        k => return Err(format!("{k} in try")),
                    }
                }
                self.labels.pop();
                if open {
                    self.out.push(0x0B);
                }
            }
            head => {
                // Operands come first, then the instruction with its immediates.
                let imm = l.iter().take_while(|s| !matches!(s, List(_)) || matches!(s.head(), "type" | "param" | "result" | "ref")).count();
                self.seq(&l[imm..])?;
                let used = self.plain(head, &l[..imm])?;
                if used != imm {
                    return Err(format!("unexpected token after {head}"));
                }
            }
        }
        Ok(())
    }
    fn memarg(&mut self, l: &[Sx], natural: u32) -> Res<usize> {
        let (mut offset, mut align, mut n, mut memory) = (0, natural as u64, 0, 0);
        if l.first().is_some_and(|s| s.is_id()) {
            memory = self.m.memories.get(&l[0])?;
            n += 1;
        }
        if let Some(o) = l.get(n).and_then(|s| s.atom().strip_prefix("offset=")) {
            offset = int(o)? as u64;
            n += 1;
        }
        if let Some(a) = l.get(n).and_then(|s| s.atom().strip_prefix("align=")) {
            let a = int(a)? as u64;
            if !a.is_power_of_two() {
                return Err("alignment".into());
            }
            align = a.trailing_zeros() as u64;
            n += 1;
        }
        if offset > u32::MAX as u64 {
            return Err("offset out of range".into());
        }
        if memory != 0 {
            align |= 64;
        }
        uleb(self.out, align);
        if memory != 0 {
            uleb(self.out, memory as u64);
        }
        uleb(self.out, offset);
        Ok(n)
    }
    /// Writes one instruction. Gives how many of the following tokens it took.
    fn plain(&mut self, name: &str, l: &[Sx]) -> Res<usize> {
        let arg = |i: usize| l.get(i).ok_or(format!("{name}: missing operand"));
        let is_index = |i: usize| l.get(i).is_some_and(|s| s.is_id() || s.atom().starts_with(|c: char| c.is_ascii_digit()));
        Ok(match name {
            "block" | "loop" | "if" | "try" | "try_table" => {
                self.out.push(match name {
                    "block" => 2,
                    "loop" => 3,
                    "if" => 4,
                    "try" => 6,
                    _ => 0x1F,
                });
                let mut n = self.block_type(l)?;
                if name == "try_table" {
                    n += self.catches(&l[n..])?;
                }
                n
            }
            "else" | "end" | "catch_all" => {
                self.out.push(match name {
                    "else" => 5,
                    "end" => 0x0B,
                    _ => 0x19,
                });
                let own = self.labels.last().ok_or("end without block")?;
                let named = name != "catch_all" && l.first().is_some_and(|s| s.is_id());
                if named && own.as_deref() != Some(l[0].atom()) {
                    return Err("mismatching label".into());
                }
                if name == "end" {
                    self.labels.pop();
                }
                named as usize
            }
            "catch" => {
                self.out.push(7);
                uleb(self.out, self.m.tags.get(arg(0)?)? as u64);
                1
            }
            "delegate" => {
                self.labels.pop();
                self.out.push(0x18);
                uleb(self.out, self.label(arg(0)?)?);
                1
            }
            "br" | "br_if" | "rethrow" => {
                self.out.push(match name {
                    "br" => 0x0C,
                    "br_if" => 0x0D,
                    _ => 9,
                });
                uleb(self.out, self.label(arg(0)?)?);
                1
            }
            "br_table" => {
                let n = (0..).take_while(|&i| is_index(i)).count();
                self.out.push(0x0E);
                uleb(self.out, n.checked_sub(1).ok_or("br_table")? as u64);
                for s in &l[..n] {
                    uleb(self.out, self.label(s)?);
                }
                n
            }
            "throw" => {
                self.out.push(8);
                uleb(self.out, self.m.tags.get(arg(0)?)? as u64);
                1
            }
            "call" | "return_call" | "ref.func" => {
                self.out.push(match name {
                    "call" => 0x10,
                    "return_call" => 0x12,
                    _ => 0xD2,
                });
                uleb(self.out, self.m.funcs.get(arg(0)?)? as u64);
                1
            }
            "call_indirect" | "return_call_indirect" => {
                let table = if is_index(0) { Some(self.m.tables.get(&l[0])?) } else { None };
                let skip = table.is_some() as usize;
                let mut names = Vec::new();
                let (t, n) = self.m.type_use(&l[skip..], &mut names)?;
                if names.iter().any(|n| n.is_some()) {
                    return Err("unexpected token".into());
                }
                self.out.push(if name == "call_indirect" { 0x11 } else { 0x13 });
                uleb(self.out, t as u64);
                uleb(self.out, table.unwrap_or(0) as u64);
                skip + n
            }
            "select" => {
                let mut types = Vec::new();
                let n = l.iter().take_while(|s| s.head() == "result").count();
                for s in &l[..n] {
                    for t in &s.list()[1..] {
                        types.push(val_type(t)?);
                    }
                }
                if n == 0 {
                    self.out.push(0x1B);
                } else {
                    self.out.push(0x1C);
                    bytes(self.out, &types);
                }
                n
            }
            "local.get" | "local.set" | "local.tee" => {
                self.out.push(0x20 + ["local.get", "local.set", "local.tee"].iter().position(|n| *n == name).unwrap() as u8);
                uleb(self.out, self.locals.get(arg(0)?)? as u64);
                1
            }
            "global.get" | "global.set" => {
                self.out.push(if name == "global.get" { 0x23 } else { 0x24 });
                uleb(self.out, self.m.globals.get(arg(0)?)? as u64);
                1
            }
            "table.get" | "table.set" => {
                self.out.push(if name == "table.get" { 0x25 } else { 0x26 });
                let named = is_index(0);
                uleb(self.out, if named { self.m.tables.get(&l[0])? } else { 0 } as u64);
                named as usize
            }
            "table.size" | "table.grow" | "table.fill" => {
                self.out.push(0xFC);
                uleb(self.out, match name {
                    "table.grow" => 15,
                    "table.size" => 16,
                    _ => 17,
                });
                let named = is_index(0);
                uleb(self.out, if named { self.m.tables.get(&l[0])? } else { 0 } as u64);
                named as usize
            }
            "table.copy" => {
                self.out.extend([0xFC, 14]);
                let two = is_index(0) && is_index(1);
                for i in 0..2 {
                    uleb(self.out, if two { self.m.tables.get(&l[i])? } else { 0 } as u64);
                }
                two as usize * 2
            }
            "table.init" => {
                self.out.extend([0xFC, 12]);
                let two = is_index(1);
                uleb(self.out, self.m.elems.get(arg(two as usize)?)? as u64);
                uleb(self.out, if two { self.m.tables.get(&l[0])? } else { 0 } as u64);
                1 + two as usize
            }
            "elem.drop" => {
                self.out.extend([0xFC, 13]);
                uleb(self.out, self.m.elems.get(arg(0)?)? as u64);
                1
            }
            "memory.size" | "memory.grow" => {
                self.out.push(if name == "memory.size" { 0x3F } else { 0x40 });
                let named = is_index(0);
                uleb(self.out, if named { self.m.memories.get(&l[0])? } else { 0 } as u64);
                named as usize
            }
            "memory.fill" => {
                self.out.extend([0xFC, 11]);
                let named = is_index(0);
                uleb(self.out, if named { self.m.memories.get(&l[0])? } else { 0 } as u64);
                named as usize
            }
            "memory.copy" => {
                self.out.extend([0xFC, 10]);
                let two = is_index(0) && is_index(1);
                for i in 0..2 {
                    uleb(self.out, if two { self.m.memories.get(&l[i])? } else { 0 } as u64);
                }
                two as usize * 2
            }
            "memory.init" => {
                self.m.uses_data = true;
                self.out.extend([0xFC, 8]);
                let two = is_index(1);
                uleb(self.out, self.m.datas.get(arg(two as usize)?)? as u64);
                uleb(self.out, if two { self.m.memories.get(&l[0])? } else { 0 } as u64);
                1 + two as usize
            }
            "data.drop" => {
                self.m.uses_data = true;
                self.out.extend([0xFC, 9]);
                uleb(self.out, self.m.datas.get(arg(0)?)? as u64);
                1
            }
            "ref.null" => {
                self.out.push(0xD0);
                self.out.push(heap_type(arg(0)?)?);
                1
            }
            "i32.const" => {
                let v = int(arg(0)?.atom())?;
                if !(-(1 << 31)..1 << 32).contains(&v) {
                    return Err("constant out of range".into());
                }
                self.out.push(0x41);
                sleb(self.out, v as i32 as i64);
                1
            }
            "i64.const" => {
                let v = int(arg(0)?.atom())?;
                if !(-(1 << 63)..1 << 64).contains(&v) {
                    return Err("constant out of range".into());
                }
                self.out.push(0x42);
                sleb(self.out, v as i64);
                1
            }
            "f32.const" => {
                self.out.push(0x43);
                self.out.extend(f32_bits(arg(0)?.atom())?.to_le_bytes());
                1
            }
            "f64.const" => {
                self.out.push(0x44);
                self.out.extend(f64_bits(arg(0)?.atom())?.to_le_bytes());
                1
            }
            "v128.const" => {
                let (b, n) = v128(l)?;
                self.out.extend([0xFD, 12]);
                self.out.extend(b);
                n
            }
            "i8x16.shuffle" => {
                self.out.extend([0xFD, 13]);
                for i in 0..16 {
                    self.out.push(int(arg(i)?.atom())? as u8);
                }
                16
            }
            _ => {
                if let Some(i) = MEMORY.split_whitespace().position(|n| n == name) {
                    self.out.push(0x28 + i as u8);
                    let bits = [2, 3, 2, 3, 0, 0, 1, 1, 0, 0, 1, 1, 2, 2, 2, 3, 2, 3, 0, 1, 0, 1, 2][i];
                    return self.memarg(l, bits);
                }
                if name.contains("atomic.") {
                    return self.atomic(name, l);
                }
                if let Some(i) = NUMERIC.split_whitespace().position(|n| n == name) {
                    self.out.push(0x45 + i as u8);
                    return Ok(0);
                }
                if let Some(i) = SATURATING.split_whitespace().position(|n| n == name) {
                    self.out.extend([0xFC, i as u8]);
                    return Ok(0);
                }
                if let Some(b) = [("unreachable", 0), ("nop", 1), ("return", 0x0F), ("drop", 0x1A), ("throw_ref", 0x0A), ("ref.is_null", 0xD1)].iter().find(|b| b.0 == name) {
                    self.out.push(b.1);
                    return Ok(0);
                }
                let i = SIMD.split_whitespace().position(|n| n == name).ok_or(format!("unknown operator {name}"))? as u64;
                self.out.push(0xFD);
                uleb(self.out, i);
                match i {
                    0 | 11 => self.memarg(l, 4)?,
                    1..=6 | 10 | 93 => self.memarg(l, 3)?,
                    7 => self.memarg(l, 0)?,
                    8 => self.memarg(l, 1)?,
                    9 | 92 => self.memarg(l, 2)?,
                    21..=34 => {
                        self.out.push(int(arg(0)?.atom())? as u8);
                        1
                    }
                    84..=91 => {
                        let n = if is_index(0) && l.len() > 1 && (is_index(1) || l[1].atom().contains('=')) { 1 } else { 0 };
                        let n = if n == 1 && !l[0].is_id() { 0 } else { n };
                        let used = self.memarg(&l[n..], (i as u32 - 84) % 4)? + n;
                        self.out.push(int(arg(used)?.atom())? as u8);
                        used + 1
                    }
                    _ => 0,
                }
            }
        })
    }
}

impl Body<'_> {
    fn atomic(&mut self, name: &str, l: &[Sx]) -> Res<usize> {
        self.out.push(0xFE);
        if name == "atomic.fence" {
            self.out.extend([3, 0]);
            return Ok(0);
        }
        let rest = name.split_once("atomic.").unwrap().1;
        let (kind, bits) = match rest {
            "notify" => (0, 2),
            "wait32" => (1, 2),
            "wait64" => (2, 3),
            _ => {
                let width = [("8", 0), ("16", 1), ("32", 2)].into_iter().find(|w| rest.trim_end_matches("_u").split('.').any(|p| p.ends_with(w.0)));
                let wide = name.starts_with("i64");
                let place = match (wide, width) {
                    (false, None) => (0, 2),
                    (true, None) => (1, 3),
                    (_, Some((_, b))) => (2 + b + wide as u8 * 2, b),
                };
                let what = rest.trim_end_matches("_u").trim_start_matches(|c: char| c.is_ascii_digit());
                let verb = what.rsplit('.').next().unwrap().trim_end_matches(|c: char| c.is_ascii_digit());
                let group = ["load", "store", "add", "sub", "and", "or", "xor", "xchg", "cmpxchg"].iter().position(|g| *g == verb).ok_or(format!("unknown operator {name}"))?;
                (0x10 + 7 * group as u8 + place.0, place.1 as u32)
            }
        };
        self.out.push(kind);
        self.memarg(l, bits)
    }
}

const MEMORY: &str = "i32.load i64.load f32.load f64.load i32.load8_s i32.load8_u i32.load16_s i32.load16_u i64.load8_s \
    i64.load8_u i64.load16_s i64.load16_u i64.load32_s i64.load32_u i32.store i64.store f32.store f64.store i32.store8 \
    i32.store16 i64.store8 i64.store16 i64.store32";
const NUMERIC: &str = "i32.eqz i32.eq i32.ne i32.lt_s i32.lt_u i32.gt_s i32.gt_u i32.le_s i32.le_u i32.ge_s i32.ge_u \
    i64.eqz i64.eq i64.ne i64.lt_s i64.lt_u i64.gt_s i64.gt_u i64.le_s i64.le_u i64.ge_s i64.ge_u \
    f32.eq f32.ne f32.lt f32.gt f32.le f32.ge f64.eq f64.ne f64.lt f64.gt f64.le f64.ge \
    i32.clz i32.ctz i32.popcnt i32.add i32.sub i32.mul i32.div_s i32.div_u i32.rem_s i32.rem_u i32.and i32.or i32.xor \
    i32.shl i32.shr_s i32.shr_u i32.rotl i32.rotr \
    i64.clz i64.ctz i64.popcnt i64.add i64.sub i64.mul i64.div_s i64.div_u i64.rem_s i64.rem_u i64.and i64.or i64.xor \
    i64.shl i64.shr_s i64.shr_u i64.rotl i64.rotr \
    f32.abs f32.neg f32.ceil f32.floor f32.trunc f32.nearest f32.sqrt f32.add f32.sub f32.mul f32.div f32.min f32.max f32.copysign \
    f64.abs f64.neg f64.ceil f64.floor f64.trunc f64.nearest f64.sqrt f64.add f64.sub f64.mul f64.div f64.min f64.max f64.copysign \
    i32.wrap_i64 i32.trunc_f32_s i32.trunc_f32_u i32.trunc_f64_s i32.trunc_f64_u i64.extend_i32_s i64.extend_i32_u \
    i64.trunc_f32_s i64.trunc_f32_u i64.trunc_f64_s i64.trunc_f64_u f32.convert_i32_s f32.convert_i32_u f32.convert_i64_s \
    f32.convert_i64_u f32.demote_f64 f64.convert_i32_s f64.convert_i32_u f64.convert_i64_s f64.convert_i64_u f64.promote_f32 \
    i32.reinterpret_f32 i64.reinterpret_f64 f32.reinterpret_i32 f64.reinterpret_i64 \
    i32.extend8_s i32.extend16_s i64.extend8_s i64.extend16_s i64.extend32_s";
const SATURATING: &str = "i32.trunc_sat_f32_s i32.trunc_sat_f32_u i32.trunc_sat_f64_s i32.trunc_sat_f64_u i64.trunc_sat_f32_s \
    i64.trunc_sat_f32_u i64.trunc_sat_f64_s i64.trunc_sat_f64_u";
const SIMD: &str = "v128.load v128.load8x8_s v128.load8x8_u v128.load16x4_s v128.load16x4_u v128.load32x2_s v128.load32x2_u \
    v128.load8_splat v128.load16_splat v128.load32_splat v128.load64_splat v128.store v128.const i8x16.shuffle i8x16.swizzle \
    i8x16.splat i16x8.splat i32x4.splat i64x2.splat f32x4.splat f64x2.splat \
    i8x16.extract_lane_s i8x16.extract_lane_u i8x16.replace_lane i16x8.extract_lane_s i16x8.extract_lane_u i16x8.replace_lane \
    i32x4.extract_lane i32x4.replace_lane i64x2.extract_lane i64x2.replace_lane f32x4.extract_lane f32x4.replace_lane \
    f64x2.extract_lane f64x2.replace_lane \
    i8x16.eq i8x16.ne i8x16.lt_s i8x16.lt_u i8x16.gt_s i8x16.gt_u i8x16.le_s i8x16.le_u i8x16.ge_s i8x16.ge_u \
    i16x8.eq i16x8.ne i16x8.lt_s i16x8.lt_u i16x8.gt_s i16x8.gt_u i16x8.le_s i16x8.le_u i16x8.ge_s i16x8.ge_u \
    i32x4.eq i32x4.ne i32x4.lt_s i32x4.lt_u i32x4.gt_s i32x4.gt_u i32x4.le_s i32x4.le_u i32x4.ge_s i32x4.ge_u \
    f32x4.eq f32x4.ne f32x4.lt f32x4.gt f32x4.le f32x4.ge f64x2.eq f64x2.ne f64x2.lt f64x2.gt f64x2.le f64x2.ge \
    v128.not v128.and v128.andnot v128.or v128.xor v128.bitselect v128.any_true \
    v128.load8_lane v128.load16_lane v128.load32_lane v128.load64_lane v128.store8_lane v128.store16_lane v128.store32_lane \
    v128.store64_lane v128.load32_zero v128.load64_zero f32x4.demote_f64x2_zero f64x2.promote_low_f32x4 \
    i8x16.abs i8x16.neg i8x16.popcnt i8x16.all_true i8x16.bitmask i8x16.narrow_i16x8_s i8x16.narrow_i16x8_u \
    f32x4.ceil f32x4.floor f32x4.trunc f32x4.nearest i8x16.shl i8x16.shr_s i8x16.shr_u i8x16.add i8x16.add_sat_s i8x16.add_sat_u \
    i8x16.sub i8x16.sub_sat_s i8x16.sub_sat_u f64x2.ceil f64x2.floor i8x16.min_s i8x16.min_u i8x16.max_s i8x16.max_u \
    f64x2.trunc i8x16.avgr_u i16x8.extadd_pairwise_i8x16_s i16x8.extadd_pairwise_i8x16_u i32x4.extadd_pairwise_i16x8_s \
    i32x4.extadd_pairwise_i16x8_u \
    i16x8.abs i16x8.neg i16x8.q15mulr_sat_s i16x8.all_true i16x8.bitmask i16x8.narrow_i32x4_s i16x8.narrow_i32x4_u \
    i16x8.extend_low_i8x16_s i16x8.extend_high_i8x16_s i16x8.extend_low_i8x16_u i16x8.extend_high_i8x16_u \
    i16x8.shl i16x8.shr_s i16x8.shr_u i16x8.add i16x8.add_sat_s i16x8.add_sat_u i16x8.sub i16x8.sub_sat_s i16x8.sub_sat_u \
    f64x2.nearest i16x8.mul i16x8.min_s i16x8.min_u i16x8.max_s i16x8.max_u - i16x8.avgr_u \
    i16x8.extmul_low_i8x16_s i16x8.extmul_high_i8x16_s i16x8.extmul_low_i8x16_u i16x8.extmul_high_i8x16_u \
    i32x4.abs i32x4.neg - i32x4.all_true i32x4.bitmask - - \
    i32x4.extend_low_i16x8_s i32x4.extend_high_i16x8_s i32x4.extend_low_i16x8_u i32x4.extend_high_i16x8_u \
    i32x4.shl i32x4.shr_s i32x4.shr_u i32x4.add - - i32x4.sub - - - i32x4.mul i32x4.min_s i32x4.min_u i32x4.max_s i32x4.max_u \
    i32x4.dot_i16x8_s - i32x4.extmul_low_i16x8_s i32x4.extmul_high_i16x8_s i32x4.extmul_low_i16x8_u i32x4.extmul_high_i16x8_u \
    i64x2.abs i64x2.neg - i64x2.all_true i64x2.bitmask - - \
    i64x2.extend_low_i32x4_s i64x2.extend_high_i32x4_s i64x2.extend_low_i32x4_u i64x2.extend_high_i32x4_u \
    i64x2.shl i64x2.shr_s i64x2.shr_u i64x2.add - - i64x2.sub - - - i64x2.mul \
    i64x2.eq i64x2.ne i64x2.lt_s i64x2.gt_s i64x2.le_s i64x2.ge_s \
    i64x2.extmul_low_i32x4_s i64x2.extmul_high_i32x4_s i64x2.extmul_low_i32x4_u i64x2.extmul_high_i32x4_u \
    f32x4.abs f32x4.neg - f32x4.sqrt f32x4.add f32x4.sub f32x4.mul f32x4.div f32x4.min f32x4.max f32x4.pmin f32x4.pmax \
    f64x2.abs f64x2.neg - f64x2.sqrt f64x2.add f64x2.sub f64x2.mul f64x2.div f64x2.min f64x2.max f64x2.pmin f64x2.pmax \
    i32x4.trunc_sat_f32x4_s i32x4.trunc_sat_f32x4_u f32x4.convert_i32x4_s f32x4.convert_i32x4_u \
    i32x4.trunc_sat_f64x2_s_zero i32x4.trunc_sat_f64x2_u_zero f64x2.convert_low_i32x4_s f64x2.convert_low_i32x4_u \
    i8x16.relaxed_swizzle i32x4.relaxed_trunc_f32x4_s i32x4.relaxed_trunc_f32x4_u i32x4.relaxed_trunc_f64x2_s_zero \
    i32x4.relaxed_trunc_f64x2_u_zero f32x4.relaxed_madd f32x4.relaxed_nmadd f64x2.relaxed_madd f64x2.relaxed_nmadd \
    i8x16.relaxed_laneselect i16x8.relaxed_laneselect i32x4.relaxed_laneselect i64x2.relaxed_laneselect \
    f32x4.relaxed_min f32x4.relaxed_max f64x2.relaxed_min f64x2.relaxed_max i16x8.relaxed_q15mulr_s \
    i16x8.relaxed_dot_i8x16_i7x16_s i32x4.relaxed_dot_i8x16_i7x16_add_s";
