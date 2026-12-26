//! Czytanie wartości CSS: kursor po tokenach, długości i `calc()`.

use crate::{
    anchor::{self, Reference},
    color::Color,
    lexer::{DEEP, Lexer, Token},
};
use std::{borrow::Cow, rc::Rc};

/// Dane potrzebne do zamiany wartości względnych na końcowe.
#[derive(Clone, Copy, Debug)]
pub struct Units {
    pub em: f32,
    pub rem: f32,
    /// Szerokość i wysokość okna w pikselach CSS.
    pub viewport: (f32, f32),
    /// Rozmiar najbliższego kontenera, od którego liczą się `cqw` i `cqh`.
    pub container: (f32, f32),
    /// Czy wiersze elementu są pionowe: wtedy `vi` mierzy wysokość okna, a `vb` szerokość.
    pub vertical: bool,
    /// Wymiary kroju elementu i kroju korzenia. `None`, gdy wartość ich nie używa albo nie ma skąd ich wziąć.
    pub font: Option<FontUnits>,
    pub root_font: Option<FontUnits>,
    /// Kolor tekstu, czyli `currentColor`.
    pub current: Color,
    /// Czy element używa ciemnego wariantu kolorów (`color-scheme: dark`).
    pub dark: bool,
    /// How many times larger `zoom` makes every length that does not depend on another size.
    pub zoom: f32,
    /// Co mierzą liczby z jednostką.
    pub(crate) dim: Dim,
}

/// Wymiar czytanej wartości. Rachunki w `calc()` są dla każdego takie same.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Dim {
    Length,
    /// Sekundy.
    Time,
    /// Stopnie.
    Angle,
    /// Punkty obrazu na piksel CSS.
    Resolution,
}

impl Units {
    pub const fn new(em: f32) -> Units {
        Units { em, rem: 16.0, viewport: (0.0, 0.0), vertical: false, container: (0.0, 0.0), font: None, root_font: None, current: Color::BLACK, dark: false, zoom: 1.0, dim: Dim::Length }
    }
}

/// Units which depend on the font, in pixels: the height of `x`, the width of `0`, the height of capitals, the width of `水`,
/// the height of a line and the distance from its top to the baseline.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FontUnits {
    pub ex: f32,
    pub ch: f32,
    pub cap: f32,
    pub ic: f32,
    pub lh: f32,
    pub base: f32,
}

impl FontUnits {
    pub fn by(self, k: f32) -> FontUnits {
        FontUnits { ex: self.ex * k, ch: self.ch * k, cap: self.cap * k, ic: self.ic * k, lh: self.lh * k, base: self.base * k }
    }

    /// Typowe proporcje, gdy kroju nie znamy.
    fn typical(em: f32) -> FontUnits {
        FontUnits { ex: em * 0.5, ch: em * 0.5, cap: em * 0.7, ic: em, lh: em * 1.2, base: em * 0.9 }
    }

    /// Czy w wartości jest liczba z taką jednostką. Pomyłka na „tak” kosztuje tylko zbędny pomiar.
    pub(crate) fn needed(value: &str) -> bool {
        let b = value.as_bytes();
        let unit = |b: &[u8]| ["ex", "ch", "cap", "ic", "lh"].iter().any(|u| b.get(..u.len()).is_some_and(|b| b.eq_ignore_ascii_case(u.as_bytes())));
        b.windows(3).enumerate().any(|(i, w)| {
            (w[0].is_ascii_digit() || w[0] == b'.') && (unit(&b[i + 1..]) || w[1].eq_ignore_ascii_case(&b'r') && unit(&b[i + 2..]))
        })
    }
}

/// Długość z częścią procentową, np. `calc(100% - 20px)`.
#[derive(Clone, PartialEq, Debug)]
pub enum Len {
    Linear { px: f32, pct: f32 },
    /// `min()`, `max()` i `clamp()` z procentami, których nie da się policzyć przed layoutem.
    Calc(Rc<Calc>),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Calc {
    Min(Vec<Len>),
    Max(Vec<Len>),
    Sum(Len, Len),
    Mul(Len, f32),
    Anchor(Reference),
}

impl Len {
    pub const ZERO: Len = Len::px(0.0);

    pub const fn px(px: f32) -> Len {
        Len::Linear { px, pct: 0.0 }
    }

    pub fn pct(pct: f32) -> Len {
        Len::Linear { px: 0.0, pct }
    }

    /// Wartość w pikselach dla podanej podstawy procentów.
    pub fn resolve(&self, base: f32) -> f32 {
        match self {
            Len::Linear { px, pct } => px + if *pct == 0.0 { 0.0 } else { pct * base },
            Len::Calc(c) => match &**c {
                Calc::Min(v) => v.iter().map(|l| l.resolve(base)).fold(f32::INFINITY, f32::min),
                Calc::Max(v) => v.iter().map(|l| l.resolve(base)).fold(f32::NEG_INFINITY, f32::max),
                Calc::Sum(a, b) => a.resolve(base) + b.resolve(base),
                Calc::Mul(a, k) => a.resolve(base) * k,
                Calc::Anchor(r) => r.fallback.as_ref().map_or(0.0, |l| l.resolve(base)),
            },
        }
    }

    pub fn has_percent(&self) -> bool {
        match self {
            // Ujemne zero to `0%`: bez podstawy procentów działa jak `auto`, a nie jak `0px`.
            Len::Linear { pct, .. } => *pct != 0.0 || pct.is_sign_negative(),
            Len::Calc(_) => true,
        }
    }

    /// Jak `resolve`, ale `None`, gdy procent nie ma określonej podstawy.
    pub fn resolve_opt(&self, base: Option<f32>) -> Option<f32> {
        match base {
            Some(b) => Some(self.resolve(b)),
            None => (!self.has_percent()).then(|| self.resolve(0.0)),
        }
    }

    /// Ta sama odległość liczona od przeciwległej krawędzi.
    pub fn from_end(self) -> Len {
        Len::pct(1.0).add(self.mul(-1.0))
    }

    pub fn add(self, o: Len) -> Len {
        match (&self, &o) {
            (Len::Linear { px: a, pct: b }, Len::Linear { px: c, pct: d }) => {
                let zero = b + d == 0.0 && (self.has_percent() || o.has_percent());
                Len::Linear { px: a + c, pct: if zero { -0.0 } else { b + d } }
            }
            _ => Len::Calc(Rc::new(Calc::Sum(self, o))),
        }
    }

    /// Stan pośredni: `t = 0` daje `self`, a `t = 1` wartość `to`.
    pub(crate) fn toward(&self, to: &Len, t: f32) -> Len {
        if self == to {
            return to.clone();
        }
        match (self, to) {
            (Len::Linear { px: a, pct: b }, Len::Linear { px: c, pct: d }) => Len::Linear { px: a + (c - a) * t, pct: b + (d - b) * t },
            _ => self.clone().mul(1.0 - t).add(to.clone().mul(t)),
        }
    }

    pub(crate) fn mul(self, k: f32) -> Len {
        match self {
            Len::Linear { px, pct } => Len::Linear { px: px * k, pct: if pct == 0.0 { pct } else { pct * k } },
            l => Len::Calc(Rc::new(Calc::Mul(l, k))),
        }
    }
}

/// Wynik `calc()`: liczba albo długość.
#[derive(Clone)]
enum Math {
    Num(f32),
    Len(Len),
}

/// Wartość bez procentów i to, czy jest długością.
fn scalar(m: Math) -> Option<(f32, bool)> {
    match m {
        Math::Num(n) => Some((n, false)),
        Math::Len(Len::Linear { px, pct: 0.0 }) => Some((px, true)),
        Math::Len(_) => None,
    }
}

/// Kursor po tokenach wartości. Białe znaki pomija sam.
#[derive(Clone)]
pub struct Cur<'a> {
    lex: Lexer<'a>,
    pub units: Units,
    /// In how many brackets it is.
    deep: usize,
}

impl<'a> Cur<'a> {
    pub fn new(src: &'a str, units: Units) -> Self {
        Cur { lex: Lexer::new(src), units, deep: 0 }
    }

    pub fn done(&self) -> bool {
        let mut l = self.lex.clone();
        l.skip_ws();
        l.pos >= l.src.len()
    }

    /// Pozostały tekst wartości.
    pub fn rest(&self) -> &'a str {
        self.lex.src[self.lex.pos..].trim()
    }

    /// Następny token, jeśli `f` go przyjmie. Inaczej kursor zostaje w miejscu.
    pub fn accept<T>(&mut self, f: impl FnOnce(Token<'a>) -> Option<T>) -> Option<T> {
        let mut l = self.lex.clone();
        l.skip_ws();
        let v = f(l.next()?)?;
        self.lex = l;
        Some(v)
    }

    /// Wykonuje `f`, a przy niepowodzeniu cofa kursor.
    pub fn attempt<T>(&mut self, f: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let saved = self.lex.clone();
        let r = f(self);
        if r.is_none() {
            self.lex = saved;
        }
        r
    }

    pub fn ident(&mut self) -> Option<Cow<'a, str>> {
        self.accept(|t| if let Token::Ident(s) = t { Some(s) } else { None })
    }

    pub fn try_ident<T>(&mut self, f: impl FnOnce(&str) -> Option<T>) -> Option<T> {
        self.accept(|t| if let Token::Ident(s) = t { f(&s) } else { None })
    }

    pub fn keyword(&mut self, k: &str) -> bool {
        self.try_ident(|s| s.eq_ignore_ascii_case(k).then_some(())).is_some()
    }

    /// Słowo kluczowe z tabeli.
    pub fn one_of<T: Clone>(&mut self, table: &[(&str, T)]) -> Option<T> {
        self.try_ident(|s| table.iter().find(|(k, _)| k.eq_ignore_ascii_case(s)).map(|(_, v)| v.clone()))
    }

    pub fn hash(&mut self) -> Option<Cow<'a, str>> {
        self.accept(|t| if let Token::Hash(s) = t { Some(s) } else { None })
    }

    pub fn string(&mut self) -> Option<Cow<'a, str>> {
        self.accept(|t| if let Token::Str(s) = t { Some(s) } else { None })
    }

    pub fn url(&mut self) -> Option<Cow<'a, str>> {
        self.accept(|t| if let Token::Url(s) = t { Some(s) } else { None })
    }

    pub fn comma(&mut self) -> bool {
        self.accept(|t| (t == Token::Comma).then_some(())).is_some()
    }

    pub fn delim(&mut self, c: char) -> bool {
        self.accept(|t| (t == Token::Delim(c)).then_some(())).is_some()
    }

    /// Zawartość bloku `[...]`.
    pub fn brackets(&mut self) -> Option<Cur<'a>> {
        self.accept(|t| (t == Token::Open(b'[')).then_some(()))?;
        Some(self.inner())
    }

    pub fn function(&mut self) -> Option<(Cow<'a, str>, Cur<'a>)> {
        let name = self.accept(|t| if let Token::Function(s) = t { Some(s) } else { None })?;
        Some((name, self.inner()))
    }

    /// Kursor po treści właśnie otwartego nawiasu. Sam przeskakuje za nawias zamykający.
    fn inner(&mut self) -> Cur<'a> {
        let inside = self.lex.skip_block();
        // Too deep a value is empty, and so not valid. See `DEEP`.
        Cur { deep: self.deep + 1, ..Cur::new(if self.deep < DEEP { inside } else { "" }, self.units) }
    }

    /// Dzieli resztę wartości na części rozdzielone przecinkami najwyższego poziomu.
    pub fn split_commas(&mut self) -> Vec<Cur<'a>> {
        self.split_by(Token::Comma)
    }

    /// The same at any token, such as the `/` between rows and columns. One inside `calc()` or a comment doesn't count.
    pub fn split_by(&mut self, by: Token) -> Vec<Cur<'a>> {
        let mut parts = Vec::new();
        let mut start = self.lex.pos;
        loop {
            let at = self.lex.pos;
            match self.lex.next() {
                Some(Token::Open(_) | Token::Function(_)) => { self.lex.skip_block(); }
                Some(t) if t == by => {
                    parts.push(Cur { deep: self.deep, ..Cur::new(&self.lex.src[start..at], self.units) });
                    start = self.lex.pos;
                }
                Some(_) => {}
                None => {
                    parts.push(Cur { deep: self.deep, ..Cur::new(&self.lex.src[start..], self.units) });
                    return parts;
                }
            }
        }
    }

    fn unit(&self, n: f32, unit: &str) -> Option<f32> {
        let u = &self.units;
        match u.dim {
            Dim::Length => {}
            Dim::Time => {
                return match () {
                    _ if unit.eq_ignore_ascii_case("s") => Some(n),
                    _ if unit.eq_ignore_ascii_case("ms") => Some(n / 1000.0),
                    _ => None,
                };
            }
            Dim::Angle => {
                return Some(n * match unit.to_ascii_lowercase().as_str() {
                    "deg" => 1.0,
                    "grad" => 0.9,
                    "rad" => 180.0 / std::f32::consts::PI,
                    "turn" => 360.0,
                    _ => return None,
                });
            }
            Dim::Resolution => {
                return Some(n * match unit.to_ascii_lowercase().as_str() {
                    "x" | "dppx" => 1.0,
                    "dpi" => 1.0 / 96.0,
                    "dpcm" => 2.54 / 96.0,
                    _ => return None,
                });
            }
        }
        let (vw, vh) = (u.viewport.0 * u.zoom / 100.0, u.viewport.1 * u.zoom / 100.0);
        let (cw, ch) = (u.container.0 / 100.0, u.container.1 / 100.0);
        let own = || u.font.unwrap_or_else(|| FontUnits::typical(u.em));
        let root = || u.root_font.unwrap_or_else(|| FontUnits::typical(u.rem));
        Some(n * match unit.to_ascii_lowercase().as_str() {
            "px" => u.zoom,
            "em" => u.em,
            "rem" => u.rem,
            "ex" => own().ex,
            "ch" => own().ch,
            "cap" => own().cap,
            "ic" => own().ic,
            "rex" => root().ex,
            "rch" => root().ch,
            "rcap" => root().cap,
            "ric" => root().ic,
            "lh" => own().lh,
            "rlh" => root().lh,
            "vw" | "svw" | "lvw" | "dvw" => vw,
            "vh" | "svh" | "lvh" | "dvh" => vh,
            "vi" | "svi" | "lvi" | "dvi" => if u.vertical { vh } else { vw },
            "vb" | "svb" | "lvb" | "dvb" => if u.vertical { vw } else { vh },
            "cqw" => cw,
            "cqh" => ch,
            "cqi" => if u.vertical { ch } else { cw },
            "cqb" => if u.vertical { cw } else { ch },
            "cqmin" => cw.min(ch),
            "cqmax" => cw.max(ch),
            "vmin" | "svmin" | "lvmin" | "dvmin" => vw.min(vh),
            "vmax" | "svmax" | "lvmax" | "dvmax" => vw.max(vh),
            "pt" => 96.0 / 72.0 * u.zoom,
            "pc" => 16.0 * u.zoom,
            "in" => 96.0 * u.zoom,
            "cm" => 96.0 / 2.54 * u.zoom,
            "mm" => 96.0 / 25.4 * u.zoom,
            "q" => 96.0 / 101.6 * u.zoom,
            _ => return None,
        })
    }

    pub fn number(&mut self) -> Option<f32> {
        self.accept(|t| if let Token::Number(n) | Token::Real(n) = t { Some(n) } else { None }).or_else(|| {
            self.attempt(|c| if let Math::Num(n) = c.math()? { Some(n) } else { None })
        })
    }

    pub fn integer(&mut self) -> Option<i32> {
        // A token keeps 24 bits of a number, too few to tell 2147483646 from 2147483647, a common pair of z-indexes.
        let text = self.rest().trim_start();
        let digits = text.trim_start_matches(['+', '-']);
        let long = text.len() - digits.len() + digits.bytes().take_while(u8::is_ascii_digit).count();
        let exact = text[..long].parse::<i64>().ok().map(|n| n.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
        // Zaokrągla się tylko wynik `calc()`, a zapis `2.0` jest błędem.
        self.attempt(|c| if c.accept(|t| matches!(t, Token::Real(_)).then_some(())).is_some() { None } else { c.number() }).map(|n| exact.filter(|e| *e as f32 == n).unwrap_or(n.round() as i32))
    }

    /// Procent jako ułamek.
    pub fn percent(&mut self) -> Option<f32> {
        self.accept(|t| if let Token::Percent(n) = t { Some(n / 100.0) } else { None }).or_else(|| {
            self.attempt(|c| match c.math()? {
                Math::Len(Len::Linear { px: 0.0, pct }) if pct != 0.0 || pct.is_sign_negative() => Some(pct),
                _ => None,
            })
        })
    }

    /// Składowa koloru: liczba lub procent podanej skali. `none` to zero.
    pub fn channel(&mut self, scale: f32) -> Option<f32> {
        if self.keyword("none") {
            return Some(0.0);
        }
        self.percent().map(|p| p * scale).or_else(|| self.number())
    }

    /// Gęstość ekranu lub obrazu w punktach na piksel CSS.
    pub fn resolution(&mut self) -> Option<f32> {
        self.measured(Dim::Resolution)
    }

    /// Kąt w stopniach.
    pub fn angle(&mut self) -> Option<f32> {
        self.accept(|t| matches!(t, Token::Number(0.0) | Token::Real(0.0)).then_some(0.0)).or_else(|| self.measured(Dim::Angle))
    }

    /// Czas w sekundach. Zero też musi mieć jednostkę.
    pub(crate) fn seconds(&mut self) -> Option<f32> {
        self.measured(Dim::Time)
    }

    fn measured(&mut self, dim: Dim) -> Option<f32> {
        let old = std::mem::replace(&mut self.units.dim, dim);
        let v = self.attempt(|c| if let Math::Len(Len::Linear { px, pct: 0.0 }) = c.math()? { Some(px) } else { None });
        self.units.dim = old;
        v
    }

    pub fn angle_or_number(&mut self) -> Option<f32> {
        self.angle().or_else(|| self.channel(360.0))
    }

    /// Długość bez procentów, w pikselach.
    pub fn px(&mut self) -> Option<f32> {
        self.attempt(|c| match c.len()? {
            Len::Linear { px, pct: 0.0 } => Some(px),
            _ => None,
        })
    }

    /// Długość lub procent. Liczba bez jednostki jest dozwolona tylko jako zero.
    pub fn len(&mut self) -> Option<Len> {
        self.attempt(|c| match c.math()? {
            Math::Len(l) => Some(l),
            Math::Num(0.0) => Some(Len::ZERO),
            Math::Num(_) => None,
        })
    }

    /// Wartość liczbowa: token albo funkcja matematyczna.
    fn math(&mut self) -> Option<Math> {
        let units = self.clone();
        if let Some(v) = self.accept(|t| match t {
            Token::Number(n) | Token::Real(n) => Some(Math::Num(n)),
            // Zero procent bez podstawy działa inaczej niż zero pikseli, więc musi być widać, że to procent.
            Token::Percent(p) => Some(Math::Len(Len::pct(if p == 0.0 { -0.0 } else { p / 100.0 }))),
            Token::Dim(n, u) => units.unit(n, &u).map(|v| Math::Len(Len::px(v))),
            _ => None,
        }) {
            return Some(v);
        }
        let (name, mut args) = self.function()?;
        let name = name.to_ascii_lowercase();
        if name == "anchor" || name == "anchor-size" {
            return anchor::reference(name != "anchor", &mut args).map(|r| Math::Len(Len::Calc(Rc::new(Calc::Anchor(r)))));
        }
        let step = if name == "round" { args.one_of(&[("nearest", 0), ("up", 1), ("down", 2), ("to-zero", 3)]) } else { None };
        args.comma();
        if name == "calc" || name == "-webkit-calc" {
            let v = args.sum()?;
            return args.done().then_some(v);
        }
        let mut list = args.split_commas().into_iter().map(|mut a| a.sum().filter(|_| a.done())).collect::<Option<Vec<_>>>()?;
        match name.as_str() {
            "min" => pick(list, true),
            "max" => pick(list, false),
            "clamp" if list.len() == 3 => {
                let hi = list.pop()?;
                let v = pick(vec![list.pop()?, hi], true)?;
                pick(vec![list.pop()?, v], false)
            }
            "abs" => match list.pop()? {
                Math::Num(n) => Some(Math::Num(n.abs())),
                Math::Len(l) => pick(vec![Math::Len(l.clone()), Math::Len(l.mul(-1.0))], false),
            },
            "sign" => scalar(list.pop()?).map(|(v, _)| Math::Num(if v == 0.0 { 0.0 } else { v.signum() })),
            "sqrt" | "exp" => match list.pop()? {
                Math::Num(n) => Some(Math::Num(if name == "exp" { n.exp() } else { n.sqrt() })),
                _ => None,
            },
            "round" | "mod" | "rem" | "pow" | "hypot" => {
                let b = if list.len() == 1 && name == "round" { Math::Num(1.0) } else { list.pop()? };
                let ((a, len), (b, same)) = (scalar(list.pop()?)?, scalar(b)?);
                let q = a / b;
                let v = match (name.as_str(), step) {
                    ("pow", _) if !len => a.powf(b),
                    ("pow", _) => return None,
                    ("hypot", _) => a.hypot(b),
                    ("mod", _) => a - b * q.floor(),
                    ("rem", _) => a % b,
                    (_, Some(1)) => q.ceil() * b,
                    (_, Some(2)) => q.floor() * b,
                    (_, Some(3)) => q.trunc() * b,
                    _ => (q + 0.5).floor() * b,
                };
                (len == same && v.is_finite()).then_some(if len { Math::Len(Len::px(v)) } else { Math::Num(v) })
            }
            _ => None,
        }
    }

    fn sum(&mut self) -> Option<Math> {
        let mut acc = self.product()?;
        loop {
            let sign = if self.delim('+') {
                1.0
            } else if self.delim('-') {
                -1.0
            } else {
                return Some(acc);
            };
            acc = match (acc, self.product()?) {
                (Math::Num(a), Math::Num(b)) => Math::Num(a + sign * b),
                (Math::Len(a), Math::Len(b)) => Math::Len(a.add(b.mul(sign))),
                _ => return None,
            };
        }
    }

    fn product(&mut self) -> Option<Math> {
        let mut acc = self.factor()?;
        loop {
            if self.delim('*') {
                acc = match (acc, self.factor()?) {
                    (Math::Num(a), Math::Num(b)) => Math::Num(a * b),
                    (Math::Len(l), Math::Num(k)) | (Math::Num(k), Math::Len(l)) => Math::Len(l.mul(k)),
                    _ => return None,
                };
            } else if self.delim('/') {
                let Math::Num(k) = self.factor()? else { return None };
                // Dzielenie przez zero daje nieskończoność, a nie błąd.
                let k = if k == 0.0 { f32::MAX.copysign(k) } else { 1.0 / k };
                acc = match acc {
                    Math::Num(a) => Math::Num(a * k),
                    Math::Len(l) => Math::Len(l.mul(k)),
                };
            } else {
                return Some(acc);
            }
        }
    }

    fn factor(&mut self) -> Option<Math> {
        if self.accept(|t| (t == Token::Open(b'(')).then_some(())).is_some() {
            let mut inner = self.inner();
            return inner.sum().filter(|_| inner.done());
        }
        if let Some(n) = self.one_of(&[("infinity", f32::MAX), ("pi", std::f32::consts::PI), ("e", std::f32::consts::E)]) {
            return Some(Math::Num(n));
        }
        self.math()
    }
}

fn pick(list: Vec<Math>, min: bool) -> Option<Math> {
    let best = |v: Vec<f32>| v.into_iter().reduce(if min { f32::min } else { f32::max });
    let nums: Vec<f32> = list.iter().filter_map(|m| if let Math::Num(n) = m { Some(*n) } else { None }).collect();
    if nums.len() == list.len() {
        return best(nums).map(Math::Num);
    }
    let lens: Vec<Len> = list
        .into_iter()
        .map(|m| match m {
            Math::Len(l) => Some(l),
            Math::Num(0.0) => Some(Len::ZERO),
            Math::Num(_) => None,
        })
        .collect::<Option<_>>()?;
    if lens.iter().all(|l| !l.has_percent()) {
        return best(lens.iter().map(|l| l.resolve(0.0)).collect()).map(|v| Math::Len(Len::px(v)));
    }
    Some(Math::Len(Len::Calc(Rc::new(if min { Calc::Min(lens) } else { Calc::Max(lens) }))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{self, Color, Paint};

    fn cur(s: &str) -> Cur<'_> {
        Cur::new(s, Units { viewport: (1000.0, 500.0), container: (200.0, 100.0), ..Units::new(20.0) })
    }

    #[test]
    fn dlugosci_i_calc() {
        for (s, want) in [
            ("10px", 10.0),
            ("0", 0.0),
            ("-.5em", -10.0),
            ("50%", 100.0),
            ("calc(100% - 2rem)", 168.0),
            ("calc((1px + 2px) * 3 - -1px)", 10.0),
            ("calc(100vw / 4)", 250.0),
            ("round(260px * 1.1, 10px)", 290.0),
            ("round(down, 29px, 10px)", 20.0),
            ("calc(mod(17px, 5px) + rem(-17px, 5px) + 1px * pow(2, 3))", 8.0),
            ("min(50%, 30px)", 30.0),
            ("min(30px, calc(1px / 0))", 30.0),
            ("clamp(10px, 80%, 90px)", 90.0),
            ("max(1px, calc(10% + min(5px, 50%)))", 25.0),
        ] {
            assert_eq!(cur(s).len().map(|l| l.resolve(200.0)), Some(want), "{s}");
        }
        for s in ["5", "calc(1px + 2)", "10foo", "calc(1px", "red"] {
            let v = cur(s).len();
            assert!(v.is_none() || s == "calc(1px", "{s}");
        }
    }

    #[test]
    fn kolory() {
        let rgba = |r, g, b, a| Some(Paint::Color(Color { r, g, b, a }));
        for (s, want) in [
            ("#f80", rgba(255, 136, 0, 255)),
            ("#11223344", rgba(17, 34, 51, 68)),
            ("RebeccaPurple", rgba(102, 51, 153, 255)),
            ("rgb(1, 2, 3)", rgba(1, 2, 3, 255)),
            ("rgb(10% 20% 30% / 50%)", rgba(26, 51, 77, 128)),
            ("rgba(0,0,0,.25)", rgba(0, 0, 0, 64)),
            ("hsl(120 100% 25%)", rgba(0, 128, 0, 255)),
            ("hwb(0 0% 0%)", rgba(255, 0, 0, 255)),
            ("oklch(0.627955 0.257683 29.2339)", rgba(255, 0, 0, 255)),
            ("oklab(1 0 0)", rgba(255, 255, 255, 255)),
            ("lab(54.29 80.81 69.89)", rgba(255, 0, 0, 255)),
            ("color-mix(in srgb, red, blue)", rgba(128, 0, 128, 255)),
            ("color(display-p3 1 1 1)", rgba(255, 255, 255, 255)),
            ("currentColor", Some(Paint::Current)),
            ("#12345", None),
            ("rgb(1,2)", None),
            ("rgb(from #369 b g r / 50%)", rgba(153, 102, 51, 128)),
            ("hsl(from red calc(h + 120) s l)", rgba(0, 255, 0, 255)),
            ("oklch(from red l c h / alpha)", rgba(255, 0, 0, 255)),
            ("color-mix(in hsl, red, lime)", rgba(255, 255, 0, 255)),
            ("color-mix(in hsl longer hue, red, lime)", rgba(0, 0, 255, 255)),
            // Szary nie ma odcienia, więc bierze go od czerwonego.
            ("color-mix(in hsl, #808080, red)", rgba(191, 64, 64, 255)),
            ("color-mix(in srgb, red 20%, blue 20%)", rgba(128, 0, 128, 102)),
            ("light-dark(red, blue)", rgba(255, 0, 0, 255)),
            ("rgb(none 128 255)", rgba(0, 128, 255, 255)),
        ] {
            assert_eq!(color::parse(&mut cur(s)), want, "{s}");
        }
        // Wyrażenie z `currentColor` liczy się dopiero przy użyciu, bo kolor bywa inny u każdego, kto je dziedziczy.
        let late = color::parse(&mut cur("color-mix(in srgb, currentColor, white)")).unwrap();
        assert_eq!([late.resolve(Color::BLACK), late.resolve(Color::WHITE)], [Color::rgb(128, 128, 128), Color::WHITE]);
    }

    #[test]
    fn przestrzenie_barw_tam_i_z_powrotem() {
        for space in ["srgb-linear", "display-p3", "a98-rgb", "prophoto-rgb", "rec2020", "xyz-d50", "xyz", "lab", "lch", "oklab", "oklch", "hsl", "hwb"] {
            let c = color::parse(&mut cur(&format!("color-mix(in {space}, #369 100%, red)")));
            assert_eq!(c, Some(Paint::Color(Color::rgb(0x33, 0x66, 0x99))), "{space}");
        }
    }
}
