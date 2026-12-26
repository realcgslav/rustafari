//! Lekser ECMAScript. Czyta bajty WTF-8 i wydaje tokeny na żądanie parsera,
//! bo tylko parser wie, czy `/` zaczyna wyrażenie regularne.
//! Komunikaty błędów są po angielsku jak w Chrome: widzi je kod stron.

use crate::atoms;
use crate::heap::Heap;
use crate::string::{HASH_SEED, JsStr, StrBuf, View, hash_step};
use crate::unicode::{is_id_continue, is_id_start};
use crate::value::PropKey;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Tok {
    // Słowa kluczowe w kolejności atomów.
    Break, Case, Catch, Class, Const, Continue, Debugger, Default, Delete, Do, Else, Enum, Export, Extends,
    False, Finally, For, Function, If, Import, In, Instanceof, New, Null, Return, Super, Switch, This, Throw,
    True, Try, Typeof, Var, Void, While, With,
    /// Identyfikator, także kontekstowe słowa kluczowe (rozpoznaje je atom).
    Ident,
    /// Słowo kluczowe zapisane z ucieczką `\u`; wolno go użyć tylko jako nazwy właściwości.
    EscapedKeyword,
    PrivateName, Num, BigInt, Str, Template, Eof,
    LBrace, RBrace, LParen, RParen, LBracket, RBracket, Dot, Ellipsis, Semi, Comma, Question, OptDot, Colon, Arrow, Tilde,
    // Przypisania.
    Assign, AddAssign, SubAssign, MulAssign, DivAssign, ModAssign, ExpAssign, ShlAssign, SarAssign, ShrAssign,
    AndAssign, OrAssign, XorAssign, LogAndAssign, LogOrAssign, CoalesceAssign,
    // Operatory dwuargumentowe.
    Coalesce, LogOr, LogAnd, BitOr, BitXor, BitAnd, Eq, Ne, StrictEq, StrictNe, Lt, Gt, Le, Ge, Shl, Sar, Shr,
    Plus, Minus, Star, Slash, Percent, Exp,
    Not, Inc, Dec,
}

const KEYWORDS: [Tok; 36] = {
    use Tok::*;
    [
        Break, Case, Catch, Class, Const, Continue, Debugger, Default, Delete, Do, Else, Enum, Export, Extends, False,
        Finally, For, Function, If, Import, In, Instanceof, New, Null, Return, Super, Switch, This, Throw, True, Try,
        Typeof, Var, Void, While, With,
    ]
};

#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub kind: Tok,
    /// Przed tokenem był koniec wiersza.
    pub nl: bool,
    /// Identyfikator zawiera ucieczki albo literał ma niedozwoloną tu ósemkową formę.
    pub escaped: bool,
    pub legacy_octal: bool,
    /// Szablon kończy się `\``, a nie `${`.
    pub tail: bool,
    /// Szablon ma błędną ucieczkę (dozwolone tylko w szablonach ze znacznikiem).
    pub bad_escape: bool,
    pub start: u32,
    pub end: u32,
    pub atom: PropKey,
    pub num: f64,
}

impl Token {
    pub fn is(&self, atom: PropKey) -> bool {
        self.kind == Tok::Ident && self.atom == atom && !self.escaped
    }
}

#[derive(Debug, Clone)]
pub struct SyntaxError {
    pub msg: String,
    pub pos: u32,
}
/// In a box, because the parser returns a result from every small function, and one that fits in registers is much cheaper.
pub type PResult<T> = Result<T, Box<SyntaxError>>;

pub struct Lexer<'a> {
    pub src: &'a [u8],
    pub pos: usize,
    pub module: bool,
}

fn is_line_end(c: u32) -> bool {
    matches!(c, 10 | 13 | 0x2028 | 0x2029)
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a [u8], pos: usize, module: bool) -> Lexer<'a> {
        let mut l = Lexer { src, pos, module };
        if pos == 0 && src.starts_with(b"#!") {
            l.skip_line();
        }
        l
    }
    #[inline(always)]
    fn at(&self, i: usize) -> u8 {
        self.src.get(self.pos + i).copied().unwrap_or(0)
    }
    /// Znak od pozycji `i` i liczba bajtów. Na końcu źródła (0, 0).
    pub fn cp(&self, i: usize) -> (u32, usize) {
        decode(self.src, i)
    }
    #[cold]
    fn err<T>(&self, msg: &str, pos: usize) -> PResult<T> {
        Err(Box::new(SyntaxError { msg: msg.into(), pos: pos as u32 }))
    }
    fn skip_line(&mut self) {
        loop {
            let (c, n) = self.cp(self.pos);
            if n == 0 || is_line_end(c) {
                return;
            }
            self.pos += n;
        }
    }
    /// Pomija odstępy i komentarze; zwraca, czy był wśród nich koniec wiersza.
    fn skip_space(&mut self) -> PResult<bool> {
        let mut nl = self.pos == 0;
        loop {
            match self.at(0) {
                b' ' | b'\t' | 0x0B | 0x0C => self.pos += 1,
                b'\n' | b'\r' => {
                    nl = true;
                    self.pos += 1;
                }
                b'/' if self.at(1) == b'/' => self.skip_line(),
                b'/' if self.at(1) == b'*' => {
                    let start = self.pos;
                    self.pos += 2;
                    loop {
                        match self.at(0) {
                            b'*' if self.at(1) == b'/' => break,
                            b'\n' | b'\r' => nl = true,
                            0 if self.pos >= self.src.len() => return self.err("Invalid or unexpected token", start),
                            0xE2 => nl |= is_line_end(self.cp(self.pos).0),
                            _ => {}
                        }
                        self.pos += 1;
                    }
                    self.pos += 2;
                }
                b'<' if !self.module && self.src[self.pos..].starts_with(b"<!--") => self.skip_line(),
                b'-' if nl && !self.module && self.src[self.pos..].starts_with(b"-->") => self.skip_line(),
                0x80.. => {
                    let (c, n) = self.cp(self.pos);
                    if is_line_end(c) {
                        nl = true;
                    } else if !crate::string::is_space(c) {
                        return Ok(nl);
                    }
                    self.pos += n;
                }
                _ => return Ok(nl),
            }
        }
    }

    /// Reads the next token into `t`.
    pub fn next(&mut self, heap: &mut Heap, t: &mut Token) -> PResult<()> {
        use Tok::*;
        let c = self.at(0);
        // In the scripts of pages hardly any token has a space or a comment before it.
        let nl = if c > b' ' && c < 0x80 && !matches!(c, b'/' | b'<' | b'-') { self.pos == 0 } else { self.skip_space()? };
        let start = self.pos;
        *t = Token {
            kind: Eof,
            nl,
            escaped: false,
            legacy_octal: false,
            tail: false,
            bad_escape: false,
            start: start as u32,
            end: start as u32,
            atom: PropKey::NONE,
            num: 0.0,
        };
        if start >= self.src.len() {
            return Ok(());
        }
        let c = self.at(0);
        let (kind, n) = match c {
            b'a'..=b'z' | b'A'..=b'Z' | b'$' | b'_' | b'\\' | 0x80.. => {
                self.ident(heap, t)?;
                let a = t.atom.0 as usize;
                t.kind = match KEYWORDS.get(a) {
                    Some(_) if t.escaped => EscapedKeyword,
                    Some(&k) => k,
                    None => Ident,
                };
                (t.kind, 0)
            }
            b'0'..=b'9' => (self.number(t)?, 0),
            b'.' if self.at(1).is_ascii_digit() => (self.number(t)?, 0),
            b'"' | b'\'' => {
                self.string(t)?;
                (Str, 0)
            }
            b'`' => {
                self.pos += 1;
                self.template(t)?;
                (Template, 0)
            }
            b'#' => {
                self.pos += 1;
                let (c, _) = self.cp(self.pos);
                if !is_id_start(c) && c != b'\\' as u32 {
                    return self.err("Invalid or unexpected token", start);
                }
                self.ident(heap, t)?;
                // Nazwy prywatne mają `#` w treści, więc nie mylą się ze zwykłymi.
                let mut name = StrBuf::new();
                name.push(b'#' as u16);
                name.push_view(heap.peek(t.atom.str()));
                t.atom = PropKey(heap.intern(name.finish().view()).0);
                (PrivateName, 0)
            }
            b'{' => (LBrace, 1),
            b'}' => (RBrace, 1),
            b'(' => (LParen, 1),
            b')' => (RParen, 1),
            b'[' => (LBracket, 1),
            b']' => (RBracket, 1),
            b';' => (Semi, 1),
            b',' => (Comma, 1),
            b':' => (Colon, 1),
            b'~' => (Tilde, 1),
            b'.' if self.at(1) == b'.' && self.at(2) == b'.' => (Ellipsis, 3),
            b'.' => (Dot, 1),
            b'?' if self.at(1) == b'?' => {
                if self.at(2) == b'=' {
                    (CoalesceAssign, 3)
                } else {
                    (Coalesce, 2)
                }
            }
            b'?' if self.at(1) == b'.' && !self.at(2).is_ascii_digit() => (OptDot, 2),
            b'?' => (Question, 1),
            b'=' => match (self.at(1), self.at(2)) {
                (b'=', b'=') => (StrictEq, 3),
                (b'=', _) => (Eq, 2),
                (b'>', _) => (Arrow, 2),
                _ => (Assign, 1),
            },
            b'!' => match (self.at(1), self.at(2)) {
                (b'=', b'=') => (StrictNe, 3),
                (b'=', _) => (Ne, 2),
                _ => (Not, 1),
            },
            b'+' => self.op(b'+', Inc, AddAssign, Plus),
            b'-' => self.op(b'-', Dec, SubAssign, Minus),
            b'*' if self.at(1) == b'*' => {
                if self.at(2) == b'=' {
                    (ExpAssign, 3)
                } else {
                    (Exp, 2)
                }
            }
            b'*' => self.op(0, Star, MulAssign, Star),
            b'/' => self.op(0, Slash, DivAssign, Slash),
            b'%' => self.op(0, Percent, ModAssign, Percent),
            b'^' => self.op(0, BitXor, XorAssign, BitXor),
            b'&' if self.at(1) == b'&' && self.at(2) == b'=' => (LogAndAssign, 3),
            b'&' => self.op(b'&', LogAnd, AndAssign, BitAnd),
            b'|' if self.at(1) == b'|' && self.at(2) == b'=' => (LogOrAssign, 3),
            b'|' => self.op(b'|', LogOr, OrAssign, BitOr),
            b'<' if self.at(1) == b'<' && self.at(2) == b'=' => (ShlAssign, 3),
            b'<' => self.op(b'<', Shl, Le, Lt),
            b'>' if self.src[self.pos..].starts_with(b">>>=") => (ShrAssign, 4),
            b'>' if self.at(1) == b'>' && self.at(2) == b'>' => (Shr, 3),
            b'>' if self.at(1) == b'>' && self.at(2) == b'=' => (SarAssign, 3),
            b'>' => self.op(b'>', Sar, Ge, Gt),
            _ => return self.err("Invalid or unexpected token", start),
        };
        self.pos += n;
        t.kind = kind;
        t.end = self.pos as u32;
        Ok(())
    }
    fn op(&self, twice: u8, double: Tok, assign: Tok, single: Tok) -> (Tok, usize) {
        match self.at(1) {
            b'=' => (assign, 2),
            c if c == twice && c != 0 => (double, 2),
            _ => (single, 1),
        }
    }

    fn ident(&mut self, heap: &mut Heap, t: &mut Token) -> PResult<()> {
        let start = self.pos;
        if let Some(b) = self.src[start..].first_chunk::<8>() {
            let w = u64::from_le_bytes(*b);
            let n = name_bytes(w);
            if n < 8 && b[n] < 0x80 && b[n] != b'\\' {
                self.pos += n;
                t.atom = PropKey(heap.intern_short(w & ((1 << (8 * n)) - 1), &self.src[start..start + n]).0);
                return Ok(());
            }
        }
        let mut hash = HASH_SEED;
        while let c = self.at(0)
            && (c.is_ascii_alphanumeric() || c == b'$' || c == b'_')
        {
            hash = hash_step(hash, c as u16);
            self.pos += 1;
        }
        if self.at(0) < 0x80 && self.at(0) != b'\\' {
            t.atom = PropKey(heap.intern_hashed(View::L(&self.src[start..self.pos]), hash).0);
            return Ok(());
        }
        // Wolna ścieżka: ucieczki i znaki spoza ASCII.
        let mut name = StrBuf::new();
        name.push_view(View::L(&self.src[start..self.pos]));
        loop {
            let at = self.pos;
            let (mut c, n) = self.cp(at);
            if n == 0 {
                break;
            }
            self.pos += n;
            let escape = c == b'\\' as u32;
            if escape {
                t.escaped = true;
                if self.at(0) != b'u' {
                    return self.err("Invalid Unicode escape sequence", at);
                }
                self.pos += 1;
                match self.unicode_escape() {
                    Some(x) => c = x,
                    None => return self.err("Invalid Unicode escape sequence", at),
                }
            }
            let ok = if name.len() == 0 { is_id_start(c) } else { is_id_continue(c) };
            if !ok {
                if escape || name.len() == 0 {
                    return self.err("Invalid or unexpected token", at);
                }
                self.pos = at;
                break;
            }
            name.push_cp(c);
        }
        t.atom = PropKey(heap.intern(name.finish().view()).0);
        Ok(())
    }
    /// Część po `\u`: cztery cyfry albo `{...}`.
    fn unicode_escape(&mut self) -> Option<u32> {
        let mut r = 0u32;
        if self.at(0) == b'{' {
            self.pos += 1;
            let start = self.pos;
            while let Some(d) = (self.at(0) as char).to_digit(16) {
                r = r * 16 + d;
                if r > 0x10FFFF {
                    return None;
                }
                self.pos += 1;
            }
            if self.at(0) != b'}' || self.pos == start {
                return None;
            }
            self.pos += 1;
            return Some(r);
        }
        for i in 0..4 {
            r = r * 16 + (self.at(i) as char).to_digit(16)?;
        }
        self.pos += 4;
        Some(r)
    }

    fn digits(&mut self, radix: u32) -> PResult<()> {
        let mut prev = false;
        loop {
            let c = self.at(0);
            if (c as char).is_digit(radix) {
                prev = true;
            } else if c == b'_' {
                if !prev || !(self.at(1) as char).is_digit(radix) {
                    return self.err("Numeric separators are not allowed here", self.pos);
                }
                prev = false;
            } else {
                return Ok(());
            }
            self.pos += 1;
        }
    }
    fn number(&mut self, t: &mut Token) -> PResult<Tok> {
        let start = self.pos;
        let radix = match (self.at(0), self.at(1) | 32) {
            (b'0', b'x') => 16,
            (b'0', b'o') => 8,
            (b'0', b'b') => 2,
            _ => 10,
        };
        let mut kind = Tok::Num;
        if radix != 10 {
            self.pos += 2;
            let s = self.pos;
            self.digits(radix)?;
            if s == self.pos {
                return self.err("Invalid or unexpected token", s);
            }
            if self.at(0) == b'n' {
                kind = Tok::BigInt;
            } else {
                let d: Vec<u8> = self.src[s..self.pos].iter().copied().filter(|&c| c != b'_').collect();
                t.num = crate::number::parse_radix(&d, radix);
            }
        } else if self.at(0) == b'0' && (self.at(1).is_ascii_digit() || self.at(1) == b'_') {
            // Stary zapis: 017 ósemkowo, 089 dziesiętnie.
            t.legacy_octal = true;
            while self.at(0).is_ascii_digit() {
                self.pos += 1;
            }
            let d = &self.src[start..self.pos];
            if d.iter().all(|&c| c < b'8') {
                t.num = crate::number::parse_radix(d, 8);
            } else {
                if self.at(0) == b'.' {
                    self.pos += 1;
                    self.digits(10)?;
                }
                self.exponent()?;
                t.num = crate::number::parse_decimal(&self.src[start..self.pos]);
            }
        } else {
            self.digits(10)?;
            if self.at(0) == b'n' && self.src[start] != b'.' {
                kind = Tok::BigInt;
            } else {
                if self.at(0) == b'.' {
                    self.pos += 1;
                    if self.at(0) == b'_' {
                        return self.err("Numeric separators are not allowed here", self.pos);
                    }
                    self.digits(10)?;
                }
                self.exponent()?;
                let d = &self.src[start..self.pos];
                t.num = if d.len() < 10 && d.iter().all(u8::is_ascii_digit) {
                    d.iter().fold(0.0, |a, &c| a * 10.0 + (c - b'0') as f64)
                } else if d.contains(&b'_') {
                    let d: Vec<u8> = d.iter().copied().filter(|&c| c != b'_').collect();
                    crate::number::parse_decimal(&d)
                } else {
                    crate::number::parse_decimal(d)
                };
            }
        }
        if kind == Tok::BigInt {
            self.pos += 1;
        }
        let (c, n) = self.cp(self.pos);
        if n > 0 && (is_id_start(c) || c == b'\\' as u32 || (48..58).contains(&c)) {
            return self.err("Invalid or unexpected token", self.pos);
        }
        Ok(kind)
    }
    fn exponent(&mut self) -> PResult<()> {
        if self.at(0) | 32 == b'e' {
            self.pos += 1;
            if matches!(self.at(0), b'+' | b'-') {
                self.pos += 1;
            }
            if !self.at(0).is_ascii_digit() {
                return self.err("Invalid or unexpected token", self.pos);
            }
            self.digits(10)?;
        }
        Ok(())
    }

    fn string(&mut self, t: &mut Token) -> PResult<()> {
        let (start, quote) = (self.pos, self.at(0));
        self.pos += 1;
        loop {
            match self.at(0) {
                c if c == quote => {
                    self.pos += 1;
                    return Ok(());
                }
                b'\\' => {
                    t.escaped = true;
                    self.pos += 1;
                    if self.at(0).is_ascii_digit() && !(self.at(0) == b'0' && !self.at(1).is_ascii_digit()) {
                        t.legacy_octal = true;
                    }
                    if !self.skip_escape() {
                        return self.err("Invalid escape sequence", self.pos);
                    }
                }
                b'\n' | b'\r' => return self.err("Invalid or unexpected token", start),
                0 if self.pos >= self.src.len() => return self.err("Invalid or unexpected token", start),
                _ => self.pos += 1,
            }
        }
    }
    /// Pomija ucieczkę po `\`; `false`, gdy jest błędna.
    fn skip_escape(&mut self) -> bool {
        match self.at(0) {
            b'x' => {
                self.pos += 1;
                let ok = self.at(0).is_ascii_hexdigit() && self.at(1).is_ascii_hexdigit();
                if ok {
                    self.pos += 2;
                }
                ok
            }
            b'u' => {
                self.pos += 1;
                self.unicode_escape().is_some()
            }
            b'\r' if self.at(1) == b'\n' => {
                self.pos += 2;
                true
            }
            0 if self.pos >= self.src.len() => false,
            _ => {
                self.pos += self.cp(self.pos).1.max(1);
                true
            }
        }
    }
    /// Kawałek szablonu od miejsca za `\`` lub `}`.
    pub fn template(&mut self, t: &mut Token) -> PResult<()> {
        let start = self.pos;
        t.kind = Tok::Template;
        loop {
            match self.at(0) {
                b'`' => {
                    t.tail = true;
                    self.pos += 1;
                    break;
                }
                b'$' if self.at(1) == b'{' => {
                    self.pos += 2;
                    break;
                }
                b'\\' => {
                    t.escaped = true;
                    self.pos += 1;
                    if matches!(self.at(0), b'1'..=b'9') || (self.at(0) == b'0' && self.at(1).is_ascii_digit()) {
                        t.bad_escape = true;
                    }
                    if !self.skip_escape() {
                        t.bad_escape = true;
                    }
                }
                0 if self.pos >= self.src.len() => return self.err("Unterminated template literal", start),
                _ => self.pos += 1,
            }
        }
        t.end = self.pos as u32;
        Ok(())
    }
    /// Wyrażenie regularne od `/` na pozycji `start`: koniec wzorca i koniec flag.
    pub fn regex(&mut self, start: usize) -> PResult<(usize, usize)> {
        self.pos = start + 1;
        let mut class = false;
        loop {
            let (c, n) = self.cp(self.pos);
            if n == 0 || is_line_end(c) {
                return self.err("Invalid regular expression: missing /", start);
            }
            self.pos += n;
            match c as u8 {
                _ if c > 127 => {}
                b'\\' => {
                    let (c, n) = self.cp(self.pos);
                    if n == 0 || is_line_end(c) {
                        return self.err("Invalid regular expression: missing /", start);
                    }
                    self.pos += n;
                }
                b'[' => class = true,
                b']' => class = false,
                b'/' if !class => break,
                _ => {}
            }
        }
        let body = self.pos - 1;
        loop {
            let (c, n) = self.cp(self.pos);
            if n == 0 || !is_id_continue(c) {
                break;
            }
            self.pos += n;
        }
        if self.at(0) == b'\\' {
            return self.err("Invalid regular expression flags", self.pos);
        }
        Ok((body, self.pos))
    }
}

/// How many of the 8 characters in `w`, from the lowest one, can belong to a name written in ASCII.
#[inline(always)]
fn name_bytes(w: u64) -> usize {
    const fn all(c: u8) -> u64 {
        u64::from_ne_bytes([c; 8])
    }
    // The top bit of every byte that is at least `c`. Bytes have 7 bits here, so nothing carries over to the next one.
    let from = |x: u64, c: u8| x + all(0x80 - c);
    let is = |x: u64, c: u8| !((x ^ all(c)) + all(0x7F));
    let x = w & all(0x7F);
    let lower = x | all(0x20);
    let letter = from(lower, b'a') & !from(lower, b'z' + 1);
    let digit = from(x, b'0') & !from(x, b'9' + 1);
    let name = (letter | digit | is(x, b'_') | is(x, b'$')) & !w;
    ((!name & all(0x80)).trailing_zeros() / 8) as usize
}

pub fn decode(src: &[u8], i: usize) -> (u32, usize) {
    let g = |k: usize| src.get(i + k).copied().unwrap_or(0) as u32 & 63;
    match src.get(i) {
        None => (0, 0),
        Some(&b @ 0..0x80) => (b as u32, 1),
        Some(&b @ 0xF0..) => ((b as u32 & 7) << 18 | g(1) << 12 | g(2) << 6 | g(3), 4),
        Some(&b @ 0xE0..) => ((b as u32 & 15) << 12 | g(1) << 6 | g(2), 3),
        Some(&b) => ((b as u32 & 31) << 6 | g(1), 2),
    }
}

/// Tekst źródła bez zmian (nazwy, wzorce regex, `Function.prototype.toString`).
pub fn raw_text(src: &[u8]) -> JsStr {
    if src.is_ascii() {
        return JsStr::latin1(src);
    }
    let mut out = StrBuf::new();
    let mut i = 0;
    while i < src.len() {
        let (c, n) = decode(src, i);
        out.push_cp(c);
        i += n;
    }
    out.finish()
}

/// Surowy tekst szablonu: końce wierszy zamienione na `\n`.
pub fn template_raw(src: &[u8]) -> JsStr {
    let mut v = Vec::with_capacity(src.len());
    for (i, &c) in src.iter().enumerate() {
        match c {
            b'\r' if src.get(i + 1) == Some(&b'\n') => {}
            b'\r' => v.push(b'\n'),
            _ => v.push(c),
        }
    }
    raw_text(&v)
}

/// Wartość literału napisowego lub kawałka szablonu (bez cudzysłowów).
/// Ucieczki sprawdził już lekser.
pub fn cook(src: &[u8]) -> JsStr {
    if src.is_ascii() && !src.iter().any(|&c| c == b'\\' || c == b'\r') {
        return JsStr::latin1(src);
    }
    let mut out = StrBuf::new();
    let mut l = Lexer { src, pos: 0, module: true };
    while l.pos < src.len() {
        let (c, n) = l.cp(l.pos);
        l.pos += n;
        if c == 13 {
            // Tylko w szablonach: CRLF i CR to jeden `\n`.
            if l.at(0) != b'\n' {
                out.push(10);
            }
            continue;
        }
        if c != b'\\' as u32 {
            out.push_cp(c);
            continue;
        }
        let (c, n) = l.cp(l.pos);
        l.pos += n;
        match c {
            0x6E => out.push(10),
            0x74 => out.push(9),
            0x72 => out.push(13),
            0x62 => out.push(8),
            0x76 => out.push(11),
            0x66 => out.push(12),
            0x78 => {
                let h = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u16;
                out.push(h(l.at(0)) << 4 | h(l.at(1)));
                l.pos += 2;
            }
            0x75 => out.push_cp(l.unicode_escape().unwrap_or(0xFFFD)),
            0x30..=0x37 => {
                let mut v = c - 0x30;
                let max = if v < 4 { 2 } else { 1 };
                for _ in 0..max {
                    if let d @ b'0'..=b'7' = l.at(0) {
                        v = v * 8 + (d - b'0') as u32;
                        l.pos += 1;
                    }
                }
                out.push(v as u16);
            }
            13 => {
                if l.at(0) == b'\n' {
                    l.pos += 1;
                }
            }
            10 | 0x2028 | 0x2029 => {}
            _ => out.push_cp(c),
        }
    }
    out.finish()
}

/// Słowa zastrzeżone tylko w trybie ścisłym.
pub fn is_strict_reserved(a: PropKey) -> bool {
    use atoms::*;
    [implements, interface, let_, package, private, protected, public, static_, yield_].contains(&a)
}
