//! Liczby i dane ścieżek w składni SVG. Używa ich też `clip-path: path()`.

use crate::path::{Path, Point};

/// Czyta liczby rozdzielone spacjami lub przecinkami. Znak i kropka też zaczynają nową liczbę.
pub struct Numbers<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> Numbers<'a> {
    pub fn new(src: &'a str) -> Self {
        Numbers { src, pos: 0 }
    }

    /// Whether nothing but numbers was there. A comma at the end promises one more.
    pub fn whole(&self) -> bool {
        self.pos == self.src.len() && !self.src.trim_ascii_end().ends_with(',')
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn skip(&mut self) {
        while self.peek().is_some_and(|b| b.is_ascii_whitespace() || b == b',') {
            self.pos += 1;
        }
    }

    fn command(&mut self) -> Option<u8> {
        self.skip();
        let b = self.peek().filter(|b| b.is_ascii_alphabetic())?;
        self.pos += 1;
        Some(b)
    }

    /// Flaga łuku: jedna cyfra, po której liczba może stać bez odstępu.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let b = self.peek().filter(|b| matches!(b, b'0' | b'1'))?;
        self.pos += 1;
        Some(b == b'1')
    }

    fn point(&mut self) -> Option<Point> {
        Some((self.next()?, self.next()?))
    }
}

impl Iterator for Numbers<'_> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        self.skip();
        let b = &self.src.as_bytes()[self.pos..];
        let at = |i: usize| b.get(i).copied().unwrap_or(0);
        let digits = |mut i: usize| {
            while at(i).is_ascii_digit() {
                i += 1;
            }
            i
        };
        let sign = matches!(at(0), b'+' | b'-') as usize;
        let mut end = digits(sign);
        let mut any = end > sign;
        if at(end) == b'.' {
            let fraction = digits(end + 1);
            any |= fraction > end + 1;
            end = fraction;
        }
        if !any {
            return None;
        }
        if matches!(at(end), b'e' | b'E') {
            let from = end + 1 + matches!(at(end + 1), b'+' | b'-') as usize;
            if digits(from) > from {
                end = digits(from);
            }
        }
        let v = self.src[self.pos..self.pos + end].parse::<f32>().ok().filter(|v| v.is_finite());
        self.pos += end;
        v
    }
}

/// Atrybut `d`. Błąd kończy ścieżkę w tym miejscu, a wcześniejsza część zostaje.
pub fn path_data(d: &str) -> Path {
    let mut out = Path::default();
    commands(&mut Numbers::new(d), &mut out);
    out
}

fn commands(n: &mut Numbers, out: &mut Path) -> Option<()> {
    let (mut at, mut start): (Point, Point) = ((0.0, 0.0), (0.0, 0.0));
    // Punkt kontrolny poprzedniej krzywej i jej stopień, potrzebne skrótom `S` i `T`.
    let mut control: Option<(Point, u8)> = None;
    let mut command = n.command().filter(|c| c.eq_ignore_ascii_case(&b'm'))?;
    loop {
        let (kind, relative) = (command.to_ascii_uppercase(), command.is_ascii_lowercase());
        let base = if relative { at } else { (0.0, 0.0) };
        let shift = |p: Point| (p.0 + base.0, p.1 + base.1);
        let reflected = |degree: u8| match control {
            Some((c, d)) if d == degree => (2.0 * at.0 - c.0, 2.0 * at.1 - c.1),
            _ => at,
        };
        let mut next = None;
        match kind {
            b'M' => {
                at = shift(n.point()?);
                start = at;
                out.move_to(at);
                // Kolejne pary po `M` to zwykłe odcinki.
                command = if relative { b'l' } else { b'L' };
            }
            b'L' => {
                at = shift(n.point()?);
                out.line_to(at);
            }
            b'H' => {
                at.0 = n.next()? + base.0;
                out.line_to(at);
            }
            b'V' => {
                at.1 = n.next()? + base.1;
                out.line_to(at);
            }
            b'C' | b'S' => {
                let a = if kind == b'C' { shift(n.point()?) } else { reflected(3) };
                let (b, p) = (shift(n.point()?), shift(n.point()?));
                out.cubic_to(a, b, p);
                (next, at) = (Some((b, 3)), p);
            }
            b'Q' | b'T' => {
                let c = if kind == b'Q' { shift(n.point()?) } else { reflected(2) };
                let p = shift(n.point()?);
                out.quad_to(c, p);
                (next, at) = (Some((c, 2)), p);
            }
            b'A' => {
                let (rx, ry, turn) = (n.next()?, n.next()?, n.next()?);
                let (large, sweep) = (n.flag()?, n.flag()?);
                at = shift(n.point()?);
                out.arc_to(rx, ry, turn, large, sweep, at);
            }
            b'Z' => {
                out.close();
                at = start;
            }
            _ => return None,
        }
        control = next;
        n.skip();
        match n.peek() {
            None => return Some(()),
            Some(b) if b.is_ascii_alphabetic() => {
                command = b;
                n.pos += 1;
            }
            // Po `Z` musi przyjść nowe polecenie.
            Some(_) if kind == b'Z' => return None,
            Some(_) => {}
        }
        if kind == b'Z' && !matches!(command.to_ascii_uppercase(), b'M' | b'Z') {
            out.move_to(start);
        }
    }
}

pub fn points(s: &str, close: bool) -> Path {
    let mut out = Path::default();
    let mut n = Numbers::new(s);
    if let Some(p) = n.point() {
        out.move_to(p);
        while let Some(p) = n.point() {
            out.line_to(p);
        }
        if close {
            out.close();
        }
    }
    out
}
