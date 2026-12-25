//! JavaScript strings: sequences of UTF-16 units, held as Latin-1 when possible.

use std::fmt;
use std::rc::Rc;

/// The longest Latin-1 string held without an allocation of its own.
pub const INLINE: usize = 22;
/// The limit of the length of a string, as in Chrome (2^29-24).
pub const MAX_LEN: usize = (1 << 29) - 24;

/// A string that does not change. Cloning is cheap. Invariant: `Wide` has at least one character outside of Latin-1.
#[derive(Clone)]
pub enum JsStr {
    Inline { len: u8, buf: [u8; INLINE] },
    Latin1(Rc<[u8]>),
    Wide(Rc<[u16]>),
    /// A large part of another string, which is not copied.
    Part(Rc<Part>),
}
pub struct Part {
    /// `Latin1` or `Wide`.
    whole: JsStr,
    from: u32,
    to: u32,
}
/// A part keeps the whole alive, so only one that has at least a quarter of it is not copied. Eating a long string
/// from the front, `s = s.slice(n)`, then takes linear time, and the memory wasted has a limit.
const PART_WASTE: usize = 4;
const PART_MIN: usize = 64;

#[derive(Clone, Copy)]
pub enum View<'a> {
    L(&'a [u8]),
    W(&'a [u16]),
}

impl Default for JsStr {
    fn default() -> JsStr {
        JsStr::empty()
    }
}
impl JsStr {
    pub fn empty() -> JsStr {
        JsStr::Inline { len: 0, buf: [0; INLINE] }
    }
    pub fn latin1(b: &[u8]) -> JsStr {
        if b.len() <= INLINE {
            let mut buf = [0; INLINE];
            buf[..b.len()].copy_from_slice(b);
            JsStr::Inline { len: b.len() as u8, buf }
        } else {
            JsStr::Latin1(b.into())
        }
    }
    pub fn wide(u: &[u16]) -> JsStr {
        if u.iter().all(|&c| c < 256) {
            let b: Vec<u8> = u.iter().map(|&c| c as u8).collect();
            JsStr::latin1(&b)
        } else {
            JsStr::Wide(u.into())
        }
    }
    pub fn from_view(v: View) -> JsStr {
        match v {
            View::L(b) => JsStr::latin1(b),
            View::W(u) => JsStr::wide(u),
        }
    }
    #[inline]
    pub fn view(&self) -> View<'_> {
        if let JsStr::Inline { len, buf } = self {
            return View::L(&buf[..(*len as usize).min(INLINE)]);
        }
        match self {
            JsStr::Inline { .. } => View::L(&[]),
            JsStr::Latin1(b) => View::L(b),
            JsStr::Wide(u) => View::W(u),
            JsStr::Part(p) => p.view(),
        }
    }
    #[inline]
    pub fn len(&self) -> usize {
        if let JsStr::Inline { len, .. } = self { *len as usize } else { self.view().len() }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    #[inline]
    pub fn at(&self, i: usize) -> u16 {
        self.view().at(i)
    }
    pub fn slice(&self, from: usize, to: usize) -> JsStr {
        if from == 0 && to == self.len() {
            return self.clone();
        }
        let part = self.view().slice(from, to);
        let (whole, skip) = match self {
            JsStr::Part(p) => (&p.whole, p.from as usize),
            s => (s, 0),
        };
        let shared = part.len() >= PART_MIN
            && part.len() * PART_WASTE >= whole.len()
            // A part of a wide string may have only Latin-1 characters and must be stored as such.
            && match part {
                View::L(_) => true,
                View::W(u) => u.iter().any(|&c| c > 255),
            };
        if shared {
            let (from, to) = ((skip + from) as u32, (skip + to) as u32);
            return JsStr::Part(Rc::new(Part { whole: whole.clone(), from, to }));
        }
        JsStr::from_view(part)
    }
    pub fn to_vec16(&self) -> Vec<u16> {
        self.view().iter().collect()
    }
    /// Memory besides the entry itself.
    pub fn heap_bytes(&self) -> usize {
        match self {
            JsStr::Inline { .. } => 0,
            JsStr::Latin1(b) => b.len() + 16,
            JsStr::Wide(u) => u.len() * 2 + 16,
            JsStr::Part(_) => size_of::<Part>() + 16,
        }
    }
}

impl Part {
    fn view(&self) -> View<'_> {
        let range = self.from as usize..self.to as usize;
        match &self.whole {
            JsStr::Latin1(b) => View::L(&b[range]),
            JsStr::Wide(u) => View::W(&u[range]),
            _ => View::L(&[]),
        }
    }
}

impl<'a> View<'a> {
    #[inline]
    pub fn len(self) -> usize {
        match self {
            View::L(b) => b.len(),
            View::W(u) => u.len(),
        }
    }
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
    #[inline]
    pub fn at(self, i: usize) -> u16 {
        match self {
            View::L(b) => b[i] as u16,
            View::W(u) => u[i],
        }
    }
    pub fn slice(self, from: usize, to: usize) -> View<'a> {
        match self {
            View::L(b) => View::L(&b[from..to]),
            View::W(u) => View::W(&u[from..to]),
        }
    }
    pub fn iter(self) -> impl DoubleEndedIterator<Item = u16> + ExactSizeIterator + 'a {
        (0..self.len()).map(move |i| self.at(i))
    }
    /// The Unicode character from the position `i` and the number of units it takes.
    pub fn code_point(self, i: usize) -> (u32, usize) {
        let a = self.at(i) as u32;
        if (0xD800..0xDC00).contains(&a) && i + 1 < self.len() {
            let b = self.at(i + 1) as u32;
            if (0xDC00..0xE000).contains(&b) {
                return (0x10000 + ((a - 0xD800) << 10) + (b - 0xDC00), 2);
            }
        }
        (a, 1)
    }
    pub fn code_points(self) -> impl Iterator<Item = u32> + 'a {
        let mut i = 0;
        std::iter::from_fn(move || {
            (i < self.len()).then(|| {
                let (c, n) = self.code_point(i);
                i += n;
                c
            })
        })
    }
    /// A hash that does not depend on the way of storing.
    pub fn hash(self) -> u32 {
        match self {
            View::L(b) => hash_units(b.iter().map(|&c| c as u16)),
            View::W(u) => hash_units(u.iter().copied()),
        }
    }
    pub fn eq(self, o: View) -> bool {
        match (self, o) {
            (View::L(a), View::L(b)) => a == b,
            (View::W(a), View::W(b)) => a == b,
            (a, b) => a.len() == b.len() && a.iter().eq(b.iter()),
        }
    }
    pub fn cmp(self, o: View) -> std::cmp::Ordering {
        match (self, o) {
            (View::L(a), View::L(b)) => a.cmp(b),
            (a, b) => a.iter().cmp(b.iter()),
        }
    }
    pub fn eq_ascii(self, s: &str) -> bool {
        self.eq(View::L(s.as_bytes()))
    }
    /// The first place of `n` from the position `from`.
    #[inline]
    pub fn find(self, n: View, from: usize) -> Option<usize> {
        if from + n.len() > self.len() { None } else { self.find_shorter(n, from) }
    }
    /// The same when there is enough room for `n`.
    fn find_shorter(self, n: View, from: usize) -> Option<usize> {
        let (hl, nl) = (self.len(), n.len());
        if nl == 0 {
            return Some(from);
        }
        if let (View::L(h), View::L(n)) = (self, n) {
            // We look for the first byte, and compare the rest as a block.
            let mut i = from;
            while i + nl <= hl {
                let k = h[i..=hl - nl].iter().position(|&c| c == n[0])?;
                i += k;
                if &h[i..i + nl] == n {
                    return Some(i);
                }
                i += 1;
            }
            return None;
        }
        let first = n.at(0);
        (from..=hl - nl).find(|&i| self.at(i) == first && self.slice(i, i + nl).eq(n))
    }
    pub fn rfind(self, n: View, from: usize) -> Option<usize> {
        if n.len() > self.len() {
            return None;
        }
        (0..=from.min(self.len() - n.len())).rev().find(|&i| self.slice(i, i + n.len()).eq(n))
    }
    /// Lone halves of surrogate pairs become U+FFFD.
    pub fn to_utf8(self) -> String {
        if let View::L(b) = self
            && b.is_ascii()
        {
            return b.iter().map(|&c| c as char).collect();
        }
        self.code_points().map(|c| char::from_u32(c).unwrap_or('\u{FFFD}')).collect()
    }
    /// UTF-8 with halves of pairs encoded directly (WTF-8). The lexer reads sources with it.
    pub fn to_wtf8(self) -> Vec<u8> {
        if let View::L(b) = self
            && b.is_ascii()
        {
            return b.to_vec();
        }
        let mut out = Vec::with_capacity(self.len());
        for c in self.code_points() {
            push_wtf8(&mut out, c);
        }
        out
    }
}

pub fn push_wtf8(out: &mut Vec<u8>, c: u32) {
    match c {
        0..0x80 => out.push(c as u8),
        0x80..0x800 => out.extend([0xC0 | (c >> 6) as u8, 0x80 | (c & 63) as u8]),
        0x800..0x10000 => out.extend([0xE0 | (c >> 12) as u8, 0x80 | (c >> 6 & 63) as u8, 0x80 | (c & 63) as u8]),
        _ => out.extend([
            0xF0 | (c >> 18) as u8,
            0x80 | (c >> 12 & 63) as u8,
            0x80 | (c >> 6 & 63) as u8,
            0x80 | (c & 63) as u8,
        ]),
    }
}

pub const HASH_SEED: u32 = 0x811C_9DC5;
#[inline(always)]
pub fn hash_step(h: u32, c: u16) -> u32 {
    (h.rotate_left(5) ^ c as u32).wrapping_mul(0x9E37_79B9)
}
fn hash_units(it: impl Iterator<Item = u16>) -> u32 {
    it.fold(HASH_SEED, hash_step)
}

pub fn push_code_point(out: &mut Vec<u16>, c: u32) {
    if c >= 0x10000 {
        let c = c - 0x10000;
        out.push(0xD800 + (c >> 10) as u16);
        out.push(0xDC00 + (c & 0x3FF) as u16);
    } else {
        out.push(c as u16);
    }
}

impl From<&str> for JsStr {
    fn from(s: &str) -> JsStr {
        if s.is_ascii() {
            return JsStr::latin1(s.as_bytes());
        }
        if s.chars().all(|c| c < '\u{100}') {
            return JsStr::latin1(&s.chars().map(|c| c as u8).collect::<Vec<u8>>());
        }
        // Never more units than bytes.
        let (mut u, mut n) = (vec![0; s.len()], 0);
        for c in s.chars() {
            n += c.encode_utf16(&mut u[n..]).len();
        }
        JsStr::Wide(u[..n].into())
    }
}
impl From<String> for JsStr {
    fn from(s: String) -> JsStr {
        s.as_str().into()
    }
}
impl PartialEq for JsStr {
    fn eq(&self, o: &JsStr) -> bool {
        self.view().eq(o.view())
    }
}
impl fmt::Display for JsStr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.view().to_utf8())
    }
}
impl fmt::Debug for JsStr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:?}", self.view().to_utf8())
    }
}

/// Bufor budowanego napisu: Latin-1 do pierwszego szerszego znaku.
pub enum StrBuf {
    L(Vec<u8>),
    W(Vec<u16>),
}

impl StrBuf {
    pub fn new() -> StrBuf {
        StrBuf::L(Vec::new())
    }
    pub fn len(&self) -> usize {
        match self {
            StrBuf::L(b) => b.len(),
            StrBuf::W(u) => u.len(),
        }
    }
    fn widen(&mut self) -> &mut Vec<u16> {
        if let StrBuf::L(b) = self {
            *self = StrBuf::W(b.iter().map(|&c| c as u16).collect());
        }
        match self {
            StrBuf::W(u) => u,
            StrBuf::L(_) => unreachable!("przed chwilą poszerzony"),
        }
    }
    #[inline]
    pub fn push(&mut self, c: u16) {
        match self {
            StrBuf::L(b) if c < 256 => b.push(c as u8),
            StrBuf::W(u) => u.push(c),
            _ => self.widen().push(c),
        }
    }
    pub fn push_cp(&mut self, c: u32) {
        if c < 0x10000 {
            self.push(c as u16);
        } else {
            push_code_point(self.widen(), c);
        }
    }
    pub fn push_str(&mut self, s: &str) {
        match self {
            StrBuf::L(b) if s.is_ascii() => b.extend_from_slice(s.as_bytes()),
            _ => s.chars().for_each(|c| self.push_cp(c as u32)),
        }
    }
    pub fn push_view(&mut self, v: View) {
        match (&mut *self, v) {
            (StrBuf::L(b), View::L(s)) => b.extend_from_slice(s),
            (StrBuf::W(u), View::W(s)) => u.extend_from_slice(s),
            (StrBuf::W(u), View::L(s)) => u.extend(s.iter().map(|&c| c as u16)),
            (_, View::W(s)) => self.widen().extend_from_slice(s),
        }
    }
    pub fn finish(self) -> JsStr {
        match self {
            StrBuf::L(b) if b.len() > INLINE => JsStr::Latin1(b.into()),
            StrBuf::L(b) => JsStr::latin1(&b),
            StrBuf::W(u) => JsStr::wide(&u),
        }
    }
}

/// White space and ends of lines by ECMAScript.
pub fn is_space(c: u32) -> bool {
    matches!(c, 9..=13 | 32 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF)
}

pub fn trim(v: View<'_>, start: bool, end: bool) -> (usize, usize) {
    let (mut a, mut b) = (0, v.len());
    while start && a < b && is_space(v.at(a) as u32) {
        a += 1;
    }
    while end && b > a && is_space(v.at(b - 1) as u32) {
        b -= 1;
    }
    (a, b)
}
