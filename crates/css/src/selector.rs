//! Selektory: parsowanie i dopasowanie do DOM.

use crate::{
    color::Color,
    lexer::{Lexer, Token, within},
};
use rf_dom::{Document, FastHasher, Name, NodeData, NodeId, Ns};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Pseudo {
    Before,
    After,
    Marker,
    Placeholder,
    /// Przycisk w polu wyboru pliku.
    FileButton,
    /// The track of `<input type=range>` and the handle that moves on it.
    SliderTrack,
    SliderThumb,
    Backdrop,
    FirstLetter,
    FirstLine,
    /// Znaczniki, gdy samo `::before` albo `::after` jest punktem listy.
    BeforeMarker,
    AfterMarker,
    /// The colours of selected text.
    Selection,
    /// The words that the address points to with `#:~:text=`.
    TargetText,
    /// Ranges that scripts keep under a name in `CSS.highlights`.
    Highlight,
    /// The part of `<details>` that opens and closes.
    DetailsContent,
    /// Rozpoznany, ale jeszcze nieobsługiwany pseudoelement.
    Other,
}

impl Pseudo {
    const NAMES: [(&'static str, Pseudo); 11] = [
        ("::details-content", Pseudo::DetailsContent),
        ("::target-text", Pseudo::TargetText),
        ("::selection", Pseudo::Selection),
        ("::before", Pseudo::Before),
        ("::after", Pseudo::After),
        ("::marker", Pseudo::Marker),
        ("::placeholder", Pseudo::Placeholder),
        ("::file-selector-button", Pseudo::FileButton),
        ("::first-letter", Pseudo::FirstLetter),
        ("::first-line", Pseudo::FirstLine),
        ("::backdrop", Pseudo::Backdrop),
    ];

    pub fn css(self) -> &'static str {
        Self::NAMES.iter().find(|n| n.1 == self).map_or("", |n| n.0)
    }

    /// The background of marked text on pages that don't choose their own.
    pub fn back(self) -> Color {
        match self {
            Pseudo::Selection => Color { r: 51, g: 128, b: 235, a: 90 },
            Pseudo::TargetText => Color { r: 255, g: 214, b: 0, a: 150 },
            _ => Color { r: 0, g: 0, b: 0, a: 0 },
        }
    }

    /// Pseudoelement o nazwie w rodzaju `::before`.
    pub fn named(name: &str) -> Option<Pseudo> {
        Self::NAMES.iter().find(|n| n.0.eq_ignore_ascii_case(name)).map(|n| n.1)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Comb {
    Descendant,
    Child,
    Next,
    Later,
    /// Od wstawionej treści do slotu, w którym się pokazuje (`::slotted`).
    Slot,
    /// Od elementu w cieniu do jego gospodarza (`::part`).
    Host,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AttrOp {
    Exists,
    Equals,
    Word,
    Dash,
    Prefix,
    Suffix,
    Contains,
}

#[derive(Clone, Debug)]
pub enum Simple {
    Tag(Box<str>),
    Id(Box<str>),
    Class(Box<str>),
    Attr { name: Box<str>, op: AttrOp, value: Box<str>, ignore_case: bool },
    Not(Rc<[Selector]>),
    Is(Rc<[Selector]>),
    Has(Box<[(Comb, Selector)]>),
    /// `of` ogranicza liczone rodzeństwo do pasującego do selektorów.
    Nth { a: i32, b: i32, last: bool, of_type: bool, of: Option<Rc<[Selector]>> },
    Root,
    /// `:scope`: element, od którego zaczęło się szukanie, a w arkuszu korzeń.
    Scope,
    Empty,
    Link,
    Hover,
    Active,
    Focus,
    /// Element, na który wskazuje adres.
    Target,
    /// The element that fills the screen, or an element around it.
    Full,
    AroundFull,
    FocusVisible,
    FocusWithin,
    Checked,
    Disabled,
    Enabled,
    PlaceholderShown,
    /// `:valid` i `:invalid`.
    Valid(bool),
    /// `:host`, `:host(…)` i `:host-context(…)`. Pusta lista oznacza każdego gospodarza.
    Host { list: Rc<[Selector]>, context: bool },
    Part(Box<[Box<str>]>),
    HasSlotted,
    /// `:lang()` z listą zakresów językowych.
    Lang(Box<[Box<str>]>),
    /// `:dir()`, prawda oznacza pismo od prawej.
    Dir(bool),
    Never,
    /// The name in `::highlight()`.
    Highlight(u64),
}

/// Z którego drzewa selektor sięga po element, gdy leży w arkuszu komponentu.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Via {
    /// Element z tego samego drzewa co arkusz.
    Own,
    /// Gospodarz cienia, w którym leży arkusz.
    Host,
    /// Treść wstawiona w slot tego cienia.
    Slotted,
    /// Element w cieniu komponentu użytego w drzewie arkusza.
    Part,
}

/// Człon selektora i jego relacja do członu po lewej.
#[derive(Clone, Debug)]
pub struct Part {
    pub simples: Box<[Simple]>,
    pub comb: Comb,
}

/// Człony od prawej do lewej, bo tak je dopasowujemy.
#[derive(Clone, Debug)]
pub struct Selector {
    pub parts: Box<[Part]>,
    pub specificity: u32,
    pub pseudo: Option<Pseudo>,
    /// Bity filtra, które musi mieć ustawione zbiór przodków. `u16::MAX` to puste miejsce.
    ancestors: [u16; 4],
    /// Whether some part asks for the host of a shadow tree.
    hosts: bool,
}

/// Filtr Blooma z nazwami, klasami i identyfikatorami przodków elementu.
/// Zwykle odrzuca selektor `.a .b` bez chodzenia po drzewie.
/// Pages that write every property as a class of its own have hundreds of names above an element, and 512 bits were full.
#[derive(Clone, Copy, Debug)]
pub struct Ancestors([u64; BITS / 64]);

const BITS: usize = 4096;

impl Default for Ancestors {
    fn default() -> Self {
        Ancestors([0; BITS / 64])
    }
}

fn bit(kind: u8, s: &str) -> u16 {
    let mut h = FastHasher::default();
    h.write_u8(kind);
    s.bytes().for_each(|b| h.write_u8(b.to_ascii_lowercase()));
    (h.finish() >> 7) as u16 % BITS as u16
}

impl Ancestors {
    /// Dodaje element, żeby uzyskać filtr dla jego dzieci.
    pub fn with(mut self, doc: &Document, n: NodeId) -> Self {
        let mut set = |b: u16| self.0[b as usize / 64] |= 1 << (b % 64);
        doc.tag(n).into_iter().for_each(|t| set(bit(0, t)));
        doc.attr_named(n, Name::ID).into_iter().for_each(|t| set(bit(1, t)));
        doc.attr_named(n, Name::CLASS).into_iter().flat_map(str::split_ascii_whitespace).for_each(|t| set(bit(2, t)));
        self
    }

    /// Adds a single name, with the kinds of `cascade::Word`: an identifier or a class.
    pub(crate) fn with_name(mut self, kind: u8, name: &str) -> Self {
        if kind < 2 {
            let b = bit(kind + 1, name);
            self.0[b as usize / 64] |= 1 << (b % 64);
        }
        self
    }

    /// `false` oznacza, że selektor na pewno nie pasuje.
    pub fn may_match(&self, s: &Selector) -> bool {
        s.ancestors.iter().take_while(|&&b| b != u16::MAX).all(|&b| self.0[b as usize / 64] & 1 << (b % 64) != 0)
    }
}

/// Najbardziej selektywny warunek członu, po którym indeksujemy regułę.
#[derive(Clone, PartialEq, Debug)]
pub enum Key {
    Id(Box<str>),
    Class(Box<str>),
    Attr(Box<str>),
    Tag(Box<str>),
    Any,
}

/// See [`Selector::keys`].
pub type Crowd<'a> = &'a dyn Fn(&Key) -> usize;

impl Selector {
    fn new(mut parts: Box<[Part]>, specificity: u32, pseudo: Option<Pseudo>) -> Selector {
        // All conditions have to hold, so the ones that are quick to tell go first: `a:not([role='button']):hover` asks for the mouse first.
        parts.iter_mut().for_each(|p| p.simples.sort_by_key(Simple::cost));
        let mut bits = Vec::new();
        for (left, right) in parts.iter().skip(1).zip(parts.iter()) {
            // Człon po `+` i `~` to rodzeństwo, a nie przodek.
            if matches!(right.comb, Comb::Descendant | Comb::Child) {
                bits.extend(left.simples.iter().filter_map(|s| match s {
                    Simple::Id(n) => Some(bit(1, n)),
                    Simple::Class(n) => Some(bit(2, n)),
                    Simple::Tag(n) => Some(bit(0, n)),
                    _ => None,
                }));
            }
        }
        let ancestors = [0, 1, 2, 3].map(|i| bits.get(i).copied().unwrap_or(u16::MAX));
        let hosts = parts.iter().flat_map(|p| &p.simples).any(|s| s.is_host(true) || s.is_host(false));
        Selector { parts, specificity, pseudo, ancestors, hosts }
    }

    pub fn via(&self) -> Via {
        match self.parts[0].comb {
            Comb::Slot => Via::Slotted,
            Comb::Host => Via::Part,
            _ if self.parts[0].simples.iter().any(|s| s.is_host(true)) => Via::Host,
            _ => Via::Own,
        }
    }

    /// Keys of which an element has to have at least one. Of equally good ones it takes the least crowded, where `crowd` tells
    /// how many selectors a key holds already: some pages put one class on every element and into every rule.
    pub fn keys(&self, crowd: Crowd) -> Vec<Key> {
        self.parts[0].keys(crowd)
    }

    /// The same for elements whose own state of the kind `on` the selector may see. See [`Selector::reach`].
    pub fn dynamic_keys(&self, on: u8, crowd: Crowd) -> Vec<Key> {
        let far = |i: usize| self.parts[..i].iter().any(|p| p.comb == Comb::Slot) || self.parts[i].simples.iter().any(|s| s.is_remote(on));
        let seen = self.parts.iter().enumerate().filter(|(_, p)| p.simples.iter().any(|s| s.stirs() & on != 0));
        let mut all: Vec<Key> = Vec::new();
        for key in seen.flat_map(|(i, p)| if far(i) { vec![Key::Any] } else { p.keys(crowd) }) {
            if !all.contains(&key) {
                all.push(key);
            }
        }
        all
    }
}

impl Part {
    fn keys(&self, crowd: Crowd) -> Vec<Key> {
        let simples = &self.simples;
        let rank = |k: &Key| match k {
            Key::Id(_) => 0,
            Key::Class(_) => 1,
            Key::Attr(_) => 2,
            Key::Tag(_) => 3,
            Key::Any => 4,
        };
        let options = simples.iter().map(|s| match s {
            Simple::Id(n) => vec![Key::Id(n.clone())],
            Simple::Class(n) => vec![Key::Class(n.clone())],
            Simple::Attr { name, .. } => vec![Key::Attr(name.clone())],
            Simple::Tag(n) => vec![Key::Tag(n.to_ascii_lowercase().into())],
            Simple::Link => vec![Key::Attr("href".into())],
            Simple::Checked => vec![Key::Tag("input".into()), Key::Tag("option".into())],
            Simple::Disabled => FORM.iter().map(|&t| Key::Tag(t.into())).collect(),
            Simple::PlaceholderShown => vec![Key::Attr("placeholder".into())],
            Simple::Root => vec![Key::Tag("html".into())],
            Simple::Is(l) if !l.is_empty() => {
                let mut all: Vec<Key> = Vec::new();
                for k in l.iter().flat_map(|s| s.keys(crowd)) {
                    if !all.contains(&k) {
                        all.push(k);
                    }
                }
                all
            }
            Simple::Never => vec![],
            _ => vec![Key::Any],
        });
        // Wygrywa warunek, którego najsłabsza alternatywa jest najmocniejsza.
        let mut best: Vec<(u8, Vec<Key>)> = options.map(|ks| (ks.iter().map(rank).max().unwrap_or(0), ks)).collect();
        let top = best.iter().map(|b| b.0).min();
        best.retain(|b| Some(b.0) == top);
        if best.len() > 1 {
            best.sort_by_cached_key(|(_, ks)| (ks.iter().map(crowd).sum::<usize>(), ks.len()));
        }
        best.into_iter().next().map_or(vec![Key::Any], |b| b.1)
    }
}

/// Stan interakcji, od którego zależą selektory.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct State {
    pub hover: Option<NodeId>,
    pub active: Option<NodeId>,
    pub focus: Option<NodeId>,
    /// Czy pokazać obrys fokusu: po przejściu klawiaturą i w polach tekstowych.
    pub focus_visible: bool,
    /// Element, na którym wywołano `querySelector`.
    pub scope: Option<NodeId>,
    /// Element, na który wskazuje część adresu po `#`.
    pub target: Option<NodeId>,
    /// The element that fills the screen.
    pub full: Option<NodeId>,
    /// The name whose `::highlight()` is asked for, as [`highlight`] writes it.
    pub highlight: u64,
}

/// The name of a highlight as a number that fits in [`State`].
pub fn highlight(name: &str) -> u64 {
    let mut h = DefaultHasher::new();
    name.hash(&mut h);
    h.finish()
}

/// What selectors with a state look at, as bits. A mouse that moves cannot turn a rule with `:focus`.
pub mod stir {
    pub const HOVER: u8 = 1;
    pub const ACTIVE: u8 = 2;
    pub const FOCUS: u8 = 4;
    /// What a form control holds.
    pub const VALUE: u8 = 8;
    pub const TARGET: u8 = 16;
    pub const FULL: u8 = 32;
    pub const ALL: [u8; 6] = [HOVER, ACTIVE, FOCUS, VALUE, TARGET, FULL];
}

/// Nazwa, od której zależy selektor.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Mention<'a> {
    Id(&'a str),
    Class(&'a str),
    Attr(&'a str),
    Tag(&'a str),
    /// Położenie wśród rodzeństwa.
    Place,
    /// Brak dzieci.
    Empty,
}

/// Gdzie szukać elementów, które może zmienić stan innego elementu.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Reach {
    /// Tylko ten sam element.
    Own,
    Descendants,
    /// Rodzeństwo i jego potomkowie.
    Siblings,
    Document,
    /// Nazwa z wnętrza `:has()`. Zasięg zależy od tego, czy zmienił się jego wynik.
    Anchor,
}

const ID: u32 = 1 << 20;
const CLASS: u32 = 1 << 10;

/// Wartości tych atrybutów HTML porównuje bez względu na wielkość liter.
const CASELESS_ATTRS: &[&str] = &["type", "rel", "lang", "dir", "align", "valign", "media", "method", "shape", "scope", "target"];

/// Lista selektorów. `parent` to selektory reguły nadrzędnej dla zagnieżdżonego CSS.
pub fn parse_list(src: &str, parent: Option<&Rc<[Selector]>>) -> Option<Vec<Selector>> {
    split(src).into_iter().map(|s| parse_one(s, parent)).collect()
}

/// Argument pseudoklasy. `&` ma tu zwykłe znaczenie, ale jego brak nie dodaje elementu nadrzędnego.
fn parse_inner(src: &str, parent: Option<&Rc<[Selector]>>) -> Option<Vec<Selector>> {
    within(|| split(src).into_iter().map(|s| parse_argument(s, parent)).collect())
}

fn parse_argument(src: &str, parent: Option<&Rc<[Selector]>>) -> Option<Selector> {
    parse_relative(src.trim(), parent).filter(|s| s.0.is_none()).map(|s| s.1)
}

/// Jak `parse_inner`, ale pomija błędne pozycje (`:is()` i `:where()`).
fn parse_forgiving(src: &str, parent: Option<&Rc<[Selector]>>) -> Rc<[Selector]> {
    let read = |s| within(|| parse_argument(s, parent));
    split(src).into_iter().filter_map(read).filter(|s| s.pseudo.is_none()).collect()
}

fn split(src: &str) -> Vec<&str> {
    let mut l = Lexer::new(src);
    let (mut parts, mut start) = (Vec::new(), 0);
    loop {
        let at = l.pos;
        match l.next() {
            Some(Token::Open(_) | Token::Function(_)) => { l.skip_block(); }
            Some(Token::Comma) => {
                parts.push(&src[start..at]);
                start = l.pos;
            }
            Some(_) => {}
            None => {
                parts.push(&src[start..]);
                return parts;
            }
        }
    }
}

fn parse_one(src: &str, parent: Option<&Rc<[Selector]>>) -> Option<Selector> {
    let (lead, sel, nested) = parse_relative(src.trim(), parent)?;
    let Some(parent) = parent else { return lead.is_none().then_some(sel) };
    if nested && lead.is_none() {
        return Some(sel);
    }
    // Zagnieżdżona reguła bez `&` dotyczy potomków elementu nadrzędnego.
    let is = Simple::Is(parent.clone());
    let specificity = sel.specificity + specificity(&is);
    let mut parts = sel.parts.into_vec();
    parts.last_mut()?.comb = lead.unwrap_or(Comb::Descendant);
    parts.push(Part { simples: [is].into(), comb: Comb::Descendant });
    Some(Selector::new(parts.into(), specificity, sel.pseudo))
}

fn combinator(t: &Token) -> Option<Comb> {
    Some(match t {
        Token::Delim('>') => Comb::Child,
        Token::Delim('+') => Comb::Next,
        Token::Delim('~') => Comb::Later,
        _ => return None,
    })
}

/// Pseudoelementy, które rozumiemy tylko jako poprawny selektor.
const PSEUDO_ELEMENTS: &[&str] = &[
    "spelling-error", "grammar-error", "search-text", "cue", "cue-region", "checkmark", "picker", "picker-icon", "column",
    "scroll-marker", "scroll-marker-group", "scroll-button", "interest-hint", "view-transition", "view-transition-group", "view-transition-image-pair", "view-transition-old", "view-transition-new",
];

/// Zwraca wiodący kombinator, selektor i informację, czy użyto `&`.
fn parse_relative(src: &str, parent: Option<&Rc<[Selector]>>) -> Option<(Option<Comb>, Selector, bool)> {
    let mut l = Lexer::new(src);
    let mut parts: Vec<(Vec<Simple>, Comb)> = vec![(Vec::new(), Comb::Descendant)];
    let (mut lead, mut pending, mut nested, mut pseudo) = (None, None, false, None);
    while let (from, Some(t)) = (l.pos, l.next()) {
        if t == Token::Ws {
            pending = pending.or(Some(Comb::Descendant));
            continue;
        }
        if let Some(c) = combinator(&t) {
            if !matches!(pending, None | Some(Comb::Descendant)) {
                return None;
            }
            pending = Some(c);
            continue;
        }
        if let Some(c) = pending.take() {
            if !parts.last()?.0.is_empty() {
                if pseudo.is_some() {
                    return None;
                }
                parts.push((Vec::new(), c));
            } else if c != Comb::Descendant {
                lead = Some(c);
            }
        }
        // Za pseudoelementem mogą stać już tylko pseudoklasy.
        if pseudo.is_some() && t != Token::Colon {
            return None;
        }
        let simples = &mut parts.last_mut()?.0;
        match t {
            Token::Ident(n) if simples.is_empty() => simples.push(Simple::Tag(n.into())),
            Token::Delim('*') => simples.push(Simple::Is(Rc::new([]))),
            Token::Delim('|') => {}
            Token::Delim('&') => {
                nested = true;
                simples.push(parent.map_or(Simple::Root, |p| Simple::Is(p.clone())));
            }
            // The name as written, after any comment: `#1a` is a hash but not an id, `#\#` is one.
            Token::Hash(n) if Lexer::is_ident(l.src[from..l.pos].rsplit("*/").next()?.get(1..)?) => simples.push(Simple::Id(n.into())),
            Token::Delim('.') => match l.next()? {
                Token::Ident(n) => simples.push(Simple::Class(n.into())),
                _ => return None,
            },
            Token::Open(b'[') => {
                simples.push(attribute(l.skip_block())?);
            }
            Token::Colon => {
                let mut t = l.next()?;
                let double = t == Token::Colon;
                if double {
                    t = l.next()?;
                }
                let (name, args) = match t {
                    Token::Ident(n) => (n, None),
                    Token::Function(n) => (n, Some(l.skip_block())),
                    _ => return None,
                };
                let name = name.to_ascii_lowercase();
                if double && matches!(name.as_str(), "slotted" | "part") {
                    let args = args?;
                    if simples.is_empty() {
                        simples.push(Simple::Is(Rc::new([])));
                    }
                    parts.push(if name == "part" {
                        (vec![Simple::Part(args.split_ascii_whitespace().map(Into::into).collect())], Comb::Host)
                    } else {
                        (vec![Simple::Is(parse_inner(args, parent)?.into())], Comb::Slot)
                    });
                } else if double || matches!(name.as_str(), "before" | "after" | "first-line" | "first-letter") {
                    // Po `::before` i `::after` może stać tylko znacznik.
                    if matches!(pseudo, Some(Pseudo::Before | Pseudo::After)) && name != "marker" {
                        return None;
                    }
                    pseudo = Some(match name.as_str() {
                        "before" => Pseudo::Before,
                        "after" => Pseudo::After,
                        "marker" => match pseudo {
                            Some(Pseudo::Before) => Pseudo::BeforeMarker,
                            Some(Pseudo::After) => Pseudo::AfterMarker,
                            _ => Pseudo::Marker,
                        },
                        "placeholder" | "-webkit-input-placeholder" => Pseudo::Placeholder,
                        "file-selector-button" | "-webkit-file-upload-button" => Pseudo::FileButton,
                        "-webkit-slider-runnable-track" => Pseudo::SliderTrack,
                        "-webkit-slider-thumb" => Pseudo::SliderThumb,
                        "first-letter" => Pseudo::FirstLetter,
                        "first-line" => Pseudo::FirstLine,
                        "backdrop" => Pseudo::Backdrop,
                        "details-content" => Pseudo::DetailsContent,
                        "selection" => Pseudo::Selection,
                        "target-text" => Pseudo::TargetText,
                        "highlight" => {
                            simples.push(Simple::Highlight(highlight(args?.trim())));
                            Pseudo::Highlight
                        }
                        // Nieznana nazwa unieważnia selektor, chyba że zaczyna się od `-webkit-`, jak w Chrome.
                        n if n.starts_with("-webkit-") || PSEUDO_ELEMENTS.contains(&n) => Pseudo::Other,
                        _ => return None,
                    });
                } else {
                    nested |= args.is_some_and(|a| a.contains('&'));
                    simples.push(pseudo_class(&name, args, parent)?);
                }
            }
            _ => return None,
        }
    }
    if matches!(pending, Some(c) if c != Comb::Descendant) || parts.iter().any(|p| p.0.is_empty()) && pseudo.is_none() {
        return None;
    }
    for (simples, _) in &mut parts {
        // Gospodarz nie ma dla swojego cienia nazwy ani klas: `:host.a` nie pasuje, trzeba napisać `:host(.a)`.
        let named = |s: &Simple| matches!(s, Simple::Tag(_) | Simple::Id(_) | Simple::Class(_) | Simple::Attr { .. });
        if simples.iter().any(|s| matches!(s, Simple::Host { .. })) && simples.iter().any(named) {
            simples.push(Simple::Never);
        }
    }
    // Relację zapisujemy przy prawym członie, więc po odwróceniu wskazuje ona na następny człon listy.
    let parts: Box<[Part]> = parts.into_iter().rev().map(|(s, comb)| Part { simples: s.into(), comb }).collect();
    let specificity = parts.iter().flat_map(|p| &p.simples).map(specificity).sum::<u32>()
        + parts.iter().filter(|p| matches!(p.comb, Comb::Slot | Comb::Host)).count() as u32
        + pseudo.is_some() as u32;
    Some((lead, Selector::new(parts, specificity, pseudo), nested))
}

fn attribute(src: &str) -> Option<Simple> {
    let mut l = Lexer::new(src);
    l.skip_ws();
    let mut t = l.next()?;
    // Przestrzeń nazw przed kreską pomijamy: atrybuty HTML jej nie mają.
    let mut rest = l.clone();
    if t == Token::Delim('|') {
        t = l.next()?;
    } else if rest.next() == Some(Token::Delim('|')) && matches!(rest.next(), Some(Token::Ident(_))) {
        l.next();
        t = l.next()?;
    }
    let Token::Ident(name) = t else { return None };
    l.skip_ws();
    let name: Box<str> = name.to_ascii_lowercase().into();
    let op = match l.next() {
        None => return Some(Simple::Attr { name, op: AttrOp::Exists, value: "".into(), ignore_case: false }),
        Some(Token::Delim('=')) => AttrOp::Equals,
        Some(Token::Delim(c)) => {
            (l.next()? == Token::Delim('=')).then_some(())?;
            match c {
                '~' => AttrOp::Word,
                '|' => AttrOp::Dash,
                '^' => AttrOp::Prefix,
                '$' => AttrOp::Suffix,
                '*' => AttrOp::Contains,
                _ => return None,
            }
        }
        _ => return None,
    };
    l.skip_ws();
    let (Token::Ident(value) | Token::Str(value)) = l.next()? else { return None };
    l.skip_ws();
    let flag = match l.next() {
        None => None,
        Some(Token::Ident(f)) if f.eq_ignore_ascii_case("i") || f.eq_ignore_ascii_case("s") => Some(f.eq_ignore_ascii_case("i")),
        _ => return None,
    };
    let ignore_case = flag.unwrap_or(CASELESS_ATTRS.contains(&&*name));
    Some(Simple::Attr { name, op, value: value.into(), ignore_case })
}

pub(crate) fn nth(args: &str) -> Option<(i32, i32)> {
    let mut s = args.trim().to_ascii_lowercase();
    // Odstęp może stać tylko przy znaku po `n`: `2n + 1`.
    if let Some((a, b)) = s.split_once('n') {
        let b = b.trim();
        let rest = b.strip_prefix(['+', '-']).map_or(b.into(), |r| format!("{}{}", &b[..1], r.trim_start()));
        s = format!("{a}n{rest}");
    }
    match s.as_str() {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    let num = |s: &str| {
        let s = s.strip_prefix('+').unwrap_or(s);
        // Za duże liczby zostają na końcu zakresu.
        s.parse::<i32>().ok().or_else(|| s.strip_prefix('-').unwrap_or(s).bytes().all(|b| b.is_ascii_digit()).then_some(if s.starts_with('-') { i32::MIN } else { i32::MAX })).filter(|_| s.bytes().any(|b| b.is_ascii_digit()))
    };
    let Some((a, b)) = s.split_once('n') else { return Some((0, num(&s)?)) };
    let a = match a {
        "" | "+" => 1,
        "-" => -1,
        a => num(a)?,
    };
    Some((a, if b.is_empty() { 0 } else { num(b)? }))
}

fn pseudo_class(name: &str, args: Option<&str>, parent: Option<&Rc<[Selector]>>) -> Option<Simple> {
    let index = |a, b, last, of_type| Some(Simple::Nth { a, b, last, of_type, of: None });
    let Some(args) = args else {
        return match name {
            "root" => Some(Simple::Root),
            "scope" => Some(Simple::Scope),
            "host" => Some(Simple::Host { list: Rc::new([]), context: false }),
            "empty" => Some(Simple::Empty),
            "first-child" => index(0, 1, false, false),
            "last-child" => index(0, 1, true, false),
            "first-of-type" => index(0, 1, false, true),
            "last-of-type" => index(0, 1, true, true),
            "only-child" => Some(Simple::Is(Rc::new([both_ends(false)]))),
            "only-of-type" => Some(Simple::Is(Rc::new([both_ends(true)]))),
            "link" | "any-link" | "-webkit-any-link" => Some(Simple::Link),
            "hover" => Some(Simple::Hover),
            "active" => Some(Simple::Active),
            "focus" => Some(Simple::Focus),
            "target" => Some(Simple::Target),
            "fullscreen" | "-webkit-full-screen" => Some(Simple::Full),
            "-rf-around-fullscreen" => Some(Simple::AroundFull),
            "focus-visible" | "-moz-focusring" => Some(Simple::FocusVisible),
            "focus-within" => Some(Simple::FocusWithin),
            "checked" => Some(Simple::Checked),
            "disabled" => Some(Simple::Disabled),
            "enabled" => Some(Simple::Enabled),
            "placeholder-shown" => Some(Simple::PlaceholderShown),
            "has-slotted" => Some(Simple::HasSlotted),
            "defined" => Some(Simple::Is(Rc::new([]))),
            "valid" => Some(Simple::Valid(true)),
            "invalid" => Some(Simple::Valid(false)),
            "required" => like(":is(input,select,textarea)[required]"),
            "optional" => like(":is(input,select,textarea):not([required])"),
            "read-write" => like(WRITABLE),
            "read-only" => Some(Simple::Not(alias(WRITABLE)?)),
            "default" => like("input:is([type=checkbox],[type=radio])[checked],option[selected]"),
            "indeterminate" => like("progress:not([value])"),
            "open" => like(":is(details,dialog)[open]"),
            // Zakłada je nasz `showModal()` i `showPopover()`.
            "modal" => like("dialog[data-rf-modal]"),
            "popover-open" => like("[data-rf-popover-open]"),
            "heading" => like("h1,h2,h3,h4,h5,h6"),
            // Poprawne pseudoklasy stanów, w których strona nigdy u nas nie jest.
            "visited" | "user-invalid" | "user-valid" | "in-range" | "out-of-range" | "autofill" | "-webkit-autofill" | "picture-in-picture" | "paused" | "playing" => {
                Some(Simple::Never)
            }
            _ => None,
        };
    };
    Some(match name {
        "not" => Simple::Not(parse_inner(args, parent)?.into()),
        "is" | "-webkit-any" | "matches" => non_empty(parse_forgiving(args, parent)),
        // `:where()` ma zerową wagę: rozpoznajemy ją po wyzerowanych selektorach.
        "where" => non_empty(parse_forgiving(args, parent).iter().map(|s| Selector { specificity: 0, ..s.clone() }).collect()),
        "has" => Simple::Has(
            split(args)
                .into_iter()
                .map(|s| parse_relative(s.trim(), parent).map(|(c, s, _)| (c.unwrap_or(Comb::Descendant), s)))
                .collect::<Option<_>>()?,
        ),
        "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
            let of_type = name.ends_with("type");
            let mut l = Lexer::new(args);
            let split = loop {
                let at = l.pos;
                match l.next() {
                    Some(Token::Ident(w)) if w.eq_ignore_ascii_case("of") => break Some((&args[..at], &args[l.pos..])),
                    Some(_) => {}
                    None => break None,
                }
            };
            let (args, of) = match split.filter(|_| !of_type) {
                Some((args, list)) => (args, Some(parse_inner(list, parent)?.into())),
                None => (args, None),
            };
            let (a, b) = nth(args)?;
            Simple::Nth { a, b, last: name.contains("last"), of_type, of }
        }
        "lang" => {
            let one = |s: &str| {
                let mut l = Lexer::new(s);
                l.skip_ws();
                let (Token::Ident(range) | Token::Str(range)) = l.next()? else { return None };
                l.skip_ws();
                l.next().is_none().then(|| range.to_ascii_lowercase().into())
            };
            Simple::Lang(split(args).into_iter().map(one).collect::<Option<_>>()?)
        }
        "dir" => {
            let rtl = args.trim().eq_ignore_ascii_case("rtl");
            if rtl || args.trim().eq_ignore_ascii_case("ltr") { Simple::Dir(rtl) } else { Simple::Never }
        }
        "host" | "host-context" => Simple::Host { list: parse_inner(args, parent)?.into(), context: name != "host" },
        "state" => Simple::Never,
        "heading" => {
            let levels = args.split(',').map(|v| v.trim().parse::<u8>().ok()).collect::<Option<Vec<_>>>()?;
            like(&levels.iter().filter(|l| (1..=6).contains(*l)).map(|l| format!("h{l}")).collect::<Vec<_>>().join(",")).unwrap_or(Simple::Never)
        }
        _ => return None,
    })
}

/// Czy element ma pismo od prawej według atrybutów `dir` i, przy `auto`, treści.
pub(crate) fn rtl(doc: &Document, n: NodeId) -> bool {
    for m in std::iter::once(n).chain(doc.flat_ancestors(n)) {
        let dir = doc.attr(m, "dir").map(str::to_ascii_lowercase);
        match dir.as_deref() {
            Some("rtl") => return true,
            Some("ltr") => return false,
            Some("auto") => return strong(doc, m, true).unwrap_or(false),
            _ if doc.is_html(m, "bdi") => return strong(doc, m, true).unwrap_or(false),
            _ => {}
        }
    }
    false
}

/// Kierunek pierwszej litery w elemencie. Pomija fragmenty, które mają własny kierunek.
fn strong(doc: &Document, n: NodeId, top: bool) -> Option<bool> {
    if let Some(t) = doc.text(n) {
        return t.chars().find(|&c| c.is_alphabetic() || matches!(c, '\u{200E}' | '\u{200F}' | '\u{61C}')).map(|c| {
            matches!(c, '\u{200F}' | '\u{590}'..='\u{8FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}' | '\u{10800}'..='\u{10FFF}' | '\u{1E800}'..='\u{1EFFF}')
        });
    }
    if !top && (doc.attr(n, "dir").is_some() || ["bdi", "script", "style", "textarea"].iter().any(|t| doc.is_html(n, t))) {
        return None;
    }
    doc.children(n).find_map(|c| strong(doc, c, false))
}

/// Pusta lista w `:is()` nie pasuje do niczego, a pusty `Is` oznacza u nas selektor uniwersalny.
fn non_empty(list: Rc<[Selector]>) -> Simple {
    if list.is_empty() { Simple::Never } else { Simple::Is(list) }
}

/// Pola, które użytkownik może zmieniać.
const WRITABLE: &str = "input:not([type=hidden],[type=checkbox],[type=radio],[type=range],[type=color],[type=file],[type=submit],[type=reset],[type=button],[type=image],[readonly],:disabled),\
textarea:not([readonly],:disabled),[contenteditable]:not([contenteditable=false])";

/// Pseudoklasa, którą można zapisać innymi selektorami. Liczy się jak jedna klasa.
fn alias(src: &str) -> Option<Rc<[Selector]>> {
    Some(parse_list(src, None)?.into_iter().map(|s| Selector { specificity: CLASS, ..s }).collect())
}

fn like(src: &str) -> Option<Simple> {
    alias(src).map(Simple::Is)
}

/// Czy język `tag` mieści się w zakresie z `:lang()`. Człony zakresu muszą wystąpić w tej samej kolejności,
/// a pomijać wolno tylko te, które nie są jednoliterowe (RFC 4647, filtrowanie rozszerzone).
fn in_range(tag: &str, range: &str) -> bool {
    let (mut tag, mut range) = (tag.split('-'), range.split('-'));
    let (Some(t), Some(r)) = (tag.next(), range.next()) else { return false };
    if r != "*" && r != t {
        return false;
    }
    range.filter(|r| *r != "*").all(|r| {
        for t in tag.by_ref() {
            if t == r {
                return true;
            }
            if t.len() == 1 {
                return false;
            }
        }
        false
    })
}

fn both_ends(of_type: bool) -> Selector {
    let end = |last| Simple::Nth { a: 0, b: 1, last, of_type, of: None };
    Selector::new([Part { simples: [end(false), end(true)].into(), comb: Comb::Descendant }].into(), CLASS, None)
}

fn specificity(s: &Simple) -> u32 {
    let max = |l: &[Selector]| l.iter().filter(|s| s.pseudo.is_none()).map(|s| s.specificity).max().unwrap_or(0);
    match s {
        Simple::Tag(_) => 1,
        Simple::Id(_) => ID,
        Simple::Not(l) | Simple::Is(l) => max(l),
        Simple::Has(l) => l.iter().map(|s| s.1.specificity).max().unwrap_or(0),
        Simple::Nth { of: Some(l), .. } => CLASS + max(l),
        Simple::Host { list, .. } => CLASS + max(list),
        Simple::Part(_) => 0,
        _ => CLASS,
    }
}

pub(crate) fn parent_element(doc: &Document, n: NodeId) -> Option<NodeId> {
    doc.parent(n).filter(|&p| doc.element_name(p).is_some())
}

pub(crate) fn prev_element(doc: &Document, n: NodeId) -> Option<NodeId> {
    std::iter::successors(doc.prev(n), |&p| doc.prev(p)).find(|&p| doc.element_name(p).is_some())
}

fn next_element(doc: &Document, n: NodeId) -> Option<NodeId> {
    std::iter::successors(doc.next(n), |&p| doc.next(p)).find(|&p| doc.element_name(p).is_some())
}

/// Czy `n` lub jego potomek to `target`.
fn contains(doc: &Document, n: NodeId, target: Option<NodeId>) -> bool {
    std::iter::successors(target, |&t| doc.flat_parent(t)).any(|t| t == n)
}

impl Selector {
    pub fn matches(&self, doc: &Document, n: NodeId, state: &State) -> bool {
        self.matches_from(0, doc, n, state, None)
    }

    /// Whether the selector looks at a single element.
    pub(crate) fn is_alone(&self) -> bool {
        let alone = |s: &Simple| match s {
            Simple::Not(l) | Simple::Is(l) => l.iter().all(Selector::is_alone),
            Simple::Nth { of, .. } => of.is_none(),
            _ => true,
        };
        self.parts.len() == 1 && self.parts[0].simples.iter().all(alone)
    }

    /// Whether the place of an element among its siblings can also decide about what is inside it, as in `:first-child b`.
    pub(crate) fn places_inside(&self) -> bool {
        let level = self.parts.iter().take_while(|p| matches!(p.comb, Comb::Next | Comb::Later)).count() + 1;
        let placed = |s: &Simple| matches!(s, Simple::Nth { .. } | Simple::Empty);
        let nested = |s: &Simple| matches!(s, Simple::Not(l) | Simple::Is(l) if l.iter().any(|s| s.parts.len() > 1 || s.parts[0].simples.iter().any(placed)));
        let (near, far) = self.parts.split_at(level.min(self.parts.len()));
        near.iter().any(|p| p.simples.iter().any(|s| matches!(s, Simple::Not(l) | Simple::Is(l) if l.iter().any(|s| s.parts.len() > 1))))
            || far.iter().any(|p| matches!(p.comb, Comb::Next | Comb::Later) || p.simples.iter().any(|s| placed(s) || nested(s)))
    }

    /// `anchor` to element z `:has()`, do którego musi się odnosić skrajny lewy człon.
    fn matches_from(&self, i: usize, doc: &Document, n: NodeId, state: &State, anchor: Option<(Comb, NodeId)>) -> bool {
        let part = &self.parts[i];
        // `:host:has()` zagląda do cienia, a nie do dzieci gospodarza.
        let inside = if self.hosts && part.simples.iter().any(|s| s.is_host(true)) { doc.shadow(n) } else { None };
        let seen_from = |s: &Simple| inside.filter(|_| matches!(s, Simple::Has(_))).unwrap_or(n);
        if !part.simples.iter().all(|s| s.matches(doc, seen_from(s), state)) {
            return false;
        }
        if i + 1 == self.parts.len() {
            return anchor.is_none_or(|(comb, a)| match comb {
                Comb::Child => doc.parent(n) == Some(a),
                Comb::Next => prev_element(doc, n) == Some(a),
                Comb::Later => std::iter::successors(prev_element(doc, n), |&p| prev_element(doc, p)).any(|p| p == a),
                _ => doc.ancestors(n).any(|p| p == a),
            });
        }
        let rest = |m| self.matches_from(i + 1, doc, m, state, anchor);
        // Gospodarz leży poza drzewem arkusza, więc zobaczy go tylko człon, który o niego pyta.
        let next = &self.parts[i + 1].simples;
        if self.hosts && matches!(part.comb, Comb::Child | Comb::Descendant) && next.iter().any(|s| s.is_host(false)) {
            let top = if part.comb == Comb::Child { doc.parent(n) } else { Some(doc.scope(n)) };
            if top.and_then(|t| doc.host(t)).is_some_and(rest) {
                return true;
            }
        }
        if self.hosts && next.iter().any(|s| s.is_host(true)) {
            return false;
        }
        match part.comb {
            Comb::Slot => doc.assigned_slot(n).is_some_and(rest),
            Comb::Host => doc.host(doc.scope(n)).is_some_and(rest),
            Comb::Child => parent_element(doc, n).is_some_and(rest),
            Comb::Next => prev_element(doc, n).is_some_and(rest),
            Comb::Descendant => std::iter::successors(parent_element(doc, n), |&p| parent_element(doc, p)).any(rest),
            Comb::Later => std::iter::successors(prev_element(doc, n), |&p| prev_element(doc, p)).any(rest),
        }
    }
}

impl Selector {
    /// Wylicza nazwy, od których zależy selektor, i jak daleko od elementu sięga zmiana każdej z nich.
    /// `Reach::Descendants` oznacza element z potomkami, bo style i tak się dziedziczą.
    pub fn mentions<'a>(&'a self, base: Reach, f: &mut dyn FnMut(Mention<'a>, Reach)) {
        for (i, part) in self.parts.iter().enumerate() {
            let before = &self.parts[..i];
            let reach = base.max(if before.iter().any(|p| matches!(p.comb, Comb::Slot | Comb::Host)) {
                Reach::Document
            } else if before.iter().any(|p| matches!(p.comb, Comb::Next | Comb::Later)) {
                Reach::Siblings
            } else {
                Reach::Descendants
            });
            for s in &part.simples {
                match s {
                    Simple::Id(n) => f(Mention::Id(n), reach),
                    Simple::Class(n) => f(Mention::Class(n), reach),
                    Simple::Tag(n) => f(Mention::Tag(n), reach),
                    Simple::Attr { name, .. } => f(Mention::Attr(name), reach),
                    Simple::Not(l) | Simple::Is(l) | Simple::Host { list: l, .. } => l.iter().for_each(|s| s.mentions(reach, f)),
                    Simple::Has(l) => {
                        // Any element may come between two neighbours, or fit a part that asks for no name, like `*` and `:not(.a)`.
                        let named = |p: &Part| p.simples.iter().any(|s| matches!(s, Simple::Id(_) | Simple::Class(_) | Simple::Tag(_) | Simple::Attr { .. }));
                        if l.iter().any(|(c, s)| *c == Comb::Next || s.parts.iter().any(|p| p.comb == Comb::Next || !named(p))) {
                            f(Mention::Place, Reach::Anchor);
                        }
                        l.iter().for_each(|s| s.1.mentions(Reach::Anchor, f));
                    }
                    Simple::Nth { of, .. } => {
                        f(Mention::Place, reach);
                        of.iter().flat_map(|l| l.iter()).for_each(|s| s.mentions(reach.max(Reach::Siblings), f));
                    }
                    Simple::Empty => f(Mention::Empty, reach),
                    Simple::Link => f(Mention::Attr("href"), reach),
                    Simple::Lang(_) => ["lang", "xml:lang"].iter().for_each(|a| f(Mention::Attr(a), reach)),
                    Simple::Dir(_) => f(Mention::Attr("dir"), reach),
                    Simple::Checked => ["checked", "selected", "type"].iter().for_each(|a| f(Mention::Attr(a), reach)),
                    Simple::Disabled | Simple::Enabled => f(Mention::Attr("disabled"), reach),
                    Simple::Valid(_) => ["required", "value", "type", "checked", "selected", "min", "max", "disabled", "readonly"].iter().for_each(|a| f(Mention::Attr(a), reach)),
                    Simple::PlaceholderShown => ["placeholder", "value", "type"].iter().for_each(|a| f(Mention::Attr(a), reach)),
                    Simple::Part(_) => f(Mention::Attr("part"), Reach::Document),
                    Simple::HasSlotted => f(Mention::Attr("slot"), Reach::Document),
                    _ => {}
                }
            }
        }
    }

    /// Czy wynik zależy od stanu, który zmienia użytkownik: wskazania, fokusu, zaznaczenia lub wpisanego tekstu.
    /// The kinds of state the selector depends on: bits from [`stir`].
    pub fn stirs(&self) -> u8 {
        self.parts.iter().flat_map(|p| &p.simples).fold(0, |a, s| a | s.stirs())
    }

    /// How far from `n` a change of its state of the kind `on` reaches. `None` when the selector surely doesn't see it.
    pub fn reach(&self, on: u8, doc: &Document, n: NodeId, state: &State) -> Option<Reach> {
        let mut out = None;
        for (i, part) in self.parts.iter().enumerate() {
            if part.simples.iter().all(|s| s.stirs() & on == 0) {
                continue;
            }
            let slotted = self.parts[..i].iter().any(|p| p.comb == Comb::Slot);
            let reach = if slotted || part.simples.iter().any(|s| s.is_remote(on)) {
                Reach::Document
            } else if !part.simples.iter().all(|s| s.stirs() & on != 0 || s.matches(doc, n, state)) {
                continue;
            } else if i == 0 {
                Reach::Own
            } else if self.parts[..i].iter().any(|p| matches!(p.comb, Comb::Next | Comb::Later)) {
                Reach::Siblings
            } else {
                Reach::Descendants
            };
            out = out.max(Some(reach));
        }
        out
    }
}

impl Simple {
    /// Czy warunek dotyczy gospodarza cienia: na pewno (`always`) albo w którejś z możliwości.
    pub(crate) fn is_host(&self, always: bool) -> bool {
        let host = |s: &Selector| s.parts.len() == 1 && s.parts[0].simples.iter().any(|s| s.is_host(always));
        match self {
            Simple::Host { .. } => true,
            Simple::Is(l) if always => !l.is_empty() && l.iter().all(host),
            Simple::Is(l) => l.iter().any(host),
            _ => false,
        }
    }

    /// How much work the condition is, roughly.
    fn cost(&self) -> u8 {
        match self {
            Simple::Tag(_) | Simple::Id(_) | Simple::Class(_) => 0,
            Simple::Attr { .. } => 2,
            Simple::Not(_) | Simple::Is(_) | Simple::Nth { .. } | Simple::Host { .. } | Simple::Lang(_) | Simple::Dir(_) => 3,
            Simple::Has(_) => 4,
            _ => 1,
        }
    }

    fn stirs(&self) -> u8 {
        match self {
            Simple::Hover => stir::HOVER,
            Simple::Active => stir::ACTIVE,
            Simple::Target => stir::TARGET,
            Simple::Full | Simple::AroundFull => stir::FULL,
            Simple::Focus | Simple::FocusVisible | Simple::FocusWithin => stir::FOCUS,
            Simple::Checked | Simple::PlaceholderShown | Simple::Valid(_) => stir::VALUE,
            Simple::Not(l) | Simple::Is(l) | Simple::Host { list: l, .. } => l.iter().fold(0, |a, s| a | s.stirs()),
            Simple::Has(l) => l.iter().fold(0, |a, s| a | s.1.stirs()),
            _ => 0,
        }
    }

    pub(crate) fn is_dynamic(&self) -> bool {
        self.stirs() != 0
    }

    /// Whether state of the kind `on` may belong to another element than the one the condition stands at.
    fn is_remote(&self, on: u8) -> bool {
        match self {
            Simple::Host { list, context: true } => list.iter().any(|s| s.stirs() & on != 0),
            Simple::Not(l) | Simple::Is(l) | Simple::Host { list: l, .. } => l.iter().any(|s| s.stirs() & on != 0 && (s.parts.len() > 1 || s.parts[0].simples.iter().any(|s| s.is_remote(on)))),
            Simple::Has(l) => l.iter().any(|s| s.1.stirs() & on != 0),
            _ => false,
        }
    }

    pub(crate) fn matches(&self, doc: &Document, n: NodeId, state: &State) -> bool {
        let is = |tags: &[&str]| tags.iter().any(|t| doc.is_html(n, t));
        match self {
            Simple::Tag(t) => doc.tag(n).is_some_and(|tag| tag == &**t || tag.eq_ignore_ascii_case(t)),
            Simple::Id(id) => doc.attr_named(n, Name::ID) == Some(id),
            Simple::Class(c) => doc.attr_named(n, Name::CLASS).is_some_and(|v| v.split_ascii_whitespace().any(|w| w == &**c)),
            Simple::Attr { name, op, value, ignore_case } => {
                doc.attr(n, name).is_some_and(|v| attr_matches(v, *op, value, *ignore_case))
            }
            Simple::Not(l) => !l.iter().any(|s| s.matches(doc, n, state)),
            // Pseudoelement nie jest elementem, więc `&` z reguły `::before` do niczego nie pasuje.
            Simple::Is(l) => l.is_empty() || l.iter().any(|s| s.pseudo.is_none() && s.matches(doc, n, state)),
            Simple::Has(l) => l.iter().any(|(comb, s)| {
                let ok = |m: NodeId| doc.element_name(m).is_some() && s.matches_from(0, doc, m, state, Some((*comb, n)));
                // Przy kilku członach szukany element może leżeć głębiej niż ten, do którego odnosi się łącznik.
                let deep = s.parts.len() > 1;
                let later = || std::iter::successors(next_element(doc, n), |&m| next_element(doc, m));
                match comb {
                    Comb::Child if !deep => doc.children(n).any(ok),
                    Comb::Next if !deep => next_element(doc, n).is_some_and(ok),
                    Comb::Later if !deep => later().any(ok),
                    Comb::Next | Comb::Later => later().any(|m| ok(m) || doc.descendants(m).any(ok)),
                    _ => doc.descendants(n).any(ok),
                }
            }),
            Simple::Nth { a, b, last, of_type, of } => {
                let counts = |m: NodeId| of.as_ref().is_none_or(|l| l.iter().any(|s| s.matches(doc, m, state)));
                if !counts(n) {
                    return false;
                }
                let step = if *last { next_element } else { prev_element };
                let name = doc.element_name(n);
                // Dla `:first-child` i podobnych nie ma po co liczyć całego rodzeństwa.
                let limit = if *a == 0 { (*b).max(0) as usize } else { usize::MAX };
                let count = std::iter::successors(step(doc, n), |&m| step(doc, m))
                    .filter(|&m| (!of_type || doc.element_name(m) == name && doc.ns(m) == doc.ns(n)) && counts(m))
                    .take(limit)
                    .count() as i32
                    + 1;
                let diff = count - b;
                if *a == 0 { diff == 0 } else { diff % a == 0 && diff / a >= 0 }
            }
            Simple::Root => doc.parent(n).is_some_and(|p| doc.data(p) == NodeData::Document),
            Simple::Scope => state.scope.map_or_else(|| doc.parent(n) == Some(NodeId::ROOT), |s| s == n),
            Simple::Empty => doc.children(n).all(|c| doc.element_name(c).is_none() && doc.text(c).is_none_or(str::is_empty)),
            Simple::Link => is(&["a", "area"]) && doc.attr(n, "href").is_some(),
            Simple::Hover => contains(doc, n, state.hover),
            Simple::Active => contains(doc, n, state.active),
            Simple::Focus => state.focus == Some(n),
            Simple::Target => state.target == Some(n),
            Simple::Full => state.full == Some(n),
            Simple::AroundFull => state.full != Some(n) && contains(doc, n, state.full),
            Simple::FocusVisible => state.focus_visible && state.focus == Some(n),
            Simple::FocusWithin => contains(doc, n, state.focus),
            Simple::Checked => is(&["input", "option"]) && doc.is_checked(n),
            Simple::Disabled => is(FORM) && doc.is_disabled(n),
            Simple::Enabled => is(FORM) && !doc.is_disabled(n),
            Simple::Valid(want) => doc.is_valid(n) == Some(*want),
            Simple::PlaceholderShown => doc.is_editable(n) && doc.attr(n, "placeholder").is_some() && doc.value(n).is_empty(),
            Simple::Host { list, context } => {
                let fits = |n: NodeId| list.is_empty() || doc.element_name(n).is_some() && list.iter().any(|s| s.matches(doc, n, state));
                fits(n) || *context && doc.flat_ancestors(n).any(fits)
            }
            Simple::Part(names) => {
                let own = doc.attr(n, "part").unwrap_or_default();
                !names.is_empty() && names.iter().all(|p| own.split_ascii_whitespace().any(|o| o == &**p))
            }
            Simple::HasSlotted => doc.is_filled(n),
            Simple::Lang(ranges) => {
                let lang = std::iter::once(n).chain(doc.flat_ancestors(n)).find_map(|m| doc.attr(m, "xml:lang").or_else(|| doc.attr(m, "lang")));
                let lang = lang.unwrap_or_default().to_ascii_lowercase();
                ranges.iter().any(|r| if r.is_empty() { lang.is_empty() } else { in_range(&lang, r) })
            }
            Simple::Dir(right) => rtl(doc, n) == *right,
            Simple::Never => false,
            Simple::Highlight(name) => state.highlight == *name,
        }
    }
}

const FORM: &[&str] = &["input", "button", "select", "textarea", "option", "optgroup", "fieldset"];

fn attr_matches(v: &str, op: AttrOp, want: &str, ignore_case: bool) -> bool {
    if ignore_case {
        return attr_matches(&v.to_ascii_lowercase(), op, &want.to_ascii_lowercase(), false);
    }
    let some = !want.is_empty();
    match op {
        AttrOp::Exists => true,
        AttrOp::Equals => v == want,
        AttrOp::Word => some && v.split_ascii_whitespace().any(|w| w == want),
        AttrOp::Dash => v.strip_prefix(want).is_some_and(|r| r.is_empty() || r.starts_with('-')),
        AttrOp::Prefix => some && v.starts_with(want),
        AttrOp::Suffix => some && v.ends_with(want),
        AttrOp::Contains => some && v.contains(want),
    }
}

/// Czy element jest z HTML. Reguły z atrybutów prezentacyjnych dotyczą tylko takich.
pub fn is_html(doc: &Document, n: NodeId) -> bool {
    doc.ns(n) == Some(Ns::Html)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers() {
        // The first ones are how StyleX raises the weight of its rules.
        for s in [r".a:not(#\#)", r"#\#", r"a /* # */#b", r".a:not(#\#):not(#\#)::before"] {
            assert!(parse_list(s, None).is_some(), "{s}");
        }
        assert!(parse_list("#1a", None).is_none());
    }
}
