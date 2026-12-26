//! Tokenizer HTML.
//!
//! Całe wejście jest w pamięci, więc zamiast 80 stanów ze specyfikacji wystarczą
//! zwykłe funkcje skanujące. Wynik ma być z nią zgodny, także dla uciętych plików.

/// Encje jako jeden posortowany blok `nazwa znaki\0`. Tablica `&str` wymagałaby
/// relokacji przy starcie i zajmowałaby prywatną pamięć każdego procesu.
static ENTITIES: &str = include_str!("entities.bin");

/// Up to so many attributes a name is looked for one by one.
const MANY: usize = 32;

#[derive(Debug, Clone, Default)]
pub struct Tag {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub self_closing: bool,
}

impl Tag {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.0 == name).map(|a| a.1.as_str())
    }
}

#[derive(Debug, Clone, Default)]
pub struct Doctype {
    pub name: String,
    pub public: Option<String>,
    pub system: Option<String>,
    pub force_quirks: bool,
}

#[derive(Debug, Clone)]
pub enum Token {
    Doctype(Doctype),
    Start(Tag),
    End(Tag),
    Comment(String),
    /// Instrukcja przetwarzania jako `cel dane`.
    Pi(String),
    Text(String),
    Eof,
}

/// Jak czytać treść elementu, który właśnie się otworzył.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    Data,
    /// Tekst z encjami, np. `<title>`.
    Rcdata,
    /// Surowy tekst, np. `<style>`.
    Raw,
    Script,
    Plaintext,
}

pub struct Tokenizer {
    input: String,
    pos: usize,
    content: Content,
    /// Znacznik, który kończy treść inną niż `Data`. Pusty: treść trwa do końca wejścia.
    end_tag: String,
}

fn is_ws(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0C' | b' ')
}

fn ends_name(b: u8) -> bool {
    is_ws(b) || b == b'/' || b == b'>'
}

fn normalize_newlines(s: &str) -> String {
    if s.contains('\r') { s.replace("\r\n", "\n").replace('\r', "\n") } else { s.to_owned() }
}

fn no_nul(s: &str) -> String {
    s.replace('\0', "\u{FFFD}")
}

impl Tokenizer {
    pub fn new(input: &str) -> Self {
        Tokenizer { input: normalize_newlines(input), pos: 0, content: Content::Data, end_tag: String::new() }
    }

    pub fn set_content(&mut self, content: Content, end_tag: &str) {
        self.content = content;
        self.end_tag = end_tag.to_owned();
    }

    /// Wstawia tekst w bieżącym miejscu (`document.write`).
    pub fn insert(&mut self, s: &str) {
        self.input.insert_str(self.pos, &normalize_newlines(s));
    }

    /// Ile bajtów wejścia zostało.
    pub fn left(&self) -> usize {
        self.input.len() - self.pos
    }

    /// Jak `next`, ale nie wychodzi poza miejsce, za którym zostaje `mark` bajtów. Niepełny token czeka na resztę wejścia.
    pub fn next_before(&mut self, cdata: bool, mark: usize) -> Option<Token> {
        let old = (self.pos, self.content);
        if self.left() <= mark {
            return None;
        }
        let token = self.next(cdata);
        if self.left() >= mark && !(mark == 0 && self.left() == 0 && !self.input.ends_with('>') && !matches!(token, Token::Text(_))) {
            return Some(token);
        }
        // Zwykły tekst można oddać do granicy, a resztę potraktować jako dalszy ciąg.
        (self.pos, self.content) = old;
        let end = self.input.len() - mark;
        if self.content == Content::Data && self.peek() != Some(b'<') && self.input.is_char_boundary(end) && !self.input[old.0..end].contains('&') {
            self.pos = end;
            return Some(Token::Text(self.input[old.0..end].to_owned()));
        }
        None
    }

    fn rest(&self) -> &str {
        &self.input[self.pos..]
    }

    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(is_ws) {
            self.pos += 1;
        }
    }

    /// Zwraca tekst do pierwszego pasującego bajtu ASCII i ustawia się na nim.
    fn take_until(&mut self, stop: impl Fn(u8) -> bool) -> &str {
        let start = self.pos;
        let len = self.rest().bytes().position(stop).unwrap_or(self.input.len() - start);
        self.pos += len;
        &self.input[start..start + len]
    }

    fn starts_with_ci(&self, at: usize, s: &str) -> bool {
        self.input.as_bytes().get(at..at + s.len()).is_some_and(|b| b.eq_ignore_ascii_case(s.as_bytes()))
    }

    /// `cdata`: czy jesteśmy w SVG lub MathML, gdzie działa `<![CDATA[`.
    pub fn next(&mut self, cdata: bool) -> Token {
        loop {
            if self.pos >= self.input.len() {
                return Token::Eof;
            }
            if self.content != Content::Data {
                let end = self.content_end();
                if end > self.pos {
                    let raw = &self.input[self.pos..end];
                    let text = no_nul(&if self.content == Content::Rcdata { decode(raw, false) } else { raw.to_owned() });
                    self.pos = end;
                    return Token::Text(text);
                }
                self.content = Content::Data;
            }
            if self.peek() != Some(b'<') {
                return Token::Text(decode(self.take_until(|b| b == b'<'), false));
            }
            let token = match self.input.as_bytes().get(self.pos + 1) {
                Some(b) if b.is_ascii_alphabetic() => {
                    self.pos += 1;
                    self.tag().map(Token::Start)
                }
                Some(b'/') => match self.input.as_bytes().get(self.pos + 2) {
                    Some(b) if b.is_ascii_alphabetic() => {
                        self.pos += 2;
                        self.tag().map(Token::End)
                    }
                    Some(b'>') => {
                        self.pos += 3;
                        None
                    }
                    Some(_) => Some(self.bogus_comment(2)),
                    None => {
                        self.pos += 2;
                        Some(Token::Text("</".into()))
                    }
                },
                Some(b'!') => Some(self.markup_declaration(cdata)),
                Some(b'?') => Some(self.processing_instruction()),
                _ => {
                    self.pos += 1;
                    Some(Token::Text("<".into()))
                }
            };
            if let Some(token) = token {
                return token;
            }
        }
    }

    /// Pozycja znacznika kończącego treść RCDATA, RAWTEXT lub skryptu.
    fn content_end(&self) -> usize {
        let b = self.input.as_bytes();
        if self.content == Content::Plaintext {
            return b.len();
        }
        let named = |at: usize| {
            !self.end_tag.is_empty() && self.starts_with_ci(at, &self.end_tag) && b.get(at + self.end_tag.len()).is_some_and(|&c| ends_name(c))
        };
        // Skrypt w komentarzu `<!-- <script> </script> -->` nie kończy się na pierwszym `</script>`.
        let (mut escaped, mut double) = (false, false);
        let mut i = self.pos;
        while let Some(off) = b[i..].iter().position(|&c| c == b'<' || (escaped && c == b'-')) {
            i += off;
            if b[i] == b'-' {
                if b[i..].starts_with(b"-->") {
                    (escaped, double) = (false, false);
                }
            } else if b.get(i + 1) == Some(&b'/') && named(i + 2) {
                if !double {
                    return i;
                }
                double = false;
            } else if self.content == Content::Script {
                if !escaped && b[i..].starts_with(b"<!--") {
                    escaped = true;
                    i += 1; // Myślniki otwarcia mogą też należeć do `-->`.
                } else if escaped && named(i + 1) {
                    double = true;
                }
            }
            i += 1;
        }
        b.len()
    }

    /// Czyta znacznik od nazwy. `None`, gdy plik kończy się w środku.
    fn tag(&mut self) -> Option<Tag> {
        let name = no_nul(self.take_until(ends_name)).to_ascii_lowercase();
        let mut tag = Tag { name, ..Tag::default() };
        let mut seen = std::collections::HashSet::new();
        loop {
            self.skip_ws();
            match self.peek()? {
                b'>' => {
                    self.pos += 1;
                    return Some(tag);
                }
                b'/' => {
                    self.pos += 1;
                    tag.self_closing = self.peek() == Some(b'>');
                    continue;
                }
                _ => {}
            }
            let start = self.pos;
            self.pos += 1; // Znak `=` na początku należy do nazwy.
            while !self.input.is_char_boundary(self.pos) {
                self.pos += 1;
            }
            self.take_until(|b| ends_name(b) || b == b'=');
            let name = no_nul(&self.input[start..self.pos]).to_ascii_lowercase();
            self.skip_ws();
            let mut value = String::new();
            if self.peek() == Some(b'=') {
                self.pos += 1;
                self.skip_ws();
                value = match self.peek()? {
                    q @ (b'"' | b'\'') => {
                        self.pos += 1;
                        let v = decode(self.take_until(|b| b == q), true);
                        self.peek()?;
                        self.pos += 1;
                        v
                    }
                    _ => decode(self.take_until(|b| is_ws(b) || b == b'>'), true),
                };
            }
            // Among many names one is found by its hash, or a hundred thousand of them would take half a minute.
            let new = if tag.attrs.len() < MANY {
                tag.attr(&name).is_none()
            } else {
                if seen.is_empty() {
                    seen.extend(tag.attrs.iter().map(|a| a.0.clone()));
                }
                seen.insert(name.clone())
            };
            if new {
                tag.attrs.push((name, no_nul(&value)));
            }
        }
    }

    fn bogus_comment(&mut self, skip: usize) -> Token {
        self.pos += skip;
        let text = no_nul(self.take_until(|b| b == b'>'));
        self.pos = (self.pos + 1).min(self.input.len());
        Token::Comment(text)
    }

    fn processing_instruction(&mut self) -> Token {
        let body = &self.rest()[2..];
        let len = body.bytes().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')).count();
        let starts_ok = body.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
        // Deklaracja `<?xml ...?>` ze stron XHTML pozostaje komentarzem.
        let starts_ok = starts_ok && !["xml", "xml-stylesheet"].iter().any(|x| body[..len].eq_ignore_ascii_case(x));
        if !body.is_empty() && (!starts_ok || !body[len..].bytes().next().is_none_or(|b| ends_name(b) && b != b'/' || b == b'?')) {
            return self.bogus_comment(1);
        }
        if !body.contains('>') {
            self.pos = self.input.len();
            return Token::Eof;
        }
        let Token::Comment(text) = self.bogus_comment(2) else { unreachable!() };
        let (target, data) = text.split_at(len);
        let data = data.trim_start_matches(|c: char| c.is_ascii() && is_ws(c as u8));
        Token::Pi(format!("{target} {}", data.strip_suffix('?').unwrap_or(data)))
    }

    fn markup_declaration(&mut self, cdata: bool) -> Token {
        if self.rest().starts_with("<!--") {
            self.pos += 4;
            return self.comment();
        }
        if self.starts_with_ci(self.pos + 2, "doctype") {
            self.pos += 9;
            return self.doctype();
        }
        if cdata && self.rest().starts_with("<![CDATA[") {
            self.pos += 9;
            let rest = self.rest();
            let (text, used) = match rest.find("]]>") {
                Some(i) => (rest[..i].to_owned(), i + 3),
                None => (rest.to_owned(), rest.len()),
            };
            self.pos += used;
            return Token::Text(text);
        }
        self.bogus_comment(2)
    }

    fn comment(&mut self) -> Token {
        let rest = self.rest();
        let (text, used) = if rest.starts_with('>') {
            ("", 1)
        } else if rest.starts_with("->") {
            ("", 2)
        } else {
            // Jedno przejście po myślnikach. Osobne `find("--!>")` czytałoby plik do końca przy każdym komentarzu.
            let b = rest.as_bytes();
            let end = b.windows(3).enumerate().find_map(|(i, w)| match w {
                b"-->" => Some((i, 3)),
                b"--!" if b.get(i + 3) == Some(&b'>') => Some((i, 4)),
                _ => None,
            });
            match end {
                Some((i, n)) => (&rest[..i], i + n),
                None => {
                    let cut = ["--!", "--", "-"].iter().find_map(|s| rest.strip_suffix(s)).unwrap_or(rest);
                    (cut, rest.len())
                }
            }
        };
        let text = no_nul(text);
        self.pos += used;
        Token::Comment(text)
    }

    fn doctype(&mut self) -> Token {
        let mut d = Doctype::default();
        self.skip_ws();
        d.name = no_nul(self.take_until(|b| is_ws(b) || b == b'>')).to_ascii_lowercase();
        self.skip_ws();
        d.force_quirks = d.name.is_empty() || self.peek().is_none();
        let public = self.starts_with_ci(self.pos, "public");
        if public || self.starts_with_ci(self.pos, "system") {
            self.pos += 6;
            let first = self.doctype_id(&mut d.force_quirks);
            d.force_quirks |= first.is_none();
            if public {
                d.public = first;
                if d.public.is_some() && !d.force_quirks {
                    d.system = self.doctype_id(&mut d.force_quirks);
                    d.force_quirks |= d.system.is_none() && self.peek() != Some(b'>');
                }
            } else {
                d.system = first;
            }
        } else if self.peek() != Some(b'>') {
            d.force_quirks = true;
        }
        self.skip_ws();
        d.force_quirks |= self.peek().is_none();
        self.take_until(|b| b == b'>');
        self.pos = (self.pos + 1).min(self.input.len());
        Token::Doctype(d)
    }

    /// Identyfikator w cudzysłowie. Znak `>` przerywa go nawet w środku.
    fn doctype_id(&mut self, force_quirks: &mut bool) -> Option<String> {
        self.skip_ws();
        let q = self.peek().filter(|b| matches!(b, b'"' | b'\''))?;
        self.pos += 1;
        let id = no_nul(self.take_until(|b| b == q || b == b'>'));
        if self.peek() == Some(q) {
            self.pos += 1;
        } else {
            *force_quirks = true;
        }
        Some(id)
    }
}

/// Zamienia encje na znaki.
fn decode(s: &str, in_attr: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let used = match rest.strip_prefix('#') {
            Some(num) => numeric(num, &mut out).map(|n| n + 1),
            None => named(rest, in_attr, &mut out),
        };
        match used {
            Some(n) => rest = &rest[n..],
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}

fn numeric(s: &str, out: &mut String) -> Option<usize> {
    let (digits, radix, skip) = match s.strip_prefix(['x', 'X']) {
        Some(hex) => (hex, 16, 1),
        None => (s, 10, 0),
    };
    let len = digits.bytes().take_while(|b| (*b as char).is_digit(radix)).count();
    if len == 0 {
        return None;
    }
    let code = digits[..len].bytes().fold(0u32, |a, b| {
        a.saturating_mul(radix).saturating_add((b as char).to_digit(radix).unwrap())
    });
    // Stare strony wpisują tu kody windows-1252.
    const C1: [u16; 32] = [
        0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D,
        0x017D, 0x8F, 0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A,
        0x0153, 0x9D, 0x017E, 0x0178,
    ];
    let code = if (0x80..0xA0).contains(&code) { C1[code as usize - 0x80] as u32 } else { code };
    out.push(char::from_u32(code).filter(|&c| c != '\0').unwrap_or('\u{FFFD}'));
    Some(skip + len + digits[len..].starts_with(';') as usize)
}

fn named(s: &str, in_attr: bool, out: &mut String) -> Option<usize> {
    let alnum = s.bytes().take_while(u8::is_ascii_alphanumeric).count();
    let longest = alnum + s[alnum..].starts_with(';') as usize;
    let (len, value) = (2..=longest.min(32)).rev().find_map(|n| Some((n, entity(&s[..n])?)))?;
    let next = s.as_bytes().get(len);
    // W adresach `?a=1&copy=2` człon `&copy` nie jest encją.
    if in_attr && !s[..len].ends_with(';') && next.is_some_and(|b| *b == b'=' || b.is_ascii_alphanumeric()) {
        return None;
    }
    out.push_str(value);
    Some(len)
}

/// Wyszukiwanie binarne po bajtach bloku `ENTITIES`.
fn entity(name: &str) -> Option<&'static str> {
    let b = ENTITIES.as_bytes();
    let (mut lo, mut hi) = (0, b.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        let start = b[lo..mid].iter().rposition(|&c| c == 0).map_or(lo, |i| lo + i + 1);
        let end = start + b[start..].iter().position(|&c| c == 0)?;
        let (key, value) = ENTITIES[start..end].split_once(' ')?;
        match key.cmp(name) {
            std::cmp::Ordering::Equal => return Some(value),
            std::cmp::Ordering::Less => lo = end + 1,
            std::cmp::Ordering::Greater => hi = start,
        }
    }
    None
}
