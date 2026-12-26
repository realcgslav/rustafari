//! Kaskada: od pasujących reguł do gotowego stylu elementu.

use crate::{
    doubt::Doubt,
    anchor::Try,
    color::Color,
    counter::Counters,
    font,
    has::Anchors,
    lexer::{Lexer, Token},
    motion, picture,
    registered::{self, Fit, Syntax},
    selector::{self, Ancestors, Crowd, Key, Mention, Pseudo, Reach, Selector, State, Via, stir},
    sheet::{self, Kind, Rule, Sheet, Test},
    style::{self, BorderStyle, Clear, Contain, ContainerType, Content, Context, Continue, Display, FlexDirection, FlexWrap, Float, Layer, LineHeight, Overflow, Position, Step, Style, Vars},
    values::{FontUnits, Units},
};
use rf_dom::{Document, FastMap, Name, NodeId, Ns, Quirks};
use std::{
    cell::{Cell, OnceCell, RefCell},
    borrow::Cow,
    collections::HashSet,
    hash::{Hash, Hasher},
    rc::Rc,
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Entry {
    /// Miejsce arkusza w jego zasięgu.
    sheet: u32,
    rule: u32,
    selector: u32,
}

/// Reguły pogrupowane po najbardziej selektywnym członie. Element sprawdza tylko swoje grupy.
#[derive(Default)]
struct Index {
    id: FastMap<Box<str>, Vec<Entry>>,
    class: FastMap<Box<str>, Vec<Entry>>,
    attr: FastMap<Box<str>, Vec<Entry>>,
    tag: FastMap<Box<str>, Vec<Entry>>,
    any: Vec<Entry>,
}

impl Index {
    fn add(&mut self, keys: impl FnOnce(Crowd) -> Vec<Key>, entry: Entry) {
        let crowd = |k: &Key| {
            let list = match k {
                Key::Id(n) => self.id.get(n),
                Key::Class(n) => self.class.get(n),
                Key::Attr(n) => self.attr.get(n),
                Key::Tag(n) => self.tag.get(n),
                Key::Any => Some(&self.any),
            };
            list.map_or(0, Vec::len)
        };
        for key in keys(&crowd) {
            let (map, name) = match key {
                Key::Id(n) => (&mut self.id, n),
                Key::Class(n) => (&mut self.class, n),
                Key::Attr(n) => (&mut self.attr, n),
                Key::Tag(n) => (&mut self.tag, n),
                Key::Any => {
                    self.any.push(entry);
                    continue;
                }
            };
            map.entry(name).or_default().push(entry);
        }
    }

    /// Listy reguł, które mogą dotyczyć elementu.
    fn candidates<'a>(&'a self, doc: &'a Document, n: NodeId) -> impl Iterator<Item = &'a Vec<Entry>> {
        let tag = doc.tag(n).unwrap_or_default();
        let id = doc.attr_named(n, Name::ID).and_then(|v| self.id.get(v));
        let classes = doc.attr_named(n, Name::CLASS).unwrap_or_default().split_ascii_whitespace();
        id.into_iter()
            .chain(classes.filter_map(|c| self.class.get(c)))
            .chain(doc.attrs(n).filter_map(|a| self.attr.get(doc.names.str(a.0))))
            .chain(self.tag.get(tag).or_else(|| self.tag.get(&*tag.to_ascii_lowercase())))
            .chain([&self.any])
    }
}

/// Arkusze jednego drzewa: przeglądarki, dokumentu albo cienia. Takie same komponenty mają wspólny zasięg.
struct Scope {
    /// Numery arkuszy w kolejności kaskady.
    sheets: Vec<u32>,
    layer_rank: Vec<Vec<u32>>,
    /// Osobno dla elementów i dla każdego pseudoelementu, bo tych reguł jest niewiele.
    index: FastMap<(Via, Option<Pseudo>), Index>,
    /// Selectors that depend on each kind of state in [`stir::ALL`], by the elements whose state they see. GitHub has thousands.
    dynamic: [Index; stir::ALL.len()],
}

/// A selector that depends on state, with the scope it lies in, and an element it matches.
pub type StateHit = (usize, Entry, NodeId);

/// Zasięg arkuszy przeglądarki, który obejmuje każde drzewo.
const BROWSER: usize = 0;
const DOCUMENT: usize = 1;

/// Trafiona reguła: pochodzenie, warstwa, waga selektora i miejsce. Pola są w kolejności pierwszeństwa.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Hit {
    origin: Origin,
    layer: u32,
    specificity: u32,
    /// Miejsce arkusza w zasięgu, a na końcu jego numer.
    place: u32,
    rule: u32,
    sheet: u32,
}

/// Zwykła deklaracja z zewnątrz komponentu wygrywa z tą z jego cienia, a `!important` odwrotnie.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    Browser,
    Inside,
    Own,
    Outside,
}

/// Klucz współdzielenia: rodzic, trafione reguły, style zapisane w samym elemencie i bity rozmiaru kontenera.
/// Styl elementu z poprzedniego przeliczenia. Jest aktualny, dopóki rodzic ma ten sam styl, a zmiana nie dotknęła elementu.
pub struct Known {
    parent: Rc<Style>,
    style: Rc<Style>,
    /// Pseudoelementy bez reguł albo bez treści, czyli takie, których nie widać.
    without: u32,
    needs: Needs,
    /// The rules that fit the element. They hold until something about the element or the sheets changes, so a new colour
    /// of `<body>` doesn't match all selectors again. `None` when they depend on the parent's style as well.
    rules: Option<Rc<[Hit]>>,
    /// The style has to be computed again. When it comes out the same, the old object stays, and with it all that
    /// was made for it: the styles inside and the layout.
    stale: bool,
}

/// What a style depends on apart from the rules and the values it inherits.
#[derive(Clone, Copy, Default)]
struct Needs {
    /// The measurements of a font.
    font: bool,
    /// The parent's values that aren't inherited on their own: the style says `inherit`.
    parent: bool,
}

impl Known {
    pub fn expire(&mut self) {
        self.stale = true;
    }

    /// Whether the direction that the `dir` and the text of the element ask for is no longer the one in its style.
    pub fn turned(&self, doc: &Document, n: NodeId) -> bool {
        self.style.rtl != crate::selector::rtl(doc, n)
    }

    /// Whether the element is animated by any of these `@keyframes`.
    pub fn runs(&self, names: &[&str]) -> bool {
        self.style.rare.moves.as_ref().and_then(|m| m.animation_name.as_ref()).is_some_and(|l| l.iter().any(|n| n.as_deref().is_some_and(|n| names.contains(&n))))
    }
}

type ShareKey = (Same<Style>, Vec<u64>, String, [u32; 2]);
/// The style, what it depends on and the rules, for all elements with the same key.
type Shared = (Rc<Style>, Needs, Option<Rc<[Hit]>>);

/// Compared by the address. Keeps the object alive, so the address won't go to another one.
struct Same<T>(Rc<T>);

impl<T> PartialEq for Same<T> {
    fn eq(&self, o: &Same<T>) -> bool {
        Rc::ptr_eq(&self.0, &o.0)
    }
}

impl<T> Eq for Same<T> {}

impl<T> Hash for Same<T> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        h.write_usize(Rc::as_ptr(&self.0) as usize);
    }
}

/// Podaje wymiary kroju opisanego stylem. Dzięki niej ten crate nie musi znać fontów.
pub type Measure = Rc<dyn Fn(&Style) -> FontUnits>;

/// Element, którego rozmiar sprawdza `@container`. Rozmiar treści zna dopiero układ strony.
#[derive(Clone, PartialEq, Debug)]
pub struct Container {
    pub size: (f32, f32),
    pub style: Rc<Style>,
}

pub type Containers = FastMap<NodeId, Container>;

pub struct Cascade {
    /// Pierwszy arkusz to style domyślne przeglądarki.
    sheets: Vec<Rc<Sheet>>,
    scopes: Vec<Scope>,
    /// Zasięgi korzeni cienia, które mają własne arkusze.
    shadows: FastMap<NodeId, usize>,
    path: Path,
    /// Nazwy odmian znaków z `@font-feature-values`.
    named: Vec<font::Named>,
    /// Palettes from `@font-palette-values`.
    palettes: Vec<font::NamedPalette>,
    /// Style numeracji z arkuszy dokumentu.
    pub counters: Counters,
    pub viewport: (f32, f32),
    /// Mierzy krój, gdy styl używa jednostek w rodzaju `ch`. Bez niej liczą się typowe proporcje.
    pub measure: Option<Measure>,
    /// Kontenery z ostatniego układu strony. Zwykle żadnych nie ma.
    pub containers: Containers,
    /// Pomija natywny wygląd kontrolek. `getComputedStyle` podaje wartości z arkusza, a nie to, co widać.
    pub plain: bool,
    /// Zmienne z `@property`, których wartość się nie dziedziczy.
    unshared: FastMap<Box<str>, ()>,
    /// Składnie zmiennych z `@property`.
    syntax: FastMap<Rc<str>, Rc<Syntax>>,
    /// Trwający ruch strony. Bez niego każda właściwość ma od razu wartość końcową.
    pub motion: Option<motion::Handle>,
    /// Czy liczy się właśnie styl początkowy z `@starting-style`.
    starting: bool,
    /// Czy któryś arkusz ma takie reguły.
    has_starting: bool,
    /// Styl korzenia dokumentu, od którego zależą `rem` i `rch`.
    top: Rc<Style>,
    /// Style policzone dla tych samych reguł i tego samego rodzica. Zostają między przeliczeniami, więc element,
    /// którego nic nie dotknęło, dostaje ten sam obiekt.
    shared: FastMap<ShareKey, Shared>,
    /// Variables set by the same declarations of sheets under the same variables of the parent. Pages like to set
    /// dozens of them on every element. The addresses of the names stand for the declarations.
    layers: RefCell<FastMap<(Same<Layer>, Vec<usize>), Variables>>,
    /// Whether the last search for rules asked about the style of the parent.
    asked_parent: Cell<bool>,
    /// What the style being computed has asked for so far.
    needs: Cell<Needs>,
    /// Czy ostatni styl zależał od samego elementu, a nie tylko od reguł.
    private: Cell<bool>,
    /// Ile stylów może tu leżeć, zanim wyrzucimy te, których nikt już nie używa.
    keep: usize,
    root: Rc<Style>,
    /// Style elementów z poprzedniego przeliczenia. `None`, gdy nie wiadomo, co się od niego zmieniło.
    pub known: Option<FastMap<NodeId, Known>>,
    /// Nazwy użyte w selektorach, z zasięgiem ich zmiany. Powstaje przy pierwszej zmianie ze skryptu.
    names: Option<Names>,
}

/// Filters of ancestors on the current path in the tree. One step deeper costs one step.
#[derive(Default)]
struct Path {
    /// What every filter starts with.
    below: Ancestors,
    list: Vec<Rung>,
}

/// What the children of an element have in common.
struct Rung {
    node: NodeId,
    filter: Ancestors,
    /// Long lists of rules, by their address, without those that need other ancestors. Wikipedia has a hundred rules with no name
    /// of an element, like `.wikiflex > *`, and thousands of siblings that would all turn them down.
    fitting: Vec<(*const Entry, Rc<[Entry]>)>,
}

impl Path {
    fn of(&mut self, doc: &Document, n: NodeId) -> Ancestors {
        let Some(parent) = doc.parent(n).filter(|&p| doc.element_name(p).is_some()) else {
            self.list.clear();
            return self.below;
        };
        if let Some(i) = self.list.iter().rposition(|p| p.node == parent) {
            self.list.truncate(i + 1);
            return self.list[i].filter;
        }
        let filter = self.of(doc, parent).with(doc, parent);
        self.list.push(Rung { node: parent, filter, fitting: Vec::new() });
        filter
    }

    /// The rules of a list that may fit the children of the last step.
    fn fitting(&mut self, list: &[Entry], may: impl Fn(&Ancestors, &Entry) -> bool) -> Option<Rc<[Entry]>> {
        let step = self.list.last_mut().filter(|_| list.len() > 8)?;
        if let Some(f) = step.fitting.iter().find(|f| f.0 == list.as_ptr()) {
            return Some(f.1.clone());
        }
        let rules: Rc<[Entry]> = list.iter().filter(|e| may(&step.filter, e)).copied().collect();
        step.fitting.push((list.as_ptr(), rules.clone()));
        Some(rules)
    }
}

/// A name in a selector: an identifier, a class, an attribute, a tag or the place among siblings.
type Word = (u8, Box<str>);
/// The place decides about the element itself.
const PLACE: u8 = 4;
/// The place decides about everything inside the element.
const PLACE_INSIDE: u8 = 5;
/// The result of the `:has()` with this number.
const HAS: u8 = 6;

/// Zasięg zmiany klas, identyfikatorów, atrybutów i znaczników wymienionych w selektorach.
#[derive(Default)]
struct Names {
    all: FastMap<Word, Reach>,
    /// Selectors in which a name decides about other elements than the one that has it. The sheet is given by its number.
    beyond: FastMap<Word, Vec<Entry>>,
    /// Names that changed, with the elements inside which the change matters.
    changed: Vec<(NodeId, Word)>,
    /// The same changes, element by element.
    doubt: Doubt,
    /// Nazwy wymienione wewnątrz `:has()`.
    within: FastMap<(u8, Box<str>), ()>,
    /// Czy jakieś `:has()` zależy od samego układu drzewa.
    has_place: bool,
    /// Jak daleko od elementu sięga to, że przestał albo zaczął być pusty.
    empty: Option<Reach>,
    anchors: Anchors,
    /// Czy arkusze czytają atrybuty przez `attr()`.
    attr_values: bool,
}

/// Czy właściwość działa na `::first-line`.
fn on_line(name: &str) -> bool {
    let groups = ["--", "font", "color", "background", "line-height", "letter-spacing", "word-spacing", "text-decoration", "text-underline", "text-transform", "text-shadow", "text-emphasis", "text-box-edge", "vertical-align"];
    groups.iter().any(|g| name.get(..g.len()).is_some_and(|n| n.eq_ignore_ascii_case(g)))
}

#[derive(Clone, Copy)]
struct Matched<'a> {
    name: &'a str,
    value: &'a str,
    /// Ile deklaracji pochodzi ze słabszych warstw. Do nich cofa `revert-layer`.
    from: usize,
    /// Comes from a sheet, whose text stays in place as long as the cascade does.
    lasting: bool,
}

/// Jeden element razem z tym, co na niego działa. Ruch prosi o jego style w innych warunkach.
struct One<'a> {
    cascade: &'a mut Cascade,
    doc: &'a Document,
    n: NodeId,
    pseudo: Option<Pseudo>,
    parent: Rc<Style>,
    state: &'a State,
    matched: Rc<[Hit]>,
    hints: String,
    inline: &'a str,
    size: (f32, f32),
}

impl One<'_> {
    fn resolve(&self, extra: &str) -> Style {
        let mut style = self.cascade.resolve(&self.matched, &self.hints, self.inline, extra, &self.parent, self.size, Here { doc: self.doc, n: self.n }, self.pseudo == Some(Pseudo::FirstLine));
        if self.pseudo == Some(Pseudo::Placeholder) {
            // Podpowiedź pisze w tym samym kierunku co pole.
            (style.writing_mode, style.rtl) = (self.parent.writing_mode, self.parent.rtl);
            if style.rare.text_orientation != self.parent.rare.text_orientation {
                Rc::make_mut(&mut style.rare).text_orientation = self.parent.rare.text_orientation;
            }
        }
        style
    }
}

impl motion::Source for One<'_> {
    fn with(&mut self, css: &str) -> Style {
        self.resolve(css)
    }

    fn starting(&mut self) -> Option<Rc<Style>> {
        self.cascade.has_starting.then_some(())?;
        self.cascade.starting = true;
        let all: Rc<[Hit]> = self.cascade.matching(self.doc, self.n, self.pseudo, &self.parent, self.state).into();
        self.cascade.starting = false;
        (all.len() > self.matched.len()).then_some(())?;
        let plain = std::mem::replace(&mut self.matched, all);
        let style = self.resolve("");
        self.matched = plain;
        Some(Rc::new(style))
    }

    fn keyframes(&mut self, name: &str) -> Option<Rc<str>> {
        let c = &self.cascade;
        c.sheets.iter().rev().find_map(|s| s.definition(Kind::Keyframes, name, c.viewport)).map(Rc::from)
    }

    fn important(&mut self, name: &str) -> bool {
        let hits = |src: &str, ds: &[sheet::Decl]| {
            ds.iter().filter(|d| d.important).any(|d| {
                let own = d.name.of(src);
                own == name || !own.starts_with("--") && (own.eq_ignore_ascii_case("all") || style::targets(&own.to_ascii_lowercase(), &self.parent).contains(&name))
            })
        };
        let rule = |m: &Hit| {
            let sheet = &self.cascade.sheets[m.sheet as usize];
            hits(sheet.source(), sheet.decls(&sheet.rules[m.rule as usize]))
        };
        self.matched.iter().any(rule) || self.inline.contains('!') && hits(self.inline, &sheet::declarations(self.inline, 0))
    }

    fn syntax(&self, name: &str) -> Option<Rc<Syntax>> {
        self.cascade.syntax.get(name).cloned()
    }

    fn registered(&self) -> Vec<Rc<str>> {
        self.cascade.syntax.keys().cloned().collect()
    }
}

impl Cascade {
    pub fn new(author: Vec<Rc<Sheet>>, viewport: (f32, f32), quirks: Quirks) -> Self {
        thread_local! {
            static UA: Rc<Sheet> = Rc::new(Sheet::parse(include_str!("ua.css").to_owned()));
            static QUIRKS: Rc<Sheet> = Rc::new(Sheet::parse(include_str!("quirks.css").to_owned()));
        }
        let mut sheets = vec![UA.with(Rc::clone)];
        if quirks == Quirks::Full {
            sheets.push(QUIRKS.with(Rc::clone));
        }
        // Rejestracja zmiennych działa w całym dokumencie, a w cieniu specyfikacja ją pomija.
        let (mut unshared, mut initial, mut syntax) = (FastMap::default(), FastMap::default(), FastMap::default());
        for (name, p) in registered::all(&author, viewport) {
            let name = &*unescape(name);
            if p.inherits { unshared.remove(name) } else { unshared.insert(name.into(), ()) };
            syntax.insert(name.into(), p.syntax);
            match p.initial {
                Some(v) => initial.insert(name.into(), v),
                None => initial.remove(name),
            };
        }
        let mut c = Cascade {
            containers: Containers::default(),
            unshared,
            syntax,
            motion: None,
            starting: false,
            has_starting: false,
            sheets: Vec::new(),
            scopes: Vec::new(),
            shadows: FastMap::default(),
            path: Path::default(),
            named: Vec::new(),
            palettes: Vec::new(),
            counters: Counters::default(),
            viewport,
            measure: None,
            plain: false,
            top: Rc::default(),
            keep: 0,
            shared: FastMap::default(),
            layers: RefCell::default(),
            asked_parent: Cell::new(false),
            needs: Cell::default(),
            private: Cell::new(false),
            known: None,
            root: Rc::new(Style { vars: Layer::extend(&Vars::default(), initial.into_iter().map(|(n, v)| (n, Some(v)))), ..Style::default() }),
            names: None,
        };
        defined(&author, Kind::CounterStyle, viewport).into_iter().for_each(|(name, body)| c.counters.add(name, body));
        c.scope(sheets);
        c.scope(author);
        c
    }

    /// Dodaje arkusze, które działają tylko w cieniu o korzeniu `root`.
    /// The colour schemes from `<meta name=color-scheme>`, for elements which don't have their own. Comes before the first style.
    pub fn page_scheme(&mut self, schemes: &str) {
        let mut root = (*self.root).clone();
        root.dark = crate::style::prefers(schemes.split_ascii_whitespace()).unwrap_or_default();
        self.root = Rc::new(root);
    }

    pub fn add_shadow(&mut self, root: NodeId, sheets: Vec<Rc<Sheet>>) {
        let numbers: Option<Vec<u32>> = sheets.iter().map(|s| self.number(s)).collect();
        let known = numbers.and_then(|n| self.scopes[DOCUMENT + 1..].iter().position(|s| s.sheets == n));
        let scope = known.map_or_else(|| self.scope(sheets), |i| DOCUMENT + 1 + i);
        self.shadows.insert(root, scope);
    }

    /// Takes over from `old` everything that still holds with these sheets, and returns the elements whose rules changed.
    /// Scripts keep adding sheets and rules, one at a time, and the rest of the page has nothing to do with them.
    /// `None` means that more than rules changed, so every style has to be made again.
    pub fn succeed(&mut self, old: Cascade, doc: &Document, state: &State) -> Option<Vec<NodeId>> {
        let of = |c: &Cascade, root: NodeId| -> Vec<Rc<Sheet>> {
            let at = if root == NodeId::ROOT { Some(DOCUMENT) } else { c.shadows.get(&root).copied() };
            let all = at.map(|i| &c.scopes[i].sheets[..]).unwrap_or_default();
            // Only the last copy of a sheet has any rules.
            all.iter().enumerate().filter(|(i, n)| !all[i + 1..].contains(n)).map(|(_, n)| c.sheets[*n as usize].clone()).collect()
        };
        // `@property` in a shadow has no meaning.
        let special = |l: &[Rc<Sheet>], root| l.iter().flat_map(|s| s.marks()).filter(move |m| !matches!(m.0, Kind::Keyframes | Kind::FontFace) && (root == NodeId::ROOT || m.0 != Kind::Property)).map(|m| m.1).collect::<Vec<u64>>();
        let mut out = Vec::new();
        let roots: HashSet<NodeId> = [NodeId::ROOT].into_iter().chain(old.shadows.keys().copied()).chain(self.shadows.keys().copied()).collect();
        for root in roots.into_iter().filter(|&r| r == NodeId::ROOT || doc.host(r).is_some_and(|h| doc.is_connected(h))) {
            let (was, now) = (of(&old, root), of(self, root));
            let same = |a: &[Rc<Sheet>], b: &[Rc<Sheet>]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Rc::ptr_eq(a, b));
            if same(&was, &now) {
                continue;
            }
            // `@layer` can be ordered anew by a sheet that has no rules at all.
            if special(&was, root) != special(&now, root) || !same_order(&layer_names(&was), &layer_names(&now)) {
                return None;
            }
            let (gone, new) = difference(&was, &now);
            let named = |l: &[Rc<Sheet>]| l.iter().flat_map(|s| s.marks()).filter(|m| m.0 == Kind::Keyframes).map(|m| (m.1, m.2.to_owned())).collect::<HashSet<_>>();
            let (before, after) = (named(&was), named(&now));
            let names: Vec<&str> = before.symmetric_difference(&after).map(|m| &*m.1).collect();
            if !names.is_empty() {
                out.extend(old.known.iter().flatten().filter(|(_, k)| k.runs(&names)).map(|(&n, _)| n));
            }
            let changed: Vec<&Rule> = [(&was, gone), (&now, new)].into_iter().flat_map(|(l, r)| r.into_iter().map(|(s, i)| (&l[s], &l[s].rules[i]))).filter(|(s, r)| s.applies(r, self.viewport)).map(|(_, r)| r).collect();
            self.reached(doc, state, root, &changed, &mut out);
        }
        (self.root, self.top, self.containers, self.motion, self.measure) = (old.root, old.top, old.containers, old.motion, old.measure);
        (self.shared, self.keep, self.known) = (old.shared, old.keep, old.known);
        // They are numbers of rules in the old sheets.
        self.known.iter_mut().flat_map(|k| k.values_mut()).for_each(|k| k.rules = None);
        self.shared.values_mut().for_each(|s| s.2 = None);
        if let Some(names) = old.names {
            self.names();
            self.names.as_mut().unwrap().anchors.succeed(names.anchors);
        }
        Some(out)
    }

    /// Adds the elements that one of these rules of the tree `root` fits, whatever its pseudo-element and container conditions.
    fn reached(&self, doc: &Document, state: &State, root: NodeId, rules: &[&Rule], out: &mut Vec<NodeId>) {
        let mut index: FastMap<Via, Index> = FastMap::default();
        for (ri, rule) in rules.iter().enumerate() {
            for (i, sel) in rule.selectors.iter().enumerate() {
                index.entry(sel.via()).or_default().add(|c| sel.keys(c), Entry { sheet: 0, rule: ri as u32, selector: i as u32 });
            }
        }
        if index.is_empty() {
            return;
        }
        let mut path = Path::default();
        // The sheets of a component also see its host and what was put into it.
        let top = doc.host(root);
        for n in top.into_iter().chain(doc.all_descendants(top.unwrap_or(NodeId::ROOT))).filter(|&n| doc.element_name(n).is_some()) {
            let above = path.of(doc, n);
            let fits = |(&via, index): (&Via, &Index)| {
                tree_of(doc, n, via) == Some(root) && index.candidates(doc, n).flatten().any(|e| {
                    let s = &rules[e.rule as usize].selectors[e.selector as usize];
                    (via != Via::Own || above.may_match(s)) && s.matches(doc, n, state)
                })
            };
            if index.iter().any(fits) {
                out.push(n);
            }
        }
    }

    fn number(&self, sheet: &Rc<Sheet>) -> Option<u32> {
        self.sheets.iter().position(|s| Rc::ptr_eq(s, sheet)).map(|i| i as u32)
    }

    fn scope(&mut self, sheets: Vec<Rc<Sheet>>) -> usize {
        self.names = None;
        let mut scope = Scope { layer_rank: layer_ranks(&sheets), sheets: Vec::new(), index: FastMap::default(), dynamic: Default::default() };
        self.named.extend(defined(&sheets, Kind::Features, self.viewport).into_iter().flat_map(|(families, body)| font::feature_values(families, body)));
        self.palettes.extend(defined(&sheets, Kind::Palette, self.viewport).into_iter().filter_map(|(name, body)| font::palette_values(name, body)));
        for (si, sheet) in sheets.iter().enumerate() {
            // The last copy of a sheet overrides every rule of the earlier ones. Those only set the order of layers.
            let rules = if sheets[si + 1..].iter().any(|s| Rc::ptr_eq(s, sheet)) { &[] } else { &sheet.rules[..] };
            self.has_starting |= sheet.has_starting();
            for (ri, rule) in rules.iter().enumerate() {
                if !sheet.applies(rule, self.viewport) {
                    continue;
                }
                for (i, sel) in rule.selectors.iter().enumerate() {
                    let entry = Entry { sheet: si as u32, rule: ri as u32, selector: i as u32 };
                    scope.index.entry((sel.via(), sel.pseudo)).or_default().add(|c| sel.keys(c), entry);
                    for (index, on) in scope.dynamic.iter_mut().zip(stir::ALL).filter(|(_, on)| sel.stirs() & on != 0) {
                        index.add(|c| sel.dynamic_keys(on, c), entry);
                    }
                }
            }
            scope.sheets.push(self.number(sheet).unwrap_or(self.sheets.len() as u32));
            if scope.sheets.last() == Some(&(self.sheets.len() as u32)) {
                self.sheets.push(sheet.clone());
            }
        }
        self.scopes.push(scope);
        self.scopes.len() - 1
    }

    /// Zasięg, którego arkusze widzą element w podany sposób.
    fn scope_of(&self, doc: &Document, n: NodeId, via: Via) -> Option<usize> {
        let root = tree_of(doc, n, via)?;
        if root == NodeId::ROOT { Some(DOCUMENT) } else { self.shadows.get(&root).copied() }
    }

    /// Matches of the selectors that depend on state of the kind `on`, within reach of the elements `touched`. The difference between
    /// the matches before a change and after it says exactly which elements got other rules, so the rest of the page needs no attention.
    pub fn dynamic_hits(&self, on: u8, doc: &Document, touched: &[NodeId], state: &State) -> Vec<StateHit> {
        let mut out = Vec::new();
        for (at, scope) in self.scopes.iter().enumerate() {
            // Where each selector has been looked for with everything inside. Ancestors come one after another, so their insides repeat.
            let mut searched: Vec<(Entry, NodeId)> = Vec::new();
            let index = &scope.dynamic[on.trailing_zeros() as usize];
            for (&n, e) in touched.iter().flat_map(|n| index.candidates(doc, *n).flatten().map(move |e| (n, e))) {
                let sel = &self.sheets[scope.sheets[e.sheet as usize] as usize].rules[e.rule as usize].selectors[e.selector as usize];
                let Some(reach) = sel.reach(on, doc, n, state) else { continue };
                let root = match reach {
                    Reach::Own | Reach::Descendants => n,
                    Reach::Siblings => doc.parent(n).unwrap_or(n),
                    Reach::Document | Reach::Anchor => NodeId::ROOT,
                };
                let via = sel.via();
                let test = |n: NodeId| {
                    if doc.element_name(n).is_some() && (at == BROWSER || self.scope_of(doc, n, via) == Some(at)) && sel.matches(doc, n, state) {
                        out.push((at, *e, n));
                    }
                };
                if reach == Reach::Own {
                    [n].into_iter().for_each(test);
                } else if !std::iter::successors(Some(root), |&r| doc.parent(r).or_else(|| doc.host(r))).any(|r| searched.contains(&(*e, r))) {
                    searched.push((*e, root));
                    doc.all_descendants(root).for_each(test);
                }
            }
        }
        out.sort_unstable_by_key(|h| (h.0, h.1, h.2.index()));
        out.dedup();
        out
    }

    fn names(&mut self) -> &Names {
        self.names.get_or_insert_with(|| {
            let mut out = Names::default();
            for (si, sheet) in self.sheets.iter().enumerate() {
                out.attr_values |= sheet.source().contains("attr(");
                let all = sheet.rules.iter().enumerate().flat_map(|(ri, r)| r.selectors.iter().enumerate().map(move |(i, s)| (Entry { sheet: si as u32, rule: ri as u32, selector: i as u32 }, s)));
                for (entry, sel) in all {
                    for i in out.anchors.note(sel) {
                        out.beyond.insert((HAS, i.to_string().into()), vec![entry]);
                    }
                    let alone = sel.is_alone();
                    let place = if sel.places_inside() { PLACE_INSIDE } else { PLACE };
                    let mut beyond = |key: Word| {
                        let list = out.beyond.entry(key).or_default();
                        if list.last() != Some(&entry) {
                            list.push(entry);
                        }
                    };
                    sel.mentions(Reach::Descendants, &mut |m, reach| {
                        let key = match m {
                            Mention::Id(n) => (0, n.into()),
                            Mention::Class(n) => (1, n.into()),
                            Mention::Attr(n) => (2, n.to_ascii_lowercase().into()),
                            Mention::Tag(n) => (3, n.to_ascii_lowercase().into()),
                            Mention::Place | Mention::Empty => {
                                if reach != Reach::Anchor {
                                    beyond((place, "".into()));
                                }
                                out.has_place |= reach == Reach::Anchor;
                                if m == Mention::Empty && reach != Reach::Anchor {
                                    out.empty = out.empty.max(Some(reach));
                                }
                                return;
                            }
                        };
                        if reach == Reach::Anchor {
                            out.within.insert(key, ());
                            return;
                        }
                        if reach == Reach::Siblings {
                            beyond((place, "".into()));
                        }
                        if !alone {
                            beyond(key.clone());
                        }
                        let r = out.all.entry(key).or_insert(reach);
                        *r = (*r).max(reach);
                    });
                }
            }
            out
        })
    }

    /// The children of `n` changed, so the ones that remain may have a different place. For the document it means all elements.
    pub fn moved(&mut self, n: NodeId) {
        self.names();
        let names = self.names.as_mut().unwrap();
        names.changed.extend([(n, (PLACE, "".into())), (n, (PLACE_INSIDE, "".into()))]);
        names.doubt.children(n);
    }

    /// Elements that rules may fit differently after the changes noted so far, apart from the changed elements themselves.
    pub fn settle(&mut self, doc: &Document) -> Vec<NodeId> {
        let Some(names) = self.names.as_mut().filter(|n| !n.changed.is_empty()) else { return vec![] };
        let changed: HashSet<(NodeId, Word)> = std::mem::take(&mut names.changed).into_iter().collect();
        let doubt = std::mem::take(&mut names.doubt);
        let mut path = Path { below: doubt.filter(), list: Vec::new() };
        let names = &*names;
        let sel = |e: &Entry| &self.sheets[e.sheet as usize].rules[e.rule as usize].selectors[e.selector as usize];
        let mut out = Vec::new();
        let mut test = |only_children: bool| {
            let (roots, keys): (HashSet<NodeId>, HashSet<&Word>) = changed.iter().filter(|c| (c.1.0 == PLACE) == only_children).map(|c| (c.0, &c.1)).unzip();
            let mut index = Index::default();
            for e in keys.into_iter().filter_map(|k| names.beyond.get(k)).flatten() {
                index.add(|c| sel(e).keys(c), *e);
            }
            let mut fits = |n: &NodeId| {
                doc.element_name(*n).is_some() && {
                    let above = path.of(doc, *n);
                    index.candidates(doc, *n).flatten().any(|e| (sel(e).via() != Via::Own || above.may_match(sel(e))) && doubt.may_match(sel(e), doc, *n))
                }
            };
            if only_children {
                if roots.contains(&NodeId::ROOT) {
                    out.extend(doc.all_descendants(NodeId::ROOT).filter(&mut fits));
                } else {
                    out.extend(roots.iter().flat_map(|&n| doc.children(n)).filter(&mut fits));
                }
            } else {
                let tops = roots.iter().filter(|&&n| !doc.flat_ancestors(n).any(|p| roots.contains(&p)));
                out.extend(tops.flat_map(|&n| doc.all_descendants(n)).filter(&mut fits));
            }
        };
        test(true);
        test(false);
        out
    }

    /// Jak daleko od elementu sięga zmiana atrybutu z `old` na `new`. `None`, gdy żaden selektor jej nie widzi.
    /// Druga wartość mówi, czy zmiana dotyczy wnętrza jakiegoś `:has()`; wtedy rozstrzygnie [`Cascade::anchors`].
    /// [`Cascade::settle`] tells which elements inside `n`, or inside its parent for `Reach::Siblings`, it concerns.
    pub fn attr_reach(&mut self, doc: &Document, n: NodeId, name: &str, old: Option<&str>) -> (Option<Reach>, bool) {
        let new = doc.attr(n, name);
        self.names();
        let names = self.names.as_mut().unwrap();
        let mut out = (names.attr_values.then_some(Reach::Own), false);
        let mut see = |kind: u8, v: &str| {
            let key = (kind, Box::from(v));
            let reach = names.all.get(&key).copied();
            out = (out.0.max(reach), out.1 || names.within.contains_key(&key));
            if names.beyond.contains_key(&key) {
                names.doubt.name(n, kind, v);
                names.changed.push((if reach == Some(Reach::Siblings) { doc.parent(n).unwrap_or(n) } else { n }, key));
            }
        };
        see(2, name);
        match name {
            "id" => [old, new].into_iter().flatten().for_each(|v| see(0, v)),
            "class" => {
                let set = |v: Option<&str>| v.unwrap_or_default().split_ascii_whitespace().map(str::to_owned).collect::<std::collections::HashSet<_>>();
                set(old).symmetric_difference(&set(new)).for_each(|c| see(1, c));
            }
            _ => {}
        }
        out
    }

    /// Jak daleko od elementu sięga zmiana jego dzieci albo tekstu przez `:empty`.
    pub fn empty_reach(&mut self) -> Option<Reach> {
        self.names().empty
    }

    /// Czy dodanie albo usunięcie poddrzewa `n` może zmienić elementy poza jego rodzicem: na pewno i przez `:has()`.
    pub fn tree_reach(&mut self, doc: &Document, n: NodeId) -> (bool, bool) {
        let names = self.names();
        let mut out = (false, names.has_place);
        let far = names.all.values().any(|r| *r == Reach::Document);
        if !far && (names.within.is_empty() || names.has_place) {
            return out;
        }
        let mut see = |kind: u8, v: &str| {
            let key = (kind, Box::from(v));
            out = (out.0 || names.all.get(&key) == Some(&Reach::Document), out.1 || names.within.contains_key(&key));
        };
        for n in std::iter::once(n).chain(doc.descendants(n)) {
            doc.tag(n).into_iter().for_each(|t| see(3, t));
            for (k, v) in doc.attrs(n) {
                match k {
                    Name::ID => see(0, v),
                    Name::CLASS => v.split_ascii_whitespace().for_each(|c| see(1, c)),
                    k => see(2, doc.names.str(k)),
                }
            }
        }
        out
    }

    /// Elementy, dla których zmiana dzieci węzłów `up` odwróciła wynik jakiegoś `:has()`, i zasięg tej zmiany.
    /// Zbiór musi zawierać też przodków. Like with [`Cascade::attr_reach`], `settle` tells which elements it concerns.
    pub fn anchors(&mut self, doc: &Document, state: &State, up: &HashSet<NodeId>) -> Vec<(NodeId, Reach)> {
        self.names();
        let names = self.names.as_mut().unwrap();
        let mut out = Vec::new();
        for (n, reach, i) in names.anchors.changed(doc, state, up) {
            let root = if reach == Reach::Siblings { doc.parent(n).unwrap_or(n) } else { n };
            names.changed.push((root, (HAS, i.to_string().into())));
            out.push((root, reach));
        }
        out
    }

    /// Whether any selector has `:has()`.
    pub fn has_anchors(&mut self) -> bool {
        let n = self.names();
        n.has_place || !n.within.is_empty()
    }

    /// Czy trzeba zgłaszać zmiany, bo jakieś `:has()` ma zapamiętany wynik.
    pub fn watching(&self) -> bool {
        self.names.as_ref().is_some_and(|n| n.anchors.watching())
    }

    /// Zapomina wyniki `:has()` zależne od stanu, który właśnie się zmienił.
    pub fn touched(&mut self) {
        if let Some(n) = &mut self.names {
            n.anchors.touched();
        }
    }

    /// Zapomina węzły, których już nie ma.
    pub fn retain(&mut self, alive: impl Fn(&NodeId) -> bool) {
        if let Some(n) = &mut self.names {
            n.anchors.retain(alive);
        }
    }

    /// Zapomina policzone style. Zostają tylko te, których używa układ strony.
    pub fn forget(&mut self) {
        self.path.list.clear();
        if self.shared.len() > self.keep {
            // The table itself holds styles, too: as results and, in the keys, as parents. An entry can only serve again when
            // somebody else has both. Old results must not stay for the sake of one another, nor old parents for a result
            // that came out the same as before.
            let mut used: FastMap<*const Style, usize> = FastMap::default();
            for s in self.shared.iter().flat_map(|(k, v)| [&k.0.0, &v.0]) {
                *used.entry(Rc::as_ptr(s)).or_insert_with(|| Rc::strong_count(s)) -= 1;
            }
            used.retain(|_, others| *others > 0);
            self.shared.retain(|k, v| [&k.0.0, &v.0].iter().all(|s| used.contains_key(&Rc::as_ptr(s))));
            self.shared.shrink_to_fit();
            self.layers.take();
            self.keep = 2 * self.shared.len() + 64;
        }
    }

    /// Wymiary fontów się zmieniły, a zależą od nich jednostki w rodzaju `ch`.
    pub fn fonts_changed(&mut self) {
        // Potomkom wystarczy nowy styl rodzica, bo jest częścią ich klucza.
        self.shared.retain(|_, s| !s.1.font);
        self.known.iter_mut().for_each(|k| k.values_mut().filter(|k| k.needs.font).for_each(Known::expire));
    }

    /// Liczba różnych stylów trzymanych w pamięci.
    pub fn shared_styles(&self) -> usize {
        self.shared.len()
    }

    /// Reguły z ciałem sparsowanym na żądanie i wszystkie reguły.
    pub fn rule_stats(&self) -> (usize, usize) {
        let author = &self.sheets[1..];
        (author.iter().map(|s| s.parsed_bodies()).sum(), author.iter().map(|s| s.rules.len()).sum())
    }

    /// Trafione reguły w kolejności rosnącego pierwszeństwa zwykłych deklaracji.
    fn matching(&mut self, doc: &Document, n: NodeId, pseudo: Option<Pseudo>, parent: &Style, state: &State) -> Vec<Hit> {
        let filter = self.path.of(doc, n);
        let mut path = std::mem::take(&mut self.path);
        let mut out = Vec::new();
        let mut collect = |scope: usize, via: Via, origin: Origin| {
            let scope = &self.scopes[scope];
            let Some(index) = scope.index.get(&(via, pseudo)) else { return };
            let selector = |e: &Entry| &self.sheets[scope.sheets[e.sheet as usize] as usize].rules[e.rule as usize].selectors[e.selector as usize];
            let mut test = |e: &Entry, sifted: bool| {
                let sheet = scope.sheets[e.sheet as usize];
                let source = &self.sheets[sheet as usize];
                let rule = &source.rules[e.rule as usize];
                let sel = &rule.selectors[e.selector as usize];
                if (via != Via::Own || sifted || filter.may_match(sel)) && sel.matches(doc, n, state) && source.tests(rule.condition).all(|t| self.test(source, t, doc, n, pseudo, parent, state)) {
                    let layer = rule.layer.map_or(u32::MAX, |l| scope.layer_rank[e.sheet as usize][l as usize]);
                    out.push(Hit { origin, layer, specificity: sel.specificity, place: e.sheet, rule: e.rule, sheet });
                }
            };
            for list in index.candidates(doc, n) {
                match Some(&mut path).filter(|_| via == Via::Own).and_then(|p| p.fitting(list, |f, e| f.may_match(selector(e)))) {
                    Some(sifted) => sifted.iter().for_each(|e| test(e, true)),
                    None => list.iter().for_each(|e| test(e, false)),
                }
            }
        };
        collect(BROWSER, Via::Own, Origin::Browser);
        for (via, origin) in [(Via::Own, Origin::Own), (Via::Host, Origin::Inside), (Via::Slotted, Origin::Inside), (Via::Part, Origin::Outside)] {
            if let Some(scope) = self.scope_of(doc, n, via) {
                collect(scope, via, origin);
            }
        }
        self.path = path;
        out.sort_unstable();
        // Jedna reguła może trafić kilkoma selektorami. Liczy się najsilniejszy, czyli ostatni.
        let mut unique: Vec<Hit> = Vec::with_capacity(out.len());
        for m in out.into_iter().rev() {
            if !unique.iter().any(|u| (u.sheet, u.rule) == (m.sheet, m.rule)) {
                unique.push(m);
            }
        }
        unique.reverse();
        unique
    }

    /// Elementy od `n` w górę, a dla zwykłego elementu od jego rodzica, bo sam dla siebie nie jest kontenerem.
    fn containers_of<'a>(&'a self, doc: &'a Document, n: NodeId, pseudo: Option<Pseudo>) -> impl Iterator<Item = &'a Container> {
        let start = if pseudo.is_some() { Some(n) } else { doc.parent(n) };
        std::iter::successors(start.filter(|_| !self.containers.is_empty()), |&p| doc.parent(p)).filter_map(|p| self.containers.get(&p))
    }

    /// Rozmiar, od którego element liczy `cqw` i `cqh`.
    fn container_size(&self, doc: &Document, n: NodeId, pseudo: Option<Pseudo>) -> (f32, f32) {
        let both = |c: &&Container| c.style.rare.container_type == ContainerType::Size;
        let w = self.containers_of(doc, n, pseudo).next().map_or(self.viewport.0, |c| c.size.0);
        (w, self.containers_of(doc, n, pseudo).find(both).map_or(self.viewport.1, |c| c.size.1))
    }

    /// Warunki, których wynik zależy od elementu. Zapytania o media rozstrzyga już indeks.
    #[allow(clippy::too_many_arguments)]
    fn test(&self, sheet: &Sheet, test: &Test, doc: &Document, n: NodeId, pseudo: Option<Pseudo>, parent: &Style, state: &State) -> bool {
        match test {
            Test::Media(_) => true,
            Test::Starting => self.starting,
            Test::Scope(roots, limits) => {
                let hit = |l: &[Selector], m| l.iter().any(|s| s.matches(doc, m, state));
                // Granica bliższa niż korzeń wyłącza element z zasięgu.
                std::iter::successors(Some(n), |&m| doc.parent(m))
                    .filter(|&m| m != NodeId::ROOT)
                    .find_map(|m| if hit(roots, m) { Some(true) } else { limits.as_ref().filter(|l| hit(l, m)).map(|_| false) })
                    .unwrap_or(false)
            }
            Test::Container(query) => {
                let query = query.of(sheet.source()).trim();
                let (name, query) = match query.find(|c: char| c.is_whitespace() || c == '(') {
                    Some(i) if i > 0 && query.as_bytes()[i] != b'(' && !query[..i].eq_ignore_ascii_case("not") => (Some(&query[..i]), &query[i..]),
                    None => (Some(query), ""),
                    _ => (None, query),
                };
                let custom = |s: &str| -> bool {
                    let (name, want) = s.split_once(':').map_or((s, None), |(n, v)| (n, Some(v.trim())));
                    let value = parent.var(name.trim());
                    want.map_or(value.is_some(), |w| value.is_some_and(|v| v.trim() == w))
                };
                let styles = |s: &str| s.strip_prefix("style(").and_then(|s| s.strip_suffix(')')).map(|s| sheet::condition(s, &|s, _| Some(custom(s))) == Some(true) || custom(s));
                let lower = query.to_ascii_lowercase();
                let tall = lower.contains("height") || lower.contains("block-size") || lower.contains("aspect-ratio") || lower.contains("orientation");
                // Kontenerem dla `style()` jest każdy element, więc wystarczy rodzic.
                self.asked_parent.set(self.asked_parent.get() || lower.contains("style("));
                if name.is_none() && lower.contains("style(") {
                    return sheet::condition(query, &|s, _| styles(s)) == Some(true);
                }
                let fits = |c: &&Container| {
                    let r = &c.style.rare;
                    name.is_none_or(|n| r.container_name.as_deref().unwrap_or_default().iter().any(|m| **m == *n)) && (!tall || r.container_type == ContainerType::Size)
                };
                let Some(c) = self.containers_of(doc, n, pseudo).find(fits) else { return false };
                let (w, h) = c.size;
                let feature = |name: &str| match name {
                    "width" | "inline-size" => Some(w),
                    "height" | "block-size" => Some(h),
                    "aspect-ratio" => Some(w / h),
                    _ => None,
                };
                let units = Units { rem: self.top.font_size, viewport: self.viewport, ..Units::new(c.style.font_size) };
                sheet::condition(query, &|s, parens| {
                    let s = s.trim().to_ascii_lowercase();
                    let side = |v: &str| (v.trim() == "landscape") == (w > h);
                    s.strip_prefix("orientation:").map(side).or_else(|| sheet::size_feature(&s, units, &feature)).filter(|_| parens)
                }) == Some(true)
            }
        }
    }

    /// Styl elementu. Rodzic korzenia dokumentu to `None`.
    pub fn style(&mut self, doc: &Document, n: NodeId, parent: Option<&Rc<Style>>, state: &State) -> Rc<Style> {
        // The content of `<details>` inherits through its `::details-content`.
        let inner = parent.and_then(|p| self.pseudo(doc, doc.folder(n)?, Pseudo::DetailsContent, p, state));
        let style = self.compute(doc, n, None, inner.as_ref().or(parent), state).unwrap_or_else(|| self.root.clone());
        if parent.is_none() {
            self.top = style.clone();
        }
        style
    }

    /// Whether any rule is about this pseudo-element. Most pages don't use most of them.
    pub fn knows(&self, pseudo: Pseudo) -> bool {
        self.scopes.iter().any(|s| [Via::Own, Via::Host, Via::Slotted, Via::Part].iter().any(|&v| s.index.contains_key(&(v, Some(pseudo)))))
    }

    /// The style of `::before` and the like. `None` when no rule is about them.
    pub fn pseudo(&mut self, doc: &Document, n: NodeId, pseudo: Pseudo, own: &Rc<Style>, state: &State) -> Option<Rc<Style>> {
        if self.knows(pseudo) { self.compute(doc, n, Some(pseudo), Some(own), state) } else { None }
    }

    fn compute(&mut self, doc: &Document, n: NodeId, pseudo: Option<Pseudo>, parent: Option<&Rc<Style>>, state: &State) -> Option<Rc<Style>> {
        let parent = parent.unwrap_or(&self.root).clone();
        let still = |c: &Cascade, s: &Rc<Style>| c.motion.as_ref().is_none_or(|m| m.borrow_mut().rests(&(n, None), s));
        // An element without one highlight may have another.
        let bit = pseudo.filter(|p| *p != Pseudo::Highlight).map_or(0, |p| 1 << p as u8);
        // A parent with a new style often passes on the same values, and a flexible box always has a style of its own.
        if let Some(k) = self.known.as_mut().and_then(|k| k.get_mut(&n)).filter(|k| pseudo.is_none() && !k.stale && !Rc::ptr_eq(&k.parent, &parent) && !k.needs.parent && k.parent.passes_same(&parent)) {
            k.parent = parent.clone();
        }
        match self.known.as_ref().and_then(|k| k.get(&n)).filter(|k| !k.stale) {
            Some(k) if pseudo.is_none() && Rc::ptr_eq(&k.parent, &parent) && still(self, &k.style) => return Some(k.style.clone()),
            // Układ podaje tu styl dopasowany do rodzaju pudełka. Regułom wystarczą te same zmienne.
            Some(k) if k.without & bit != 0 && Rc::ptr_eq(&k.style.vars, &parent.vars) => return None,
            _ => {}
        }
        // Only the inherited values are different.
        let before = self.known.as_ref().and_then(|k| k.get(&n)).filter(|k| pseudo.is_none() && !k.stale).map(|k| (k.rules.clone(), k.without, k.style.vars.clone()));
        let kept = before.as_ref().and_then(|b| b.0.clone());
        self.asked_parent.set(false);
        let matched = kept.clone().unwrap_or_else(|| self.matching(doc, n, pseudo, &parent, state).into());
        let rules = kept.or_else(|| Some(matched.clone()).filter(|_| !self.asked_parent.get()));
        if pseudo.is_some() && matched.is_empty() {
            self.lacks(n, &parent, bit);
            return None;
        }
        // A page that sets something on `*, ::before, ::after` would otherwise get two more styles for every element, for nothing.
        let shows = |m: &Hit| {
            let sheet = &self.sheets[m.sheet as usize];
            sheet.shows(&sheet.rules[m.rule as usize])
        };
        let moving = |c: &Cascade| c.motion.as_ref().is_some_and(|m| m.borrow().knows(&(n, pseudo)));
        if self.known.is_some() && matches!(pseudo, Some(Pseudo::Before | Pseudo::After)) && !matched.iter().any(shows) && !moving(self) {
            self.lacks(n, &parent, bit);
            return None;
        }
        let (hints, inline) = match pseudo {
            None if selector::is_html(doc, n) => (hints(doc, n, self.viewport), doc.attr_named(n, Name::STYLE).unwrap_or_default()),
            None => (svg_hints(doc, n), doc.attr_named(n, Name::STYLE).unwrap_or_default()),
            Some(Pseudo::Marker | Pseudo::BeforeMarker | Pseudo::AfterMarker) => ("unicode-bidi:isolate;text-transform:none;font-variant-numeric:tabular-nums".into(), ""),
            Some(p @ (Pseudo::Selection | Pseudo::TargetText)) => {
                let Color { r, g, b, a } = p.back();
                (format!("background-color:#{r:02x}{g:02x}{b:02x}{a:02x}").into(), "")
            }
            Some(_) => (String::new(), ""),
        };
        let own = if hints.is_empty() && inline.is_empty() { String::new() } else { format!("{hints}\0{inline}") };
        let marks = matched.iter().map(|m| self.mark(m)).collect();
        let size = self.container_size(doc, n, pseudo);
        let key: ShareKey = (Same(parent.clone()), marks, own, [size.0.to_bits(), size.1.to_bits()]);
        let known = self.shared.get(&key).filter(|_| !self.plain).cloned();
        let last = self.known.as_ref().and_then(|k| k.get(&n)).filter(|_| pseudo.is_none()).map(|k| k.style.clone());
        let mut one = One { cascade: self, doc, n, pseudo, parent, state, matched, hints, inline, size };
        let (style, needs, rules) = known.map(|k| (k.0, k.1, k.2.filter(|_| rules.is_some()).or(rules.clone()))).unwrap_or_else(|| {
            one.cascade.needs.set(Needs::default());
            one.cascade.private.set(false);
            let style = one.resolve("");
            let style = last.filter(|l| **l == style).unwrap_or_else(|| Rc::new(style));
            let needs = one.cascade.needs.get();
            if !one.cascade.plain && !one.cascade.private.get() {
                one.cascade.shared.insert(key, (style.clone(), needs, rules.clone()));
            }
            (style, needs, rules.clone())
        });
        if pseudo.is_none() {
            let without = before.filter(|b| rules.is_some() && Rc::ptr_eq(&b.2, &style.vars)).map_or(0, |b| b.1);
            one.cascade.known.iter_mut().for_each(|k| drop(k.insert(n, Known { parent: one.parent.clone(), style: style.clone(), without, needs, rules: rules.clone(), stale: false })));
        } else if matches!(pseudo, Some(Pseudo::Before | Pseudo::After)) && style.rare.moves.is_none() && style.content.as_deref().is_none_or(|c| *c == [Content::None]) {
            one.cascade.lacks(n, &one.parent, bit);
        }
        let Some(motion) = one.cascade.motion.clone().filter(|_| !one.cascade.plain) else { return Some(style) };
        if style.rare.moves.is_none() && !motion.borrow().knows(&(n, pseudo)) {
            return Some(style);
        }
        let parent = one.parent.clone();
        let out = motion.borrow_mut().flow(doc, (n, pseudo), style, &parent, &mut one);
        Some(out)
    }

    /// What tells a rule apart from others in every set of sheets.
    fn mark(&self, m: &Hit) -> u64 {
        self.sheets[m.sheet as usize].rules[m.rule as usize].mark ^ m.origin as u64
    }

    /// Pseudoelement nie ma reguł albo treści, więc nie powstanie z niego pudełko.
    fn lacks(&mut self, n: NodeId, own: &Style, bit: u32) {
        if let Some(k) = self.known.as_mut().and_then(|k| k.get_mut(&n)).filter(|k| Rc::ptr_eq(&k.style.vars, &own.vars)) {
            k.without |= bit;
        }
    }

    /// `extra` to deklaracje ruchu. Wygrywają ze zwykłymi regułami, ale nie z `!important`.
    #[allow(clippy::too_many_arguments)]
    fn resolve<'a>(&'a self, matched: &[Hit], hints: &'a str, inline: &'a str, extra: &'a str, parent: &Style, container: (f32, f32), here: Here, line: bool) -> Style {
        let hint_decls = sheet::declarations(hints, 0);
        let inline_decls = sheet::declarations(inline, 0);
        let extra_decls = sheet::declarations(extra, 0);
        // Deklaracje od najsłabszej do najsilniejszej: zwykłe, a potem `!important` w odwrotnej kolejności źródeł.
        let mut decls: Vec<Matched> = Vec::new();
        // `layer` rozróżnia warstwy, a `from` to początek bieżącej warstwy na liście.
        let (mut layer, mut from) = (None, 0);
        let mut push = |src: &'a str, ds: &[sheet::Decl], important: bool, next: Option<(Origin, u32)>, lasting: bool| {
            if layer != Some((next, important)) {
                (layer, from) = (Some((next, important)), decls.len());
            }
            let new = ds.iter().filter(|d| d.important == important && (!line || on_line(d.name.of(src))));
            decls.extend(new.map(|d| Matched { name: d.name.of(src), value: d.value.of(src), from, lasting }));
            decls.len()
        };
        let rule = |m: &Hit| {
            let sheet = &self.sheets[m.sheet as usize];
            (sheet.source(), sheet.decls(&sheet.rules[m.rule as usize]), Some((m.origin, m.layer)))
        };
        let (browser, author) = matched.split_at(matched.partition_point(|m| m.origin == Origin::Browser));
        let mut own = 0;
        for (src, ds, layer) in browser.iter().map(rule) {
            own = push(src, ds, false, layer, true);
        }
        push(hints, &hint_decls, false, Some((Origin::Browser, 0)), false);
        for (src, ds, layer) in author.iter().map(rule) {
            push(src, ds, false, layer, true);
        }
        // Miejsca zapasowe wygrywają ze zwykłymi regułami, ale przegrywają z ruchem.
        let normal = push(inline, &inline_decls, false, None, false);
        push(extra, &extra_decls, false, Some((Origin::Outside, u32::MAX)), false);
        let mut important: Vec<_> = author.iter().collect();
        important.sort_by_key(|m| std::cmp::Reverse((m.origin, m.layer))); // Stabilne: w warstwie zostaje zwykła kolejność.
        for (src, ds, layer) in important.into_iter().map(rule) {
            push(src, ds, true, layer, true);
        }
        push(inline, &inline_decls, true, None, false);
        for (src, ds, layer) in browser.iter().map(rule) {
            push(src, ds, true, layer, true);
        }
        let mut s = self.apply_all(&decls, own, parent, container, here);
        if s.rare.try_fallbacks.is_some() && matches!(s.position, Position::Absolute | Position::Fixed) {
            let options = self.options(&s, &decls, normal, |d| self.apply_all(d, own, parent, container, here));
            Rc::make_mut(&mut s.rare).options = Some(options);
        }
        s
    }

    /// Style miejsc zapasowych. Deklaracje z `@position-try` wygrywają ze zwykłymi regułami.
    fn options(&self, s: &Style, decls: &[Matched], normal: usize, apply: impl Fn(&[Matched]) -> Style) -> Rc<[Rc<Style>]> {
        let one = |t: &Try| {
            let mut new = match t {
                Try::Rule(Some(name), _) => {
                    let body = self.sheets.iter().rev().find_map(|s| s.definition(Kind::PositionTry, name, self.viewport))?;
                    let extra = sheet::declarations(body, 0);
                    let mut all = decls.to_vec();
                    splice(&mut all, normal, extra.iter().filter(|d| !d.important).map(|d| Matched { name: d.name.of(body), value: d.value.of(body), from: normal, lasting: true }).collect());
                    apply(&all)
                }
                _ => s.clone(),
            };
            match t {
                Try::Area(a) => Rc::make_mut(&mut new.rare).position_area = Some(*a),
                Try::Rule(_, tactics) => tactics.iter().for_each(|&t| new.flip(t)),
            }
            Rc::make_mut(&mut new.rare).try_fallbacks = None;
            Some(Rc::new(new))
        };
        s.rare.try_fallbacks.iter().flat_map(|l| l.iter()).filter_map(one).collect()
    }

    /// The variables of an element: those that its children inherit, those that they don't, and whether some registered
    /// ones wait for `units`. Until then the element shares its set with others, whatever the size of their font or
    /// container. Those measured in the font of the element have no value then, because the font mustn't depend on them.
    fn variables(&self, decls: &[Matched], own: usize, parent: &Style, here: Here, units: Option<(Units, &Style)>) -> Variables {
        let mut out = (parent.vars.clone(), None, false);
        let set: Vec<&Matched> = decls.iter().filter(|d| d.name.starts_with("--") && d.name.len() > 2).collect();
        if set.is_empty() {
            return out;
        }
        // What `revert` goes back to depends on the other declarations too.
        let common = units.is_none() && set.iter().all(|d| d.lasting && !d.value.get(..6).is_some_and(|v| v.eq_ignore_ascii_case("revert")));
        let key = common.then(|| (Same(parent.vars.clone()), set.iter().map(|d| d.name.as_ptr() as usize).collect()));
        if let Some(known) = key.as_ref().and_then(|k| self.layers.borrow().get(k).cloned()) {
            return known;
        }
        let private = self.private.replace(false);
        let mut custom: FastMap<Cow<str>, &str> = FastMap::default();
        for d in set {
            let mut found = Some(d);
            while let Some(d) = found {
                let end = match d.value {
                    v if v.eq_ignore_ascii_case("revert-layer") => d.from,
                    v if v.eq_ignore_ascii_case("revert") => own.min(d.from),
                    _ => break,
                };
                found = decls[..end].iter().rev().find(|o| o.name == d.name);
            }
            match found {
                Some(f) => custom.insert(unescape(d.name), f.value),
                None => custom.remove(&unescape(d.name)),
            };
        }
        if !custom.is_empty() {
            let (mut shared, mut own) = (Vec::new(), Vec::new());
            let mut search = Search { here: Reader { cascade: self, here }, own: &custom, parent, units, late: false, path: Vec::new(), cyclic: Vec::new(), known: FastMap::default(), size: 0 };
            for name in custom.keys() {
                let value = search.resolve(name);
                let name = &**name;
                let initial = self.root.vars.get(name);
                if !self.unshared.contains_key(name) {
                    shared.push((name.into(), value));
                } else if value.as_ref() != initial {
                    own.push((name.into(), value));
                }
            }
            let unshared = (!own.is_empty()).then(|| Layer::new(own.into_iter().collect(), None));
            out = (Layer::extend(&parent.vars, shared.into_iter()), unshared, search.late);
        }
        if let Some(key) = key.filter(|_| !self.private.get()) {
            self.layers.borrow_mut().insert(key, out.clone());
        }
        self.private.set(self.private.get() || private);
        out
    }

    /// Pierwsze `own` deklaracji pochodzi z arkusza przeglądarki.
    fn apply_all(&self, decls: &[Matched], own: usize, parent: &Style, container: (f32, f32), here: Here) -> Style {
        let mut s = Style::inherit(parent);
        let late;
        (s.vars, s.own_vars, late) = self.variables(decls, own, parent, here, None);
        // `revert` cofa właściwość do arkusza przeglądarki, a `revert-layer` do słabszych warstw.
        // Taki stan liczymy tylko wtedy, gdy jest potrzebny.
        let mut bases: Vec<(usize, Style)> = Vec::new();
        // Ciemna strona bez podanego koloru ma jasny tekst.
        let top = std::ptr::eq(parent, &*self.root);
        s.top_element = top;
        // Własne tło lub ramka wyłączają natywny wygląd kontrolki, tak samo jak `appearance: none`, ale nie zmieniają jej rozmiaru.
        // Arkusz przeglądarki podaje osobno wartości dla obu wyglądów.
        // Dawne `menulist-button` coś znaczy tylko dla listy wyboru, którą arkusz przeglądarki oznacza jako `menulist`.
        let bare = look(decls).is_some_and(|v| v.eq_ignore_ascii_case("none") || v.eq_ignore_ascii_case("menulist-button") && look(&decls[..own]) == Some("menulist"));
        let styled = self.plain || bare || decls[own..].iter().any(|d| {
            let starts = |p: &str| d.name.get(..p.len()).is_some_and(|s| s.eq_ignore_ascii_case(p));
            starts("background") || starts("border") && !starts("border-spacing") && !starts("border-collapse")
        });
        // Skrót `font` zeruje `line-height` podane przed nim.
        let mut shorthand = 0;
        let steps: Vec<Option<Step>> = decls.iter().map(|d| (!d.name.starts_with("--")).then(|| Step::of(&unescape(d.name)))).collect();
        let wide = decls.iter().any(|d| d.name.eq_ignore_ascii_case("all"));
        let (origin, zoomed) = (parent, OnceCell::new());
        let mut parent = parent;
        for step in Step::ALL {
            let em = if step <= Step::Font { parent.font_size } else { s.font_size };
            let current = if step <= Step::Font { parent.color } else { s.color };
            let mut units = Units { rem: self.top.font_size, viewport: self.viewport, vertical: s.writing_mode.vertical(), container, current, dark: s.dark, zoom: s.rare.zoomed, ..Units::new(em) };
            if step == Step::Mode {
                units.dark = self.root.dark;
            }
            let bigger = s.rare.zoomed / self.top.rare.zoomed;
            units.rem *= bigger;
            let mut cx = Context { units, parent, step: Some(step) };
            // Skrót `font` podaje też wysokość wiersza, a ta liczy się od ostatecznej wielkości pisma.
            let again = Some(shorthand).filter(|&i| step == Step::Line && decls.get(i).is_some_and(|d| d.name.eq_ignore_ascii_case("font") && d.value.contains('/')));
            let mine = |i: usize| again == Some(i) || steps[i] == Some(step) || wide && decls[i].name.eq_ignore_ascii_case("all");
            for (i, d) in decls.iter().enumerate().filter(|(i, _)| mine(*i)) {
                let lower;
                let name = if d.name.bytes().any(|b| b.is_ascii_uppercase() || b == b'\\') {
                    lower = unescape(d.name).to_ascii_lowercase();
                    &lower
                } else {
                    d.name
                };
                let (only, name) = match (name.strip_prefix("-rf-native-"), name.strip_prefix("-rf-styled-")) {
                    (Some(n), _) if i < own => (Some(false), n),
                    (_, Some(n)) if i < own => (Some(true), n),
                    _ => (None, name),
                };
                if only.is_some_and(|o| o != styled) || step == Step::Line && i < shorthand {
                    continue;
                }
                let vars;
                let substituted = sheet::has_var(d.value);
                let value = if substituted {
                    vars = (s.vars.clone(), s.own_vars.clone());
                    substitute(d.value, &Reader { cascade: self, here }, &mut |n| style::var(&vars.0, vars.1.as_ref(), n).cloned(), 0).map(Cow::Owned)
                } else {
                    Some(Cow::Borrowed(d.value))
                };
                if let (Some(measure), None) = (&self.measure, cx.units.font)
                    && value.as_deref().is_some_and(FontUnits::needed)
                {
                    self.needs.set(Needs { font: true, ..self.needs.get() });
                    cx.units.font = Some(measure(if step <= Step::Font { parent } else { &s }));
                    cx.units.root_font = Some(measure(&self.top).by(bigger));
                }
                if value.as_deref().is_some_and(|v| v.trim().eq_ignore_ascii_case("inherit")) && !style::inherits(name) {
                    self.needs.set(Needs { parent: true, ..self.needs.get() });
                }
                let old = (name == "font").then(|| std::mem::replace(&mut s.line_height, LineHeight::Px(f32::NAN)));
                let end = match value.as_deref().unwrap_or_default().trim() {
                    v if v.eq_ignore_ascii_case("revert") => Some(own.min(d.from)),
                    v if v.eq_ignore_ascii_case("revert-layer") => Some(d.from),
                    _ => None,
                };
                if let Some(end) = end {
                    let at = bases.iter().position(|b| b.0 == end).unwrap_or_else(|| {
                        bases.push((end, self.apply_all(&decls[..end], own.min(end), origin, container, here)));
                        bases.len() - 1
                    });
                    style::apply(&mut s, name, "inherit", &Context { units, parent: &bases[at].1, step: Some(step) });
                } else if substituted {
                    // Błąd po podstawieniu zmiennej nie cofa się do słabszej reguły, tylko zeruje wartość.
                    if value.and_then(|v| style::apply(&mut s, name, &v, &cx)).is_none() {
                        style::apply(&mut s, name, "unset", &cx);
                    }
                } else if style::apply(&mut s, name, d.value, &cx).is_none() && here.doc.quirks == Quirks::Full && unitless(name, d.value) {
                    style::apply(&mut s, name, &format!("{}px", d.value), &cx);
                }
                // Niezmieniona wartość oznacza, że skrót był niepoprawny.
                match old {
                    Some(old) if matches!(s.line_height, LineHeight::Px(v) if v.is_nan()) => s.line_height = old,
                    Some(_) => shorthand = i,
                    None => {}
                }
            }
            match step {
                Step::Mode => {
                    if s.dark && top {
                        s.color = Color::WHITE;
                    }
                    if s.rare.zoom != 1.0 {
                        // Whatever comes from the parent grows, both by itself and through `inherit`.
                        let k = s.rare.zoom;
                        s = s.magnified(k);
                        parent = zoomed.get_or_init(|| parent.magnified(k));
                    }
                    if s.rare.zoomed != 1.0 {
                        s.initial_lines();
                    }
                }
                Step::Font => {
                    monospace_size(&mut s, parent);
                    if late {
                        // Scripts and children see lengths without `zoom`.
                        let k = 1.0 / units.zoom;
                        let units = Units { zoom: 1.0, em: s.font_size * k, rem: units.rem * k, container: (container.0 * k, container.1 * k), vertical: s.writing_mode.vertical(), dark: s.dark, ..units };
                        (s.vars, s.own_vars, _) = self.variables(decls, own, origin, here, Some((units, &s)));
                    }
                }
                _ => {}
            }
        }
        if s.native && !styled && matches!(s.border_top_style, BorderStyle::Inset | BorderStyle::Outset) {
            s.flat_rim();
        }
        s.collect_features(&self.named, &self.palettes);
        // Wiersz nie może skręcić w połowie, więc element z innym kierunkiem pisma staje się osobnym pudełkiem.
        if s.display == Display::Inline && s.writing_mode != parent.writing_mode {
            s.display = Display::InlineBlock;
        }
        // Around the root element there is no line and no box that it could be a part of.
        if top {
            s.display = if s.display == Display::Contents { Display::Block } else { blockify(s.display) };
        }
        finish(&mut s);
        s
    }
}

/// The root of the tree whose sheets see the element in this way.
fn tree_of(doc: &Document, n: NodeId, via: Via) -> Option<NodeId> {
    if !doc.has_shadows() {
        return (via == Via::Own).then_some(NodeId::ROOT);
    }
    match via {
        Via::Own => Some(doc.scope(n)),
        Via::Host => doc.shadow(n),
        Via::Slotted => Some(doc.scope(doc.assigned_slot(n)?)),
        Via::Part => Some(doc.scope(doc.host(doc.scope(n))?)),
    }
}

/// Rules, by the place of the sheet on its list and in the sheet, that are only in `was` and only in `now`.
/// Those that are in both come in the same order.
fn difference(was: &[Rc<Sheet>], now: &[Rc<Sheet>]) -> (Vec<(usize, usize)>, Vec<(usize, usize)>) {
    // The longest list of sheets that are in both. Usually it is all of them but one.
    let (w, n) = (was.len(), now.len());
    let mut longest = vec![vec![0u32; n + 1]; w + 1];
    for i in (0..w).rev() {
        for j in (0..n).rev() {
            longest[i][j] = if Rc::ptr_eq(&was[i], &now[j]) { longest[i + 1][j + 1] + 1 } else { longest[i + 1][j].max(longest[i][j + 1]) };
        }
    }
    let (mut gone, mut new) = (Vec::new(), Vec::new());
    let (mut i, mut j) = (0, 0);
    while i < w || j < n {
        if i < w && j < n && Rc::ptr_eq(&was[i], &now[j]) {
            (i, j) = (i + 1, j + 1);
            continue;
        }
        // Sheets up to the next common one. A changed sheet stands where the old one did and differs in a few rules.
        let (from, to) = (i, j);
        while i < w && longest[i + 1][j] == longest[i][j] {
            i += 1;
        }
        while j < n && longest[i][j + 1] == longest[i][j] {
            j += 1;
        }
        for k in 0..(i - from).max(j - to) {
            let (a, b) = (was.get(from + k).filter(|_| from + k < i), now.get(to + k).filter(|_| to + k < j));
            let (a, b) = (a.map_or(&[][..], |s| &s.rules), b.map_or(&[][..], |s| &s.rules));
            let start = a.iter().zip(b).take_while(|(a, b)| a.mark == b.mark).count();
            let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(a, b)| a.mark == b.mark).count();
            gone.extend((start..a.len() - end).map(|r| (from + k, r)));
            new.extend((start..b.len() - end).map(|r| (to + k, r)));
        }
    }
    (gone, new)
}

/// Whether what is in both lists comes in the same order.
fn same_order(a: &[String], b: &[String]) -> bool {
    let places: Vec<usize> = a.iter().filter_map(|n| b.iter().position(|m| m == n)).collect();
    places.is_sorted()
}

/// Wstawia deklaracje za pierwszymi `at`.
fn splice<'a>(decls: &mut Vec<Matched<'a>>, at: usize, new: Vec<Matched<'a>>) {
    decls[at..].iter_mut().filter(|d| d.from >= at).for_each(|d| d.from += new.len());
    decls.splice(at..at, new);
}

/// Stare strony bez DOCTYPE piszą `width: 100` bez jednostki.
fn unitless(name: &str, value: &str) -> bool {
    value.parse::<f32>().is_ok()
        && ["width", "height", "margin", "padding", "top", "left", "right", "bottom", "font-size", "border"].iter().any(|p| name.starts_with(p))
}

/// Pismo o stałej szerokości jest domyślnie mniejsze (13 zamiast 16 px), jeśli autor nie podał rozmiaru
/// w pikselach ani tu, ani u przodka.
fn monospace_size(s: &mut Style, parent: &Style) {
    let mono = |s: &Style| s.font_family.as_deref().is_some_and(|f| matches!(f, [one] if &**one == "monospace"));
    match (mono(parent), mono(s)) {
        _ if s.absolute_size => {}
        (false, true) => s.font_size *= 13.0 / 16.0,
        (true, false) => s.font_size *= 16.0 / 13.0,
        _ => {}
    }
}

/// Ostatnia wartość `appearance` na liście deklaracji.
fn look<'a>(decls: &[Matched<'a>]) -> Option<&'a str> {
    let named = |d: &&Matched| ["appearance", "-webkit-appearance"].iter().any(|n| d.name.eq_ignore_ascii_case(n));
    decls.iter().rev().find(named).map(|d| d.value.trim())
}

/// Zależności między właściwościami, które CSS rozstrzyga po kaskadzie.
fn finish(s: &mut Style) {
    for (w, st) in [
        (&mut s.border_top_width, s.border_top_style),
        (&mut s.border_right_width, s.border_right_style),
        (&mut s.border_bottom_width, s.border_bottom_style),
        (&mut s.border_left_width, s.border_left_style),
    ] {
        if matches!(st, BorderStyle::None | BorderStyle::Hidden) {
            *w = 0.0;
        }
    }
    if s.outline_offset == f32::NEG_INFINITY {
        s.outline_offset = -s.outline_width;
    }
    if matches!(s.position, Position::Absolute | Position::Fixed) {
        s.float = Float::None;
    }
    // Dawne `-webkit-box` to dziś kontener flex, a przy skracaniu wierszy zwykły blok.
    let inline = s.display == Display::InlineOldBox;
    let old = inline || s.display == Display::OldBox;
    let clamps = s.rare.carry != Continue::Normal && s.rare.box_vertical && old;
    if clamps {
        s.display = if inline { Display::InlineBlock } else { Display::FlowRoot };
    } else if old {
        s.display = if inline { Display::InlineFlex } else { Display::Flex };
        s.flex_direction = if s.rare.box_vertical { FlexDirection::Column } else { FlexDirection::Row };
        s.flex_wrap = FlexWrap::Nowrap;
        Rc::make_mut(&mut s.rare).old_box = true;
    }
    if s.rare.carry == Continue::Legacy && !clamps {
        Rc::make_mut(&mut s.rare).carry = Continue::Normal;
    }
    if s.float != Float::None || matches!(s.position, Position::Absolute | Position::Fixed) {
        s.was_block = blockify(s.display) == s.display;
        s.display = blockify(s.display);
    }
    if s.float == Float::None && s.position == Position::Static && s.display == Display::None {
        s.clear = Clear::None;
    }
    // Odcięcie wnętrza nie dotyczy tekstu w wierszu ani wnętrza tabeli poza komórkami, a rozmiaru nie odcina też sama tabela.
    let hold = s.rare.contain.with(s.rare.content_visibility);
    if hold.any {
        let hold = match s.display {
            Display::Inline | Display::Row | Display::RowGroup | Display::HeaderGroup | Display::FooterGroup | Display::Column | Display::ColumnGroup => Contain { style: hold.style, ..Contain::NONE },
            Display::Contents => Contain::NONE,
            Display::Table | Display::InlineTable | Display::Cell => Contain { size: false, inline: false, skip: false, ..hold },
            _ => hold,
        };
        if hold != s.rare.contain {
            Rc::make_mut(&mut s.rare).contain = hold;
        }
    }
    // `visible` w jednej osi nie może sąsiadować z przewijaniem w drugiej.
    let scrolls = |o: Overflow| !matches!(o, Overflow::Visible | Overflow::Clip);
    if scrolls(s.overflow_x) != scrolls(s.overflow_y) {
        for o in [&mut s.overflow_x, &mut s.overflow_y] {
            *o = match *o {
                Overflow::Visible => Overflow::Auto,
                Overflow::Clip => Overflow::Hidden,
                o => o,
            };
        }
    }
}

/// Odpowiednik blokowy, używany też dla elementów flex i grid.
pub fn blockify(d: Display) -> Display {
    match d {
        Display::Inline | Display::InlineBlock | Display::Row | Display::RowGroup | Display::HeaderGroup | Display::FooterGroup
        | Display::Cell | Display::Column | Display::ColumnGroup | Display::Caption => Display::Block,
        Display::InlineFlex => Display::Flex,
        Display::InlineGrid => Display::Grid,
        Display::InlineGridLanes => Display::GridLanes,
        Display::InlineTable => Display::Table,
        d => d,
    }
}

impl Style {
    /// Styl pudełka bez własnego elementu: dziedziczy po rodzicu i nie ma ramek.
    pub fn anonymous(parent: &Style, display: Display) -> Style {
        let mut s = Style { display, ..Style::inherit(parent) };
        finish(&mut s);
        s
    }

    /// Czy styl dzieli treść na kolumny.
    pub fn multicol(&self) -> bool {
        self.rare.column_count.is_some() || self.rare.column_width.is_some() || self.rare.column_height.is_some()
    }

    /// Wartość zmiennej `--nazwa`.
    pub fn var(&self, name: &str) -> Option<&Rc<str>> {
        style::var(&self.vars, self.own_vars.as_ref(), name)
    }

    /// Czy treść jest przycinana do pudełka.
    pub fn overflow_hidden(&self) -> bool {
        // Części tabeli poza komórką niczego nie przycinają.
        let part = matches!(self.display, Display::RowGroup | Display::HeaderGroup | Display::FooterGroup | Display::Row | Display::Column | Display::ColumnGroup);
        (self.overflow_x != Overflow::Visible || self.overflow_y != Overflow::Visible) && !part
    }

    /// Czy pudełko da się przewinąć, choćby tylko skryptem. `clip` samo przycina.
    pub fn scrolls(&self) -> bool {
        self.overflow_hidden() && self.overflow_x != Overflow::Clip && self.overflow_y != Overflow::Clip
    }

    /// Wysokość linii w pikselach. `normal` podaje font.
    pub fn line_height_px(&self, normal: f32) -> f32 {
        match self.line_height {
            LineHeight::Normal => normal,
            LineHeight::Number(n) => n * self.font_size,
            LineHeight::Px(p) => p,
        }
    }
}

/// Nazwa z zamienionymi sekwencjami ucieczki: `--w-1\/2` to `--w-1/2`.
fn unescape(name: &str) -> Cow<'_, str> {
    match name.contains('\\').then(|| Lexer::new(name).next()) {
        Some(Some(Token::Ident(n))) => n,
        _ => Cow::Borrowed(name),
    }
}

/// What [`Cascade::variables`] gives.
type Variables = (Vars, Option<Vars>, bool);

/// Finds the variables of an element.
struct Search<'a> {
    here: Reader<'a>,
    own: &'a FastMap<Cow<'a, str>, &'a str>,
    parent: &'a Style,
    /// What lengths are measured in, and the style for the measures of its font, once these are known.
    units: Option<(Units, &'a Style)>,
    /// Some value waits for the units.
    late: bool,
    /// Zmienne, których wartości właśnie szukamy.
    path: Vec<String>,
    /// Zmienne odwołujące się do siebie nawzajem. Nie ratuje ich nawet wartość zapasowa.
    cyclic: Vec<String>,
    /// What has been found already. Sixty variables that each use the next one twice would be looked for 2^60 times.
    known: FastMap<String, Option<Rc<str>>>,
    /// The length of all the values put together from others.
    size: usize,
}

/// How long the values of the variables of one element may be together, if they are put together from others.
const TOTAL: usize = 16 << 20;

impl Search<'_> {
    fn resolve(&mut self, name: &str) -> Option<Rc<str>> {
        let Some(raw) = self.own.get(name) else { return self.parent.vars.get(name).cloned() };
        if let Some(known) = self.known.get(name) {
            return known.clone();
        }
        let value = self.find(name, raw);
        // A name on the way to itself has no answer yet.
        if !self.path.iter().any(|p| p == name) {
            self.known.insert(name.to_owned(), value.clone());
        }
        value
    }

    fn find(&mut self, name: &str, raw: &str) -> Option<Rc<str>> {
        if let Some(i) = self.path.iter().position(|p| p == name) {
            self.cyclic.extend_from_slice(&self.path[i..]);
            return None;
        }
        let value: Option<Rc<str>> = if !sheet::has_var(raw) {
            Some(raw.into())
        } else if self.path.len() > 100 || self.size > TOTAL {
            return None;
        } else {
            self.path.push(name.to_owned());
            let value = { let here = self.here; substitute(raw, &here, &mut |n| self.resolve(n), 0) };
            self.path.pop();
            self.size += value.as_ref().map_or(0, String::len);
            value.filter(|_| !self.cyclic.iter().any(|c| c == name)).map(|v| v.trim().into())
        };
        let c = self.here.cascade;
        let syntax = c.syntax.get(name).filter(|s| !s.any());
        // Without a value of its own a registered property falls back like any other, and an ordinary one has none.
        let Some(value) = value else { return syntax.and_then(|_| self.unset(name)) };
        match value.to_ascii_lowercase().as_str() {
            "initial" => return c.root.vars.get(name).cloned(),
            "inherit" if c.unshared.contains_key(name) => {
                c.needs.set(Needs { parent: true, ..c.needs.get() });
                c.private.set(true);
                return self.parent.var(name).cloned();
            }
            "inherit" | "unset" | "revert" | "revert-layer" => return self.unset(name),
            _ => {}
        }
        let Some(syntax) = syntax else { return Some(value) };
        let computed = match (syntax.known(&value, c.viewport), &mut self.units) {
            (Fit::Yes(v), _) => Some(v),
            (Fit::No, _) => None,
            (Fit::Later(font), None) => {
                self.late = true;
                return (!font).then_some(value);
            }
            (Fit::Later(_), Some((units, s))) => {
                if let (Some(measure), None) = (&c.measure, units.font)
                    && FontUnits::needed(&value)
                {
                    c.needs.set(Needs { font: true, ..c.needs.get() });
                    units.font = Some(measure(s).by(1.0 / s.rare.zoomed));
                    units.root_font = Some(measure(&c.top).by(1.0 / c.top.rare.zoomed));
                }
                syntax.compute(&value, *units)
            }
        };
        computed.map_or_else(|| self.unset(name), |v| Some(v.into()))
    }

    fn unset(&self, name: &str) -> Option<Rc<str>> {
        // The parent has the initial value too, when nobody has set another one.
        self.parent.vars.get(name).cloned()
    }
}

/// Element, którego styl powstaje.
#[derive(Clone, Copy)]
struct Here<'a> {
    doc: &'a Document,
    n: NodeId,
}

/// Czyta z dokumentu to, co zależy od samego elementu. Taki styl nie nadaje się dla innych elementów o tych samych regułach.
#[derive(Clone, Copy)]
struct Reader<'a> {
    cascade: &'a Cascade,
    here: Here<'a>,
}

impl Reader<'_> {
    /// Miejsce elementu wśród rodzeństwa albo jego liczebność.
    fn place(&self, count: bool) -> usize {
        self.cascade.private.set(true);
        let Here { doc, n } = self.here;
        let mut all = doc.parent(n).into_iter().flat_map(|p| doc.children(p)).filter(|&c| doc.element_name(c).is_some());
        if count { all.count().max(1) } else { all.position(|c| c == n).unwrap_or(0) + 1 }
    }

    /// Wartość z `attr(nazwa rodzaj)` bez wartości zapasowej.
    fn attr(&self, ask: &str) -> Option<String> {
        self.cascade.private.set(true);
        let Here { doc, n } = self.here;
        let mut l = Lexer::new(ask);
        let name = l.name().to_owned();
        let name = if selector::is_html(doc, n) { unescape(&name).to_ascii_lowercase() } else { unescape(&name).into_owned() };
        let rest = ask[l.pos..].trim();
        let value = doc.attr(n, &name);
        if let Some(syntax) = rest.strip_prefix("type(") {
            let value = value?.trim();
            return registered::suits(syntax.strip_suffix(')')?, value).then(|| value.to_owned());
        }
        match rest.to_ascii_lowercase().as_str() {
            "" | "raw-string" | "string" => value.map(crate::canon::string),
            unit => {
                let v: f32 = value?.trim().parse().ok()?;
                let unit = if unit == "number" { "" } else { unit };
                (unit.is_empty() || unit == "%" || Lexer::is_ident(unit)).then(|| format!("{v}{unit}"))
            }
        }
    }
}

/// Podstawia `var()`, `env()`, `attr()` i miejsce wśród rodzeństwa w tekście wartości.
fn substitute(src: &str, here: &Reader, get: &mut dyn FnMut(&str) -> Option<Rc<str>>, depth: u32) -> Option<String> {
    let mut out = String::with_capacity(src.len());
    let mut l = Lexer::new(src);
    let mut copied = 0;
    loop {
        let at = l.pos;
        let Some(t) = l.next() else {
            out.push_str(&src[copied..]);
            return (out.len() < 1 << 20).then_some(out);
        };
        let Token::Function(f) = t else { continue };
        let is = |n: &str| f.eq_ignore_ascii_case(n);
        let (var, env, attr, index, count) = (is("var"), is("env"), is("attr"), is("sibling-index"), is("sibling-count"));
        if !var && !env && !attr && !index && !count {
            continue; // Wnętrze innych funkcji przejrzymy w tej samej pętli.
        }
        let args = l.skip_block();
        let (name, fallback) = args.split_once(',').map_or((args, None), |(n, f)| (n, Some(f)));
        out.push_str(&src[copied..at]);
        copied = l.pos;
        let value: Option<Rc<str>> = match () {
            _ if var => get(&unescape(Lexer::new(name).name())),
            _ if attr => here.attr(name.trim()).map(Into::into),
            _ if index || count => Some(here.place(count).to_string().into()),
            _ => None,
        };
        match (value, fallback) {
            (Some(v), _) => out.push_str(&v),
            (None, Some(f)) if depth < 32 => out.push_str(&substitute(f, here, get, depth + 1)?),
            (None, None) if env => out.push_str("0px"),
            // Zwykły tekst z atrybutu, którego nie ma, jest pusty.
            (None, None) if attr && !name.trim().contains(' ') => out.push_str("\"\""),
            _ => return None,
        }
        // Komentarz nie pozwala skleić się sąsiednim tokenom, np. `var(--a)var(--b)`.
        if copied < src.len() {
            out.push_str("/**/");
        }
    }
}

/// Kolejność warstw `@layer` we wszystkich arkuszach. Reguły samej warstwy wygrywają z jej podwarstwami.
/// What the sheets define, from the weakest layer to the strongest: what the rule names and its body.
pub fn defined(sheets: &[Rc<Sheet>], kind: Kind, viewport: (f32, f32)) -> Vec<(&str, &str)> {
    let mut all: Vec<_> = sheets.iter().enumerate().flat_map(|(i, s)| s.defined(kind, viewport).map(move |d| (i, d))).collect();
    if all.iter().any(|(_, d)| d.0.is_some()) {
        let ranks = layer_ranks(sheets);
        all.sort_by_key(|(i, d)| d.0.map_or(u32::MAX, |l| ranks[*i][l as usize]));
    }
    all.into_iter().map(|(_, d)| (d.1, d.2)).collect()
}

fn layer_ranks(sheets: &[Rc<Sheet>]) -> Vec<Vec<u32>> {
    let sorted = layer_names(sheets);
    let ranks: FastMap<&str, u32> = sorted.iter().zip(0..).map(|(n, i)| (&**n, i)).collect();
    let rank = |n: String| ranks[&*n];
    sheets.iter().map(|s| s.layers.iter().map(|l| rank(layer_name(s, l))).collect()).collect()
}

/// A layer without a name belongs to its sheet alone.
fn layer_name(s: &Rc<Sheet>, layer: &str) -> String {
    if layer.contains('\0') { format!("{:p}{layer}", Rc::as_ptr(s)) } else { layer.to_owned() }
}

/// All layers of the sheets, from the weakest.
fn layer_names(sheets: &[Rc<Sheet>]) -> Vec<String> {
    let mut names: FastMap<String, usize> = FastMap::default();
    for s in sheets {
        for l in &s.layers {
            let l = layer_name(s, l);
            for (i, _) in l.match_indices('.').chain([(l.len(), "")]) {
                let next = names.len();
                if !names.contains_key(&l[..i]) {
                    names.insert(l[..i].to_owned(), next);
                }
            }
        }
    }
    let key = |n: &String| -> Vec<usize> { n.match_indices('.').chain([(n.len(), "")]).map(|(i, _)| names[&n[..i]]).chain([usize::MAX]).collect() };
    let mut sorted: Vec<String> = names.keys().cloned().collect();
    sorted.sort_by_cached_key(key);
    sorted
}

/// Atrybuty prezentacyjne SVG zapisane jako CSS.
fn svg_hints(doc: &Document, n: NodeId) -> String {
    const NAMES: &[&str] = &[
        "fill", "fill-opacity", "fill-rule", "clip-rule", "clip-path", "mask", "stroke", "stroke-opacity", "stroke-width", "stroke-linecap",
        "stroke-linejoin", "stroke-miterlimit", "stroke-dasharray", "stroke-dashoffset", "paint-order", "shape-rendering", "text-anchor",
        "marker-start", "marker-mid", "marker-end", "stop-color", "stop-opacity", "dominant-baseline", "alignment-baseline", "mask-type",
        "filter", "flood-color", "flood-opacity", "lighting-color", "color-interpolation-filters", "color", "opacity", "display", "visibility", "overflow", "transform-origin", "pointer-events", "text-decoration", "direction",
        "font-family", "font-style", "font-weight",
    ];
    const LENGTHS: &[&str] = &["font-size", "letter-spacing", "word-spacing"];
    let mut out = String::new();
    if doc.ns(n) != Some(Ns::Svg) {
        return out;
    }
    // Rozmiar z atrybutów ma tylko `<svg>` leżący w HTML. W środku rysunku liczy go sam SVG.
    let outer = doc.tag(n) == Some("svg") && doc.parent(n).is_none_or(|p| doc.ns(p) != Some(Ns::Svg));
    for (name, v) in doc.attrs(n) {
        let (name, v) = (doc.names.str(name), v.trim());
        let sized = LENGTHS.contains(&name) || outer && matches!(name, "width" | "height");
        // Średnik jest bezpieczny tylko w środku pojedynczego adresu, np. `url(data:…;base64,…)`.
        let address = v.strip_prefix("url(").and_then(|v| v.strip_suffix(')')).is_some_and(|v| !v.contains([')', '"', '\'', '\\']));
        if (sized || NAMES.contains(&name)) && !v.contains(['{', '}', '!']) && (address || !v.contains(';')) {
            // W atrybutach SVG długość nie potrzebuje jednostki.
            let plain = sized || name == "transform-origin";
            let unit = |t: &str| if plain && t.parse::<f32>().is_ok() { "px" } else { "" };
            out += &format!("{name}:");
            v.split_whitespace().for_each(|t| out += &format!("{t}{} ", unit(t)));
            out += ";";
        }
    }
    out
}

/// Dawne atrybuty wyglądu (`bgcolor`, `width`, `align`) zapisane jako CSS.
fn hints(doc: &Document, n: NodeId, viewport: (f32, f32)) -> String {
    let mut out = String::new();
    let Some(tag) = doc.tag(n) else { return out };
    let mut add = |name: &str, value: &str| {
        // Wartość pochodzi ze strony, więc nie może dopisać własnych deklaracji.
        if !value.contains([';', '{', '}', '!', '(']) {
            out += &format!("{name}:{value};");
        }
    };
    let dim = |v: &str| {
        let v = v.trim();
        let end = v.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(v.len());
        (end > 0).then(|| format!("{}{}", &v[..end], if v[end..].starts_with('%') { "%" } else { "px" }))
    };
    if doc.attr(n, "dir").is_some() || tag == "bdi" {
        add("direction", if selector::rtl(doc, n) { "rtl" } else { "ltr" });
    }
    let color = |v: &str| if v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()) { format!("#{v}") } else { v.trim().to_owned() };
    let table = matches!(tag, "table" | "td" | "th" | "tr" | "thead" | "tbody" | "tfoot" | "col" | "colgroup");
    // Rozmiar obrazu może podawać wybrany `<source>`.
    let pictured = tag == "img" && doc.parent(n).is_some_and(|p| doc.is_html(p, "picture"));
    let sized = if pictured { picture::choose(doc, n, viewport, 1.0, None).map_or(n, |c| c.sized) } else { n };
    if sized != n {
        for a in ["width", "height"] {
            if let Some(d) = doc.attr(sized, a).and_then(dim) {
                add(a, &d);
            }
        }
    }
    if matches!(tag, "img" | "canvas" | "video") || tag == "input" && doc.attr(n, "type").is_some_and(|t| t.eq_ignore_ascii_case("image")) {
        let side = |a: &str| doc.attr(sized, a).and_then(dim).filter(|d| d.ends_with("px")).map(|d| d.trim_end_matches("px").to_owned());
        if let (Some(w), Some(h)) = (side("width"), side("height")) {
            add("aspect-ratio", &format!("auto {w} / {h}"));
        }
    }
    for (name, v) in doc.attrs(n) {
        match doc.names.str(name) {
            "width" | "height" if sized != n => {}
            "lang" | "xml:lang" => add("-webkit-locale", &format!("\"{v}\"")),
            "bgcolor" if table || tag == "body" => add("background-color", &color(v)),
            "text" if tag == "body" => add("color", &color(v)),
            "color" if tag == "font" => add("color", &color(v)),
            "face" if tag == "font" => add("font-family", v),
            "size" if tag == "font" => {
                let k: Option<i32> = v.trim().parse().ok();
                let k = k.map(|k| if v.trim().starts_with(['+', '-']) { 3 + k } else { k }.clamp(1, 7));
                if let Some(k) = k {
                    add("font-size", ["x-small", "small", "medium", "large", "x-large", "xx-large", "xxx-large"][k as usize - 1]);
                }
            }
            "size" if tag == "hr" => match v.trim().parse::<f32>() {
                Ok(n) if n > 1.0 => add("height", &format!("{}px", n - 2.0)),
                Ok(_) => add("border-bottom-width", "0"),
                Err(_) => {}
            },
            // Linia w jednym kolorze: bez cieniowania krawędzi.
            a @ ("color" | "noshade") if tag == "hr" => {
                if a == "color" || doc.attr(n, "color").is_none() {
                    let c = if a == "color" { color(v) } else { "gray".into() };
                    add("border-style", "solid");
                    add("border-color", &c);
                    add("background-color", &c);
                }
            }
            a @ ("width" | "height") if table || matches!(tag, "img" | "iframe" | "video" | "embed" | "object" | "hr" | "input") => {
                if let Some(d) = dim(v).filter(|d| !(table && d == "0px")) {
                    add(a, &d);
                }
            }
            "align" if matches!(tag, "img" | "table" | "iframe" | "object") && matches!(v, "left" | "right") => add("float", v),
            "align" if tag == "table" && v.eq_ignore_ascii_case("center") => add("margin-inline", "auto"),
            "align" if tag != "img" => add("text-align", if v.eq_ignore_ascii_case("center") { "-webkit-center" } else { v }),
            "valign" => add("vertical-align", v),
            "clear" if tag == "br" => add("clear", if v.eq_ignore_ascii_case("all") { "both" } else { v }),
            "nowrap" if matches!(tag, "td" | "th") => add("white-space", "nowrap"),
            "border" if tag == "table" => {
                let d = dim(v).unwrap_or("1px".into());
                if d != "0px" {
                    add("border", &format!("{d} outset gray"));
                }
            }
            // Films, maps and advertisements are embedded this way. Whatever isn't a number means zero, also in Chrome.
            "frameborder" if tag == "iframe" && dim(v).is_none_or(|d| d == "0px") => add("border-width", "0"),
            // Each stands for both sides, and the last one written wins, as in Chrome.
            a @ ("leftmargin" | "marginwidth" | "topmargin" | "marginheight") if tag == "body" => {
                if let Some(d) = dim(v) {
                    add(if matches!(a, "leftmargin" | "marginwidth") { "margin-inline" } else { "margin-block" }, &d);
                }
            }
            "border" if tag == "img" => {
                if let Some(d) = dim(v) {
                    add("border", &format!("{d} solid"));
                }
            }
            "cellspacing" if tag == "table" => {
                if let Some(d) = dim(v) {
                    add("border-spacing", &d);
                }
            }
            "hspace" => add("margin-inline", &dim(v).unwrap_or_default()),
            "vspace" => add("margin-block", &dim(v).unwrap_or_default()),
            "type" if matches!(tag, "ol" | "ul" | "li") => {
                let kind = match v {
                    "a" => "lower-alpha",
                    "A" => "upper-alpha",
                    "i" => "lower-roman",
                    "I" => "upper-roman",
                    "1" => "decimal",
                    v => v,
                };
                add("list-style-type", kind);
            }
            _ => {}
        }
    }
    if matches!(tag, "td" | "th") {
        let table = std::iter::successors(doc.parent(n), |&p| doc.parent(p)).find(|&p| doc.is_html(p, "table"));
        if let Some(t) = table {
            if let Some(d) = doc.attr(t, "cellpadding").and_then(dim) {
                add("padding", &d);
            }
            if doc.attr(t, "border").is_some_and(|b| b.trim() != "0") {
                add("border", "1px inset gray");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_class_shared_by_all_rules_does_not_make_them_all_candidates() {
        let css: String = (0..500).map(|i| format!(".all.c{i} {{ color: red }} .all:is(.d{i}, .e{i}) {{ color: red }}")).collect();
        let sheet = Sheet::parse(css);
        let mut index = Index::default();
        for (r, rule) in sheet.rules.iter().enumerate() {
            index.add(|c| rule.selectors[0].keys(c), Entry { sheet: 0, rule: r as u32, selector: 0 });
        }
        let doc = rf_html::parse("<p class='all c7 e9'>");
        let p = doc.descendants(NodeId::ROOT).find(|&n| doc.is_html(n, "p")).unwrap();
        let found: Vec<u32> = index.candidates(&doc, p).flatten().map(|e| e.rule).collect();
        assert!(found.contains(&14) && found.contains(&19) && found.len() < 5, "{found:?}");
    }
}
