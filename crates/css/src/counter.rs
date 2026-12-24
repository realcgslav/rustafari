//! Style numeracji: reguły `@counter-style`, funkcja `symbols()` i zapis liczb.

use crate::{
    sheet::{self, Kind, Sheet, UNITS},
    values::Cur,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

/// Dłuższy zapis zastępujemy stylem zapasowym, żeby wielka liczba nie zajęła całej pamięci.
const LIMIT: usize = 256;

#[derive(Clone, PartialEq, Debug)]
enum System {
    Cyclic,
    Numeric,
    Alphabetic,
    Symbolic,
    Fixed(i32),
    Additive,
    Extends(Rc<str>),
    /// Zapisy, których nie da się opisać regułą, więc liczy je kod.
    Ethiopic,
    Chinese { informal: bool },
    Japanese { informal: bool },
    Korean { informal: bool },
}

/// Sposób zapisu liczb wybrany w stylu elementu.
#[derive(Clone, PartialEq, Debug)]
pub enum Numbering {
    /// Gotowy tekst: `list-style-type: "→ "`.
    Text(Rc<str>),
    Name(Rc<str>),
    Inline(Rc<Counter>),
}

impl Numbering {
    pub fn parse(c: &mut Cur) -> Option<Numbering> {
        if let Some(s) = c.string() {
            return Some(Numbering::Text(s.into()));
        }
        name_of(c).map(Numbering::Name).or_else(|| {
            let (name, mut a) = c.function()?;
            let counter = if name.eq_ignore_ascii_case("symbols") { Counter::inline(&mut a)? } else { return None };
            Some(Numbering::Inline(counter.into()))
        })
    }
}

/// Styl numeracji. Puste pola przejmuje ze stylu, który rozszerza, albo mają wartość domyślną.
#[derive(Clone, PartialEq, Debug)]
pub struct Counter {
    system: System,
    symbols: Vec<Rc<str>>,
    /// Waga i znak, od największej wagi.
    additive: Vec<(u32, Rc<str>)>,
    negative: Option<(Rc<str>, Rc<str>)>,
    prefix: Option<Rc<str>>,
    suffix: Option<Rc<str>>,
    /// Pusta lista to `auto`.
    range: Option<Vec<(i32, i32)>>,
    pad: Option<(usize, Rc<str>)>,
    fallback: Option<Rc<str>>,
}

impl Counter {
    fn new(system: System) -> Counter {
        let (symbols, additive) = Default::default();
        Counter { system, symbols, additive, negative: None, prefix: None, suffix: None, range: None, pad: None, fallback: None }
    }

    /// Ciało reguły `@counter-style`.
    fn parse(body: &str) -> Option<Counter> {
        let mut s = Counter::new(System::Symbolic);
        for d in sheet::declarations(body, 0) {
            let mut c = Cur::new(d.value.of(body), UNITS);
            // Błędny deskryptor nie kasuje wcześniejszego poprawnego.
            let _ = s.descriptor(d.name.of(body), &mut c);
        }
        let ok = match s.system {
            System::Extends(_) => s.symbols.is_empty() && s.additive.is_empty(),
            System::Additive => !s.additive.is_empty(),
            System::Numeric | System::Alphabetic => s.symbols.len() > 1,
            System::Ethiopic => true,
            _ => !s.symbols.is_empty(),
        };
        ok.then_some(s)
    }

    fn descriptor(&mut self, name: &str, c: &mut Cur) -> Option<()> {
        macro_rules! set {
            ($field:ident = $v:expr) => {{
                let v = $v;
                if !c.done() {
                    return None;
                }
                self.$field = v;
            }};
        }
        match name.to_ascii_lowercase().as_str() {
            "system" => set!(system = system(c)?),
            "symbols" => set!(symbols = {
                let list: Vec<_> = std::iter::from_fn(|| symbol(c)).collect();
                if list.is_empty() {
                    return None;
                }
                list
            }),
            "additive-symbols" => {
                let list = c.split_commas().into_iter().map(|mut c| weighted(&mut c).filter(|_| c.done())).collect::<Option<Vec<_>>>()?;
                if !list.is_sorted_by(|a, b| a.0 > b.0) {
                    return None;
                }
                self.additive = list.into_iter().map(|(w, s)| (w as u32, s)).collect();
            }
            "negative" => set!(negative = Some((symbol(c)?, symbol(c).unwrap_or_default()))),
            "prefix" => set!(prefix = Some(symbol(c)?)),
            "suffix" => set!(suffix = Some(symbol(c)?)),
            "pad" => set!(pad = Some(weighted(c)?)),
            "fallback" => set!(fallback = Some(name_of(c)?)),
            "range" => {
                if c.keyword("auto") {
                    set!(range = Some(vec![]));
                } else {
                    let bound = |c: &mut Cur, open| if c.keyword("infinite") { Some(open) } else { c.integer() };
                    let pair = |mut c: Cur| {
                        let (from, to) = (bound(&mut c, i32::MIN)?, bound(&mut c, i32::MAX)?);
                        (from <= to && c.done()).then_some((from, to))
                    };
                    self.range = Some(c.split_commas().into_iter().map(pair).collect::<Option<_>>()?);
                }
            }
            _ => return None,
        }
        Some(())
    }

    /// Argumenty funkcji `symbols()`.
    fn inline(c: &mut Cur) -> Option<Counter> {
        let system = c
            .one_of(&[
                ("cyclic", System::Cyclic),
                ("numeric", System::Numeric),
                ("alphabetic", System::Alphabetic),
                ("symbolic", System::Symbolic),
                ("fixed", System::Fixed(1)),
            ])
            .unwrap_or(System::Symbolic);
        let least = if matches!(system, System::Numeric | System::Alphabetic) { 2 } else { 1 };
        let symbols: Vec<Rc<str>> = std::iter::from_fn(|| c.string().map(|s| s.into())).collect();
        (symbols.len() >= least && c.done()).then(|| Counter { symbols, suffix: Some(" ".into()), ..Counter::new(system) })
    }

    fn holds(&self, n: i32) -> bool {
        match self.range.as_deref() {
            None | Some([]) => match self.system {
                System::Alphabetic | System::Symbolic | System::Ethiopic => n > 0,
                System::Additive => n >= 0,
                _ => true,
            },
            Some(list) => list.iter().any(|r| (r.0..=r.1).contains(&n)),
        }
    }

    /// Zapis liczby albo nic, gdy styl jej nie obejmuje.
    fn write(&self, n: i32) -> Option<String> {
        if !self.holds(n) {
            return None;
        }
        let (len, v) = (self.symbols.len(), n.unsigned_abs() as usize);
        let at = |i: usize| self.symbols.get(i).map(|s| &**s);
        // Cyfry od najmniej znaczącej. Zapis alfabetyczny nie ma zera, więc każda pozycja jest przesunięta o jeden.
        let digits = |shift: usize| {
            let (mut v, mut out) = (v, Vec::new());
            while v > 0 {
                out.push(at((v - shift) % len).unwrap_or_default());
                v = (v - shift) / len;
            }
            out.iter().rev().copied().collect::<String>()
        };
        let text = match self.system {
            System::Cyclic => return at((n as i64 - 1).rem_euclid(len as i64) as usize).map(|s| self.padded(s.into(), 0))?,
            System::Fixed(first) => return at(usize::try_from(n as i64 - first as i64).ok()?).map(|s| self.padded(s.into(), 0))?,
            System::Numeric if v == 0 => at(0)?.into(),
            System::Numeric => digits(0),
            System::Alphabetic | System::Symbolic | System::Ethiopic if v == 0 => return None,
            System::Alphabetic => digits(1),
            System::Symbolic => {
                let times = v.div_ceil(len);
                (times <= LIMIT).then(|| at((v - 1) % len).unwrap_or_default().repeat(times))?
            }
            System::Additive => self.sum(v as u32)?,
            System::Ethiopic => ethiopic(v),
            System::Extends(_) => return None,
            _ => self.grouped(v),
        };
        if n >= 0 {
            return self.padded(text, 0);
        }
        let (before, after) = self.negative.as_ref().map_or(("-", ""), |(a, b)| (a, b));
        let text = self.padded(text, length(before) + length(after))?;
        Some(format!("{before}{text}{after}"))
    }

    /// Dopełnia zapis do długości z `pad`. Znak minus też zajmuje miejsce.
    fn padded(&self, text: String, used: usize) -> Option<String> {
        let len = length(&text) + used;
        match &self.pad {
            Some((to, with)) if *to > len => (*to <= LIMIT).then(|| with.repeat(to - len) + &text),
            _ => (len <= LIMIT * 4).then_some(text),
        }
    }

    fn sum(&self, mut v: u32) -> Option<String> {
        if v == 0 {
            return self.additive.last().filter(|a| a.0 == 0).map(|a| a.1.to_string());
        }
        let mut out = String::new();
        for (w, s) in self.additive.iter().filter(|a| a.0 > 0) {
            let times = (v / w) as usize;
            if times > LIMIT {
                return None;
            }
            out.push_str(&s.repeat(times));
            v %= w;
        }
        (v == 0).then_some(out)
    }

    /// Zapisy wschodnioazjatyckie: grupy po cztery cyfry, każda ze swoją nazwą.
    /// Znaki stylu to dziesięć cyfr, trzy jednostki (10, 100, 1000) i dwie nazwy grup.
    fn grouped(&self, v: usize) -> String {
        let at = |i: usize| &*self.symbols[i];
        if v == 0 {
            return at(0).into();
        }
        let (mut out, mut gap) = (String::new(), false);
        for group in (0..3).rev() {
            let g = v / 10_000_usize.pow(group) % 10_000;
            if g == 0 {
                gap |= !out.is_empty();
                continue;
            }
            if !out.is_empty() && matches!(self.system, System::Korean { .. }) {
                out.push(' ');
            }
            for place in (0..4).rev() {
                let digit = g / 10_usize.pow(place) % 10;
                if digit == 0 {
                    gap |= !out.is_empty();
                    continue;
                }
                if std::mem::take(&mut gap) && matches!(self.system, System::Chinese { .. }) {
                    out.push_str(at(0));
                }
                // Potoczny zapis pomija jedynkę: „dziesięć” zamiast „jeden dziesięć”.
                let bare = digit == 1
                    && match self.system {
                        System::Chinese { informal } => informal && place == 1 && g < 20,
                        System::Japanese { informal } => informal && place > 0,
                        System::Korean { informal } => informal && (place > 0 || (group == 1 && g == 1)),
                        _ => false,
                    };
                if !bare {
                    out.push_str(at(digit));
                }
                if place > 0 {
                    out.push_str(at(9 + place as usize));
                }
            }
            // Zera na końcu grupy się nie liczą, bo zaraz po nich stoi jej nazwa.
            gap = false;
            if group > 0 {
                out.push_str(at(12 + group as usize));
            }
        }
        out
    }
}

/// Zapis etiopski: pary cyfr, a między nimi na zmianę znaki stu i dziesięciu tysięcy.
fn ethiopic(v: usize) -> String {
    if v == 1 {
        return "፩".into();
    }
    let pairs: Vec<usize> = std::iter::successors(Some(v), |v| Some(v / 100).filter(|&v| v > 0)).map(|v| v % 100).collect();
    let sign = |base: u32, i: usize| char::from_u32(base + i as u32 - 1);
    let mut out = String::new();
    for (i, &p) in pairs.iter().enumerate().rev() {
        if p != 1 || (i + 1 != pairs.len() && i % 2 == 0) {
            out.extend((p >= 10).then(|| sign(0x1372, p / 10)).flatten());
            out.extend((p % 10 > 0).then(|| sign(0x1369, p % 10)).flatten());
        }
        match i {
            0 => {}
            _ if i % 2 == 0 => out.push('፼'),
            _ if p > 0 => out.push('፻'),
            _ => {}
        }
    }
    out
}

fn system(c: &mut Cur) -> Option<System> {
    let word = c.ident()?.to_ascii_lowercase();
    Some(match word.as_str() {
        "cyclic" => System::Cyclic,
        "numeric" => System::Numeric,
        "alphabetic" => System::Alphabetic,
        "symbolic" => System::Symbolic,
        "additive" => System::Additive,
        "fixed" => System::Fixed(c.integer().unwrap_or(1)),
        "extends" => System::Extends(name_of(c)?),
        "-rf-ethiopic" => System::Ethiopic,
        _ => {
            let informal = word.ends_with("-informal");
            match word.strip_prefix("-rf-")?.split('-').next()? {
                "simp" | "trad" => System::Chinese { informal },
                "japanese" => System::Japanese { informal },
                "korean" => System::Korean { informal },
                _ => return None,
            }
        }
    })
}

fn symbol(c: &mut Cur) -> Option<Rc<str>> {
    c.string().map(|s| s.into()).or_else(|| custom(c, &["default"]))
}

/// Słowo wymyślone przez autora, czyli żadne z zastrzeżonych.
fn custom(c: &mut Cur, reserved: &[&str]) -> Option<Rc<str>> {
    const ALWAYS: [&str; 5] = ["initial", "inherit", "unset", "revert", "revert-layer"];
    c.try_ident(|s| (!ALWAYS.iter().chain(reserved).any(|r| r.eq_ignore_ascii_case(s))).then(|| s.into()))
}

/// Długość zapisu na oko, bez znaków dopisywanych do poprzedniej litery.
fn length(s: &str) -> usize {
    s.chars().filter(|c| !matches!(c, '\u{300}'..='\u{36F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE00}'..='\u{FE0F}')).count()
}

/// Liczba nieujemna i znak, w dowolnej kolejności.
fn weighted(c: &mut Cur) -> Option<(usize, Rc<str>)> {
    let first = symbol(c);
    // Wynik `calc()` przycina się do zakresu, a zwykła liczba ujemna jest błędem.
    let least = if c.clone().function().is_some() { 0 } else { i32::MIN };
    let n = usize::try_from(c.integer()?.max(least)).ok()?;
    Some((n, first.or_else(|| symbol(c))?))
}

/// Nazwa stylu w regule.
fn name_of(c: &mut Cur) -> Option<Rc<str>> {
    custom(c, &["none", "default"])
}

/// Wielkość liter nie ma znaczenia tylko w nazwach gotowych stylów.
fn canonical(name: &str) -> Rc<str> {
    let lower = name.to_ascii_lowercase();
    if ready(&lower).is_some() { lower.into() } else { name.into() }
}

/// Styl, który przeglądarka zna sama. Rzadsze czytamy dopiero, gdy nazwy nie ma wśród podstawowych.
fn ready(name: &str) -> Option<Counter> {
    fn read(css: &str) -> HashMap<Rc<str>, Counter> {
        Sheet::parse(css.into()).defined(Kind::CounterStyle, (0.0, 0.0)).filter_map(|(_, name, body)| Some((name.into(), Counter::parse(body)?))).collect()
    }
    thread_local! {
        static BASIC: HashMap<Rc<str>, Counter> = read(include_str!("counters.css"));
        static MORE: HashMap<Rc<str>, Counter> = read(include_str!("counters-more.css"));
    }
    BASIC.with(|r| r.get(name).cloned()).or_else(|| MORE.with(|r| r.get(name).cloned()))
}

/// Style numeracji strony razem z gotowymi.
#[derive(Default)]
pub struct Counters {
    own: HashMap<Rc<str>, Counter>,
    /// Style po dołączeniu tych, które rozszerzają.
    full: RefCell<HashMap<Rc<str>, Rc<Counter>>>,
}

impl Counters {
    /// Dodaje regułę `@counter-style`. Późniejsza o tej samej nazwie zastępuje wcześniejszą w całości.
    pub fn add(&mut self, name: &str, body: &str) {
        let mut c = Cur::new(name, UNITS);
        if let Some(name) = name_of(&mut c).map(|n| canonical(&n))
            && c.done()
            && !matches!(&*name, "decimal" | "disc" | "square" | "circle" | "disclosure-open" | "disclosure-closed")
            && let Some(style) = Counter::parse(body)
        {
            self.own.insert(name, style);
            self.full.get_mut().clear();
        }
    }

    fn raw(&self, name: &str) -> Option<Counter> {
        self.own.get(name).cloned().or_else(|| ready(name))
    }

    /// Styl o tej nazwie, a gdy go nie ma, zwykłe cyfry.
    fn get(&self, name: &str) -> Rc<Counter> {
        if let Some(c) = self.full.borrow().get(name) {
            return c.clone();
        }
        let key = canonical(name);
        let mut style = self.raw(&key).unwrap_or_else(|| self.raw("decimal").unwrap());
        if let System::Extends(base) = &style.system {
            let base = self.get(if self.loops(&key) { "decimal" } else { base });
            let (system, symbols, additive) = (base.system.clone(), base.symbols.clone(), base.additive.clone());
            let or = |own: Option<Rc<str>>, base: &Option<Rc<str>>| own.or_else(|| base.clone());
            style = Counter {
                system,
                symbols,
                additive,
                negative: style.negative.or_else(|| base.negative.clone()),
                prefix: or(style.prefix, &base.prefix),
                suffix: or(style.suffix, &base.suffix),
                range: style.range.or_else(|| base.range.clone()),
                pad: style.pad.or_else(|| base.pad.clone()),
                fallback: or(style.fallback, &base.fallback),
            };
        }
        let style = Rc::new(style);
        self.full.borrow_mut().insert(name.into(), style.clone());
        style
    }

    /// Czy łańcuch `extends` wraca do tego samego stylu albo nigdy się nie kończy.
    fn loops(&self, name: &str) -> bool {
        let next = |n: &str| if let System::Extends(base) = self.raw(n)?.system { Some(canonical(&base)) } else { None };
        std::iter::successors(next(name), |n| next(n)).take(self.own.len() + 2).any(|n| &*n == name)
    }

    /// Zapis liczby. W znaczniku listy razem z tym, co przed nim i za nim.
    pub fn write(&self, kind: &Numbering, n: i32, marker: bool) -> String {
        let style = match kind {
            Numbering::Text(t) => return t.to_string(),
            Numbering::Name(name) => self.get(name),
            Numbering::Inline(style) => style.clone(),
        };
        if marker { self.marker(&style, n) } else { self.text(&style, n) }
    }

    fn text(&self, style: &Counter, n: i32) -> String {
        let (mut text, mut next, mut tried) = (style.write(n), style.fallback.clone(), Vec::new());
        while text.is_none() {
            let Some(name) = next.filter(|n| !tried.contains(n)) else { return n.to_string() };
            let style = self.get(&name);
            (text, next) = (style.write(n), style.fallback.clone());
            tried.push(name);
        }
        text.unwrap()
    }

    fn marker(&self, style: &Counter, n: i32) -> String {
        let (before, after) = (style.prefix.as_deref().unwrap_or(""), style.suffix.as_deref().unwrap_or(". "));
        format!("{before}{}{after}", self.text(style, n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(c: &Counters, name: &str, list: &[i32]) -> String {
        list.iter().map(|&n| c.text(&c.get(name), n)).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn gotowe_style() {
        let c = Counters::default();
        for (name, n, want) in [
            ("decimal", vec![0, 10, -7, i32::MIN], "0 10 -7 -2147483648"),
            ("Decimal-Leading-Zero", vec![5, -5, 12], "05 -5 12"),
            ("lower-alpha", vec![1, 26, 27, 703, 0], "a z aa aaa 0"),
            ("upper-roman", vec![4, 1994, 3999, 4000], "IV MCMXCIV MMMCMXCIX 4000"),
            ("armenian", vec![1, 9999, 10000], "Ա ՔՋՂԹ 10000"),
            ("georgian", vec![19999], "ჵჰშჟთ"),
            ("hebrew", vec![1, 15, 16, 10999], "א טו טז י׳תתקצט"),
            ("ethiopic-numeric", vec![1, 100, 101, 1000001, 78010092, 10000], "፩ ፻ ፻፩ ፻፼፩ ፸፰፻፩፼፺፪ ፼"),
            ("cjk-heavenly-stem", vec![1, 10, 11], "甲 癸 一一"),
            ("simp-chinese-informal", vec![0, 11, 110, 101, 6001, 10010, 100010000, 101000, -1], "零 十一 一百一十 一百零一 六千零一 一万零十 一亿零一万 十万一千 负一"),
            ("trad-chinese-formal", vec![10, 10100], "壹拾 壹萬零壹佰"),
            ("japanese-informal", vec![0, 1000, 11000, 110000000], "〇 千 一万千 一億千万"),
            ("japanese-formal", vec![12345], "壱萬弐阡参百四拾伍"),
            ("binary", vec![5, -2], "101 -10"),
            ("nieznany", vec![3], "3"),
        ] {
            assert_eq!(all(&c, name, &n), want, "{name}");
        }
        assert_eq!(c.text(&c.get("korean-hanja-informal"), 100010000), "一億 萬");
        assert_eq!(c.text(&c.get("korean-hangul-formal"), 12345), "일만 이천삼백사십오");
        assert_eq!(c.marker(&c.get("lower-alpha"), 2), "b. ");
        assert_eq!(c.marker(&c.get("cjk-decimal"), 10), "一〇、");
    }

    #[test]
    fn wlasne_style() {
        let mut c = Counters::default();
        for (name, body) in [
            ("a", "system: extends upper-roman; range: infinite -3, -1 2, 4 4, 7 9; prefix: '('; suffix: ') '"),
            ("nawias", "system: numeric; symbols: '0' '1'; negative: '(' ')'; pad: 5 '0'"),
            ("staly", "system: fixed 3; symbols: x y; fallback: lower-alpha"),
            ("gwiazdki", "symbols: '*' '†'"),
            ("akcent", "system: alphabetic; symbols: a\\0304  b; pad: 3 o"),
            ("zle", "symbols: a inherit"),
            ("zero", "system: additive; additive-symbols: 1 I, calc(-1) X"),
            ("suma", "system: additive; additive-symbols: 3 c, 2 b, 1 a; additive-symbols: 1 x, 2 y"),
            ("p", "system: extends q; prefix: '<'"),
            ("q", "system: extends p; suffix: '>'"),
            ("bez", "system: numeric; symbols: a"),
            ("decimal", "symbols: x"),
            ("w", "system: fixed; symbols: a; fallback: v"),
            ("v", "system: fixed; symbols: b; fallback: w"),
        ] {
            c.add(name, body);
        }
        assert_eq!(all(&c, "a", &[-1, 1, 3, 4, 7]), "-I I 3 IV VII");
        assert_eq!(c.marker(&c.get("a"), 4), "(IV) ");
        assert_eq!(all(&c, "nawias", &[2, -2, 63]), "00010 (010) 111111");
        assert_eq!(all(&c, "staly", &[2, 3, 4, 5]), "b x y e");
        assert_eq!(all(&c, "gwiazdki", &[1, 2, 3, 1_000_000]), "* † ** 1000000");
        assert_eq!((all(&c, "akcent", &[1]), all(&c, "zle", &[1]), all(&c, "zero", &[0])), ("ooa\u{304}".into(), "1".into(), "X".into()));
        assert_eq!(all(&c, "suma", &[1, 5, 7]), "a cb cca");
        assert_eq!((c.marker(&c.get("p"), 1), c.marker(&c.get("q"), 1)), ("<1. ".into(), "1>".into()));
        assert_eq!(all(&c, "bez", &[1]) + &all(&c, "decimal", &[1]) + &all(&c, "w", &[2]), "112");
        c.add("a", "system: cyclic; symbols: x");
        assert_eq!(all(&c, "a", &[0, 5]), "x x");
    }

    #[test]
    fn funkcja_symbols() {
        let parse = |s| Counter::inline(&mut Cur::new(s, UNITS));
        let (c, s) = (Counters::default(), parse("cyclic '*' '†'").unwrap());
        assert_eq!((c.marker(&s, 2), c.marker(&s, 3)), ("† ".into(), "* ".into()));
        assert!(parse("numeric '0'").is_none() && parse("cyclic").is_none() && parse("'a' b").is_none());
    }
}
