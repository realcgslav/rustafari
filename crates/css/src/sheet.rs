//! Arkusz stylów. Struktura reguł powstaje od razu, a ich ciała dopiero przy pierwszym trafieniu.

use crate::{
    lexer::{DEEP, Lexer, Token, within},
    selector::{self, Selector},
    style::{self, Context, Style},
    values::{Cur, Units},
};
use rf_dom::FastHasher;
use std::{cell::OnceCell, hash::Hasher, ops::Range, rc::Rc, sync::{OnceLock, atomic::{AtomicBool, Ordering}}};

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
    content: OnceCell<Content>,
    /// Indeks w `Sheet::conditions`.
    pub condition: Option<u32>,
    /// Indeks w `Sheet::layers`.
    pub layer: Option<u32>,
    /// A hash of everything that makes the rule what it is, wherever it stands.
    pub mark: u64,
}

/// The parsed body of a rule.
struct Content {
    decls: Box<[Decl]>,
    /// Whether it could make `::before` or `::after` appear.
    shows: bool,
}

/// Warunek obejmujący grupę reguł.
pub enum Test {
    Media(Span),
    /// Nazwa kontenera i zapytanie.
    Container(Span),
    /// Element musi leżeć w poddrzewie pierwszego selektora, ale nie w poddrzewie drugiego.
    Scope(Rc<[Selector]>, Option<Rc<[Selector]>>),
    /// Reguły z `@starting-style`: styl, od którego zaczyna element, który dopiero się pojawia.
    Starting,
}

struct Condition {
    test: Test,
    parent: Option<u32>,
}

/// Zmienna zarejestrowana przez `@property`.
#[derive(PartialEq)]
pub struct Property {
    pub name: Box<str>,
    pub inherits: bool,
    pub syntax: Rc<str>,
    pub initial: Option<Rc<str>>,
}

pub struct Sheet {
    src: String,
    /// Czy były już reguły, po których `@import` nie działa.
    begun: bool,
    pub rules: Vec<Rule>,
    conditions: Vec<Condition>,
    /// Pełne nazwy warstw w kolejności pojawienia się.
    pub layers: Vec<Box<str>>,
    /// Adres i nagłówki bloków, w których ma się znaleźć importowany arkusz.
    pub imports: Vec<(String, String)>,
    pub properties: Vec<Property>,
    definitions: Vec<Definition>,
}

/// At-rules that define something instead of styling elements.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    FontFace,
    /// `@font-feature-values`
    Features,
    /// `@font-palette-values`
    Palette,
    CounterStyle,
    Keyframes,
    PositionTry,
}

struct Definition {
    kind: Kind,
    /// What stands between the name of the rule and its body, usually the defined name.
    head: Span,
    body: Span,
    condition: Option<u32>,
    layer: Option<u32>,
    mark: u64,
}

fn mix(mark: u64, text: &str) -> u64 {
    let mut h = FastHasher::default();
    h.write_u64(mark);
    h.write(text.as_bytes());
    h.write_usize(text.len());
    h.finish()
}

#[derive(Clone, Default)]
struct Scope {
    /// A hash of the headers of the blocks around.
    mark: u64,
    condition: Option<u32>,
    layer: Option<u32>,
    parent: Option<Rc<[Selector]>>,
    /// Selektory z `@scope`, na które wskazuje `:scope`.
    root: Option<Rc<[Selector]>>,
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
        let after = if named { l.next() } else { None };
        if after == Some(Token::Semi) || !named && src[start..].starts_with(';') {
            continue;
        }
        let mut ok = after == Some(Token::Colon);
        let from = l.pos;
        let (mut end, mut bang) = (src.len(), None);
        loop {
            let at = l.pos;
            match l.next() {
                Some(Token::Open(_) | Token::Function(_)) => { l.skip_block(); }
                // Liczy się pierwszy wykrzyknik, więc podwójne `!important` jest błędem.
                Some(Token::Delim('!')) => bang = bang.or(Some(at)),
                Some(Token::Close(_)) => ok = false,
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
            if !sound(&src[from..end]) {
                continue;
            }
            out.push(Decl { name: Span::new(base + name.start..base + name.end), value: Span::new(base + from..base + end), important });
        }
    }
    out
}

/// Czy w wartości jest coś, co podstawia się przed jej odczytaniem: zmienna, środowisko, atrybut albo miejsce wśród rodzeństwa.
/// Samo `attr(nazwa)` to tekst, który `content` czyta bez podstawiania, więc elementy mogą dalej dzielić styl.
pub(crate) fn has_var(value: &str) -> bool {
    value.match_indices('(').any(|(i, _)| {
        let head = &value.as_bytes()[..i];
        let ends = |f: &str| head.len() >= f.len() && head[head.len() - f.len()..].eq_ignore_ascii_case(f.as_bytes());
        let inside = || value[i + 1..].split(')').next().unwrap().trim();
        ends("var") || ends("env") || ends("sibling-index") || ends("sibling-count") || ends("attr") && inside().contains([',', ' ', '\n', '\t', '('])
    })
}

/// Czy każde `var()` ma poprawną nazwę i zapasową wartość bez `!` i `;`. Błąd unieważnia całą deklarację.
fn sound(value: &str) -> bool {
    if !has_var(value) {
        return true;
    }
    let mut l = Lexer::new(value);
    // The brackets that are open here: how each one ends, and whether it is of a `var()`.
    let mut open: Vec<(u8, bool)> = Vec::new();
    while let Some(t) = l.next() {
        let var = matches!(&t, Token::Function(f) if f.eq_ignore_ascii_case("var"));
        match t {
            Token::Open(b) => open.push((if b == b'(' { b')' } else { b + 2 }, false)),
            Token::Function(_) if !var => open.push((b')', false)),
            Token::Close(b) if open.last().is_some_and(|o| o.0 == b) => _ = open.pop(),
            Token::Delim('!') | Token::Semi if open.last().is_some_and(|o| o.1) => return false,
            _ => {}
        }
        if !var {
            continue;
        }
        l.skip_ws();
        if !matches!(l.next(), Some(Token::Ident(n)) if n.starts_with("--")) {
            return false;
        }
        l.skip_ws();
        match l.next() {
            Some(Token::Comma) => open.push((b')', true)),
            Some(Token::Close(b')')) | None => {}
            _ => return false,
        }
    }
    true
}

impl Sheet {
    pub fn parse(src: String) -> Sheet {
        assert!(src.len() <= u32::MAX as usize, "arkusz większy niż 4 GB");
        let mut sheet =
            Sheet { src: String::new(), begun: false, rules: vec![], conditions: vec![], layers: vec![], imports: vec![], properties: vec![], definitions: vec![] };
        sheet.block(&src, 0..src.len(), &Scope::default());
        sheet.src = src;
        sheet.rules.shrink_to_fit();
        sheet
    }

    pub fn source(&self) -> &str {
        &self.src
    }

    pub fn decls<'a>(&self, rule: &'a Rule) -> &'a [Decl] {
        &self.content(rule).decls
    }

    fn content<'a>(&self, rule: &'a Rule) -> &'a Content {
        rule.content.get_or_init(|| {
            let decls = declarations(rule.body.of(&self.src), rule.body.start as usize);
            let any = |f: &dyn Fn(&str) -> bool| decls.iter().any(|d| f(d.name.of(&self.src)));
            // An animation may bring the content by itself.
            let shows = any(&|n| !n.starts_with("--") && (n.contains('\\') || ["content", "all", "animation", "transition"].iter().any(|p| n.trim_start_matches("-webkit-").get(..p.len()).is_some_and(|s| s.eq_ignore_ascii_case(p)))));
            Content { decls: decls.into(), shows }
        })
    }

    /// Whether the rule could make `::before` or `::after` appear.
    pub(crate) fn shows(&self, rule: &Rule) -> bool {
        self.content(rule).shows
    }

    /// Ile reguł ma już sparsowane ciało.
    pub fn parsed_bodies(&self) -> usize {
        self.rules.iter().filter(|r| r.content.get().is_some()).count()
    }

    /// Przetwarza listę reguł, a wewnątrz reguły stylu także deklaracje.
    fn block(&mut self, src: &str, range: Range<usize>, scope: &Scope) {
        within(|| Some(self.rules(src, range, scope)));
    }

    fn rules(&mut self, src: &str, range: Range<usize>, scope: &Scope) {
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
                    Some(Token::Open(b'{')) if custom => { l.skip_block(); }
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
                self.add_rule(src, plain..range.end, scope);
                return;
            };
            let at_rule = if let Some(Token::At(name)) = first { Some(name.to_ascii_lowercase()) } else { None };
            if !braces && at_rule.is_none() {
                continue;
            }
            self.add_rule(src, plain..start, scope);
            let mut body = l.pos..l.pos;
            if braces {
                body.end += l.skip_block().len();
            }
            plain = l.pos;
            match at_rule {
                Some(name) => {
                    self.begun |= braces;
                    let prelude = start + 1 + name.len()..head_end;
                    self.at_rule(src, &name, prelude, braces.then_some(body), scope);
                }
                None => {
                    let head = src[start..head_end].to_owned();
                    let sel = match &scope.root {
                        Some(root) if scope.parent.is_none() && (head.contains(":scope") || head.contains('&')) => {
                            selector::parse_list(&head.replace(":scope", "&"), Some(root))
                        }
                        _ => selector::parse_list(&head, scope.parent.as_ref()),
                    };
                    if let Some(sel) = sel {
                        self.begun = true;
                        let scope = Scope { parent: Some(sel.into()), mark: mix(scope.mark, &head), ..scope.clone() };
                        if src[body.clone()].contains('{') {
                            self.block(src, body, &scope);
                        } else {
                            self.add_rule(src, body, &scope);
                        }
                    }
                }
            }
        }
    }

    fn add_rule(&mut self, src: &str, body: Range<usize>, scope: &Scope) {
        if let Some(selectors) = &scope.parent
            && !body.is_empty()
        {
            let (condition, layer) = (scope.condition, scope.layer);
            let mark = mix(scope.mark, &src[body.clone()]);
            self.rules.push(Rule { selectors: selectors.clone(), body: Span::new(body), content: OnceCell::new(), condition, layer, mark });
        }
    }

    fn layer(&mut self, name: &str, parent: Option<u32>) -> u32 {
        let full = match parent {
            Some(p) => format!("{}.{name}", self.layers[p as usize]),
            None => name.to_owned(),
        };
        // The order of layers needs all the names around each one, so their depth has a limit like that of brackets.
        let full = full.match_indices('.').nth(DEEP).map_or(&*full, |(i, _)| &full[..i]);
        if let Some(i) = self.layers.iter().position(|l| **l == *full) {
            return i as u32;
        }
        self.layers.push(full.into());
        self.layers.len() as u32 - 1
    }

    fn at_rule(&mut self, src: &str, name: &str, prelude: Range<usize>, body: Option<Range<usize>>, scope: &Scope) {
        let head = src[prelude.clone()].trim();
        let mark = mix(mix(scope.mark, name), head);
        let under = |this: &mut Self, test: Test, body: Range<usize>, scope: Scope| {
            this.conditions.push(Condition { test, parent: scope.condition });
            let condition = Some(this.conditions.len() as u32 - 1);
            this.block(src, body, &Scope { condition, mark, ..scope });
        };
        match (name, body) {
            ("media", Some(body)) => under(self, Test::Media(Span::new(prelude)), body, scope.clone()),
            ("container", Some(body)) => under(self, Test::Container(Span::new(prelude)), body, scope.clone()),
            ("starting-style", Some(body)) => under(self, Test::Starting, body, scope.clone()),
            ("scope", Some(body)) => {
                let list = |s: &str| -> Option<Rc<[Selector]>> { Some(selector::parse_list(s.trim().strip_prefix('(')?.strip_suffix(')')?, scope.parent.as_ref())?.into()) };
                let (root, limit) = match head.split_once(" to ") {
                    Some((root, limit)) => (root, Some(limit)),
                    None => (head, None),
                };
                if let (Some(root), Some(limit)) = (list(root), limit.map_or(Some(None), |l| list(l).map(Some))) {
                    under(self, Test::Scope(root.clone(), limit), body, Scope { parent: None, root: Some(root), ..scope.clone() });
                }
            }
            ("property", Some(body)) if head.starts_with("--") => {
                let text = &src[body];
                let decls = declarations(text, 0);
                let get = |n: &str| decls.iter().find(|d| d.name.of(text).eq_ignore_ascii_case(n)).map(|d| d.value.of(text));
                self.properties.push(Property { name: head.into(), inherits: get("inherits") == Some("true"), syntax: get("syntax").unwrap_or_default().into(), initial: get("initial-value").map(Into::into) });
            }
            ("supports", Some(body)) if supports(head) => self.block(src, body, scope),
            ("layer", Some(body)) => {
                let anonymous = format!("\0{}", self.layers.len());
                let layer = self.layer(if head.is_empty() { &anonymous } else { head }, scope.layer);
                // Layers without a name in two sheets are two layers.
                let mark = if head.is_empty() { mix(mark, &format!("{anonymous} {}", src.len())) } else { mark };
                self.block(src, body, &Scope { layer: Some(layer), mark, ..scope.clone() });
            }
            ("layer", None) => {
                for name in head.split(',') {
                    self.layer(name.trim(), scope.layer);
                }
            }
            ("import", None) if !self.begun => {
                let mut c = Cur::new(head, UNITS);
                let Some(url) = c.url().or_else(|| c.string()) else { return };
                // Warstwy ogłoszone przed importem muszą zachować swoją kolejność.
                let known: Vec<&str> = self.layers.iter().map(|l| &**l).filter(|l| !l.contains('\0')).collect();
                let mut wrap = if known.is_empty() { String::new() } else { format!("@layer {};", known.join(",")) };
                if c.keyword("layer") {
                    wrap += "@layer{";
                } else if let Some(name) = c.clone().function().filter(|f| f.0.eq_ignore_ascii_case("layer")).map(|f| f.1.rest().to_owned()) {
                    c.function();
                    wrap += &format!("@layer {name}{{");
                    self.layer(name.trim(), None);
                }
                if let Some(test) = c.clone().function().filter(|f| f.0.eq_ignore_ascii_case("supports")).map(|f| f.1.rest().to_owned()) {
                    c.function();
                    // W nawiasie może stać sama deklaracja.
                    wrap += &if supports(&test) { format!("@supports {test}{{") } else { format!("@supports ({test}){{") };
                }
                if !c.done() {
                    wrap += &format!("@media {}{{", c.rest());
                }
                self.imports.push((url.into_owned(), wrap));
            }
            // `none` i słowa wspólne dla wszystkich właściwości mogą być nazwą tylko w cudzysłowie.
            ("keyframes" | "-webkit-keyframes", Some(_)) if ["none", "initial", "inherit", "unset", "revert", "revert-layer", "default"].iter().any(|w| head.eq_ignore_ascii_case(w)) => {}
            (name, Some(body)) => {
                let kind = match name {
                    "font-face" => Kind::FontFace,
                    "font-feature-values" => Kind::Features,
                    "font-palette-values" => Kind::Palette,
                    "counter-style" => Kind::CounterStyle,
                    "keyframes" | "-webkit-keyframes" => Kind::Keyframes,
                    "position-try" => Kind::PositionTry,
                    _ => return,
                };
                self.definitions.push(Definition { kind, mark: mix(mark, &src[body.clone()]), head: Span::new(prelude), body: Span::new(body), condition: scope.condition, layer: scope.layer });
            }
            _ => {}
        }
    }

    /// Hashes of all definitions, with their kinds and names.
    pub(crate) fn marks(&self) -> impl Iterator<Item = (Kind, u64, &str)> {
        self.definitions.iter().map(|d| (d.kind, d.mark, d.head.of(&self.src).trim().trim_matches(['"', '\''])))
    }

    /// Czy warunki `@media` reguły są spełnione.
    pub fn applies(&self, rule: &Rule, viewport: (f32, f32)) -> bool {
        self.holds(rule.condition, viewport)
    }

    fn holds(&self, condition: Option<u32>, viewport: (f32, f32)) -> bool {
        self.tests(condition).all(|t| if let Test::Media(q) = t { media(q.of(&self.src), viewport) } else { true })
    }

    /// Warunki obejmujące regułę, od najbardziej wewnętrznego.
    pub fn tests(&self, condition: Option<u32>) -> impl Iterator<Item = &Test> {
        std::iter::successors(condition, |&c| self.conditions[c as usize].parent).map(|c| &self.conditions[c as usize].test)
    }

    /// Definitions of one kind whose conditions hold, in the order of the source: the layer, what the rule names and its body.
    pub fn defined(&self, kind: Kind, viewport: (f32, f32)) -> impl DoubleEndedIterator<Item = (Option<u32>, &str, &str)> {
        let own = move |d: &&Definition| d.kind == kind && self.holds(d.condition, viewport);
        self.definitions.iter().filter(own).map(|d| (d.layer, d.head.of(&self.src).trim(), d.body.of(&self.src)))
    }

    /// Body of the last definition with this name, which may be quoted.
    pub(crate) fn definition(&self, kind: Kind, name: &str, viewport: (f32, f32)) -> Option<&str> {
        self.defined(kind, viewport).rfind(|d| d.1.trim_matches(['"', '\'']) == name).map(|d| d.2)
    }

    /// Czy arkusz ma reguły `@starting-style`.
    pub(crate) fn has_starting(&self) -> bool {
        self.conditions.iter().any(|c| matches!(c.test, Test::Starting))
    }

    /// Punkty, w których zmiana rozmiaru okna może zmienić zestaw reguł, są w zapytaniach.
    pub fn has_media(&self) -> bool {
        !self.conditions.is_empty()
    }
}

/// Skąd wiadomo, że użytkownik nie chce animacji. Ustawia to okno przeglądarki, a pytamy dopiero, gdy strona ma taką regułę.
pub static CALM: OnceLock<fn() -> bool> = OnceLock::new();

pub fn calm() -> bool {
    static KNOWN: OnceLock<bool> = OnceLock::new();
    *KNOWN.get_or_init(|| CALM.get().is_some_and(|f| f()))
}

/// Whether the user's system is set to dark colours. The browser window sets this, and may change it at any time.
pub static DARK: AtomicBool = AtomicBool::new(false);

pub fn dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

pub(crate) const UNITS: Units = Units::new(16.0);

/// Wyrażenie logiczne `not`, `and`, `or` z nawiasami. `leaf` ocenia pojedynczy człon.
/// `None` to wynik nieznany: człon, którego nie rozumiemy, albo błąd w zapisie. Zaprzeczenie go nie zmienia.
pub(crate) fn condition(src: &str, leaf: &dyn Fn(&str, bool) -> Option<bool>) -> Option<bool> {
    let mut l = Lexer::new(src.trim());
    let (mut acc, mut first) = (None::<bool>, true);
    // Spójnik całego wyrażenia. Bez nawiasów nie wolno mieszać różnych.
    let (mut joint, mut not) = (None::<bool>, false);
    loop {
        l.skip_ws();
        if !first {
            let or = match l.next() {
                None => return acc,
                Some(Token::Ident(w)) if w.eq_ignore_ascii_case("and") => false,
                Some(Token::Ident(w)) if w.eq_ignore_ascii_case("or") => true,
                _ => return None,
            };
            if not || *joint.get_or_insert(or) != or {
                return None;
            }
            l.skip_ws();
        }
        let mut start = l.pos;
        let mut t = l.next();
        if first && matches!(&t, Some(Token::Ident(w)) if w.eq_ignore_ascii_case("not")) {
            not = true;
            l.skip_ws();
            (start, t) = (l.pos, l.next());
        }
        let value = match t {
            Some(Token::Ident(w)) if !["and", "or", "not", "only", "layer"].iter().any(|r| w.eq_ignore_ascii_case(r)) => leaf(&w, false),
            Some(Token::Open(b'(')) => {
                let inner = l.skip_block().trim();
                let negated = inner.get(..3).is_some_and(|n| n.eq_ignore_ascii_case("not")) && inner[3..].starts_with(|c: char| c == '(' || c.is_whitespace());
                if negated || inner.starts_with('(') { within(|| condition(inner, leaf)) } else { leaf(inner, true) }
            }
            Some(Token::Function(_)) => {
                l.skip_block();
                leaf(&l.src[start..l.pos], false)
            }
            _ => return None,
        };
        let value = value.map(|v| v != not);
        acc = match (first, joint) {
            (true, _) => value,
            // Nieznany człon rozstrzyga tylko wtedy, gdy drugi nie wystarcza.
            (_, Some(true)) => if acc == Some(true) || value == Some(true) { Some(true) } else { acc.and(value) },
            _ => if acc == Some(false) || value == Some(false) { Some(false) } else { acc.and(value) },
        };
        first = false;
    }
}

pub fn supports(src: &str) -> bool {
    let known = |s: &str, parens: bool| {
        if !parens {
            let Some((name, inner)) = s.strip_suffix(')').and_then(|s| s.split_once('(')) else { return false };
            return match name.to_ascii_lowercase().as_str() {
                "selector" => selector::parse_list(inner, None).is_some(),
                "font-format" => matches!(inner.trim().trim_matches('"'), "woff" | "woff2" | "truetype" | "opentype"),
                "font-tech" => matches!(inner.trim(), "variations" | "features-opentype" | "color-COLRv0" | "color-COLRv1"),
                _ => false,
            };
        }
        let parsed = declarations(s, 0);
        let [d] = &parsed[..] else { return false };
        !s.trim_end().ends_with(';') && accepts(d.name.of(s), d.value.of(s))
    };
    condition(src, &|s, parens| Some(known(s, parens))) == Some(true)
}

/// Czy silnik rozumie właściwość z taką wartością. Tej z `var()` nie da się sprawdzić przed użyciem.
pub fn accepts(name: &str, value: &str) -> bool {
    let cx = Context { units: UNITS, parent: &Style::default(), step: None };
    name.starts_with("--") && name.len() > 2 || has_var(value) || style::apply(&mut Style::default(), name, value, &cx).is_some()
}

/// Wartość części skrótu, np. `background-color` z `background: red`.
pub fn part(shorthand: &str, value: &str, name: &str) -> Option<String> {
    let mut s = Style::default();
    style::apply(&mut s, shorthand, value, &Context { units: UNITS, parent: &Style::default(), step: None })?;
    s.css(name)
}

pub fn media(src: &str, viewport: (f32, f32)) -> bool {
    let query = |q: &str| condition(q, &|s, parens| media_feature(s, parens, viewport));
    src.trim().is_empty()
        || src.split(',').map(str::trim).any(|q| {
            let value = match q.split_once(char::is_whitespace) {
                // `not screen and (...)` neguje całe zapytanie, a nie tylko typ medium.
                Some((not, rest)) if not.eq_ignore_ascii_case("not") && !rest.trim_start().starts_with('(') => query(rest).map(|v| !v),
                Some((only, rest)) if only.eq_ignore_ascii_case("only") => query(rest),
                _ => query(q),
            };
            value == Some(true)
        })
}

/// Cechy ze słowami: nazwa, możliwe wartości i to, czy sama nazwa wystarcza (`(hover)`), gdy obowiązuje inna niż pierwsza.
const FEATURES: &[(&str, &[&str])] = &[
    ("orientation", &["portrait", "landscape"]),
    ("prefers-color-scheme", &["light", "dark"]),
    ("prefers-reduced-motion", &["no-preference", "reduce"]),
    ("prefers-contrast", &["no-preference", "more", "less", "custom"]),
    ("prefers-reduced-transparency", &["no-preference", "reduce"]),
    ("prefers-reduced-data", &["no-preference", "reduce"]),
    ("hover", &["none", "hover"]),
    ("any-hover", &["none", "hover"]),
    ("pointer", &["none", "coarse", "fine"]),
    ("any-pointer", &["none", "coarse", "fine"]),
    ("forced-colors", &["none", "active"]),
    ("inverted-colors", &["none", "inverted"]),
    ("display-mode", &["", "browser", "fullscreen", "standalone", "minimal-ui", "picture-in-picture", "window-controls-overlay"]),
    ("scripting", &["none", "initial-only", "enabled"]),
    ("update", &["none", "slow", "fast"]),
    ("color-gamut", &["", "srgb", "p3", "rec2020"]),
    ("dynamic-range", &["", "standard", "high"]),
    ("video-dynamic-range", &["", "standard", "high"]),
    ("overflow-block", &["none", "scroll", "paged"]),
    ("overflow-inline", &["none", "scroll"]),
    ("scan", &["", "interlace", "progressive"]),
    ("nav-controls", &["none", "back"]),
];

fn media_feature(s: &str, parens: bool, (w, h): (f32, f32)) -> Option<bool> {
    let s = s.trim().to_ascii_lowercase();
    if !parens {
        return (!s.contains('(')).then(|| matches!(s.as_str(), "all" | "screen"));
    }
    let units = Units { viewport: (w, h), ..UNITS };
    let feature = |name: &str| match name {
        "width" | "device-width" => Some(w),
        "height" | "device-height" => Some(h),
        "aspect-ratio" | "device-aspect-ratio" => Some(w / h),
        "resolution" | "-webkit-device-pixel-ratio" | "device-pixel-ratio" => Some(1.0),
        "color" => Some(8.0),
        "monochrome" | "grid" | "color-index" => Some(0.0),
        _ => None,
    };
    if let Some(v) = size_feature(&s, units, &feature) {
        return Some(v);
    }
    let (name, want) = s.split_once(':').map_or((s.as_str(), None), |(n, v)| (n.trim(), Some(v.trim())));
    let (_, all) = FEATURES.iter().find(|f| f.0 == name)?;
    let now = match name {
        "orientation" => if w > h { "landscape" } else { "portrait" },
        "prefers-color-scheme" if dark() => "dark",
        "prefers-reduced-motion" if calm() => "reduce",
        "hover" | "any-hover" => "hover",
        "pointer" | "any-pointer" => "fine",
        "display-mode" => "browser",
        "scripting" => "enabled",
        "update" => "fast",
        "color-gamut" => "srgb",
        "dynamic-range" | "video-dynamic-range" => "standard",
        "overflow-block" | "overflow-inline" => "scroll",
        "scan" => "progressive",
        "nav-controls" => "back",
        _ => all[0],
    };
    match want {
        Some(v) => all.iter().any(|a| *a == v && !v.is_empty()).then_some(v == now),
        None => Some(name == "orientation" || now != all[0]),
    }
}

/// Porównanie wielkości: `min-width: 600px`, `width >= 600px`, `400px <= width < 700px` albo samo `width`.
/// `None` oznacza, że zapytanie nie dotyczy żadnej wielkości znanej funkcji `feature`.
pub(crate) fn size_feature(s: &str, units: Units, feature: &dyn Fn(&str) -> Option<f32>) -> Option<bool> {
    // Liczba, długość, proporcja albo rozdzielczość.
    let value = |v: &str| -> Option<f32> {
        let mut c = Cur::new(v, units);
        if let Some(l) = c.px().filter(|_| c.done()) {
            return Some(l);
        }
        let mut c = Cur::new(v, units);
        if let Some(n) = c.number() {
            // Proporcja z zerem jest nieskończona.
            let n = if c.delim('/') { Some(c.number()?).filter(|d| *d != 0.0).map_or(f32::INFINITY, |d| n / d) } else { n };
            return c.done().then_some(n);
        }
        Cur::new(v, units).resolution()
    };
    if let Some((name, v)) = s.split_once(':') {
        let name = name.trim().replace("-webkit-min-device", "min-device").replace("-webkit-max-device", "max-device");
        let compare = |name: &str, f: fn(f32, f32) -> bool| feature(name).and_then(|a| value(v).map(|b| f(a, b)));
        if let Some(n) = name.strip_prefix("min-") {
            return compare(n, |a, b| a >= b);
        }
        if let Some(n) = name.strip_prefix("max-") {
            return compare(n, |a, b| a <= b);
        }
        return compare(&name, |a, b| a == b);
    }
    // Składnia zakresów: `width >= 600px`, `400px <= width < 700px`.
    let ops: Vec<(usize, &str)> = ["<=", ">=", "<", ">", "="]
        .iter()
        .flat_map(|o| s.match_indices(o))
        .filter(|(i, o)| !(o.len() == 1 && (s[i + 1..].starts_with('=') || *o == "=" && *i > 0 && matches!(s.as_bytes()[i - 1], b'<' | b'>'))))
        .collect();
    if ops.is_empty() {
        return feature(s).map(|v| v != 0.0);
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
    let n = nums?;
    Some(ops.iter().enumerate().all(|(i, (_, o))| match *o {
            "<=" => n[i] <= n[i + 1],
            ">=" => n[i] >= n[i + 1],
            "<" => n[i] < n[i + 1],
            ">" => n[i] > n[i + 1],
            _ => n[i] == n[i + 1],
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zapytania_o_media() {
        let yes = |q: &str| media(q, (800.0, 600.0));
        for q in ["", "screen", "not print", "only screen and (width >= 800px)", "not all and (color-gamut: p3)", "(resolution: calc(96dpi))", "(hover) and (not (width < 5px))", "(bzdura) or (width > 1px)", "print, (orientation: landscape)"] {
            assert!(yes(q), "{q}");
        }
        // Zaprzeczenie nieznanego członu dalej jest nieznane, a `and` z `or` bez nawiasów to błąd.
        for q in ["print", "not screen", "not (bzdura)", "(bzdura) and (width > 1px)", "(width) and (height) or (color)", "(hover: nie)", "not", "or", "(update: none)"] {
            assert!(!yes(q), "{q}");
        }
    }
}
