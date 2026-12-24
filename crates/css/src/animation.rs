//! Stan, w którym animacje CSS zostawiają element. Ruchu nie pokazujemy, ale strony często chowają treść
//! przez `opacity: 0` i odsłaniają ją animacją z `forwards`, więc bez jej końca treść by znikła.

use crate::{
    lexer::{Lexer, Token},
    sheet::UNITS,
    values::Cur,
};

/// Która klatka jest widoczna: początek albo koniec `@keyframes`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Frame {
    First,
    Last,
}

#[derive(Default)]
struct Settings {
    names: Vec<Box<str>>,
    iterations: Vec<f32>,
    reverse: Vec<(bool, bool)>,
    fill: Vec<bool>,
    /// Postęp zależy od przewijania strony, a ona stoi na początku.
    scroll: bool,
}

pub(crate) fn animated(name: &str) -> bool {
    let n = name.strip_prefix("-webkit-").unwrap_or(name);
    n.get(..9).is_some_and(|p| p.eq_ignore_ascii_case("animation"))
}

/// Animacje, po których zostaje ślad, wyznaczone z deklaracji od najsłabszej do najsilniejszej.
pub(crate) fn endings<'a>(decls: impl Iterator<Item = (&'a str, String)>) -> Vec<(Box<str>, Frame)> {
    let mut s = Settings::default();
    for (name, value) in decls {
        let name = name.to_ascii_lowercase();
        let mut parts = Cur::new(&value, UNITS).split_commas();
        match name.strip_prefix("-webkit-").unwrap_or(&name) {
            "animation" => {
                s = Settings::default();
                for p in &mut parts {
                    let (mut name, mut n, mut turn, mut fill) = (None, 1.0, (false, false), false);
                    while !p.done() {
                        if let Some(v) = iterations(p) {
                            n = v;
                        } else if let Some(v) = direction(p) {
                            turn = v;
                        } else if let Some(v) = fills(p) {
                            fill = v;
                        } else if p.one_of(&TIMING).is_some() {
                        } else if let Some(v) = title(p) {
                            name = v.or(name);
                        } else if p.accept(Some).is_none() {
                            break;
                        }
                    }
                    s.names.push(name.unwrap_or_default());
                    s.iterations.push(n);
                    s.reverse.push(turn);
                    s.fill.push(fill);
                }
            }
            "animation-name" => s.names = parts.iter_mut().filter_map(title).map(Option::unwrap_or_default).collect(),
            "animation-iteration-count" => s.iterations = parts.iter_mut().filter_map(iterations).collect(),
            "animation-direction" => s.reverse = parts.iter_mut().filter_map(direction).collect(),
            "animation-fill-mode" => s.fill = parts.iter_mut().filter_map(fills).collect(),
            "animation-timeline" => s.scroll = value.trim_start().starts_with("scroll("),
            _ => {}
        }
    }
    fn nth<T: Copy>(list: &[T], i: usize, or: T) -> T {
        if list.is_empty() { or } else { list[i % list.len()] }
    }
    let mut out = Vec::new();
    for (i, name) in s.names.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
        let n = nth(&s.iterations, i, 1.0);
        let (reverse, alternate) = nth(&s.reverse, i, (false, false));
        if !nth(&s.fill, i, false) || n.is_infinite() && !s.scroll {
            continue;
        }
        let back = !s.scroll && alternate && n.ceil() % 2.0 == 0.0;
        out.push((name.clone(), if (reverse != back) != s.scroll { Frame::First } else { Frame::Last }));
    }
    out
}

const TIMING: [(&str, ()); 9] =
    [("linear", ()), ("ease", ()), ("ease-in", ()), ("ease-out", ()), ("ease-in-out", ()), ("step-start", ()), ("step-end", ()), ("running", ()), ("paused", ())];

fn iterations(c: &mut Cur) -> Option<f32> {
    if c.keyword("infinite") { Some(f32::INFINITY) } else { c.attempt(|c| c.number()) }
}

/// Czy animacja biegnie od końca i czy zawraca.
fn direction(c: &mut Cur) -> Option<(bool, bool)> {
    c.one_of(&[("normal", (false, false)), ("reverse", (true, false)), ("alternate", (false, true)), ("alternate-reverse", (true, true))])
}

fn fills(c: &mut Cur) -> Option<bool> {
    c.one_of(&[("forwards", true), ("both", true), ("backwards", false)])
}

fn title(c: &mut Cur) -> Option<Option<Box<str>>> {
    if c.keyword("none") {
        return Some(None);
    }
    c.string().map(|s| s.as_ref().into()).or_else(|| c.ident().map(Into::into)).map(Some)
}

/// Deklaracje pierwszej lub ostatniej klatki z ciała `@keyframes`.
pub(crate) fn frame(body: &str, which: Frame) -> impl Iterator<Item = std::ops::Range<usize>> {
    let mut l = Lexer::new(body);
    let mut head = 0;
    std::iter::from_fn(move || {
        while let Some(t) = l.next() {
            if t != Token::Open(b'{') {
                continue;
            }
            let (names, start) = (&body[head..l.pos - 1], l.pos);
            l.skip_block();
            let end = if body[..l.pos].ends_with('}') { l.pos - 1 } else { l.pos };
            head = l.pos;
            let hit = names.split(',').any(|n| {
                let n = n.trim();
                let at = n.strip_suffix('%').and_then(|v| v.trim().parse::<f32>().ok());
                match which {
                    Frame::First => at == Some(0.0) || n.eq_ignore_ascii_case("from"),
                    Frame::Last => at == Some(100.0) || n.eq_ignore_ascii_case("to"),
                }
            });
            if hit {
                return Some(start..end);
            }
        }
        None
    })
}
