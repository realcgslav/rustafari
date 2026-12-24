//! Kaskada: od pasujących reguł do gotowego stylu elementu.

use crate::{
    has::Anchors,
    lexer::{Lexer, Token},
    selector::{self, Ancestors, Key, Mention, Pseudo, Reach, Selector, State, Via},
    sheet::{self, Sheet},
    style::{self, BorderStyle, Clear, Context, Display, Float, LineHeight, Overflow, Position, Style, Vars},
    values::{FontUnits, Units},
};
use rf_dom::{Document, FastMap, Name, NodeId, Ns, Quirks};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
    rc::Rc,
};

#[derive(Clone, Copy)]
struct Entry {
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
    fn add(&mut self, sel: &Selector, entry: Entry) {
        for key in sel.keys() {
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
    fn candidates<'a>(&'a self, doc: &'a Document, n: NodeId) -> impl Iterator<Item = &'a Entry> {
        let tag = doc.tag(n).unwrap_or_default();
        let id = doc.attr_named(n, Name::ID).and_then(|v| self.id.get(v));
        let classes = doc.attr_named(n, Name::CLASS).unwrap_or_default().split_ascii_whitespace();
        id.into_iter()
            .chain(classes.filter_map(|c| self.class.get(c)))
            .chain(doc.attrs(n).filter_map(|a| self.attr.get(doc.names.str(a.0))))
            .chain(self.tag.get(tag).or_else(|| self.tag.get(&*tag.to_ascii_lowercase())))
            .chain([&self.any])
            .flatten()
    }
}

/// Arkusze jednego drzewa: przeglądarki, dokumentu albo cienia. Takie same komponenty mają wspólny zasięg.
struct Scope {
    /// Numery arkuszy w kolejności kaskady.
    sheets: Vec<u32>,
    layer_rank: Vec<Vec<u32>>,
    /// Osobno dla elementów i dla każdego pseudoelementu, bo tych reguł jest niewiele.
    index: FastMap<(Via, Option<Pseudo>), Index>,
    /// Selektory zależne od stanu, np. z `:hover`. Zwykle jest ich niewiele.
    dynamic: Vec<(Via, Entry)>,
}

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

/// Klucz współdzielenia: rodzic, trafione reguły i style zapisane w samym elemencie.
type ShareKey = (Same, Vec<u64>, String);

/// Styl porównywany po adresie. Trzyma go przy życiu, więc adres nie trafi do innego stylu.
#[derive(Clone)]
struct Same(Rc<Style>);

impl PartialEq for Same {
    fn eq(&self, o: &Same) -> bool {
        Rc::ptr_eq(&self.0, &o.0)
    }
}

impl Eq for Same {}

impl Hash for Same {
    fn hash<H: Hasher>(&self, h: &mut H) {
        h.write_usize(Rc::as_ptr(&self.0) as usize);
    }
}

/// Podaje wymiary kroju opisanego stylem. Dzięki niej ten crate nie musi znać fontów.
pub type Measure = Rc<dyn Fn(&Style) -> FontUnits>;

pub struct Cascade {
    /// Pierwszy arkusz to style domyślne przeglądarki.
    sheets: Vec<Rc<Sheet>>,
    scopes: Vec<Scope>,
    /// Zasięgi korzeni cienia, które mają własne arkusze.
    shadows: FastMap<NodeId, usize>,
    /// Filtry przodków na bieżącej ścieżce w drzewie: element i filtr dla jego dzieci.
    path: Vec<(NodeId, Ancestors)>,
    pub viewport: (f32, f32),
    /// Mierzy krój, gdy styl używa jednostek w rodzaju `ch`. Bez niej liczą się typowe proporcje.
    pub measure: Option<Measure>,
    /// Styl korzenia dokumentu, od którego zależą `rem` i `rch`.
    top: Rc<Style>,
    shared: FastMap<ShareKey, Rc<Style>>,
    root: Rc<Style>,
    /// Nazwy użyte w selektorach, z zasięgiem ich zmiany. Powstaje przy pierwszej zmianie ze skryptu.
    names: Option<Names>,
}

/// Zasięg zmiany klas, identyfikatorów, atrybutów i znaczników wymienionych w selektorach.
#[derive(Default)]
struct Names {
    all: FastMap<(u8, Box<str>), Reach>,
    /// Nazwy wymienione wewnątrz `:has()`.
    within: FastMap<(u8, Box<str>), ()>,
    /// Czy jakieś `:has()` zależy od samego układu drzewa.
    has_place: bool,
    anchors: Anchors,
    /// Czy arkusze czytają atrybuty przez `attr()`.
    attr_values: bool,
}

struct Matched<'a> {
    name: &'a str,
    value: &'a str,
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
        let mut c = Cascade {
            sheets: Vec::new(),
            scopes: Vec::new(),
            shadows: FastMap::default(),
            path: Vec::new(),
            viewport,
            measure: None,
            top: Rc::default(),
            shared: FastMap::default(),
            root: Rc::default(),
            names: None,
        };
        c.scope(sheets);
        c.scope(author);
        c
    }

    /// Dodaje arkusze, które działają tylko w cieniu o korzeniu `root`.
    pub fn add_shadow(&mut self, root: NodeId, sheets: Vec<Rc<Sheet>>) {
        let numbers: Option<Vec<u32>> = sheets.iter().map(|s| self.number(s)).collect();
        let known = numbers.and_then(|n| self.scopes[DOCUMENT + 1..].iter().position(|s| s.sheets == n));
        let scope = known.map_or_else(|| self.scope(sheets), |i| DOCUMENT + 1 + i);
        self.shadows.insert(root, scope);
    }

    fn number(&self, sheet: &Rc<Sheet>) -> Option<u32> {
        self.sheets.iter().position(|s| Rc::ptr_eq(s, sheet)).map(|i| i as u32)
    }

    fn scope(&mut self, sheets: Vec<Rc<Sheet>>) -> usize {
        self.names = None;
        let mut scope = Scope { layer_rank: layer_ranks(&sheets), sheets: Vec::new(), index: FastMap::default(), dynamic: Vec::new() };
        for (si, sheet) in sheets.into_iter().enumerate() {
            for (ri, rule) in sheet.rules.iter().enumerate() {
                if !sheet.applies(rule, self.viewport) {
                    continue;
                }
                for (i, sel) in rule.selectors.iter().enumerate() {
                    let entry = Entry { sheet: si as u32, rule: ri as u32, selector: i as u32 };
                    scope.index.entry((sel.via(), sel.pseudo)).or_default().add(sel, entry);
                    if sel.is_dynamic() {
                        scope.dynamic.push((sel.via(), entry));
                    }
                }
            }
            scope.sheets.push(self.number(&sheet).unwrap_or(self.sheets.len() as u32));
            if scope.sheets.last() == Some(&(self.sheets.len() as u32)) {
                self.sheets.push(sheet);
            }
        }
        self.scopes.push(scope);
        self.scopes.len() - 1
    }

    /// Zasięg, którego arkusze widzą element w podany sposób.
    fn scope_of(&self, doc: &Document, n: NodeId, via: Via) -> Option<usize> {
        let of = |root: NodeId| if root == NodeId::ROOT { Some(DOCUMENT) } else { self.shadows.get(&root).copied() };
        if !doc.has_shadows() {
            return (via == Via::Own).then_some(DOCUMENT);
        }
        match via {
            Via::Own => of(doc.scope(n)),
            Via::Host => of(doc.shadow(n)?),
            Via::Slotted => of(doc.scope(doc.assigned_slot(n)?)),
            Via::Part => of(doc.scope(doc.host(doc.scope(n))?)),
        }
    }

    /// Trafienia selektorów zależnych od stanu w zasięgu elementów `touched`. Różnica trafień sprzed zmiany
    /// i po niej mówi dokładnie, które elementy zmieniły reguły, więc resztą strony nie trzeba się zajmować.
    pub fn dynamic_hits(&self, doc: &Document, touched: &[NodeId], state: &State) -> Vec<(u32, NodeId)> {
        let mut out = Vec::new();
        let all = self.scopes.iter().enumerate().flat_map(|(s, scope)| scope.dynamic.iter().map(move |(via, e)| (s, *via, scope.sheets[e.sheet as usize], e)));
        for (i, (scope, via, sheet, e)) in all.enumerate() {
            let sel = &self.sheets[sheet as usize].rules[e.rule as usize].selectors[e.selector as usize];
            let mut test = |n: NodeId| {
                if doc.element_name(n).is_some() && (scope == BROWSER || self.scope_of(doc, n, via) == Some(scope)) && sel.matches(doc, n, state) {
                    out.push((i as u32, n));
                }
            };
            for &n in touched {
                match sel.reach(doc, n, state) {
                    None => {}
                    Some(Reach::Own) => test(n),
                    Some(Reach::Descendants) => doc.all_descendants(n).for_each(&mut test),
                    Some(Reach::Siblings) => doc.all_descendants(doc.parent(n).unwrap_or(n)).for_each(&mut test),
                    Some(Reach::Document | Reach::Anchor) => {
                        doc.all_descendants(NodeId::ROOT).for_each(&mut test);
                        break;
                    }
                }
            }
        }
        out.sort_unstable_by_key(|h| (h.0, h.1.index()));
        out.dedup();
        out
    }

    fn names(&mut self) -> &Names {
        self.names.get_or_insert_with(|| {
            let mut out = Names::default();
            for sheet in &self.sheets {
                out.attr_values |= sheet.source().contains("attr(");
                for sel in sheet.rules.iter().flat_map(|r| r.selectors.iter()) {
                    out.anchors.note(sel);
                    sel.mentions(Reach::Descendants, &mut |m, reach| {
                        let key = match m {
                            Mention::Id(n) => (0, n.into()),
                            Mention::Class(n) => (1, n.into()),
                            Mention::Attr(n) => (2, n.to_ascii_lowercase().into()),
                            Mention::Tag(n) => (3, n.to_ascii_lowercase().into()),
                            Mention::Place => {
                                out.has_place |= reach == Reach::Anchor;
                                return;
                            }
                        };
                        if reach == Reach::Anchor {
                            out.within.insert(key, ());
                            return;
                        }
                        let r = out.all.entry(key).or_insert(reach);
                        *r = (*r).max(reach);
                    });
                }
            }
            out
        })
    }

    /// Jak daleko od elementu sięga zmiana atrybutu z `old` na `new`. `None`, gdy żaden selektor jej nie widzi.
    /// Druga wartość mówi, czy zmiana dotyczy wnętrza jakiegoś `:has()`; wtedy rozstrzygnie [`Cascade::anchors`].
    pub fn attr_reach(&mut self, name: &str, old: Option<&str>, new: Option<&str>) -> (Option<Reach>, bool) {
        let names = self.names();
        let mut out = (names.attr_values.then_some(Reach::Descendants), false);
        let mut see = |kind: u8, n: &str| {
            let key = (kind, Box::from(n));
            out = (out.0.max(names.all.get(&key).copied()), out.1 || names.within.contains_key(&key));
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
    /// Zbiór musi zawierać też przodków.
    pub fn anchors(&mut self, doc: &Document, state: &State, up: &HashSet<NodeId>) -> Vec<(NodeId, Reach)> {
        self.names();
        self.names.as_mut().map_or(vec![], |n| n.anchors.changed(doc, state, up))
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
        self.shared = FastMap::default();
        self.path.clear();
    }

    /// Filtr przodków elementu. Przy przejściu w głąb drzewa kosztuje jeden krok.
    fn ancestors(&mut self, doc: &Document, n: NodeId) -> Ancestors {
        let Some(parent) = doc.parent(n).filter(|&p| doc.element_name(p).is_some()) else {
            self.path.clear();
            return Ancestors::default();
        };
        if let Some(i) = self.path.iter().rposition(|p| p.0 == parent) {
            self.path.truncate(i + 1);
            return self.path[i].1;
        }
        let filter = self.ancestors(doc, parent).with(doc, parent);
        self.path.push((parent, filter));
        filter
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
    fn matching(&mut self, doc: &Document, n: NodeId, pseudo: Option<Pseudo>, state: &State) -> Vec<Hit> {
        let filter = self.ancestors(doc, n);
        let mut out = Vec::new();
        let mut collect = |scope: usize, via: Via, origin: Origin| {
            let scope = &self.scopes[scope];
            let Some(index) = scope.index.get(&(via, pseudo)) else { return };
            for e in index.candidates(doc, n) {
                let sheet = scope.sheets[e.sheet as usize];
                let rule = &self.sheets[sheet as usize].rules[e.rule as usize];
                let sel = &rule.selectors[e.selector as usize];
                if (via != Via::Own || filter.may_match(sel)) && sel.matches(doc, n, state) {
                    let layer = rule.layer.map_or(u32::MAX, |l| scope.layer_rank[e.sheet as usize][l as usize]);
                    out.push(Hit { origin, layer, specificity: sel.specificity, place: e.sheet, rule: e.rule, sheet });
                }
            }
        };
        collect(BROWSER, Via::Own, Origin::Browser);
        for (via, origin) in [(Via::Own, Origin::Own), (Via::Host, Origin::Inside), (Via::Slotted, Origin::Inside), (Via::Part, Origin::Outside)] {
            if let Some(scope) = self.scope_of(doc, n, via) {
                collect(scope, via, origin);
            }
        }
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

    /// Styl elementu. Rodzic korzenia dokumentu to `None`.
    pub fn style(&mut self, doc: &Document, n: NodeId, parent: Option<&Rc<Style>>, state: &State) -> Rc<Style> {
        let style = self.compute(doc, n, None, parent, state).unwrap_or_else(|| self.root.clone());
        if parent.is_none() {
            self.top = style.clone();
        }
        style
    }

    /// Styl `::before` i podobnych. `None`, gdy żadna reguła ich nie dotyczy.
    pub fn pseudo(&mut self, doc: &Document, n: NodeId, pseudo: Pseudo, own: &Rc<Style>, state: &State) -> Option<Rc<Style>> {
        self.compute(doc, n, Some(pseudo), Some(own), state)
    }

    fn compute(&mut self, doc: &Document, n: NodeId, pseudo: Option<Pseudo>, parent: Option<&Rc<Style>>, state: &State) -> Option<Rc<Style>> {
        let matched = self.matching(doc, n, pseudo, state);
        if pseudo.is_some() && matched.is_empty() {
            return None;
        }
        let (hints, inline) = match pseudo {
            None if selector::is_html(doc, n) => (hints(doc, n), doc.attr_named(n, Name::STYLE).unwrap_or_default()),
            None => (svg_hints(doc, n), doc.attr_named(n, Name::STYLE).unwrap_or_default()),
            Some(_) => (String::new(), ""),
        };
        let parent = parent.unwrap_or(&self.root).clone();
        let own = if hints.is_empty() && inline.is_empty() { String::new() } else { format!("{hints}\0{inline}") };
        let rules = matched.iter().map(|m| (m.sheet as u64) << 32 | m.rule as u64).collect();
        let key: ShareKey = (Same(parent.clone()), rules, own);
        if let Some(s) = self.shared.get(&key) {
            return Some(s.clone());
        }
        let style = Rc::new(self.resolve(&matched, &hints, inline, &parent, doc.quirks));
        self.shared.insert(key, style.clone());
        Some(style)
    }

    fn resolve(&self, matched: &[Hit], hints: &str, inline: &str, parent: &Style, quirks: Quirks) -> Style {
        let hint_decls = sheet::declarations(hints, 0);
        let inline_decls = sheet::declarations(inline, 0);
        // Deklaracje od najsłabszej do najsilniejszej: zwykłe, a potem `!important` w odwrotnej kolejności źródeł.
        let mut decls: Vec<Matched> = Vec::new();
        fn push<'a>(list: &mut Vec<Matched<'a>>, src: &'a str, ds: &[sheet::Decl], important: bool) {
            let new = ds.iter().filter(|d| d.important == important);
            list.extend(new.map(|d| Matched { name: d.name.of(src), value: d.value.of(src) }));
        }
        let rules = |list: &mut Vec<_>, m: &Hit, important| {
            let sheet = &self.sheets[m.sheet as usize];
            push(list, sheet.source(), sheet.decls(&sheet.rules[m.rule as usize]), important);
        };
        let author = matched.partition_point(|m| m.origin == Origin::Browser);
        matched[..author].iter().for_each(|m| rules(&mut decls, m, false));
        let own = decls.len();
        push(&mut decls, hints, &hint_decls, false);
        matched[author..].iter().for_each(|m| rules(&mut decls, m, false));
        push(&mut decls, inline, &inline_decls, false);
        let mut important: Vec<_> = matched[author..].iter().collect();
        important.sort_by_key(|m| std::cmp::Reverse((m.origin, m.layer))); // Stabilne: w warstwie zostaje zwykła kolejność.
        important.into_iter().for_each(|m| rules(&mut decls, m, true));
        push(&mut decls, inline, &inline_decls, true);
        matched[..author].iter().for_each(|m| rules(&mut decls, m, true));
        self.apply_all(&decls, own, parent, quirks)
    }

    /// Pierwsze `own` deklaracji pochodzi z arkusza przeglądarki.
    fn apply_all(&self, decls: &[Matched], own: usize, parent: &Style, quirks: Quirks) -> Style {
        let mut s = Style::inherit(parent);
        let custom: HashMap<&str, &str> = decls.iter().filter(|d| d.name.starts_with("--")).map(|d| (d.name, d.value)).collect();
        if !custom.is_empty() {
            let mut vars = (*parent.vars).clone();
            for name in custom.keys() {
                match resolve_custom(name, &custom, &parent.vars, 0) {
                    Some(v) => vars.insert((*name).into(), v),
                    None => vars.remove(*name),
                };
            }
            s.vars = Rc::new(vars);
        }
        // `revert` cofa właściwość do arkusza przeglądarki. Ten stan liczymy tylko wtedy, gdy jest potrzebny.
        let reverts = |d: &Matched| d.value.eq_ignore_ascii_case("revert") || d.value.eq_ignore_ascii_case("revert-layer");
        let base = decls.iter().any(|d| reverts(d) && !d.name.starts_with("--")).then(|| self.apply_all(&decls[..own], own, parent, quirks));
        // Najpierw font, bo od niego zależy `em` we wszystkich innych właściwościach.
        // Skrót `font` zeruje `line-height` podane przed nim.
        let mut shorthand = 0;
        for font in [true, false] {
            let em = if font { parent.font_size } else { s.font_size };
            let units = Units { rem: self.top.font_size, viewport: self.viewport, ..Units::new(em) };
            let mut cx = Context { units, parent };
            for (i, d) in decls.iter().enumerate().filter(|(_, d)| !d.name.starts_with("--")) {
                let lower;
                let name = if d.name.bytes().any(|b| b.is_ascii_uppercase()) {
                    lower = d.name.to_ascii_lowercase();
                    &lower
                } else {
                    d.name
                };
                if style::is_font(name) != font || name == "line-height" && i < shorthand {
                    continue;
                }
                let vars;
                let substituted = d.value.contains("var(") || d.value.contains("env(");
                let value = if substituted {
                    vars = s.vars.clone();
                    substitute(d.value, &|n| vars.get(n).cloned(), 0).map(Cow::Owned)
                } else {
                    Some(Cow::Borrowed(d.value))
                };
                if let (Some(measure), None) = (&self.measure, cx.units.font)
                    && value.as_deref().is_some_and(FontUnits::needed)
                {
                    cx.units.font = Some(measure(if font { parent } else { &s }));
                    cx.units.root_font = Some(measure(&self.top));
                }
                let old = (name == "font").then(|| std::mem::replace(&mut s.line_height, LineHeight::Px(f32::NAN)));
                if let Some(base) = base.as_ref().filter(|_| reverts(d)) {
                    style::apply(&mut s, name, "inherit", &Context { units, parent: base });
                } else if substituted {
                    // Błąd po podstawieniu zmiennej nie cofa się do słabszej reguły, tylko zeruje wartość.
                    if value.and_then(|v| style::apply(&mut s, name, &v, &cx)).is_none() {
                        style::apply(&mut s, name, "unset", &cx);
                    }
                } else if style::apply(&mut s, name, d.value, &cx).is_none() && quirks == Quirks::Full && unitless(name, d.value) {
                    style::apply(&mut s, name, &format!("{}px", d.value), &cx);
                }
                // Niezmieniona wartość oznacza, że skrót był niepoprawny.
                match old {
                    Some(old) if matches!(s.line_height, LineHeight::Px(v) if v.is_nan()) => s.line_height = old,
                    Some(_) => shorthand = i,
                    None => {}
                }
            }
            if font {
                monospace_size(&mut s, parent);
            }
        }
        finish(&mut s);
        s
    }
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

/// Zależności między właściwościami, które CSS rozstrzyga po kaskadzie.
fn finish(s: &mut Style) {
    s.collect_features();
    for (w, st) in [
        (&mut s.border_top_width, s.border_top_style),
        (&mut s.border_right_width, s.border_right_style),
        (&mut s.border_bottom_width, s.border_bottom_style),
        (&mut s.border_left_width, s.border_left_style),
        (&mut s.outline_width, s.outline_style),
    ] {
        if matches!(st, BorderStyle::None | BorderStyle::Hidden) {
            *w = 0.0;
        }
    }
    if matches!(s.position, Position::Absolute | Position::Fixed) {
        s.float = Float::None;
    }
    if s.float != Float::None || matches!(s.position, Position::Absolute | Position::Fixed) {
        s.display = blockify(s.display);
    }
    if s.float == Float::None && s.position == Position::Static && s.display == Display::None {
        s.clear = Clear::None;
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

    /// Czy treść jest przycinana do pudełka.
    pub fn overflow_hidden(&self) -> bool {
        self.overflow_x != Overflow::Visible || self.overflow_y != Overflow::Visible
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

fn resolve_custom(name: &str, own: &HashMap<&str, &str>, inherited: &Vars, depth: u32) -> Option<Rc<str>> {
    let Some(raw) = own.get(name) else { return inherited.get(name).cloned() };
    match raw.to_ascii_lowercase().as_str() {
        "initial" => None,
        "inherit" | "unset" | "revert" | "revert-layer" => inherited.get(name).cloned(),
        _ if !raw.contains("var(") => Some((*raw).into()),
        // Limit głębokości przerywa też cykle `--a: var(--b); --b: var(--a)`.
        _ if depth > 32 => None,
        _ => substitute(raw, &|n| resolve_custom(n, own, inherited, depth + 1), 0).map(Into::into),
    }
}

/// Podstawia `var()` i `env()` w tekście wartości.
fn substitute(src: &str, get: &dyn Fn(&str) -> Option<Rc<str>>, depth: u32) -> Option<String> {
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
        let (var, env) = (f.eq_ignore_ascii_case("var"), f.eq_ignore_ascii_case("env"));
        if !var && !env {
            continue; // Wnętrze innych funkcji przejrzymy w tej samej pętli.
        }
        let args = l.skip_block();
        let (name, fallback) = args.split_once(',').map_or((args, None), |(n, f)| (n, Some(f)));
        out.push_str(&src[copied..at]);
        copied = l.pos;
        let value = if var { get(name.trim()) } else { None };
        match (value, fallback) {
            (Some(v), _) => out.push_str(&v),
            (None, Some(f)) if depth < 32 => out.push_str(&substitute(f, get, depth + 1)?),
            (None, None) if env => out.push_str("0px"),
            _ => return None,
        }
        // Komentarz nie pozwala skleić się sąsiednim tokenom, np. `var(--a)var(--b)`.
        out.push_str("/**/");
    }
}

/// Kolejność warstw `@layer` we wszystkich arkuszach. Reguły samej warstwy wygrywają z jej podwarstwami.
fn layer_ranks(sheets: &[Rc<Sheet>]) -> Vec<Vec<u32>> {
    let mut names: Vec<String> = Vec::new();
    let full = |si: usize, l: &str| if l.contains('\0') { format!("{si}{l}") } else { l.to_owned() };
    for (si, s) in sheets.iter().enumerate() {
        for l in &s.layers {
            let l = full(si, l);
            for (i, _) in l.match_indices('.').chain([(l.len(), "")]) {
                if !names.iter().any(|n| *n == l[..i]) {
                    names.push(l[..i].to_owned());
                }
            }
        }
    }
    let key = |n: &str| -> Vec<usize> {
        let mut k: Vec<usize> = n
            .match_indices('.')
            .chain([(n.len(), "")])
            .map(|(i, _)| names.iter().position(|m| *m == n[..i]).unwrap())
            .collect();
        k.push(usize::MAX);
        k
    };
    let mut sorted: Vec<&String> = names.iter().collect();
    sorted.sort_by_key(|n| key(n));
    let rank = |n: String| sorted.iter().position(|s| **s == n).unwrap() as u32;
    sheets.iter().enumerate().map(|(si, s)| s.layers.iter().map(|l| rank(full(si, l))).collect()).collect()
}

/// Atrybuty prezentacyjne SVG zapisane jako CSS.
fn svg_hints(doc: &Document, n: NodeId) -> String {
    const NAMES: &[&str] = &[
        "fill", "fill-opacity", "fill-rule", "clip-rule", "clip-path", "mask", "stroke", "stroke-opacity", "stroke-width", "stroke-linecap",
        "stroke-linejoin", "stroke-miterlimit", "stroke-dasharray", "stroke-dashoffset", "paint-order", "shape-rendering", "text-anchor",
        "marker-start", "marker-mid", "marker-end", "stop-color", "stop-opacity", "dominant-baseline", "alignment-baseline", "mask-type",
        "color", "opacity", "display", "visibility", "overflow", "transform-origin", "pointer-events", "text-decoration", "direction",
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
        if (sized || NAMES.contains(&name)) && !v.contains([';', '{', '}', '!']) {
            let unit = if sized && v.parse::<f32>().is_ok() { "px" } else { "" };
            out += &format!("{name}:{v}{unit};");
        }
    }
    out
}

/// Dawne atrybuty wyglądu (`bgcolor`, `width`, `align`) zapisane jako CSS.
fn hints(doc: &Document, n: NodeId) -> String {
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
    let color = |v: &str| if v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()) { format!("#{v}") } else { v.trim().to_owned() };
    let table = matches!(tag, "table" | "td" | "th" | "tr" | "thead" | "tbody" | "tfoot" | "col" | "colgroup");
    for (name, v) in doc.attrs(n) {
        match doc.names.str(name) {
            "lang" | "xml:lang" => add("-webkit-locale", &format!("\"{v}\"")),
            "dir" if matches!(v, "rtl" | "ltr") => add("direction", v),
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
            a @ ("width" | "height") if table || matches!(tag, "img" | "iframe" | "video" | "canvas" | "embed" | "object" | "hr" | "input") => {
                if let Some(d) = dim(v).filter(|d| !(table && d == "0px")) {
                    add(a, &d);
                }
            }
            "align" if matches!(tag, "img" | "table" | "iframe" | "object") && matches!(v, "left" | "right") => add("float", v),
            "align" if tag == "table" && v.eq_ignore_ascii_case("center") => add("margin-inline", "auto"),
            "align" if tag != "img" => add("text-align", if v.eq_ignore_ascii_case("center") { "-webkit-center" } else { v }),
            "valign" => add("vertical-align", v),
            "nowrap" if matches!(tag, "td" | "th") => add("white-space", "nowrap"),
            "border" if tag == "table" => {
                let d = dim(v).unwrap_or("1px".into());
                if d != "0px" {
                    add("border", &format!("{d} outset gray"));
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
