//! Arkusz stylów. Struktura reguł powstaje od razu, a ich ciała dopiero przy pierwszym trafieniu.

use crate::{
    font,
    lexer::{Lexer, Token},
    selector::{self, Selector},
    style::{self, Context, Style},
    values::{Cur, Units},
};
use std::{cell::OnceCell, ops::Range, rc::Rc};

pub struct Decl {
    pub name: Span,
    pub value: Span,
    pub important: bool,
}

/// Wycinek źródła arkusza. Zwykły `Range<usize>` zająłby dwa razy więcej.
#[derive(Clone, Copy)]
pub struct Span {
    start: u32,
    end: u32,
}

impl Span {
    fn new(r: Range<usize>) -> Span {
        Span { start: r.start as u32, end: r.end as u32 }
    }

    pub fn of(self, src: &str) -> &str {
        &src[self.start as usize..self.end as usize]
    }
}

pub struct Rule {
    pub selectors: Rc<[Selector]>,
    body: Span,
    decls: OnceCell<Box<[Decl]>>,
    /// Indeks w `Sheet::conditions`.
    pub condition: Option<u32>,
    /// Indeks w `Sheet::layers`.
    pub layer: Option<u32>,
}

/// Zapytanie `@media` i warunek nadrzędny.
struct Condition {
    query: Span,
    parent: Option<u32>,
}

pub struct Sheet {
    src: String,
    pub rules: Vec<Rule>,
    conditions: Vec<Condition>,
    /// Pełne nazwy warstw w kolejności pojawienia się.
    pub layers: Vec<Box<str>>,
    /// Adres i zapytanie o media.
    pub imports: Vec<(String, String)>,
    /// Ciała reguł `@font-face` i ich warunki.
    font_faces: Vec<(Span, Option<u32>)>,
    /// Rodziny i ciała reguł `@font-feature-values`.
    feature_values: Vec<(Span, Span)>,
}

#[derive(Clone, Default)]
struct Scope {
    condition: Option<u32>,
    layer: Option<u32>,
    parent: Option<Rc<[Selector]>>,
}

/// Rozkłada ciało reguły na deklaracje. Błędne pomija.
pub fn declarations(src: &str, base: usize) -> Vec<Decl> {
    let mut out = Vec::new();
    let mut l = Lexer::new(src);
    while l.pos < src.len() {
        l.skip_ws();
        let start = l.pos;
        let named = matches!(l.next(), Some(Token::Ident(_)));
        let name = start..l.pos;
        l.skip_ws();
        let mut ok = named && l.next() == Some(Token::Colon);
        if !named && src[start..].starts_with(';') {
            continue;
        }
        let from = l.pos;
        let (mut end, mut bang) = (src.len(), None);
        loop {
            let at = l.pos;
            match l.next() {
                Some(Token::Open(_) | Token::Function(_)) => l.skip_block(),
                Some(Token::Delim('!')) => bang = Some(at),
                Some(Token::Semi) => {
                    end = at;
                    break;
                }
                Some(_) => {}
                None => break,
            }
        }
        let from = from.min(end);
        let mut important = false;
        if let Some(b) = bang.filter(|&b| b >= from) {
            important = src[b + 1..end].trim().eq_ignore_ascii_case("important");
            ok &= important;
            end = b;
        }
        if ok {
            let text = &src[from..end];
            let from = from + text.len() - text.trim_start().len();
            let end = from + src[from.min(end)..end].trim_end().len();
            out.push(Decl { name: Span::new(base + name.start..base + name.end), value: Span::new(base + from..base + end), important });
        }
    }
    out
}

impl Sheet {
    pub fn parse(src: String) -> Sheet {
        assert!(src.len() <= u32::MAX as usize, "arkusz większy niż 4 GB");
        let mut sheet =
            Sheet { src: String::new(), rules: vec![], conditions: vec![], layers: vec![], imports: vec![], font_faces: vec![], feature_values: vec![] };
        sheet.block(&src, 0..src.len(), &Scope::default());
        sheet.src = src;
        sheet.rules.shrink_to_fit();
        sheet
    }

    pub fn source(&self) -> &str {
        &self.src
    }

    pub fn decls<'a>(&self, rule: &'a Rule) -> &'a [Decl] {
        rule.decls.get_or_init(|| declarations(rule.body.of(&self.src), rule.body.start as usize).into())
    }

    /// Ile reguł ma już sparsowane ciało.
    pub fn parsed_bodies(&self) -> usize {
        self.rules.iter().filter(|r| r.decls.get().is_some()).count()
    }

    /// Przetwarza listę reguł, a wewnątrz reguły stylu także deklaracje.
    fn block(&mut self, src: &str, range: Range<usize>, scope: &Scope) {
        let mut l = Lexer { src: &src[..range.end], pos: range.start };
        let mut plain = range.start; // Początek ciągu deklaracji bez zagnieżdżeń.
        loop {
            l.skip_ws();
            let start = l.pos;
            // Szukamy końca nagłówka: `{`, `;` albo końca bloku.
            let mut custom = false;
            let (mut first, mut n) = (None, 0);
            let end = loop {
                let at = l.pos;
                match l.next() {
                    None => break None,
                    Some(Token::Open(b'{')) if custom => l.skip_block(),
                    Some(Token::Open(b'{')) => break Some((at, true)),
                    // Poza regułą stylu średnik kończy tylko `@reguły`. Inaczej psuje następny selektor, jak w Chrome.
                    Some(Token::Semi) if scope.parent.is_some() || matches!(first, Some(Token::At(_))) => break Some((at, false)),
                    Some(Token::Close(b'}')) if scope.parent.is_none() => {}
                    Some(t @ (Token::Open(_) | Token::Function(_))) => {
                        first.get_or_insert(t);
                        l.skip_block();
                    }
                    Some(t) => {
                        // `--x: {}` to deklaracja, a nie zagnieżdżona reguła.
                        custom |= n == 1 && t == Token::Colon && matches!(&first, Some(Token::Ident(i)) if i.starts_with("--"));
                        first.get_or_insert(t);
                        n += 1;
                    }
                }
            };
            let Some((head_end, braces)) = end else {
                self.add_rule(plain..range.end, scope);
                return;
            };
            let at_rule = if let Some(Token::At(name)) = first { Some(name.to_ascii_lowercase()) } else { None };
            if !braces && at_rule.is_none() {
                continue;
            }
            self.add_rule(plain..start, scope);
            let mut body = l.pos..l.pos;
            if braces {
                l.skip_block();
                body.end = if src[..l.pos].ends_with('}') && l.pos > body.start { l.pos - 1 } else { l.pos };
            }
            plain = l.pos;
            match at_rule {
                Some(name) => {
                    let prelude = start + 1 + name.len()..head_end;
                    self.at_rule(src, &name, prelude, braces.then_some(body), scope);
                }
                None => {
                    if let Some(sel) = selector::parse_list(&src[start..head_end], scope.parent.as_ref()) {
                        let scope = Scope { parent: Some(sel.into()), ..scope.clone() };
                        if src[body.clone()].contains('{') {
                            self.block(src, body, &scope);
                        } else {
                            self.add_rule(body, &scope);
                        }
                    }
                }
            }
        }
    }

    fn add_rule(&mut self, body: Range<usize>, scope: &Scope) {
        if let Some(selectors) = &scope.parent
            && !body.is_empty()
        {
            let (condition, layer) = (scope.condition, scope.layer);
            self.rules.push(Rule { selectors: selectors.clone(), body: Span::new(body), decls: OnceCell::new(), condition, layer });
        }
    }

    fn layer(&mut self, name: &str, parent: Option<u32>) -> u32 {
        let full = match parent {
            Some(p) => format!("{}.{name}", self.layers[p as usize]),
            None => name.to_owned(),
        };
        if let Some(i) = self.layers.iter().position(|l| **l == *full) {
            return i as u32;
        }
        self.layers.push(full.into());
        self.layers.len() as u32 - 1
    }

    fn at_rule(&mut self, src: &str, name: &str, prelude: Range<usize>, body: Option<Range<usize>>, scope: &Scope) {
        let head = src[prelude.clone()].trim();
        match (name, body) {
            ("media", Some(body)) => {
                self.conditions.push(Condition { query: Span::new(prelude), parent: scope.condition });
                let condition = Some(self.conditions.len() as u32 - 1);
                self.block(src, body, &Scope { condition, ..scope.clone() });
            }
            ("supports", Some(body)) if supports(head) => self.block(src, body, scope),
            ("layer", Some(body)) => {
                let anonymous = format!("\0{}", self.layers.len());
                let layer = self.layer(if head.is_empty() { &anonymous } else { head }, scope.layer);
                self.block(src, body, &Scope { layer: Some(layer), ..scope.clone() });
            }
            ("layer", None) => {
                for name in head.split(',') {
                    self.layer(name.trim(), scope.layer);
                }
            }
            ("import", None) => {
                let mut c = Cur::new(head, UNITS);
                if let Some(url) = c.url().or_else(|| c.string()) {
                    self.imports.push((url.into_owned(), c.rest().to_owned()));
                }
            }
            ("font-feature-values", Some(body)) => self.feature_values.push((Span::new(prelude), Span::new(body))),
            ("font-face", Some(body)) => self.font_faces.push((Span::new(body), scope.condition)),
            _ => {}
        }
    }

    /// Czy warunki `@media` reguły są spełnione.
    pub fn applies(&self, rule: &Rule, viewport: (f32, f32)) -> bool {
        self.holds(rule.condition, viewport)
    }

    fn holds(&self, condition: Option<u32>, viewport: (f32, f32)) -> bool {
        std::iter::successors(condition, |&c| self.conditions[c as usize].parent)
            .all(|c| media(self.conditions[c as usize].query.of(&self.src), viewport))
    }

    /// Ciała obowiązujących reguł `@font-face`.
    pub fn font_faces(&self, viewport: (f32, f32)) -> impl Iterator<Item = &str> {
        self.font_faces.iter().filter(move |f| self.holds(f.1, viewport)).map(|f| f.0.of(&self.src))
    }

    pub(crate) fn feature_values(&self) -> impl Iterator<Item = font::Named> {
        self.feature_values.iter().flat_map(|(families, body)| font::feature_values(families.of(&self.src), body.of(&self.src)))
    }

    /// Punkty, w których zmiana rozmiaru okna może zmienić zestaw reguł, są w zapytaniach.
    pub fn has_media(&self) -> bool {
        !self.conditions.is_empty()
    }
}

pub(crate) const UNITS: Units = Units::new(16.0);

/// Wyrażenie logiczne `not`, `and`, `or` z nawiasami. `leaf` ocenia pojedynczy człon.
fn condition(src: &str, leaf: &dyn Fn(&str, bool) -> bool) -> bool {
    let mut l = Lexer::new(src.trim());
    let (mut acc, mut or, mut not) = (None::<bool>, false, false);
    loop {
        l.skip_ws();
        let start = l.pos;
        let value = match l.next() {
            None => return acc.unwrap_or(true),
            Some(Token::Ident(w)) => match w.to_ascii_lowercase().as_str() {
                "and" => {
                    or = false;
                    continue;
                }
                "or" => {
                    or = true;
                    continue;
                }
                "not" => {
                    not = true;
                    continue;
                }
                "only" => continue,
                _ => leaf(&w, false),
            },
            Some(Token::Open(_)) => {
                l.skip_block();
                let inner = l.src[start + 1..l.pos.max(start + 2) - 1].trim();
                let nested = inner.starts_with('(') || inner.to_ascii_lowercase().starts_with("not");
                if nested { condition(inner, leaf) } else { leaf(inner, true) }
            }
            Some(Token::Function(_)) => {
                l.skip_block();
                leaf(&l.src[start..l.pos], false)
            }
            Some(_) => return false,
        };
        let value = value != std::mem::take(&mut not);
        acc = Some(match acc {
            None => value,
            Some(a) if or => a || value,
            Some(a) => a && value,
        });
    }
}

pub fn supports(src: &str) -> bool {
    condition(src, &|s, parens| {
        if !parens {
            let inner = s.strip_prefix("selector(").and_then(|s| s.strip_suffix(')'));
            return inner.is_some_and(|s| selector::parse_list(s, None).is_some());
        }
        let Some((name, value)) = s.split_once(':') else { return false };
        let cx = Context { units: UNITS, parent: &Style::default() };
        let name = name.trim();
        name.starts_with("--") || value.contains("var(") || style::apply(&mut Style::default(), name, value, &cx).is_some()
    })
}

pub fn media(src: &str, viewport: (f32, f32)) -> bool {
    let query = |q: &str| condition(q, &|s, parens| media_feature(s, parens, viewport));
    src.trim().is_empty()
        || src.split(',').map(str::trim).any(|q| match q.split_once(char::is_whitespace) {
            // `not screen and (...)` neguje całe zapytanie, a nie tylko typ medium.
            Some((not, rest)) if not.eq_ignore_ascii_case("not") && !rest.trim_start().starts_with('(') => !query(rest),
            _ => query(q),
        })
}

fn media_feature(s: &str, parens: bool, (w, h): (f32, f32)) -> bool {
    let s = s.trim().to_ascii_lowercase();
    if !parens {
        return matches!(s.as_str(), "all" | "screen");
    }
    let units = Units { viewport: (w, h), ..UNITS };
    // Liczba, długość, proporcja albo rozdzielczość.
    let value = |v: &str| -> Option<f32> {
        let mut c = Cur::new(v, units);
        if let Some(l) = c.px().filter(|_| c.done()) {
            return Some(l);
        }
        let mut c = Cur::new(v, units);
        if let Some(n) = c.number() {
            return if c.delim('/') { Some(n / c.number()?) } else { Some(n) };
        }
        let v = v.trim();
        v.strip_suffix("dppx").or(v.strip_suffix('x')).and_then(|n| n.parse().ok()).or_else(|| Some(v.strip_suffix("dpi")?.parse::<f32>().ok()? / 96.0))
    };
    let feature = |name: &str| match name {
        "width" | "device-width" => Some(w),
        "height" | "device-height" => Some(h),
        "aspect-ratio" => Some(w / h),
        "resolution" | "-webkit-device-pixel-ratio" | "device-pixel-ratio" => Some(1.0),
        "color" => Some(8.0),
        "monochrome" | "grid" => Some(0.0),
        _ => None,
    };
    if let Some((name, v)) = s.split_once(':') {
        let (name, v) = (name.trim(), v.trim());
        let name = name.replace("-webkit-min-device", "min-device").replace("-webkit-max-device", "max-device");
        let compare = |name: &str, f: fn(f32, f32) -> bool| matches!((feature(name), value(v)), (Some(a), Some(b)) if f(a, b));
        if let Some(n) = name.strip_prefix("min-") {
            return compare(n, |a, b| a >= b);
        }
        if let Some(n) = name.strip_prefix("max-") {
            return compare(n, |a, b| a <= b);
        }
        return match name.as_str() {
            "orientation" => (v == "landscape") == (w > h),
            "prefers-color-scheme" => v == "light",
            "prefers-reduced-motion" | "prefers-contrast" | "prefers-reduced-transparency" | "prefers-reduced-data" => v == "no-preference",
            "hover" | "any-hover" => v == "hover",
            "pointer" | "any-pointer" => v == "fine",
            "forced-colors" | "inverted-colors" => v == "none",
            "display-mode" => v == "browser",
            "scripting" => v == "enabled",
            "update" => v == "fast",
            "color-gamut" => v == "srgb",
            "dynamic-range" => v == "standard",
            n => compare(n, |a, b| a == b),
        };
    }
    // Składnia zakresów: `width >= 600px`, `400px <= width < 700px`.
    let ops: Vec<(usize, &str)> = ["<=", ">=", "<", ">", "="]
        .iter()
        .flat_map(|o| s.match_indices(o))
        .filter(|(i, o)| !(o.len() == 1 && (s[i + 1..].starts_with('=') || *o == "=" && *i > 0 && matches!(s.as_bytes()[i - 1], b'<' | b'>'))))
        .collect();
    if ops.is_empty() {
        return feature(&s).is_some_and(|v| v != 0.0) || matches!(s.as_str(), "hover" | "pointer" | "any-hover" | "any-pointer");
    }
    let mut ops = ops;
    ops.sort();
    let mut start = 0;
    let mut operands = Vec::new();
    for (i, o) in &ops {
        operands.push(&s[start..*i]);
        start = i + o.len();
    }
    operands.push(&s[start..]);
    let nums: Option<Vec<f32>> = operands.iter().map(|o| feature(o.trim()).or_else(|| value(o))).collect();
    nums.is_some_and(|n| {
        ops.iter().enumerate().all(|(i, (_, o))| match *o {
            "<=" => n[i] <= n[i + 1],
            ">=" => n[i] >= n[i + 1],
            "<" => n[i] < n[i + 1],
            ">" => n[i] > n[i + 1],
            _ => n[i] == n[i + 1],
        })
    })
}
