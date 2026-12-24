//! Selektor zapisany w postaci, w której oddaje go CSSOM: jednolite odstępy, cudzysłowy i małe litery nazw.

use crate::{
    lexer::{Lexer, Token},
    selector::nth,
};
use std::fmt::Write;

/// Nazwa ze znakami specjalnymi poprzedzonymi ukośnikiem, jak `CSS.escape`.
fn escape(out: &mut String, s: &str) {
    for (i, c) in s.chars().enumerate() {
        let lead = i == 0 || i == 1 && s.starts_with('-');
        match c {
            '\0' => out.push('\u{FFFD}'),
            '\x01'..='\x1F' | '\x7F' => drop(write!(out, "\\{:x} ", c as u32)),
            '0'..='9' if lead => drop(write!(out, "\\{:x} ", c as u32)),
            '-' if s.len() == 1 => out.push_str("\\-"),
            c if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c as u32 >= 0x80 => out.push(c),
            c => out.extend(['\\', c]),
        }
    }
}

pub(crate) fn ident(s: &str) -> String {
    let mut out = String::new();
    escape(&mut out, s);
    out
}

/// Tekst w cudzysłowie.
pub fn string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\0' => out.push('\u{FFFD}'),
            '\x01'..='\x1F' | '\x7F' => drop(write!(out, "\\{:x} ", c as u32)),
            '"' | '\\' => out.extend(['\\', c]),
            c => out.push(c),
        }
    }
    out + "\""
}

fn attribute(out: &mut String, src: &str) {
    let mut l = Lexer::new(src);
    let mut value = false;
    out.push('[');
    while let Some(t) = l.next() {
        match t {
            Token::Ident(s) | Token::Str(s) if value => {
                out.push_str(&string(&s));
                l.skip_ws();
                if let Some(Token::Ident(flag)) = l.next() {
                    out.push(' ');
                    out.push_str(&flag.to_ascii_lowercase());
                }
            }
            Token::Ident(s) => escape(out, &s),
            Token::Delim(c) => {
                out.push(c);
                value |= c == '=';
            }
            _ => {}
        }
    }
    out.push(']');
}

fn function(out: &mut String, name: &str, src: &str) {
    let name = name.to_ascii_lowercase();
    let args = match &*name {
        "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
            let lower = src.to_ascii_lowercase();
            let (index, of) = lower.split_once(" of ").map_or((src, None), |(a, _)| (&src[..a.len()], Some(&src[a.len() + 4..])));
            let index = match nth(index) {
                Some((0, b)) => b.to_string(),
                Some((a, b)) => {
                    let a = match a {
                        1 => "n".into(),
                        -1 => "-n".into(),
                        a => format!("{a}n"),
                    };
                    if b == 0 { a } else { format!("{a}{b:+}") }
                }
                None => index.trim().into(),
            };
            of.map_or(index.clone(), |s| format!("{index} of {}", selector(s)))
        }
        "is" | "where" | "not" | "has" | "host" | "host-context" | "slotted" | "matches" | "-webkit-any" | "cue" => selector(src),
        "lang" => src.split(',').map(str::trim).collect::<Vec<_>>().join(", "),
        _ => src.split_ascii_whitespace().collect::<Vec<_>>().join(" "),
    };
    let _ = write!(out, "{name}({args})");
}

/// Zapis listy selektorów. Treści, której nie rozumie, nie zmienia poza odstępami.
pub fn selector(src: &str) -> String {
    let mut out = String::new();
    let mut l = Lexer::new(src.trim());
    // Odstęp jest łącznikiem dopiero, gdy nie stoi przy nim inny.
    let mut gap = false;
    while let Some(t) = l.next() {
        let joint = matches!(t, Token::Comma | Token::Delim('>' | '+' | '~'));
        if std::mem::take(&mut gap) && !joint && !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        match t {
            Token::Ws => gap = true,
            Token::Comma => out.push_str(", "),
            Token::Delim(c @ ('>' | '+' | '~')) => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                out.extend([c, ' ']);
            }
            Token::Delim(c) => {
                out.push(c);
                if let ('.', Some(Token::Ident(s))) = (c, l.clone().next()) {
                    l.next();
                    escape(&mut out, &s);
                }
            }
            Token::Ident(s) => escape(&mut out, &s),
            Token::Hash(s) => {
                out.push('#');
                escape(&mut out, &s);
            }
            Token::Open(b'[') => attribute(&mut out, l.skip_block()),
            Token::Colon => {
                out.push(':');
                match l.clone().next() {
                    Some(Token::Ident(s)) => {
                        l.next();
                        let s = s.to_ascii_lowercase();
                        // Cztery stare pseudoelementy wolno pisać z jednym dwukropkiem.
                        if !out.ends_with("::") && matches!(&*s, "before" | "after" | "first-line" | "first-letter") {
                            out.push(':');
                        }
                        escape(&mut out, &s);
                    }
                    Some(Token::Function(s)) => {
                        l.next();
                        let inner = l.skip_block();
                        function(&mut out, &s, inner);
                    }
                    _ => {}
                }
            }
            Token::Function(s) => {
                let inner = l.skip_block();
                function(&mut out, &s, inner);
            }
            Token::Str(s) => out.push_str(&string(&s)),
            Token::Number(v) | Token::Percent(v) => drop(write!(out, "{v}")),
            Token::Dim(v, unit) => drop(write!(out, "{v}{unit}")),
            _ => {}
        }
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn zapis_selektora() {
        for (src, want) in [
            ("div ol>li p", "div ol > li p"),
            (" a ,b+ c ~d ", "a, b + c ~ d"),
            ("[att=val]", "[att=\"val\"]"),
            ("[ data-x ~= 'a\"b' I ]:HOVER", "[data-x~=\"a\\\"b\" i]:hover"),
            (":nth-child( 1N + 0 )", ":nth-child(n)"),
            (":nth-child(even)", ":nth-child(2n)"),
            (":nth-last-of-type(-n-3)", ":nth-last-of-type(-n-3)"),
            (":is(div , .a>.b):before", ":is(div, .a > .b)::before"),
            (":has(> img)", ":has(> img)"),
            ("*.a#b", "*.a#b"),
            (".\\31 a\\:b", ".\\31 a\\:b"),
            ("&:not(.x) .y", "&:not(.x) .y"),
        ] {
            assert_eq!(super::selector(src), want, "{src}");
        }
    }
}
