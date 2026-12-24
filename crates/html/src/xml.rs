//! Budowanie drzewa z XHTML: każdy znacznik otwiera i zamyka dokładnie to, co nazywa.

use crate::{
    foreign,
    tokenizer::{Tag, Token},
    tree::Parser,
};
use rf_dom::Ns;

impl Parser {
    /// Parser strony XHTML. Różni się od HTML tokenami (`<div/>`, CDATA, komentarze w `<style>`) i budową drzewa.
    pub fn xml(input: &str, scripting: bool) -> Self {
        let mut p = Parser::new(input, scripting);
        p.xml = true;
        p
    }

    pub(crate) fn feed_xml(&mut self, token: Token) {
        match token {
            Token::Start(mut t) => {
                let ns = self.namespace(&mut t);
                foreign::adjust(&mut t, ns);
                let n = self.create(ns, &t);
                self.insert_open(n);
            }
            Token::End(t) => {
                let name = t.name.rsplit(':').next().unwrap_or_default();
                let named = |&n: &_| self.doc.tag(n).is_some_and(|tag| tag.eq_ignore_ascii_case(name));
                if let Some(i) = self.open.iter().rposition(named) {
                    self.open.truncate(i);
                }
            }
            // Poza elementem głównym dokument nie ma tekstu.
            Token::Text(s) if !self.open.is_empty() => self.insert_text(&s),
            Token::Text(_) => {}
            t @ (Token::Comment(_) | Token::Pi(_)) => _ = self.insert_comment(t, None),
            Token::Doctype(d) => {
                let n = self.doc.create_doctype(&d.name);
                self.doc.append(self.root, n);
            }
            Token::Eof => _ = self.stop(),
        }
    }

    /// Przestrzeń nazw z `xmlns` elementu albo jego przodków. Z nazwy znika przedrostek, który na nią wskazywał.
    fn namespace(&self, t: &mut Tag) -> Ns {
        let of = |uri: &str| match uri {
            "http://www.w3.org/1999/xhtml" => Ns::Html,
            "http://www.w3.org/2000/svg" => Ns::Svg,
            "http://www.w3.org/1998/Math/MathML" => Ns::MathMl,
            _ => Ns::Other,
        };
        if let Some((prefix, local)) = t.name.split_once(':') {
            let attr = format!("xmlns:{prefix}");
            if let Some(uri) = t.attr(&attr).or_else(|| self.open.iter().rev().find_map(|&n| self.doc.attr(n, &attr))) {
                let ns = of(uri);
                t.name = local.to_owned();
                return ns;
            }
        }
        t.attr("xmlns").map(of).or_else(|| self.doc.ns(*self.open.last()?)).unwrap_or(Ns::Other)
    }
}
