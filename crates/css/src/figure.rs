//! Ścieżki z `clip-path`: `path()` z danymi SVG i `shape()` z długościami CSS. Obie mają tę samą postać, więc mieszają się ze sobą.

use crate::{
    mix::Mix,
    computed::{len, number},
    style::position,
    values::{Cur, Len},
};
use std::{fmt::Write, rc::Rc};

/// Punkt, od którego liczy się punkt kontrolny.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum From {
    Origin,
    Start,
    End,
}

/// Jedno polecenie ścieżki.
#[derive(Clone, PartialEq, Debug)]
pub struct Step {
    /// Wielka litera polecenia SVG.
    kind: u8,
    /// Czy punkt końcowy liczy się od bieżącego.
    by: bool,
    /// Wartości w kolejności z danych SVG.
    values: Vec<Len>,
    /// Punkty odniesienia kolejnych punktów kontrolnych.
    from: [From; 2],
    /// Czy łuk ma jeden promień, którego procent liczy się od przekątnej.
    round: bool,
}

impl Step {
    fn new(kind: u8, by: bool, values: Vec<Len>) -> Step {
        Step { kind, by, values, from: [if by { From::Start } else { From::Origin }; 2], round: false }
    }

    /// Stan pośredni poleceń tego samego rodzaju.
    pub(crate) fn mix(&self, to: &Step, t: f32) -> Option<Step> {
        if (self.kind, self.by, self.from, self.round) != (to.kind, to.by, to.from, to.round) {
            return None;
        }
        // Przy różnych flagach łuku wygrywa większy łuk i kierunek zgodny z zegarem.
        let flag = |i: usize| self.kind == b'A' && (i == 3 || i == 4);
        let one = |(i, (a, b)): (usize, (&Len, &Len))| if flag(i) && a != b && t > 0.0 && t < 1.0 { Len::px(1.0) } else { a.toward(b, t) };
        Some(Step { values: self.values.iter().zip(&to.values).enumerate().map(one).collect(), ..self.clone() })
    }
}

impl Mix for Step {
    fn grown(&self, k: f32) -> Step {
        // An arc has an angle and two flags between its radii and its end.
        let plain = |i: usize| self.kind == b'A' && (2..5).contains(&i);
        let values = self.values.iter().enumerate().map(|(i, v)| if plain(i) { v.clone() } else { v.grown(k) }).collect();
        Step { values, ..self.clone() }
    }
}

/// Dane ścieżki SVG dla pudełka o podanym rozmiarze.
pub fn data(steps: &[Step], (w, h): (f32, f32)) -> String {
    let mut out = String::new();
    let (mut at, mut start) = ((0.0, 0.0), (0.0, 0.0));
    for s in steps {
        let v = &s.values;
        let base = if s.by { at } else { (0.0, 0.0) };
        let end = match (s.kind, v.as_slice()) {
            (b'Z', _) => start,
            (b'H', [x]) => (base.0 + x.resolve(w), at.1),
            (b'V', [y]) => (at.0, base.1 + y.resolve(h)),
            (_, [.., x, y]) => (base.0 + x.resolve(w), base.1 + y.resolve(h)),
            _ => continue,
        };
        out.push(s.kind as char);
        let mut put = |(x, y): (f32, f32)| write!(out, "{x} {y} ").unwrap();
        match s.kind {
            b'C' | b'S' | b'Q' => {
                for (i, p) in v[..v.len() - 2].chunks_exact(2).enumerate() {
                    let base = match s.from[i] {
                        From::Origin => (0.0, 0.0),
                        From::Start => at,
                        From::End => end,
                    };
                    put((base.0 + p[0].resolve(w), base.1 + p[1].resolve(h)));
                }
                put(end);
            }
            b'A' => {
                let round = w.hypot(h) / std::f32::consts::SQRT_2;
                put((v[0].resolve(if s.round { round } else { w }), v[1].resolve(if s.round { round } else { h })));
                write!(out, "{} {} {} ", v[2].resolve(0.0), v[3].resolve(0.0), v[4].resolve(0.0)).unwrap();
                write!(out, "{} {} ", end.0, end.1).unwrap();
            }
            b'H' => write!(out, "{} ", end.0).unwrap(),
            b'V' => write!(out, "{} ", end.1).unwrap(),
            b'Z' => {}
            _ => put(end),
        }
        at = end;
        if s.kind == b'M' {
            start = end;
        }
    }
    out
}

/// Zapis dla skryptów: `shape()` z długościami CSS albo `path()` z danymi SVG.
pub(crate) fn css(steps: &[Step], css: bool, even_odd: bool) -> String {
    let join = |v: &[Len]| v.iter().map(len).collect::<Vec<_>>().join(" ");
    if !css {
        let one = |s: &Step| {
            let kind = if s.by { s.kind.to_ascii_lowercase() } else { s.kind } as char;
            s.values.iter().fold(kind.to_string(), |out, v| out + " " + &number(v.resolve(0.0)))
        };
        return format!("path({}\"{}\")", if even_odd { "evenodd, " } else { "" }, steps.iter().map(one).collect::<Vec<_>>().join(" "));
    }
    let mut out = format!("shape({}from {}", if even_odd { "evenodd " } else { "" }, join(&steps[0].values));
    for s in &steps[1..] {
        let Some(&(name, _)) = KINDS.iter().find(|k| k.1 == match s.kind { b'Q' => b'C', b'T' => b'S', k => k }) else { continue };
        out += &format!(", {name}");
        if s.kind == b'Z' {
            continue;
        }
        let (rest, end) = s.values.split_at(s.values.len() - if matches!(s.kind, b'H' | b'V') { 1 } else { 2 });
        out += &format!(" {} {}", if s.by { "by" } else { "to" }, join(end));
        if let [rx, ry, turn, large, sweep] = rest {
            out += &format!(" of {}", if s.round || rx == ry { len(rx) } else { format!("{} {}", len(rx), len(ry)) });
            out += if sweep.resolve(0.0) != 0.0 { " cw" } else { "" };
            out += if large.resolve(0.0) != 0.0 { " large" } else { "" };
            if turn.resolve(0.0) != 0.0 {
                out += &format!(" rotate {}deg", number(turn.resolve(0.0)));
            }
            continue;
        }
        for (i, p) in rest.chunks_exact(2).enumerate() {
            out += if i == 0 { " with " } else { " / " };
            out += &join(p);
            out += match s.from[i] {
                From::Origin if s.by => " from origin",
                From::Start if !s.by => " from start",
                From::End => " from end",
                _ => "",
            };
        }
    }
    out + ")"
}

/// Polecenia z danych SVG. `None`, gdy dane są niepoprawne.
pub(crate) fn path(d: &str) -> Option<Rc<[Step]>> {
    let mut rest = d.trim_ascii_start();
    let mut out: Vec<Step> = Vec::new();
    let mut kind = 0;
    while let Some(&first) = rest.as_bytes().first() {
        if first.is_ascii_alphabetic() {
            (kind, rest) = (first, &rest[1..]);
        } else if out.is_empty() || kind.eq_ignore_ascii_case(&b'z') {
            return None;
        } else if kind.eq_ignore_ascii_case(&b'm') {
            // Kolejne pary po `M` to zwykłe odcinki.
            kind -= 1;
        }
        let upper = kind.to_ascii_uppercase();
        let count = match upper {
            b'M' | b'L' | b'T' => 2,
            b'H' | b'V' => 1,
            b'C' => 6,
            b'S' | b'Q' => 4,
            b'A' => 7,
            b'Z' => 0,
            _ => return None,
        };
        if out.is_empty() && upper != b'M' {
            return None;
        }
        let mut values = Vec::with_capacity(count);
        for i in 0..count {
            let (v, tail) = value(rest, upper == b'A' && (i == 3 || i == 4))?;
            values.push(Len::px(v));
            rest = tail;
        }
        out.push(Step::new(upper, kind != upper && upper != b'Z', values));
        rest = rest.trim_ascii_start();
    }
    Some(out.into())
}

/// Liczba z początku danych i reszta za nią. Flaga łuku to jedna cyfra, po której liczba może stać bez odstępu.
fn value(s: &str, flag: bool) -> Option<(f32, &str)> {
    let s = s.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
    let b = s.as_bytes();
    if flag {
        return Some((match b.first()? { b'0' => 0.0, b'1' => 1.0, _ => return None }, &s[1..]));
    }
    let digits = |from: usize| from + b[from.min(b.len())..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut end = digits(matches!(b.first(), Some(b'+' | b'-')) as usize);
    if b.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let from = end + 1 + matches!(b.get(end + 1), Some(b'+' | b'-')) as usize;
        end = if digits(from) > from { digits(from) } else { end };
    }
    let v: f32 = s[..end].parse().ok()?;
    v.is_finite().then_some((v, &s[end..]))
}

/// Zawartość `shape()` bez reguły wypełniania.
pub(crate) fn shape(c: &mut Cur) -> Option<Rc<[Step]>> {
    if !c.keyword("from") {
        return None;
    }
    let (x, y) = position(c)?;
    if !c.comma() {
        return None;
    }
    let steps = c.split_commas().into_iter().map(|mut c| step(&mut c).filter(|_| c.done()));
    [Some(Step::new(b'M', false, vec![x, y]))].into_iter().chain(steps).collect()
}

const KINDS: &[(&str, u8)] = &[("move", b'M'), ("line", b'L'), ("hline", b'H'), ("vline", b'V'), ("curve", b'C'), ("smooth", b'S'), ("arc", b'A'), ("close", b'Z')];

fn step(c: &mut Cur) -> Option<Step> {
    let kind = c.one_of(KINDS)?;
    if kind == b'Z' {
        return Some(Step::new(kind, false, vec![]));
    }
    let by = c.one_of(&[("to", false), ("by", true)])?;
    let pair = |c: &mut Cur| Some((c.len()?, c.len()?));
    let end = match kind {
        b'H' | b'V' => {
            let sides: &[(&str, f32)] = if kind == b'H' { &[("left", 0.0), ("center", 0.5), ("right", 1.0), ("x-start", 0.0), ("x-end", 1.0)] } else { &[("top", 0.0), ("center", 0.5), ("bottom", 1.0), ("y-start", 0.0), ("y-end", 1.0)] };
            let side = if by { None } else { c.one_of(sides).map(Len::pct) };
            return Some(Step::new(kind, by, vec![side.or_else(|| c.len())?]));
        }
        _ if by => pair(c)?,
        _ => position(c)?,
    };
    let mut s = Step::new(kind, by, vec![]);
    let control = |c: &mut Cur, i: usize, s: &mut Step| {
        let (x, y) = if by { pair(c)? } else { position(c)? };
        if c.keyword("from") {
            s.from[i] = c.one_of(&[("start", From::Start), ("end", From::End), ("origin", From::Origin)])?;
        }
        s.values.extend([x, y]);
        Some(())
    };
    match kind {
        b'C' => {
            c.keyword("with").then_some(())?;
            control(c, 0, &mut s)?;
            if c.delim('/') { control(c, 1, &mut s)? } else { s.kind = b'Q' }
        }
        b'S' => {
            if c.keyword("with") { control(c, 0, &mut s)? } else { s.kind = b'T' }
        }
        b'A' => {
            c.keyword("of").then_some(())?;
            let rx = c.len()?;
            let ry = c.len();
            s.round = ry.is_none();
            let (mut sweep, mut large, mut turn) = (None, None, None);
            while !c.done() {
                if let Some(v) = c.one_of(&[("cw", 1.0), ("ccw", 0.0)]).filter(|_| sweep.is_none()) {
                    sweep = Some(v);
                } else if let Some(v) = c.one_of(&[("large", 1.0), ("small", 0.0)]).filter(|_| large.is_none()) {
                    large = Some(v);
                } else if turn.is_none() && c.keyword("rotate") {
                    turn = Some(c.angle()?);
                } else {
                    return None;
                }
            }
            let rest = [turn, large, sweep].map(|v| Len::px(v.unwrap_or(0.0)));
            s.values = [ry.map_or([rx.clone(), rx.clone()], |ry| [rx, ry]).to_vec(), rest.to_vec()].concat();
        }
        _ => {}
    }
    s.values.extend([end.0, end.1]);
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::values::Units;

    #[test]
    fn dane_i_ksztalt_daja_to_samo() {
        let of = |s: &str| data(&shape(&mut Cur::new(s, Units::new(16.0))).unwrap(), (200.0, 100.0));
        let svg = |s: &str| data(&path(s).unwrap(), (0.0, 0.0));
        assert_eq!(of("from 10px 10%, hline by 25%, vline to bottom, line to center, close, move by 1em 0"), svg("M10 10h50V100L100 50zm16 0"));
        assert_eq!(of("from 0 0, curve to 50% 50% with 10px 0 / 0 -10px from end"), svg("M0 0C10 0 100 40 100 50"));
        assert_eq!(of("from 5px 5px, smooth by 10px 10px, arc to 0 0 of 10px 20px large cw rotate 30deg"), svg("M5 5t10 10A10 20 30 1 1 0 0"));
        assert_eq!(svg("m1-2.5.5e1,-.25 a1 1 0 01 3 4"), "M1 -2.5 L6 -2.75 A1 1 0 0 1 9 1.25 ");
        assert!(path("L1 1").is_none() && path("M1").is_none() && path("M1 1 z 5").is_none() && path("").is_some());
        let bad = |s: &str| shape(&mut Cur::new(s, Units::new(16.0))).is_none();
        assert!(bad("from 0 0") && bad("from 0 0, line 1px 1px") && bad("from 0 0, curve to 1px 1px") && bad("from 0 0, arc to 1px 1px of 1px cw ccw"));
    }

    #[test]
    fn stan_posredni_luku() {
        let (a, b) = (path("M0 0A10 10 0 0 0 5 5").unwrap(), path("M0 0A20 10 0 1 0 9 5").unwrap());
        let mixed: Vec<Step> = a.iter().zip(&*b).map(|(a, b)| a.mix(b, 0.5).unwrap()).collect();
        assert_eq!(data(&mixed, (0.0, 0.0)), "M0 0 A15 10 0 1 0 7 5 ");
        // Zamknięcie jest tym samym poleceniem bez względu na wielkość litery i funkcję.
        let close = shape(&mut Cur::new("from 0 0, close", Units::new(16.0))).unwrap();
        assert_eq!((&path("M0 0z").unwrap(), &path("M0 0Z").unwrap()), (&close, &close));
    }
}
