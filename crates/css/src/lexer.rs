//! Tokenizer CSS. Tokeny pożyczają tekst źródłowy, więc czytanie wartości nie alokuje.

use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq)]
pub enum Token<'a> {
    Ident(Cow<'a, str>),
    /// Nazwa funkcji. Nawias otwierający jest już skonsumowany.
    Function(Cow<'a, str>),
    At(Cow<'a, str>),
    Hash(Cow<'a, str>),
    Str(Cow<'a, str>),
    Url(Cow<'a, str>),
    Number(f32),
    /// Liczba zapisana z kropką albo wykładnikiem. Nie pasuje tam, gdzie ma stać całkowita.
    Real(f32),
    Percent(f32),
    Dim(f32, Cow<'a, str>),
    Delim(char),
    Ws,
    Colon,
    Semi,
    Comma,
    Open(u8),
    Close(u8),
}

#[derive(Clone)]
pub struct Lexer<'a> {
    pub src: &'a str,
    pub pos: usize,
}

/// How deep brackets of any kind may lie in one another. Nobody writes that many. A page that nests thousands of them would run
/// out of stack, and that ends the whole program, so from here on it isn't valid.
pub const DEEP: usize = 200;

/// Reads something that may hold the same thing inside and has no cursor that counts: a rule, a condition, a selector.
pub fn within<T>(read: impl FnOnce() -> Option<T>) -> Option<T> {
    thread_local!(static DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
    let depth = DEPTH.get();
    if depth >= DEEP {
        return None;
    }
    DEPTH.set(depth + 1);
    let out = read();
    DEPTH.set(depth);
    out
}

fn is_name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_name(b: u8) -> bool {
    is_name_start(b) || b.is_ascii_digit() || b == b'-'
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0C')
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Lexer { src, pos: 0 }
    }

    fn at(&self, i: usize) -> u8 {
        self.src.as_bytes().get(self.pos + i).copied().unwrap_or(0)
    }

    fn starts_ident(&self, i: usize) -> bool {
        match self.at(i) {
            b'-' => is_name_start(self.at(i + 1)) || self.at(i + 1) == b'-' || self.valid_escape(i + 1),
            b'\\' => self.valid_escape(i),
            b => is_name_start(b),
        }
    }

    fn valid_escape(&self, i: usize) -> bool {
        self.at(i) == b'\\' && self.at(i + 1) != b'\n' && self.pos + i + 1 < self.src.len()
    }

    fn starts_number(&self) -> bool {
        let i = matches!(self.at(0), b'+' | b'-') as usize;
        self.at(i).is_ascii_digit() || self.at(i) == b'.' && self.at(i + 1).is_ascii_digit()
    }

    fn escape(&mut self) -> char {
        self.pos += 1;
        let hex = (0..6).take_while(|&i| self.at(i).is_ascii_hexdigit()).count();
        if hex == 0 {
            let c = self.src[self.pos..].chars().next().unwrap_or('\u{FFFD}');
            self.pos += c.len_utf8().min(self.src.len() - self.pos);
            return c;
        }
        let code = u32::from_str_radix(&self.src[self.pos..self.pos + hex], 16).unwrap();
        self.pos += hex;
        if self.at(0) == b'\r' && self.at(1) == b'\n' {
            self.pos += 2;
        } else if is_ws(self.at(0)) {
            self.pos += 1;
        }
        char::from_u32(code).filter(|&c| c != '\0').unwrap_or('\u{FFFD}')
    }

    /// Czyta znaki spełniające `ok`, zamieniając sekwencje ucieczki.
    fn take(&mut self, ok: impl Fn(u8) -> bool) -> Cow<'a, str> {
        let start = self.pos;
        let mut owned: Option<String> = None;
        let mut from = start;
        while self.pos < self.src.len() {
            if self.valid_escape(0) {
                let s = owned.get_or_insert_default();
                s.push_str(&self.src[from..self.pos]);
                let c = self.escape();
                owned.as_mut().unwrap().push(c);
                from = self.pos;
            } else if ok(self.at(0)) {
                self.pos += 1;
            } else {
                break;
            }
        }
        match owned {
            None => Cow::Borrowed(&self.src[start..self.pos]),
            Some(mut s) => {
                s.push_str(&self.src[from..self.pos]);
                Cow::Owned(s)
            }
        }
    }

    fn number(&mut self) -> f32 {
        let start = self.pos;
        let digits = |l: &mut Self| {
            while l.at(0).is_ascii_digit() {
                l.pos += 1;
            }
        };
        self.pos += matches!(self.at(0), b'+' | b'-') as usize;
        digits(self);
        if self.at(0) == b'.' && self.at(1).is_ascii_digit() {
            self.pos += 1;
            digits(self);
        }
        let sign = matches!(self.at(1), b'+' | b'-') as usize;
        if matches!(self.at(0), b'e' | b'E') && self.at(1 + sign).is_ascii_digit() {
            self.pos += 1 + sign;
            digits(self);
        }
        self.src[start..self.pos].parse().unwrap_or(0.0)
    }

    fn string(&mut self, quote: u8) -> Cow<'a, str> {
        self.pos += 1;
        let mut out = self.take(|b| b != quote && b != b'\n' && b != b'\\');
        // Ukośnik przed końcem linii łączy wiersze.
        while self.at(0) == b'\\' && self.at(1) == b'\n' {
            self.pos += 2;
            let more = self.take(|b| b != quote && b != b'\n' && b != b'\\');
            out.to_mut().push_str(&more);
        }
        // Ukośnik na samym końcu arkusza nic nie znaczy.
        self.pos += (self.at(0) == b'\\') as usize;
        self.pos += (self.at(0) == quote) as usize;
        out
    }

    fn skip_comments(&mut self) {
        while self.src[self.pos..].starts_with("/*") {
            self.pos = self.src[self.pos + 2..].find("*/").map_or(self.src.len(), |i| self.pos + 2 + i + 2);
        }
    }

    pub fn skip_ws(&mut self) {
        loop {
            self.skip_comments();
            if self.pos < self.src.len() && is_ws(self.at(0)) {
                self.pos += 1;
            } else {
                return;
            }
        }
    }

    /// Nazwa bez otaczających ją białych znaków i komentarzy, z zachowaniem sekwencji ucieczki.
    pub fn name(&mut self) -> &'a str {
        self.skip_ws();
        let start = self.pos;
        self.take(is_name);
        &self.src[start..self.pos]
    }

    /// Czy `#nazwa` może być identyfikatorem w selektorze: `#1a` to tylko kolor. Pyta o tekst za krzyżykiem.
    pub fn is_ident(text: &str) -> bool {
        Lexer::new(text).starts_ident(0)
    }

    /// Przewija do końca bloku lub funkcji, której otwarcie właśnie przeczytano.
    /// Zwraca treść bez nawiasu zamykającego, którego na końcu tekstu może zabraknąć.
    pub fn skip_block(&mut self) -> &'a str {
        let start = self.pos;
        let pair = |open: u8| if open == b'(' { b')' } else { open + 2 };
        // Blok kończy tylko nawias do pary. Inny zamykający jest w nim zwykłym znakiem.
        let mut end = self.src.as_bytes().get(start.wrapping_sub(1)).map_or(b')', |b| pair(*b));
        let mut outer = Vec::new();
        loop {
            match self.next() {
                Some(Token::Open(b)) => outer.push(std::mem::replace(&mut end, pair(b))),
                Some(Token::Function(_)) => outer.push(std::mem::replace(&mut end, b')')),
                Some(Token::Close(b)) if b == end => match outer.pop() {
                    Some(o) => end = o,
                    None => break,
                },
                Some(_) => {}
                None => return &self.src[start.min(self.src.len())..],
            }
        }
        &self.src[start..self.pos - 1]
    }
}

impl<'a> Iterator for Lexer<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        self.skip_comments();
        if self.pos >= self.src.len() {
            return None;
        }
        let b = self.at(0);
        Some(match b {
            _ if is_ws(b) => {
                self.skip_ws();
                Token::Ws
            }
            b'"' | b'\'' => Token::Str(self.string(b)),
            b'#' if is_name(self.at(1)) || self.valid_escape(1) => {
                self.pos += 1;
                Token::Hash(self.take(is_name))
            }
            b'@' if self.starts_ident(1) => {
                self.pos += 1;
                Token::At(self.take(is_name))
            }
            _ if self.starts_number() => {
                let start = self.pos;
                let n = self.number();
                let real = self.src[start..self.pos].contains(['.', 'e', 'E']);
                if self.at(0) == b'%' {
                    self.pos += 1;
                    Token::Percent(n)
                } else if self.starts_ident(0) {
                    Token::Dim(n, self.take(is_name))
                } else if real {
                    Token::Real(n)
                } else {
                    Token::Number(n)
                }
            }
            b'<' if self.src[self.pos..].starts_with("<!--") => {
                self.pos += 4;
                Token::Ws
            }
            b'-' if self.src[self.pos..].starts_with("-->") => {
                self.pos += 3;
                Token::Ws
            }
            _ if self.starts_ident(0) => {
                let name = self.take(is_name);
                if self.at(0) != b'(' {
                    return Some(Token::Ident(name));
                }
                self.pos += 1;
                if !name.eq_ignore_ascii_case("url") {
                    return Some(Token::Function(name));
                }
                // W adresie nie ma komentarzy.
                let blank = |l: &mut Self| l.pos += l.src[l.pos..].bytes().take_while(|b| is_ws(*b)).count();
                blank(self);
                let url = match self.at(0) {
                    q @ (b'"' | b'\'') => self.string(q),
                    _ => self.take(|b| !matches!(b, b')' | b'(' | b'"' | b'\'') && !is_ws(b)),
                };
                blank(self);
                if self.pos < self.src.len() && self.at(0) != b')' {
                    // Zepsuty adres ciągnie się do nawiasu i unieważnia deklarację.
                    self.take(|b| b != b')');
                    self.pos = (self.pos + 1).min(self.src.len());
                    return Some(Token::Delim('\u{FFFD}'));
                }
                self.pos += (self.at(0) == b')') as usize;
                Token::Url(url)
            }
            _ => {
                let c = self.src[self.pos..].chars().next().unwrap();
                self.pos += c.len_utf8();
                match c {
                    ':' => Token::Colon,
                    ';' => Token::Semi,
                    ',' => Token::Comma,
                    '(' | '[' | '{' => Token::Open(b),
                    ')' | ']' | '}' => Token::Close(b),
                    c => Token::Delim(c),
                }
            }
        })
    }
}
