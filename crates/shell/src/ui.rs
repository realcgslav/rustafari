//! Pasek przeglądarki. To zwykła strona HTML, którą rysuje ten sam silnik.

use rf_engine::Page;
use rf_net::Url;
use rf_text::{Fonts, Spec};

pub const HEIGHT: f32 = 48.0;
const FONT: f32 = 14.0;
const FIELD_LEFT: f32 = 132.0;

const CSS: &str = "
* { box-sizing: border-box }
body { margin: 0; height: 48px; display: flex; align-items: center; gap: 4px; padding: 0 12px; background: #f6f5f3; border-bottom: 1px solid #dcd9d4; font: 14px system-ui; color: #24221f }
.b { width: 34px; height: 34px; border-radius: 9px; display: flex; align-items: center; justify-content: center; font-size: 18px }
.b.off { color: #bdb8b0 }
.b.hot { background: #e6e3de }
#field { flex: 1; height: 34px; margin-left: 6px; border-radius: 10px; background: #fff; border: 1px solid #dcd9d4; padding: 0 12px; line-height: 32px; overflow: hidden; white-space: pre }
#field.on { border: 2px solid #1f7a4d; padding: 0 11px; line-height: 30px }
#field .dim { color: #8b867e }
#field .all { background: #b9e2cb }
#caret { display: inline-block; width: 1px; height: 18px; background: #1f7a4d; vertical-align: middle; margin-right: -1px }
#load { position: absolute; left: 0; bottom: 0; height: 2px; width: 35%; background: #1f7a4d }
";

/// Stan paska adresu.
#[derive(Default)]
pub struct Bar {
    pub text: String,
    /// Położenie kursora w bajtach.
    pub caret: usize,
    pub focused: bool,
    pub all: bool,
}

impl Bar {
    pub fn focus(&mut self) {
        (self.focused, self.all, self.caret) = (true, !self.text.is_empty(), self.text.len());
    }

    pub fn insert(&mut self, s: &str) {
        self.take_all();
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        self.text.insert_str(self.caret, &s);
        self.caret += s.len();
    }

    /// Usuwa zaznaczenie. Zwraca, czy było co usuwać.
    fn take_all(&mut self) -> bool {
        if std::mem::take(&mut self.all) {
            self.text.clear();
            self.caret = 0;
            return true;
        }
        false
    }

    pub fn backspace(&mut self) {
        if !self.take_all() && self.caret > 0 {
            self.left();
            self.text.remove(self.caret);
        }
    }

    pub fn delete(&mut self) {
        if !self.take_all() && self.caret < self.text.len() {
            self.text.remove(self.caret);
        }
    }

    pub fn left(&mut self) {
        self.caret = if std::mem::take(&mut self.all) { 0 } else { self.text[..self.caret].char_indices().next_back().map_or(0, |c| c.0) };
    }

    pub fn right(&mut self) {
        self.all = false;
        self.caret += self.text[self.caret..].chars().next().map_or(0, char::len_utf8);
    }
}

pub struct Look<'a> {
    pub bar: &'a Bar,
    pub back: bool,
    pub forward: bool,
    pub loading: bool,
    pub hot: Option<&'a str>,
    pub width: f32,
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;")
}

pub fn page(l: &Look, fonts: &Fonts) -> Page {
    let button = |id: &str, sign: &str, on: bool| {
        let class = if !on { " off" } else if l.hot == Some(id) { " hot" } else { "" };
        format!("<div class='b{class}' id={id}>{sign}</div>")
    };
    let bar = l.bar;
    let (text, shift) = if !bar.focused {
        // Poza edycją wyróżniamy nazwę serwera, bo to ona mówi, gdzie jesteśmy.
        let host = Url::parse(&bar.text).filter(Url::is_http).map(|u| u.authority());
        let html = match host.as_ref().and_then(|h| bar.text.split_once(h.as_str())) {
            Some((a, b)) => format!("<span class=dim>{}</span>{}<span class=dim>{}</span>", escape(a), escape(host.as_ref().unwrap()), escape(b)),
            None if bar.text.is_empty() => "<span class=dim>Wpisz adres lub szukaj</span>".into(),
            None => escape(&bar.text),
        };
        (html, 0.0)
    } else if bar.all {
        (format!("<span class=all>{}</span>", escape(&bar.text)), 0.0)
    } else {
        let (a, b) = bar.text.split_at(bar.caret);
        let spec = Spec { families: &["system-ui".into()], size: FONT, weight: 400, italic: false };
        // Długi adres przesuwa się tak, by kursor był widoczny.
        let room = l.width - FIELD_LEFT - 40.0;
        (format!("{}<i id=caret></i>{}", escape(a), escape(b)), (fonts.width(a, &spec) - room).max(0.0))
    };
    let html = format!(
        "<!doctype html><style>{CSS}</style><body>{}{}{}<div id=field class='{}'><span style='margin-left:-{shift}px'>{text}</span></div>{}",
        button("back", "←", l.back),
        button("forward", "→", l.forward),
        button("reload", if l.loading { "×" } else { "↻" }, true),
        if bar.focused { "on" } else { "" },
        if l.loading { "<div id=load></div>" } else { "" }
    );
    Page::from_html(Url::parse("about:ui").expect("stały adres"), &html)
}

/// Zamienia wpisany tekst na adres albo wyszukiwanie.
pub fn address(s: &str) -> Option<Url> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(u) = Url::parse(s).filter(|u| u.is_http() || matches!(u.scheme.as_str(), "file" | "data")) {
        return Some(u);
    }
    if s.starts_with('/') {
        return Url::parse(&format!("file://{s}"));
    }
    let host = s.split(['/', '?', '#']).next().unwrap_or_default();
    let name = host.split(':').next().unwrap_or_default();
    if !s.contains(' ') && (name == "localhost" || name.contains('.') && !name.starts_with('.') && !name.ends_with('.')) {
        let local = name == "localhost" || name.parse::<std::net::Ipv4Addr>().is_ok();
        return Url::parse(&format!("{}://{s}", if local { "http" } else { "https" }));
    }
    let query: String = s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    Url::parse(&format!("https://html.duckduckgo.com/html/?q={query}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wpisany_tekst() {
        for (text, want) in [
            ("example.com/a", "https://example.com/a"),
            ("localhost:3000", "http://localhost:3000/"),
            ("http://x.pl", "http://x.pl/"),
            ("żółw morski", "https://html.duckduckgo.com/html/?q=%C5%BC%C3%B3%C5%82w%20morski"),
            ("rust", "https://html.duckduckgo.com/html/?q=rust"),
            ("/tmp/a.html", "file:///tmp/a.html"),
        ] {
            assert_eq!(address(text).unwrap().to_string(), want);
        }
    }

    #[test]
    fn edycja() {
        let mut b = Bar { text: "ąb".into(), ..Default::default() };
        b.focus();
        b.right();
        b.left();
        b.backspace();
        assert_eq!((b.text.as_str(), b.caret), ("b", 0));
        b.focus();
        b.insert("nowy\n");
        assert_eq!((b.text.as_str(), b.caret), ("nowy", 4));
    }
}
