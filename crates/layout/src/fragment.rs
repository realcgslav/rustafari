//! Dzielenie gotowego układu między kolumny (css-break).
//!
//! Treść układa się raz, w jednym wysokim pasku o szerokości kolumny. Ten moduł tnie pasek na obszary i przepisuje
//! względne położenia pudełek tak, jakby od razu stały w swoich kolumnach. Tekst nie łamie się ponownie, więc próba
//! innej wysokości kolumn kosztuje tylko przejście po pudełkach. Pudełko przecięte dostaje listę części
//! w `Tree::pieces`, a cała reszta programu widzi zwykłe drzewo.

use crate::{
    block::Layout,
    columns::{Flow, Strip},
    gaps::{Gaps, Mark},
    inline::Frag,
    tree::{Id, Kind, Rule, Widget},
};
use rf_css::{
    Style,
    style::{Break, Clear, Overflow, Position, Size},
};
use std::collections::{HashMap, HashSet};

type Rect = (f32, f32, f32, f32);

pub(crate) const EPS: f32 = 0.01;

/// Część pudełka w jednej kolumnie.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    /// Położenie względem rogu pudełka, czyli jego pierwszej części.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Róg części względem rogu całego pudełka, gdyby nikt go nie przeciął. W poprzek wierszy to miejsce zużyte przez części poprzednie.
    pub skip: (f32, f32),
    /// Pierwszy wiersz i liczba wierszy w tej części.
    pub lines: (u32, u32),
    /// Numer kolumny. Potomkowie przecięci w tym samym miejscu mają ten sam.
    pub port: u32,
}

/// Miejsce w ciągu kolumn: numer obszaru i odległość od jego góry.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub(crate) struct At {
    pub port: usize,
    pub y: f32,
}

/// Jakość miejsca podziału, od najgorszej.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Appeal {
    /// Miejsce niedozwolone, brane tylko wtedy, gdy innego nie ma.
    Last,
    /// Łamie `break-*: avoid`.
    Avoid,
    /// Łamie `orphans` albo `widows`.
    Orphans,
    Perfect,
}

/// Przed czym dzielimy: pudełko (`WHOLE`) albo jego wiersz.
type Spot = (Id, usize);
const WHOLE: usize = usize::MAX;

/// Dlaczego przejście po treści się zatrzymało. Obsługuje to pętla ciągu `flow`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Halt {
    pub flow: usize,
    pub why: Why,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Why {
    /// Zaczyna się wiersz kolumn, którego wysokości jeszcze nie znamy.
    Row,
    /// Treść nie mieści się w próbnej wysokości, a wiadomo już, o ile ją zwiększyć.
    Full,
    /// Dalej jest element na wszystkie kolumny, więc te przed nim trzeba wyrównać.
    Span,
    /// Wcześniej było lepsze miejsce podziału.
    Rewind(Spot),
}

pub(crate) type Res<T> = Result<T, Halt>;

/// Elementy leżące obok siebie w jednym rzędzie flexa, siatki lub tabeli. `y` liczy się od góry kontenera.
#[derive(Clone, Debug)]
pub(crate) struct Band {
    pub y: f32,
    pub h: f32,
    pub items: Vec<Id>,
    /// Górny margines jedynego elementu, gdy elementy stoją jeden pod drugim. Wtedy `y` i `h` go nie obejmują.
    pub margin: Option<f32>,
}

/// Co trzeba wiedzieć o pudełku, zanim się w nie wejdzie. Zależy tylko od paska, więc liczy się raz.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Probe {
    /// Dolny brzeg treści razem z tym, co wystaje.
    reach: f32,
    /// Ile miejsca potrzeba do pierwszego dobrego podziału i do jakiegokolwiek.
    head: f32,
    least: f32,
    /// Dla takiej wysokości warto pominąć kolumny skrócone przez koniec kolumny kontenera wyżej.
    tall: f32,
    /// O ile rośnie treść kolumny, gdy zmieści się w niej początek pudełka.
    want: f32,
    /// W środku jest wymuszony podział, element na wszystkie kolumny albo osobny układ kolumn.
    special: bool,
    /// Czy w środku jest element na wszystkie kolumny. Wysokość w pasku obejmuje wtedy także jego.
    spans: bool,
    /// Ostatnie dobre miejsce podziału w środku, na wypadek gdyby pudełko trafiło do kolumny w całości.
    spot: Option<(Appeal, Spot)>,
    /// Nie da się przeciąć.
    solid: bool,
    before: Break,
    after: Break,
}

/// Nowe położenie pudełka.
pub(crate) struct Entry {
    id: Id,
    /// Ciąg i kolumna, w której się zaczyna.
    port: (usize, usize),
    rel: (f32, f32),
    split: Option<Split>,
    /// Pudełko tu nie sięga, ale sięga jego potomek. Przekształcenie pudełka liczy się wtedy od pustej części,
    /// a `rel` to jej położenie względem rogu.
    empty: bool,
}

impl Entry {
    pub(crate) fn whole(id: Id, flow: usize, at: At, rel: (f32, f32)) -> Entry {
        Entry { id, port: (flow, at.port), rel, split: None, empty: false }
    }
}

#[derive(Default)]
struct Split {
    h: f32,
    pieces: Vec<Piece>,
    /// Przesunięcie każdego wiersza.
    lines: Vec<(f32, f32)>,
}

/// Stan przejścia, wspólny dla jednego ciągu kolumn.
#[derive(Clone, Default)]
pub(crate) struct Cx {
    pub flow: usize,
    /// Najlepsze dotąd miejsce podziału w bieżącej kolumnie.
    pub best: Option<(Appeal, Spot)>,
    pub avoid: bool,
    /// Miejsce zajęte na górze i na dole każdej kolumny, np. przez powtarzane ramki.
    pub top: f32,
    pub bottom: f32,
    /// Kolumna, w której kończy się pudełko z powtarzaną ramką, i ta ramka. Treść, która wystaje dalej, już jej nie omija.
    pub ending: Option<(usize, f32, f32)>,
    /// Elementy pływające: dolna krawędź w pasku, a po podziale początek i koniec.
    pub floats: Vec<(f32, At, At)>,
    /// Góra dalszych kolumn zajęta przez elementy pływające, obok których pudełko się nie mieści.
    pub blocked: Vec<At>,
    /// Ostatnia kolumna przodka, który przycina treść w pionie. Dalej i tak nic nie widać, więc nie ma co tworzyć kolumn.
    pub last: Option<usize>,
    /// Czy wolno wejść do kolumn, których zwykła treść nie użyła, bo rząd zamknął element na całą szerokość.
    pub spare: bool,
    /// Początek pudełka, w którym jesteśmy, i jego lewa krawędź.
    pub owner: (At, f32),
}

impl Cx {
    pub fn of(flow: usize) -> Cx {
        Cx { flow, ..Cx::default() }
    }

    /// Miejsce zajęte na górze i na dole kolumny.
    fn edges(&self, port: usize) -> (f32, f32) {
        match self.ending {
            Some((last, t, b)) if port >= last => (if port > last { self.top - t } else { self.top }, self.bottom - b),
            _ => (self.top, self.bottom),
        }
    }
}

/// Wszystko, co dotyczy kolumn. Strona bez nich nie alokuje tu niczego.
#[derive(Default)]
pub(crate) struct Flows {
    /// Czy układamy właśnie pasek, który potnie ktoś wyżej.
    pub inside: bool,
    /// Wolne miejsce nad układanym właśnie blokiem, w które mogą wejść dopiski jego pierwszego wiersza.
    pub room: f32,
    /// Szerokość dla `column-span: all`.
    pub span: Option<f32>,
    /// Najmniejsza i największa szerokość takich elementów, zbierana przy mierzeniu kontenera.
    pub spanning: Option<(f32, f32)>,
    pub strips: HashMap<Id, Strip>,
    /// Położenie, jakie pudełko miałoby bez elementów pływających, które zepchnęły je niżej.
    pub pushed: HashMap<Id, f32>,
    /// O ile `align-content` przesunęło treść bloku.
    pub aligned: HashMap<Id, f32>,
    /// Elementy na wszystkie kolumny, które rzeczywiście leżą w kontekście kontenera.
    pub spanners: HashSet<Id>,
    pub bands: HashMap<Id, Vec<Vec<Band>>>,
    /// Odstępy z liniami, a po podziale kontenera same linie.
    pub gaps: HashMap<Id, Gaps>,
    pub ruled: HashMap<Id, Vec<Rule>>,
    pub list: Vec<Flow>,
    pub plan: Vec<Entry>,
    pub probes: HashMap<Id, Probe>,
    pub spots: HashSet<Spot>,
    /// Czy przestać szukać lepszych miejsc podziału, bo poprzednie poprawki się zapętliły.
    pub stubborn: bool,
    pub cx: Cx,
    /// Elementy pozycjonowane, które czekają na swój obszar odniesienia.
    pub pending: Vec<Pending>,
    /// Te, które go w kolumnach znalazły i są już ułożone, z położeniem w pasku.
    pub settled: HashMap<Id, (f32, f32)>,
    /// Whether columns are being laid out, on any level. They look for such elements in all their content.
    pub cut: bool,
    pub jobs: Vec<Job>,
}

/// Element wyjęty z przepływu i miejsce, w którym by stał.
#[derive(Clone, Copy)]
pub(crate) struct Pending {
    id: Id,
    flow: usize,
    /// Rodzic: jego początek, lewa krawędź i róg pierwszej części.
    parent: (At, f32),
    corner: (f32, f32),
    at: At,
    x: f32,
}

/// Pudełko w kolumnach, które jest obszarem odniesienia dla elementów pozycjonowanych.
#[derive(Clone, Copy)]
pub(crate) struct Job {
    id: Id,
    flow: usize,
    /// Obszar wewnątrz ramek: początek, lewa krawędź, szerokość i łączna wysokość części.
    at: At,
    x: f32,
    w: f32,
    h: f32,
    last: Option<usize>,
}

/// Wynik ułożenia treści: koniec po podziale i w pasku.
struct Done {
    at: At,
    orig: f32,
    /// Dolny margines ostatniego dziecka, który nie połączył się z niczym.
    margin: f32,
    lines: Vec<(f32, f32)>,
    /// Kolumna każdego wiersza.
    ports: Vec<usize>,
}

fn forces(b: Break) -> bool {
    matches!(b, Break::Column | Break::Always | Break::All)
}

fn avoids(b: Break) -> bool {
    matches!(b, Break::Avoid | Break::AvoidColumn)
}

/// Łączy wartości spotykające się w jednym miejscu: wymuszenie wygrywa z unikaniem.
fn join(a: Break, b: Break) -> Break {
    if forces(b) || !forces(a) && avoids(b) { b } else { a }
}

/// Dokłada miejsce przed pudełkiem `next` do najlepszego dotąd.
fn later_spot(best: Option<(Appeal, Spot)>, between: Break, next: Id) -> Option<(Appeal, Spot)> {
    let appeal = if avoids(between) { Appeal::Avoid } else { Appeal::Perfect };
    if best.is_none_or(|b| appeal >= b.0) { Some((appeal, (next, WHOLE))) } else { best }
}

fn later(a: At, b: At) -> At {
    if b > a { b } else { a }
}

/// Czy środka pudełka lepiej nie dzielić.
fn whole(s: &Style) -> bool {
    avoids(s.rare.break_inside)
}

impl Layout<'_> {
    /// Czy pudełko trafia do kolumny tylko w całości.
    pub(crate) fn solid(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        let s = &b.style;
        matches!(b.kind, Kind::Replaced | Kind::Turn(_))
            || matches!(s.overflow_y, Overflow::Auto | Overflow::Scroll | Overflow::Hidden)
            || s.rare.contain.size
            || !matches!(b.widget, Widget::None | Widget::Fieldset | Widget::Legend)
            || self.tree.is_inline_level(id)
    }

    /// Element na wszystkie kolumny bieżącego paska.
    pub(crate) fn spans(&self, id: Id) -> bool {
        self.tree.boxes[id].style.rare.column_span_all && self.flows.span.is_some() && !self.tree.is_float(id) && !self.tree.is_out_of_flow(id)
    }

    /// Element na wszystkie kolumny, w trakcie układania paska albo już po nim.
    pub(crate) fn spanner(&self, id: Id) -> bool {
        self.spans(id) || self.tree.boxes[id].style.rare.column_span_all && self.flows.spanners.contains(&id)
    }

    /// Dzieci układane jedno pod drugim, od góry.
    fn stack(&self, id: Id) -> Vec<Id> {
        let b = &self.tree.boxes[id];
        if !matches!(b.kind, Kind::Table | Kind::RowGroup) {
            return b.children.clone();
        }
        let mut v: Vec<Id> = b.children.iter().copied().filter(|&c| matches!(self.tree.boxes[c].kind, Kind::RowGroup | Kind::Row)).collect();
        v.sort_by(|a, b| self.tree.boxes[*a].y.total_cmp(&self.tree.boxes[*b].y));
        v
    }

    /// Rzędy kontenera, którego dzieci leżą obok siebie. Kolumny flexa dają kilka niezależnych ciągów.
    fn bands(&self, id: Id) -> Option<Vec<Vec<Band>>> {
        let b = &self.tree.boxes[id];
        let flow = || b.children.iter().copied().filter(|&c| !self.tree.is_out_of_flow(c));
        match b.kind {
            Kind::Row => Some(vec![vec![Band { y: 0.0, h: b.h, items: flow().collect(), margin: None }]]),
            Kind::Flex => Some(self.flows.bands.get(&id).cloned().unwrap_or_default()),
            Kind::Grid => {
                // Rząd to elementy, które zachodzą na siebie w pionie.
                let mut items: Vec<(f32, f32, Id)> = flow().map(|c| (&self.tree.boxes[c], c)).map(|(b, c)| (b.y - b.margin.top, b.y + b.h + b.margin.bottom, c)).collect();
                items.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut out: Vec<Band> = Vec::new();
                for (a, b, c) in items {
                    match out.last_mut() {
                        Some(l) if a < l.y + l.h - EPS || (a - l.y).abs() < EPS => {
                            l.h = l.h.max(b - l.y);
                            l.items.push(c);
                        }
                        _ => out.push(Band { y: a, h: b - a, items: vec![c], margin: None }),
                    }
                }
                Some(vec![out])
            }
            _ => None,
        }
    }

    pub(crate) fn probe(&mut self, id: Id) -> Probe {
        if let Some(p) = self.flows.probes.get(&id) {
            return *p;
        }
        let b = &self.tree.boxes[id];
        let (h, style, kind, edge) = (b.h, b.style.clone(), b.kind.clone(), b.border.top + b.padding.top);
        let r = &style.rare;
        let mut p = Probe { reach: h, head: 0.0, least: 0.0, tall: 0.0, want: 0.0, special: self.flows.strips.contains_key(&id), spans: false, spot: None, solid: self.solid(id), before: r.break_before, after: r.break_after };
        if p.solid {
            (p.head, p.least) = (h, h);
        } else if kind == Kind::Lines {
            let lines: Vec<(f32, f32)> = b.lines.iter().map(|l| (l.y, l.y + l.h)).collect();
            if let (Some(first), Some(last)) = (lines.first(), lines.last()) {
                let (o, w) = (r.orphans as usize, r.widows as usize);
                p.least = first.1;
                p.head = if lines.len() < o + w { last.1 } else { lines[o - 1].1 };
                p.reach = p.reach.max(last.1);
                p.spot = (lines.len() >= o + w).then(|| (Appeal::Perfect, (id, lines.len() - w)));
            }
            let mut floats = self.loose_children(id);
            floats.retain(|&c| self.tree.is_float(c));
            p.special |= self.absolutes(id);
            for c in floats {
                let q = self.probe(c);
                p.reach = p.reach.max(self.tree.boxes[c].y + q.reach);
                p.special |= q.special;
            }
        } else if let Some(lanes) = self.bands(id) {
            p.special |= self.absolutes(id);
            for lane in &lanes {
                p.spot = None;
                let mut last = Break::Auto;
                for (i, band) in lane.iter().enumerate() {
                    let mut before = Break::Auto;
                    let mut after = Break::Auto;
                    for &c in &band.items {
                        let (q, y) = (self.probe(c), self.tree.boxes[c].y);
                        if i == 0 && band.margin.is_some_and(|m| m > EPS) {
                            // Margines pierwszego elementu może przejść do następnej kolumny.
                            (p.head, p.least) = (edge, edge);
                        } else if i == 0 {
                            p.head = p.head.max(y + q.head);
                            p.least = p.least.max(y + q.least);
                        }
                        p.reach = p.reach.max(y + q.reach);
                        p.special |= q.special;
                        before = join(before, q.before);
                        after = join(after, q.after);
                    }
                    if i == 0 {
                        p.before = join(p.before, before);
                    } else {
                        p.spot = later_spot(p.spot, join(last, before), band.items[0]);
                    }
                    p.special |= i > 0 && forces(join(last, before));
                    last = after;
                }
                p.after = join(p.after, last);
            }
        } else {
            let mut last: Option<Break> = None;
            for c in self.stack(id) {
                if self.tree.is_out_of_flow(c) {
                    p.special = true;
                    continue;
                }
                if self.spanner(c) {
                    let own = &self.tree.boxes[c].style.rare;
                    if last.is_none() {
                        p.before = join(p.before, own.break_before);
                    }
                    (p.special, p.spans, last) = (true, true, Some(own.break_after));
                    continue;
                }
                let (q, y) = (self.probe(c), self.tree.boxes[c].y);
                p.reach = p.reach.max(y + q.reach);
                p.special |= q.special;
                p.spans |= q.spans;
                if self.tree.is_float(c) {
                    continue;
                }
                match last {
                    None => {
                        p.before = join(p.before, q.before);
                        // Między elementem pływającym a treścią zepchniętą pod niego też wolno dzielić.
                        (p.head, p.least) = match self.flows.pushed.get(&c) {
                            Some(&top) => (top, top),
                            None => (y + q.head, y + q.least),
                        };
                    }
                    Some(l) => {
                        p.special |= forces(join(l, q.before));
                        p.spot = later_spot(p.spot, join(l, q.before), c);
                    }
                }
                p.spot = q.spot.filter(|s| p.spot.is_none_or(|t| s.0 >= t.0)).or(p.spot);
                last = Some(q.after);
            }
            p.after = join(p.after, last.unwrap_or(Break::Auto));
        }
        if r.contain.layout {
            // Wymuszone złamanie z odciętego wnętrza nie wychodzi na zewnątrz.
            (p.before, p.after) = (r.break_before, r.break_after);
        }
        if !p.solid && whole(&style) {
            (p.head, p.spot) = (p.reach, None);
        } else if matches!(&style.height, Size::Len(l) if !l.has_percent()) && !p.solid && !matches!(kind, Kind::Cell { .. } | Kind::Row) {
            // Treść wystająca z pudełka o stałej wysokości nie przenosi go do następnej kolumny.
            (p.head, p.least) = (p.head.min(h), p.least.min(h));
        }
        p.want = if p.head > 0.0 { p.head } else { h };
        // Pudełko, które ma wysokość, nie zaczyna się na samym dole kolumny, a jego górna krawędź się nie dzieli.
        let least = if p.spans { 0.0 } else { h.min(edge.max(0.1)) };
        (p.head, p.least) = (p.head.max(least), p.least.max(least));
        p.tall = if whole(&style) || kind == Kind::Lines { p.head } else { p.least };
        self.flows.probes.insert(id, p);
        p
    }

    fn absolutes(&self, id: Id) -> bool {
        let kids = if self.tree.boxes[id].kind == Kind::Lines { self.loose_children(id) } else { self.tree.boxes[id].children.clone() };
        kids.into_iter().any(|c| self.tree.is_out_of_flow(c))
    }

    // --- Ruch po ciągu kolumn ---

    fn flow(&self) -> &Flow {
        &self.flows.list[self.flows.cx.flow]
    }

    /// Położenie miejsca względem treści najwyższego kontenera kolumn.
    pub(crate) fn point(&self, flow: usize, at: At) -> (f32, f32) {
        let p = &self.flows.list[flow].ports[at.port];
        (p.x, p.y + at.y)
    }

    fn room(&self, at: At) -> f32 {
        self.room_in(&self.flows.cx, at)
    }

    pub(crate) fn room_in(&self, cx: &Cx, at: At) -> f32 {
        if cx.last == Some(at.port) { f32::INFINITY } else { self.flows.list[cx.flow].ports[at.port].h - cx.edges(at.port).1 - at.y }
    }

    fn at_top(&self, at: At) -> bool {
        at.y <= self.flows.cx.edges(at.port).0 + EPS
    }

    /// Skąd zaczyna się treść w kolumnie.
    fn top_of(&self, port: usize) -> f32 {
        let cx = &self.flows.cx;
        cx.blocked.iter().filter(|b| b.port == port).map(|b| b.y).fold(cx.edges(port).0, f32::max)
    }

    /// Czy na niższej kolumnie nic nie zyskamy: ta zaczyna się dopiero tutaj i żadna dalsza nie będzie wyższa.
    fn stuck(&self, at: At) -> bool {
        self.at_top(at) && !self.squeezed(self.flows.cx.flow, at.port)
    }

    /// Góra następnej kolumny.
    pub(crate) fn next_port(&mut self, at: At) -> Res<At> {
        let f = self.flows.cx.flow;
        if self.flows.cx.last == Some(at.port) {
            return Ok(At { y: at.y.max(self.flows.list[f].ports[at.port].h), ..at });
        }
        if at.port + 1 == self.flows.list[f].ports.len() {
            self.grow(f)?;
        }
        let next = (at.port + 1..).find(|&p| self.flows.cx.spare || !self.flow().ports[p].spare).unwrap();
        self.flows.list[f].ports[next].idle = false;
        Ok(At { port: next, y: self.top_of(next) })
    }

    /// Następna kolumna, w której zmieści się `need` pikseli. Pomija te, które skrócił koniec kolumny kontenera wyżej.
    fn next_fit(&mut self, at: At, need: f32) -> Res<At> {
        let p = &self.flow().ports[at.port];
        if p.col == 0 && p.end <= 0.0 && self.at_top(at) && at.port + 1 == self.flow().ports.len() && need > self.room(at) + EPS && self.squeezed(self.flows.cx.flow, at.port) {
            // Cały rząd jest za niski, więc nie zostaje po nim nic, nawet tło pudełek.
            let flow = self.flows.cx.flow;
            self.flows.list[flow].ports[at.port].cut = Some(0.0);
            return self.skip_row(at);
        }
        let mut at = self.next_port(at)?;
        while need > self.room(at) + EPS && !self.stuck(at) && self.flows.cx.last != Some(at.port) {
            at = self.next_port(at)?;
        }
        Ok(at)
    }

    /// Miejsce o `d` pikseli dalej, z pominięciem przerw między kolumnami.
    pub(crate) fn advance(&mut self, at: At, d: f32) -> Res<At> {
        self.stretch(at, d, 0.0)
    }

    /// Jak `advance`, ale tylko patrzy: nie tworzy kolumn, a za ostatnią się zatrzymuje.
    pub(crate) fn follow(&self, mut at: At, mut d: f32) -> At {
        let count = self.flow().ports.len();
        while d.is_finite() && d > self.room(at) + EPS && at.port + 1 < count {
            d -= self.room(at).max(0.0);
            at = At { port: at.port + 1, y: self.top_of(at.port + 1) };
        }
        At { y: at.y + d.min(self.room(at).max(0.0)), ..at }
    }

    /// Dno kolumny to dla następnej treści początek kolejnej.
    pub(crate) fn top_after(&self, at: At) -> At {
        let ends = self.room(at) <= EPS && at.port + 1 < self.flow().ports.len();
        if ends { At { port: at.port + 1, y: self.top_of(at.port + 1) } } else { at }
    }

    /// Jak `advance`, ale każda następna kolumna zużywa jeszcze `per` pikseli.
    fn stretch(&mut self, mut at: At, mut d: f32, per: f32) -> Res<At> {
        while d > self.room(at) + EPS {
            // Kolumna bez miejsca, np. pod za wysoką ramką, nie zatrzymuje ruchu na zawsze.
            let room = self.room(at).max(0.0);
            if room == 0.0 && self.at_top(at) && self.flows.cx.top + self.flows.cx.bottom > 0.0 {
                break;
            }
            self.short(at.port, d - room);
            d = (d - room - per).max(0.0);
            at = self.next_port(at)?;
        }
        Ok(At { y: at.y + d, ..at })
    }

    fn used(&mut self, at: At) {
        let f = &mut self.flows.list[self.flows.cx.flow];
        let p = &mut f.ports[at.port];
        p.end = p.end.max(at.y);
    }

    fn short(&mut self, port: usize, by: f32) {
        let f = &mut self.flows.list[self.flows.cx.flow];
        if by > EPS && f.ports[port].row == f.decided.len() {
            f.short = f.short.min(by);
        }
    }

    fn rewind<T>(&self, spot: Spot) -> Res<T> {
        Err(Halt { flow: self.flows.cx.flow, why: Why::Rewind(spot) })
    }

    fn offer(&mut self, appeal: Appeal, spot: Spot) {
        let best = &mut self.flows.cx.best;
        if appeal > Appeal::Last && best.is_none_or(|b| appeal >= b.0) {
            *best = Some((appeal, spot));
        }
    }

    /// Miejsce potrzebne na początek pudełka, przed którym lepiej nie dzielić. Środka, którego też lepiej nie dzielić,
    /// szkoda, gdy wcześniej było dobre miejsce.
    fn need(&self, id: Id, p: &Probe) -> f32 {
        let better = !self.flows.stubborn && self.flows.cx.best.is_some_and(|b| b.0 > Appeal::Avoid);
        if better && whole(&self.tree.boxes[id].style) { p.head } else { p.least }
    }

    /// Decyduje, czy przed `spot` jest podział. `need` to miejsce potrzebne na początek tego, co dalej.
    /// Zwraca miejsce, od którego treść się zaczyna, i czy doszło do podziału.
    fn gate(&mut self, spot: Spot, cur: At, gap: f32, (need, want, tall): (f32, f32, f32), appeal: Appeal) -> Res<(At, bool)> {
        let appeal = if self.flows.cx.avoid && appeal > Appeal::Avoid { Appeal::Avoid } else { appeal };
        let pos = At { y: cur.y + gap, ..cur };
        let stuck = gap <= EPS && self.stuck(cur);
        if !stuck && self.flows.spots.contains(&spot) {
            self.flows.cx.best = None;
            return Ok((self.next_fit(cur, tall)?, true));
        }
        let room = self.room(pos);
        // To, co ma wysokość, nie zaczyna się na samym dole kolumny.
        if need <= room + EPS || stuck {
            if !self.at_top(cur) {
                self.offer(appeal, spot);
            }
            return Ok((pos, false));
        }
        self.short(cur.port, want.max(need) - room);
        if let Some((a, better)) = self.flows.cx.best
            && a > appeal
            && !self.flows.stubborn
        {
            return self.rewind(better);
        }
        self.flows.cx.best = None;
        self.broken(cur.port, appeal);
        let tall = if self.tree.boxes[spot.0].kind == Kind::Lines && self.flow().violated { 0.0 } else { tall };
        Ok((self.next_fit(cur, tall)?, true))
    }

    /// Notuje podział w gorszym miejscu. Wyższa kolumna może go uniknąć.
    fn broken(&mut self, port: usize, appeal: Appeal) {
        let f = &mut self.flows.list[self.flows.cx.flow];
        let row = f.ports[port].row;
        f.violated |= appeal < Appeal::Perfect && row == f.decided.len();
        f.starved |= appeal < Appeal::Perfect && f.rows[row].bound;
    }

    // --- Układanie ---

    /// Ustawia pudełko od miejsca `at`. `x` to jego lewa krawędź względem kolumny, `base` róg rodzica,
    /// a `oy` położenie góry w pasku. Zwraca miejsce pod dolną krawędzią.
    pub(crate) fn place(&mut self, id: Id, at: At, x: f32, base: (f32, f32), oy: f32) -> Res<At> {
        let p = self.probe(id);
        let flow = self.flows.cx.flow;
        let corner = self.point(flow, at);
        let corner = (corner.0 + x, corner.1);
        let rel = (corner.0 - base.0, corner.1 - base.1);
        let (h, style) = (self.tree.boxes[id].h, self.tree.boxes[id].style.clone());
        let known = p.spot.is_none() || self.flows.spots.is_empty();
        // Element pływający, który wystaje z pudełka, wpływa też na to, co stoi za nim.
        let contained = p.reach <= h + EPS || self.isolates(id);
        if p.solid || !p.special && known && contained && p.reach <= self.room(at) + EPS {
            if let Some((appeal, spot)) = p.spot {
                self.offer(if self.flows.cx.avoid { appeal.min(Appeal::Avoid) } else { appeal }, spot);
            }
            if p.solid {
                self.escape(id, at, x, corner);
            }
            if p.solid && p.reach > self.room(at) + EPS {
                // Niepodzielna treść wystaje poza kolumnę, a pudełka wokół niej razem z nią.
                let port = &mut self.flows.list[flow].ports[at.port];
                port.h = port.h.max(at.y + p.reach + self.flows.cx.bottom);
            }
            let f = &mut self.flows.list[flow];
            if p.solid || whole(&style) {
                f.tallest = f.tallest.max(h);
            }
            if f.trial.measures() {
                self.tallest_line(id);
            }
            self.flows.plan.push(Entry::whole(id, flow, at, rel));
            self.used(At { y: at.y + p.reach, ..at });
            return Ok(At { y: at.y + h, ..at });
        }
        let slot = self.flows.plan.len();
        self.flows.plan.push(Entry::whole(id, flow, at, rel));
        let b = &self.tree.boxes[id];
        let (border, padding, kind) = (b.border, b.padding, b.kind.clone());
        let (before, after) = (border.top + padding.top, border.bottom + padding.bottom);
        // Powtarzana ramka zabiera miejsce w każdej kolumnie.
        let clone = style.rare.decoration_clone;
        let outer = self.flows.cx.clone();
        let edge = if clone { (before, after) } else { (0.0, 0.0) };
        self.flows.cx.avoid |= whole(&style);
        self.flows.cx.owner = (at, x);
        if self.isolates(id) {
            self.flows.cx.floats.clear();
        }
        let start = if clone { At { y: at.y + before, ..at } } else { self.advance(at, before)? };
        self.flows.cx.top += edge.0;
        self.flows.cx.bottom += edge.1;
        let mut ending = None;
        if clone && matches!(&style.height, Size::Len(l) if !l.has_percent()) && !matches!(kind, Kind::Cell { .. } | Kind::Row) {
            let end = self.stretch(start, h - before - after, if style.border_box { before + after } else { 0.0 })?;
            self.flows.cx.ending = self.flows.cx.ending.or(Some((end.port, before, after)));
            ending = Some(end);
        }
        let clips = style.overflow_y != Overflow::Visible || style.rare.contain.paint;
        let (outer_last, jobs, seen) = (self.flows.cx.last, self.flows.jobs.len(), self.flow().ports.len());
        if clips && matches!(style.height, Size::Len(_)) && !matches!(kind, Kind::Cell { .. } | Kind::Row) {
            self.flows.cx.last = Some(self.advance(start, h - before - after)?.port);
        }
        let done = if self.flows.strips.contains_key(&id) {
            let (at, lines) = self.nested_columns(id, start, x, corner)?;
            Done { at, orig: h - after, margin: 0.0, lines, ports: Vec::new() }
        } else {
            self.contents(id, start, x, corner, oy)?
        };
        // Koniec pudełka: wysokość z CSS liczy się razem z przerwami, a wynikająca z treści rośnie.
        let content = h - before - after;
        let trailing = h - after - done.orig;
        let cell = matches!(kind, Kind::Cell { .. } | Kind::Row);
        let given = match &style.height {
            Size::Len(l) => !l.has_percent() || trailing.abs() > EPS,
            _ => style.aspect_ratio.is_some(),
        };
        let fixed = !cell && (trailing < -EPS || given && !(self.tree.boxes[id].item && style.flex_basis != Size::Auto));
        let mut end = if let Some(end) = ending {
            end
        } else if fixed {
            self.advance(start, content)?
        } else {
            let margin = trailing.min(done.margin).max(0.0);
            let mut end = done.at;
            end.y += margin.min(self.room(end).max(0.0));
            if self.isolates(id) {
                end = self.flows.cx.floats.iter().map(|f| f.2).fold(end, later);
            }
            if trailing > margin + EPS {
                let least = self.advance(start, content)?;
                end = later(end, least);
            }
            if let Size::Len(l) = &style.max_height
                && !l.has_percent()
            {
                let most = l.resolve(0.0) - if style.border_box { before + after } else { 0.0 };
                let most = self.advance(start, most.max(0.0))?;
                end = if end > most { most } else { end };
            }
            if let Size::Len(l) = &style.min_height
                && !l.has_percent()
            {
                let least = l.resolve(0.0) - if style.border_box { before + after } else { 0.0 };
                let least = self.advance(start, least.max(0.0))?;
                end = later(end, least);
            }
            end
        };
        if !clone && !fixed && after > 0.0 && trailing <= done.margin + EPS && done.at.port == end.port && !self.at_top(end) && self.room(end) < after - EPS {
            // Między ostatnim dzieckiem a dolną krawędzią nie ma dobrego miejsca podziału.
            self.short(end.port, after - self.room(end));
            match self.flows.cx.best {
                Some((_, better)) if !self.flows.stubborn => return self.rewind(better),
                _ => self.broken(end.port, Appeal::Last),
            }
        }
        let own = end;
        if let Some(cut) = (start.port..done.at.port).rev().find(|&i| self.flow().ports[i].cut.is_some()) {
            // Element na całą szerokość zamknął rząd, więc dalszy ciąg jest już pod nim.
            let row = self.flow().ports[cut].row;
            if let Some(next) = self.flow().ports.iter().position(|p| p.row > row) {
                end = later(end, At { port: next, y: 0.0 });
            }
        }
        let floats = std::mem::take(&mut self.flows.cx.floats);
        // Dobre miejsca podziału w środku liczą się też dla tego, co stoi dalej, o ile są w tej samej kolumnie.
        let best = match () {
            _ if done.at.port == end.port => self.flows.cx.best,
            _ if end.port == at.port => outer.best,
            _ => None,
        };
        self.flows.cx = outer;
        self.flows.cx.best = best;
        if !self.isolates(id) {
            self.flows.cx.floats = floats;
        }
        end = if clone { At { y: end.y + after, ..end } } else { self.advance(end, after)? };
        self.used(end);
        if whole(&style) && end.port != at.port {
            self.broken(at.port, Appeal::Avoid);
            let f = &mut self.flows.list[flow];
            f.tallest = f.tallest.max(h);
        }
        if clips {
            for p in self.flows.list[flow].ports.iter_mut().skip(seen.max(end.port + 1)) {
                (p.idle, p.end) = (true, 0.0);
            }
            for j in self.flows.jobs[jobs..].iter_mut().filter(|j| j.flow == flow) {
                j.last = Some(j.last.map_or(end.port, |l| l.min(end.port)));
            }
        }
        let last = if clips { Some(outer_last.map_or(end.port, |l| l.min(end.port))) } else { outer_last };
        let mut split = self.split(at, end, done.lines, &done.ports);
        if fixed && own.port < end.port {
            // Ustalona wysokość skończyła się przed ostatnim elementem na wszystkie kolumny. Dalej pudełko już tylko trzyma treść.
            split.h = 0.0;
            for p in &mut split.pieces {
                p.skip.1 = split.h;
                if p.port as usize >= own.port {
                    let left = own.y + after - if own.port == at.port { at.y } else { self.top_of(own.port) };
                    p.h = if p.port as usize == own.port { p.h.min(left) } else { 0.0 };
                }
                split.h += p.h;
            }
        }
        if style.anchors() {
            let at = At { y: at.y + border.top, ..at };
            self.flows.jobs.push(Job { id, flow, at, x: x + border.left, w: self.tree.boxes[id].w - border.h(), h: split.h - border.v(), last });
        }
        self.flows.plan[slot].split = Some(split);
        Ok(end)
    }

    fn set_height(&mut self, port: usize, h: f32) {
        self.flows.list[self.flows.cx.flow].ports[port].h = h;
    }

    /// Wydłuża ustawione już pudełko do miejsca `to`.
    fn extend(&mut self, slot: usize, from: At, to: At) {
        let id = self.flows.plan[slot].id;
        let count = self.tree.boxes[id].lines.len();
        let (lines, ports) = match self.flows.plan[slot].split.take() {
            Some(s) => (s.lines, s.pieces.iter().flat_map(|p| std::iter::repeat_n(p.port as usize, (p.lines.1 - p.lines.0) as usize)).collect()),
            None => (Vec::new(), vec![from.port; count]),
        };
        self.flows.plan[slot].split = Some(self.split(from, to, lines, &ports));
    }

    /// Najwyższy wiersz też wyznacza najmniejszą wysokość kolumny.
    fn tallest_line(&mut self, id: Id) {
        let mut stack = vec![id];
        let mut most = 0.0f32;
        while let Some(i) = stack.pop() {
            let b = &self.tree.boxes[i];
            most = b.lines.iter().map(|l| l.h).fold(most, f32::max);
            if self.solid(i) || whole(&b.style) {
                most = most.max(b.h);
            } else {
                stack.extend(b.children.iter().filter(|&&c| !self.tree.is_out_of_flow(c)));
            }
        }
        let f = &mut self.flows.list[self.flows.cx.flow];
        f.tallest = f.tallest.max(most);
    }

    /// Części pudełka, które ciągnie się od `start` do `end`.
    fn split(&self, start: At, end: At, lines: Vec<(f32, f32)>, ports: &[usize]) -> Split {
        let f = self.flow();
        let (first, cx) = (&f.ports[start.port], &self.flows.cx);
        let mut out = Split { lines, ..Split::default() };
        for i in (start.port..=end.port).filter(|&i| cx.spare || !f.ports[i].spare) {
            let p = &f.ports[i];
            let y0 = if i == start.port { start.y } else { self.top_of(i) };
            let y1 = if i == end.port { end.y } else { p.cut.unwrap_or(p.h - cx.bottom) };
            let h = (y1 - y0).max(0.0);
            let from = ports.partition_point(|&p| p < i) as u32;
            let to = ports.partition_point(|&p| p <= i) as u32;
            out.pieces.push(Piece { x: p.x - first.x, y: p.y + y0 - first.y - start.y, w: 0.0, h, skip: (0.0, out.h), lines: (from, to), port: i as u32 });
            out.h += h;
        }
        out
    }

    /// Układa treść pudełka od miejsca `cur`, w którym zaczyna się jego obszar treści.
    pub(crate) fn contents_at(&mut self, id: Id, cur: At, x: f32, corner: (f32, f32), oy: f32) -> Res<(At, Vec<(f32, f32)>)> {
        let d = self.contents(id, cur, x, corner, oy)?;
        let mut end = d.at;
        end.y += d.margin.max(0.0).min(self.room(end).max(0.0));
        self.used(end);
        Ok((self.flows.cx.floats.iter().map(|f| f.2).fold(end, later), d.lines))
    }

    fn contents(&mut self, id: Id, cur: At, x: f32, corner: (f32, f32), oy: f32) -> Res<Done> {
        if self.tree.boxes[id].kind == Kind::Lines {
            return self.lines(id, cur, x, corner, oy);
        }
        match self.bands(id) {
            Some(lanes) => self.lanes(id, lanes, cur, x, corner, oy),
            None => self.blocks(id, cur, x, corner, oy),
        }
    }

    /// Skąd liczyć odstęp pierwszego dziecka. Treść wyrównana przez `align-content` zaczyna się niżej tylko w całym pudełku.
    fn content_top(&self, id: Id) -> f32 {
        let b = &self.tree.boxes[id];
        b.border.top + b.padding.top + self.flows.aligned.get(&id).copied().unwrap_or(0.0)
    }

    /// Pudełka jedno pod drugim.
    fn blocks(&mut self, id: Id, mut cur: At, x: f32, corner: (f32, f32), oy: f32) -> Res<Done> {
        let mut orig = self.content_top(id);
        let (mut first, mut last, mut margin) = (true, Break::Auto, 0.0);
        // Czy tuż przed nami stoi element na wszystkie kolumny.
        let mut spanned = false;
        let legend = self.tree.legend(id);
        for c in self.stack(id) {
            let b = &self.tree.boxes[c];
            let (cx, cy, ch) = (b.x, b.y, b.h);
            let top = self.flows.pushed.get(&c).copied();
            let pushed = top.is_some();
            let gap = top.unwrap_or(cy) - orig;
            if self.tree.is_out_of_flow(c) {
                let at = At { y: cur.y + gap, ..cur };
                self.note(c, at, x + cx, corner);
                continue;
            }
            if self.tree.is_float(c) {
                let m = b.margin.top;
                let mut at = At { y: cur.y + gap - if pushed { 0.0 } else { m }, ..cur };
                if pushed {
                    at = self.below_floats(at, oy + cy - m);
                }
                self.float(c, at, x + cx, corner, oy + cy)?;
                continue;
            }
            if legend == Some(c) && self.flows.strips.contains_key(&id) {
                // Kolumny zaczynają się dopiero pod legendą, a ona leży obok nich, w kontenerze.
                let flow = self.flows.cx.flow;
                self.flows.plan.push(Entry::whole(c, flow, cur, (cx, cy)));
                orig += self.under_legend(id);
                continue;
            }
            if legend == Some(c) {
                self.place(c, At { y: cur.y + gap, ..cur }, x + cx, corner, oy + cy)?;
                orig = orig.max(cy + ch + self.tree.boxes[c].margin.bottom);
                continue;
            }
            if self.spanner(c) {
                let rare = &self.tree.boxes[c].style.rare;
                let (between, after) = (join(last, rare.break_before), rare.break_after);
                cur = self.span(c, cur, corner, forces(between) && !first)?;
                self.flows.cx.best = None;
                (orig, first, last, margin, spanned) = (cy + ch, false, after, 0.0, true);
                continue;
            }
            // Marginesy dwóch elementów na wszystkie kolumny łączą się tylko wtedy, gdy nic ich nie rozdziela.
            let flow = self.flows.cx.flow;
            self.flows.list[flow].margin = 0.0;
            let p = self.probe(c);
            let between = join(last, p.before);
            if forces(between) && std::mem::take(&mut spanned) {
                cur = self.skip_row(cur)?;
                last = Break::Auto;
            }
            let between = join(last, p.before);
            let mut gap = gap;
            let beside = pushed && self.tree.boxes[c].style.clear == Clear::None;
            if beside {
                self.flows.cx.blocked = self.blocked(oy + cy);
            }
            if pushed && !(forces(between) && !first) {
                let at = At { y: cur.y + gap, ..cur };
                let at = if beside { At { y: at.y.max(self.top_of(at.port)), ..at } } else { self.below_floats(at, oy + cy) };
                if at.port != cur.port {
                    self.flows.cx.best = None;
                }
                (cur, gap) = (at, 0.0);
            }
            let (at, _) = if forces(between) && !first {
                self.flows.cx.best = None;
                let mut at = self.next_port(cur)?;
                let own = &self.tree.boxes[id];
                let width = own.w - own.border.h() - own.padding.h();
                at.y += self.margin_above(c, width);
                (at, true)
            } else {
                let appeal = if first && !pushed {
                    Appeal::Last
                } else if avoids(between) {
                    Appeal::Avoid
                } else {
                    Appeal::Perfect
                };
                // Przeniesienie samego pierwszego dziecka zostawiłoby pustego rodzica, więc niepodzielne raczej wystaje.
                if appeal == Appeal::Last && p.solid && !self.stuck(cur) {
                    (At { y: cur.y + gap, ..cur }, false)
                } else {
                    self.gate((c, WHOLE), cur, gap, (if appeal == Appeal::Perfect { p.head } else { self.need(c, &p) }, p.want, p.tall), appeal)?
                }
            };
            cur = self.place(c, at, x + cx, corner, oy + cy)?;
            if beside {
                self.flows.cx.blocked.clear();
            }
            (orig, first, last) = (cy + ch, false, p.after);
            margin = self.margin_below(c);
        }
        Ok(Done { at: cur, orig, margin, lines: Vec::new(), ports: Vec::new() })
    }

    /// O ile legenda wystaje pod górną ramkę.
    pub(crate) fn under_legend(&self, id: Id) -> f32 {
        let Some(l) = self.tree.legend(id) else { return 0.0 };
        let l = &self.tree.boxes[l];
        (l.h + l.margin.v() - self.tree.boxes[id].border.top).max(0.0)
    }

    /// Zapamiętuje miejsce elementu wyjętego z przepływu. Ułoży go dopiero ostatni przebieg.
    fn note(&mut self, id: Id, at: At, x: f32, corner: (f32, f32)) {
        let flow = self.flows.cx.flow;
        let p = self.point(flow, at);
        self.flows.pending.push(Pending { id, flow, parent: self.flows.cx.owner, corner, at, x });
        self.flows.plan.push(Entry::whole(id, flow, at, (p.0 + x - corner.0, p.1 - corner.1)));
    }

    /// Zapamiętuje elementy z wnętrza niepodzielnego pudełka, których obszar odniesienia leży poza nim.
    fn escape(&mut self, id: Id, at: At, x: f32, corner: (f32, f32)) {
        let holds = |s: &Style| (s.anchors(), s.anchors_fixed());
        let mut stack = vec![(id, (0.0, 0.0), holds(&self.tree.boxes[id].style))];
        while let Some((b, (dx, dy), (abs, fixed))) = stack.pop() {
            for i in 0..self.tree.boxes[b].children.len() {
                let c = self.tree.boxes[b].children[i];
                let k = &self.tree.boxes[c];
                let (cx, cy) = (dx + k.x, dy + k.y);
                if !self.tree.is_out_of_flow(c) {
                    let own = holds(&k.style);
                    stack.push((c, (cx, cy), (abs || own.0, fixed || own.1)));
                } else if !(if k.style.position == Position::Fixed { fixed } else { abs }) {
                    let (flow, rel) = (self.flows.cx.flow, (k.x, k.y));
                    let down = |y: f32| At { y: at.y + y, ..at };
                    self.flows.pending.push(Pending { id: c, flow, parent: (down(dy), x + dx), corner: (corner.0 + dx, corner.1 + dy), at: down(cy), x: x + cx });
                    self.flows.plan.push(Entry::whole(c, flow, at, rel));
                }
            }
        }
    }

    /// Miejsce w ciągu `flow`, w którym leży miejsce z ciągu zagnieżdżonego.
    fn lift(&self, mut from: usize, mut at: At, flow: usize) -> At {
        while from != flow {
            let Some((up, base)) = self.flows.list[from].outside(at.port) else { break };
            (from, at) = (up, At { y: base.y + at.y, ..base });
        }
        at
    }

    /// Odległość między miejscami, liczona bez przerw między kolumnami.
    fn distance(&self, from: At, to: At) -> f32 {
        if to.port <= from.port {
            return to.y - from.y;
        }
        let cx = &self.flows.cx;
        let height = |p: usize| self.flow().ports[p].cut.unwrap_or(self.flow().ports[p].h - cx.bottom);
        height(from.port) - from.y + (from.port + 1..to.port).filter(|&p| !self.flow().ports[p].spare).map(|p| height(p) - self.top_of(p)).sum::<f32>() + to.y - self.top_of(to.port)
    }

    /// Miejsce o `d` pikseli dalej albo wcześniej w pudełku, które zaczyna się w `at`. Liczy się tylko wysokość jego części.
    fn seek(&mut self, mut at: At, mut d: f32) -> Res<At> {
        while at.y + d < -EPS && at.port > 0 {
            d += at.y;
            at = At { port: at.port - 1, y: self.depth(at.port - 1) };
        }
        while at.port + 1 < self.flow().ports.len() && self.flows.cx.last != Some(at.port) && d > self.depth(at.port) - at.y + EPS {
            d -= self.depth(at.port) - at.y;
            at = At { port: at.port + 1, y: 0.0 };
        }
        self.advance(at, d)
    }

    fn depth(&self, port: usize) -> f32 {
        let p = &self.flow().ports[port];
        p.cut.unwrap_or(p.h)
    }

    /// Układa i dzieli elementy pozycjonowane, dla których obszarem odniesienia jest któreś z pudełek `jobs`.
    pub(crate) fn settle_jobs(&mut self, jobs: Vec<Job>) -> Res<()> {
        for job in jobs {
            while let Some(i) = self.flows.pending.iter().position(|p| self.holds(&job, p.id)) {
                let p = self.flows.pending.remove(i);
                self.flows.cx = Cx { last: job.last, spare: true, ..Cx::of(job.flow) };
                self.settle_one(&job, p)?;
                // To, co leży w ułożonym elemencie, odnosi się najpierw do niego, a dopiero potem do przodków.
                let inner = std::mem::take(&mut self.flows.jobs);
                self.settle_jobs(inner)?;
            }
        }
        Ok(())
    }

    /// Sprawdza, czy elementy pozycjonowane zmieszczą się w kolumnach, i cofa wszystko, co przy tym zrobiły.
    pub(crate) fn rehearse(&mut self, from: usize) -> Res<()> {
        let jobs = self.flows.jobs.split_off(from);
        if jobs.is_empty() {
            return Ok(());
        }
        let f = &mut self.flows;
        let (outer, pending, plan, list, spots) = (std::mem::take(&mut f.jobs), f.pending.clone(), f.plan.len(), f.list.len(), std::mem::take(&mut f.spots));
        let settled = std::mem::take(&mut self.flows.settled);
        let out = self.settle_jobs(jobs.clone());
        for (id, at) in std::mem::replace(&mut self.flows.settled, settled) {
            (self.tree.boxes[id].x, self.tree.boxes[id].y) = at;
        }
        let f = &mut self.flows;
        (f.jobs, f.pending, f.spots) = (outer, pending, spots);
        f.jobs.extend(jobs);
        f.plan.truncate(plan);
        f.list.truncate(list);
        out
    }

    /// Czy pudełko jest obszarem odniesienia dla elementu.
    fn holds(&self, job: &Job, id: Id) -> bool {
        let style = &self.tree.boxes[job.id].style;
        (self.tree.boxes[id].style.position == Position::Absolute || style.anchors_fixed()) && id != job.id && !self.waits(id) && self.tree.descendants(job.id).contains(&id)
    }

    /// Suma przesunięć `position: relative` na drodze od pudełka `top` do elementu `fixed`. Element `absolute` takich nie ma,
    /// bo pierwszy przesunięty przodek jest jego obszarem odniesienia.
    fn shifts(&self, top: Id, id: Id) -> (f32, f32) {
        fn path(l: &Layout, at: Id, id: Id) -> Option<(f32, f32)> {
            l.tree.boxes[at].children.iter().find_map(|&c| {
                let (x, y) = if c == id { (0.0, 0.0) } else { path(l, c, id)? };
                let (dx, dy) = if c == id { (0.0, 0.0) } else { l.relative_shift(c, (0.0, None, l.tree.boxes[at].style.rtl)) };
                Some((x + dx, y + dy))
            })
        }
        if self.tree.boxes[id].style.position == Position::Fixed { path(self, top, id).unwrap_or_default() } else { (0.0, 0.0) }
    }

    fn settle_one(&mut self, job: &Job, p: Pending) -> Res<()> {
        let b = &self.tree.boxes[job.id];
        let (start, left, area) = (job.at, job.x, (0.0, 0.0, job.w, job.h));
        let shift = self.shifts(job.id, p.id);
        let spot = |at: At, x: f32| {
            let up = self.lift(p.flow, at, job.flow);
            let dx = self.flows.list[p.flow].ports[at.port].x - self.flows.list[job.flow].ports[up.port].x;
            (x + dx - left + shift.0, self.distance(start, up) + shift.1)
        };
        let (parent, own) = (spot(p.parent.0, p.parent.1), spot(p.at, p.x));
        let direct = b.children.contains(&p.id);
        let b = &mut self.tree.boxes[p.id];
        self.flows.settled.insert(p.id, (b.x, b.y));
        (b.x, b.y) = (own.0 - parent.0, own.1 - parent.1);
        let inside = std::mem::replace(&mut self.flows.inside, true);
        self.layout_out_of_flow(p.id, parent, area, direct);
        self.flows.inside = inside;
        let b = &self.tree.boxes[p.id];
        let (x, y) = (b.x, b.y);
        let mut at = self.seek(start, y)?;
        let q = self.probe(p.id);
        if q.solid && q.head > self.room(at) + EPS && !self.stuck(at) {
            self.short(at.port, q.want - self.room(at));
            at = self.next_port(at)?;
        }
        let end = self.place(p.id, at, x + left, (p.corner.0 + shift.0, p.corner.1 + shift.1), 0.0)?;
        // An inline box isn't transformed, and has no place of its own in the columns.
        if self.tree.boxes[job.id].style.transformed() && self.tree.boxes[job.id].kind != Kind::Inline {
            let from = self.point(job.flow, At { y: start.y - self.tree.boxes[job.id].border.top, ..start });
            for port in at.port..=end.port {
                let to = self.point(job.flow, At { port, y: 0.0 });
                self.flows.plan.push(Entry { empty: true, ..Entry::whole(job.id, job.flow, At { port, y: 0.0 }, (to.0 - from.0, to.1 - from.1)) });
            }
        }
        Ok(())
    }

    /// Miejsce nie wyżej niż koniec elementów pływających, które w pasku kończyły się nad `oy`.
    fn below_floats(&self, at: At, oy: f32) -> At {
        self.flows.cx.floats.iter().filter(|f| f.0 <= oy + 0.5).map(|f| f.2).fold(at, later)
    }

    /// Miejsca zajęte przez te same elementy pływające, kolumna po kolumnie.
    fn blocked(&self, oy: f32) -> Vec<At> {
        let blocking = self.flows.cx.floats.iter().filter(|f| f.0 <= oy + 0.5);
        blocking.flat_map(|&(_, top, end)| (top.port..=end.port).map(move |port| At { port, y: if port == end.port { end.y } else { f32::INFINITY } })).map(|at| At { y: at.y.min(self.depth(at.port)), ..at }).collect()
    }

    /// Element pływający tworzy własny ciąg: przechodzi do następnej kolumny, ale nie zabiera ze sobą reszty.
    /// `at` to górna krawędź jego marginesu.
    fn float(&mut self, id: Id, at: At, x: f32, corner: (f32, f32), oy: f32) -> Res<At> {
        let p = self.probe(id);
        let m = self.tree.boxes[id].margin;
        let saved = self.flows.cx.clone();
        self.flows.cx.best = None;
        self.flows.cx.avoid = false;
        // Nie może stać wyżej niż elementy pływające, które były przed nim.
        let at = saved.floats.iter().map(|f| f.1).fold(at, later);
        let mut start = At { y: at.y + m.top, ..at };
        if p.head > self.room(start) + EPS && !self.stuck(at) {
            self.short(at.port, p.want - self.room(start));
            start = self.next_port(at)?;
        }
        let top = At { y: start.y - if start.port == at.port { m.top } else { 0.0 }, ..start };
        let mut end = self.place(id, start, x, corner, oy)?;
        if p.solid {
            let f = &mut self.flows.list[saved.flow];
            f.tallest = f.tallest.max(at.y.min(0.0) + m.v() + self.tree.boxes[id].h);
        }
        end.y += m.bottom.min(self.room(end).max(0.0)).max(m.bottom.min(0.0));
        self.used(end);
        self.flows.cx = saved;
        let bottom = oy + self.tree.boxes[id].h + m.bottom;
        self.flows.cx.floats.push((bottom, top, end));
        Ok(end)
    }

    /// Wiersze tekstu.
    fn lines(&mut self, id: Id, mut cur: At, x: f32, corner: (f32, f32), oy: f32) -> Res<Done> {
        let b = &self.tree.boxes[id];
        let lines: Vec<(f32, f32)> = b.lines.iter().map(|l| (l.y, l.h)).collect();
        let (orphans, widows) = (b.style.rare.orphans as usize, b.style.rare.widows as usize);
        let mut loose = self.loose_children(id);
        loose.sort_by(|a, b| self.tree.boxes[*a].y.total_cmp(&self.tree.boxes[*b].y));
        let (top, noted) = (self.content_top(id), self.flows.pending.len());
        let n = lines.len();
        let mut spots: Vec<At> = Vec::with_capacity(n);
        let mut i = 0;
        // Pierwszy wiersz w tej kolumnie i miejsce, w którym kolumna się zaczęła.
        let mut from = 0;
        let mut orig = top;
        let mut pieces = 0;
        let appeal = |i: usize, pieces: usize, avoid: bool| {
            if i == 0 {
                Appeal::Last
            } else if avoid {
                Appeal::Avoid
            } else if pieces == 0 && i < orphans || n - i < widows {
                Appeal::Orphans
            } else {
                Appeal::Perfect
            }
        };
        let mut waiting = loose.into_iter().peekable();
        while i <= n {
            // To, co wyjęte z wierszy, zaczyna się na wysokości wiersza, przy którym stoi.
            let limit = if i < n { lines[i].0 } else { f32::MAX };
            while let Some(c) = waiting.next_if(|&c| self.tree.boxes[c].y - self.float_top(c) < limit - EPS) {
                self.loose(c, cur, orig, x, corner, oy)?;
            }
            let Some(&(y, h)) = lines.get(i) else { break };
            let avoid = self.flows.cx.avoid;
            let mut pos = At { y: cur.y + y - orig, ..cur };
            if y - orig > EPS && i > 0 {
                pos = self.below_floats(cur, oy + y);
            }
            let stuck = pos.y - cur.y <= EPS && self.stuck(cur);
            let chosen = i > from && self.flows.spots.contains(&(id, i));
            if !stuck && (chosen || h > self.room(pos) + EPS) {
                let mut to = i;
                if !chosen {
                    self.short(pos.port, h - self.room(pos));
                    let mut best = if i == from && pieces > 0 { Appeal::Last } else { appeal(i, pieces, avoid) };
                    for j in (from + 1..i).rev() {
                        if appeal(j, pieces, avoid) > best {
                            (to, best) = (j, appeal(j, pieces, avoid));
                        }
                    }
                    if let Some((a, better)) = self.flows.cx.best
                        && a > best
                        && !self.flows.stubborn
                    {
                        return self.rewind(better);
                    }
                    self.broken(pos.port, best);
                }
                spots.truncate(to);
                self.flows.cx.best = None;
                // Dla całego początku akapitu warto przejść niżej, ale nie wtedy, gdy podział i tak już jest zły.
                let least = if to == 0 && !self.flow().violated { orphans.max(1) } else { 1 };
                let until = if least > 1 && least + widows > n { n } else { to + least };
                cur = self.next_fit(cur, lines[until - 1].0 + lines[until - 1].1 - lines[to].0)?;
                (i, from, pieces) = (to, to, pieces + 1);
                pos = cur;
            }
            let (_, h) = lines[i];
            // Miejsce przed tym wierszem wciąż może się przydać temu, co stoi dalej.
            if i > from {
                self.offer(appeal(i, pieces, avoid), (id, i));
            }
            spots.push(pos);
            if h > self.room(pos) + EPS {
                // Za wysoki wiersz wystaje poza kolumnę razem z pudełkami, w których leży.
                self.set_height(pos.port, pos.y + h + self.flows.cx.bottom);
            }
            let f = &mut self.flows.list[self.flows.cx.flow];
            f.tallest = f.tallest.max(h);
            let y = lines[i].0;
            while let Some(c) = waiting.next_if(|&c| self.tree.boxes[c].y - self.float_top(c) < y + h - EPS) {
                self.loose(c, pos, y, x, corner, oy)?;
            }
            cur = At { y: pos.y + h, ..pos };
            self.used(cur);
            orig = y + h;
            i += 1;
        }
        let flow = self.flows.cx.flow;
        for i in noted..self.flows.pending.len() {
            let Some(owner) = self.inline_holder(id, self.flows.pending[i].id) else { continue };
            if self.flows.jobs.iter().any(|j| j.id == owner) {
                continue;
            }
            // Element śródliniowy ciągnie się od początku pierwszego kawałka do końca ostatniego.
            let p = self.flows.pending[i];
            let (at, x, w, h) = match self.inline_area(id, owner) {
                Some([(a, x0, y0), (b, x1, y1)]) => {
                    let at = At { y: spots[a].y + y0 - lines[a].0, ..spots[a] };
                    let end = At { y: spots[b].y + y1 - lines[b].0, ..spots[b] };
                    (at, x + x0, x1 - x0, self.distance(at, end))
                }
                None => (p.at, p.x, 0.0, 0.0),
            };
            self.flows.jobs.push(Job { id: owner, flow, at, x, w, h, last: self.flows.cx.last });
        }
        let shift = spots.iter().zip(&lines).map(|(&at, l)| {
            let p = self.point(flow, at);
            (p.0 + x - corner.0, p.1 - corner.1 - l.0)
        });
        let shift = shift.collect();
        Ok(Done { at: cur, orig, margin: 0.0, lines: shift, ports: spots.iter().map(|s| s.port).collect() })
    }

    fn float_top(&self, id: Id) -> f32 {
        if self.tree.is_float(id) { self.tree.boxes[id].margin.top } else { 0.0 }
    }

    /// Element pływający albo pozycjonowany między wierszami. `orig` to wysokość w pasku, której odpowiada `cur`.
    fn loose(&mut self, c: Id, cur: At, orig: f32, x: f32, corner: (f32, f32), oy: f32) -> Res<()> {
        let b = &self.tree.boxes[c];
        let (cx, cy) = (b.x, b.y);
        if self.tree.is_float(c) {
            let at = At { y: cur.y + cy - b.margin.top - orig, ..cur };
            self.float(c, at, x + cx, corner, oy + cy)?;
        } else {
            self.note(c, At { y: cur.y + cy - orig, ..cur }, x + cx, corner);
        }
        Ok(())
    }

    /// Rzędy elementów leżących obok siebie. Każdy element dzieli się niezależnie, a rząd kończy się z najdłuższym.
    fn lanes(&mut self, id: Id, lanes: Vec<Vec<Band>>, start: At, x: f32, corner: (f32, f32), oy: f32) -> Res<Done> {
        let top = self.content_top(id);
        let mut done = Done { at: start, orig: top, margin: 0.0, lines: Vec::new(), ports: Vec::new() };
        let outer = self.flows.cx.best;
        for c in self.tree.boxes[id].children.clone() {
            if self.tree.is_out_of_flow(c) {
                let (cx, cy) = (self.tree.boxes[c].x, self.tree.boxes[c].y);
                let at = self.advance(start, (cy - top).max(0.0))?;
                self.note(c, at, x + cx, corner);
            }
        }
        let gaps = self.flows.gaps.get(&id).cloned();
        let mut marks: Vec<Vec<Mark>> = Vec::new();
        for lane in lanes {
            self.flows.cx.best = outer;
            marks.push(Vec::new());
            let (mut cur, mut orig, mut last, mut first, mut tail) = (start, top, Break::Auto, true, 0.0f32);
            for band in lane {
                let mut gap = band.y - orig;
                let next = band.items.iter().map(|&c| self.probe(c).before).fold(last, join);
                let forced = forces(next) && !first;
                if let Some(own) = band.margin
                    && gap > self.room(cur) + EPS
                    && !forced
                {
                    // Margines dłuższy niż reszta kolumny przechodzi do następnej, a odstęp między elementami przepada.
                    let own = if first { gap } else { own };
                    let above = (gap - own).min(tail);
                    cur = self.advance(cur, above)?;
                    cur.y += (gap - own - above).clamp(0.0, self.room(cur).max(0.0));
                    gap = own;
                    if gap > self.room(cur) + EPS {
                        (cur, gap) = (self.advance(cur, gap)?, 0.0);
                    }
                }
                let room = self.room(cur) - gap;
                let (mut before, mut after, mut head, mut least, mut want) = (Break::Auto, Break::Auto, 0.0f32, 0.0f32, 0.0f32);
                let mut trailing = 0.0f32;
                for &c in &band.items {
                    let (p, y) = (self.probe(c), self.tree.boxes[c].y - band.y);
                    (before, after) = (join(before, p.before), join(after, p.after));
                    trailing = trailing.max(self.tree.boxes[c].margin.bottom);
                    if y > EPS && y > room - EPS {
                        // Ten element i tak zaczyna się dopiero w dalszej kolumnie.
                        continue;
                    }
                    (head, least) = (head.max(y + p.head), least.max(y + self.need(c, &p)));
                    want = want.max(y + p.want);
                }
                let Some(&lead) = band.items.first() else { continue };
                let between = join(last, before);
                let (at, broke) = if forced {
                    self.flows.cx.best = None;
                    let at = self.next_port(cur)?;
                    (self.advance(at, band.margin.unwrap_or(0.0))?, false)
                } else {
                    // Przed marginesem pierwszego elementu kolumny flexa też wolno dzielić.
                    let appeal = if first && !(band.margin.is_some() && band.y - orig > EPS) {
                        Appeal::Last
                    } else if avoids(between) {
                        Appeal::Avoid
                    } else {
                        Appeal::Perfect
                    };
                    self.gate((lead, WHOLE), cur, gap, (if appeal == Appeal::Perfect { head } else { least }, want, least), appeal)?
                };
                let best = self.flows.cx.best;
                let mut end = at;
                let mut stretched = Vec::new();
                let mut grown: Vec<(usize, f32)> = Vec::new();
                for &c in &band.items {
                    self.flows.cx.best = best;
                    let q = self.probe(c);
                    let b = &self.tree.boxes[c];
                    let (cx, cy, ch, margin) = (b.x, b.y, b.h, b.margin);
                    let cell = matches!(b.kind, Kind::Cell { .. });
                    let spans = matches!(b.kind, Kind::Cell { rowspan, .. } if rowspan > 1);
                    let fills = b.style.height == Size::Auto || cell;
                    // Margines na górze kolumny znika, tak jak między blokami.
                    let skip = if broke && band.margin.is_none() && !cell { margin.top.clamp(0.0, (cy - band.y).max(0.0)) } else { 0.0 };
                    let mut from = self.advance(at, cy - band.y - skip)?;
                    if q.least > self.room(from) + EPS && !self.at_top(from) && band.items.len() > 1 {
                        self.short(from.port, q.want.max(q.least) - self.room(from));
                        from = self.next_port(from)?;
                    }
                    let slot = self.flows.plan.len();
                    // Kolumnę wydłużoną przez niepodzielną treść widzi tylko ten element, a nie jego sąsiedzi.
                    let heights: Vec<f32> = self.flow().ports.iter().map(|p| p.h).collect();
                    let mut to = self.place(c, from, x + cx, corner, oy + cy)?;
                    let own: Vec<(usize, f32)> = heights.iter().enumerate().map(|(i, h)| (i, self.flow().ports[i].h, h)).filter(|g| g.1 > *g.2).map(|g| (g.0, g.1)).collect();
                    let natural = self.advance(from, ch)?;
                    heights.iter().enumerate().for_each(|(i, &h)| self.set_height(i, h));
                    if fills && !spans && (cell || band.margin.is_none() && (ch + margin.v() - band.h).abs() < 0.1) {
                        stretched.push((slot, from, to, margin.bottom, own.clone()));
                    }
                    grown.extend(own);
                    if to > natural && !spans {
                        if band.margin.is_none() {
                            to.y += margin.bottom.min(self.room(to).max(0.0));
                        }
                        end = later(end, to);
                    } else if from.port != at.port {
                        end = later(end, natural);
                    }
                }
                for (i, h) in grown {
                    self.set_height(i, h.max(self.flow().ports[i].h));
                }
                end = later(self.advance(at, band.h)?, end);
                for (slot, from, to, margin, own) in stretched {
                    let until = At { y: (end.y - margin).max(self.flows.cx.top), ..end };
                    if until > to {
                        let heights: Vec<(usize, f32)> = own.iter().map(|&(i, _)| (i, self.flow().ports[i].h)).collect();
                        own.iter().for_each(|&(i, h)| self.set_height(i, h));
                        self.extend(slot, from, until);
                        heights.iter().for_each(|&(i, h)| self.set_height(i, h));
                    }
                }
                self.flows.cx.best = if end.port == at.port { best } else { None };
                if gaps.is_some() {
                    marks.last_mut().unwrap().push(Mark { y: band.y, h: band.h, at, end });
                }
                (cur, orig, last, first) = (end, band.y + band.h, after, false);
                (done.margin, tail) = (trailing, trailing);
            }
            done.at = later(done.at, cur);
            done.orig = done.orig.max(orig);
        }
        if let Some(gaps) = gaps {
            let bottom = self.follow(start, self.tree.boxes[id].h - top - self.tree.boxes[id].padding.bottom - self.tree.boxes[id].border.bottom);
            let rules = self.cut_gaps(id, &gaps, &marks, x, corner, (start, later(done.at, bottom)));
            self.flows.ruled.insert(id, rules);
        }
        Ok(done)
    }

    /// Zapamiętuje podział flexa na rzędy. `row` mówi, czy elementy rzędu stoją obok siebie.
    pub(crate) fn note_bands(&mut self, id: Id, lines: Vec<Vec<Id>>, row: bool) {
        let boxes = &self.tree.boxes;
        let band = |items: Vec<Id>| {
            let y = items.iter().map(|&c| boxes[c].y - boxes[c].margin.top).fold(f32::INFINITY, f32::min);
            let end = items.iter().map(|&c| boxes[c].y + boxes[c].h + boxes[c].margin.bottom).fold(y, f32::max);
            Band { y, h: end - y, items, margin: None }
        };
        let single = |c: Id| Band { y: boxes[c].y, h: boxes[c].h, items: vec![c], margin: Some(boxes[c].margin.top) };
        let mut lanes: Vec<Vec<Band>> = if row { vec![lines.into_iter().map(band).collect()] } else { lines.into_iter().map(|l| l.into_iter().map(single).collect()).collect() };
        lanes.iter_mut().for_each(|l| l.sort_by(|a, b| a.y.total_cmp(&b.y)));
        self.flows.bands.insert(id, lanes);
    }

    /// Miejsce dla elementu, który stoi bezpośrednio w ciągu, np. na szerokość wszystkich kolumn niżej.
    pub(crate) fn settle_single(&mut self, id: Id, cur: At, gap: f32) -> Res<At> {
        let p = self.probe(id);
        self.gate((id, WHOLE), cur, gap, (p.head, p.want, p.tall), Appeal::Perfect).map(|r| r.0)
    }

    // --- Zapis ---

    /// Przepisuje plan do drzewa. Ciągi od `root` to kontener i wszystko, co w nim zagnieżdżone.
    pub(crate) fn commit(&mut self, root: usize) {
        let mut base = self.tree.columns.len() as u32;
        let mut first = Vec::new();
        for f in &self.flows.list[root..] {
            first.push(base);
            base += f.ports.len() as u32;
        }
        let number = |flow: usize, port: usize| first[flow - root] + port as u32;
        for f in &self.flows.list[root..] {
            self.tree.columns.extend((0..f.ports.len()).map(|p| f.outside(p).map_or(u32::MAX, |(up, at)| number(up, at.port))));
        }
        let (plan, empty): (Vec<_>, Vec<_>) = std::mem::take(&mut self.flows.plan).into_iter().partition(|e| !e.empty);
        // Linie wspólnych krawędzi tabela podała dla wierszy ułożonych jeden pod drugim.
        let cut = |e: &&Entry| e.split.as_ref().is_some_and(|s| s.pieces.len() > 1) && self.tree.boxes[e.id].kind == Kind::Table && self.tree.rules.contains_key(&e.id);
        let tables: Vec<(Id, Vec<(Id, Rect)>)> = plan.iter().filter(cut).map(|e| (e.id, self.table_rows(e.id))).collect();
        self.struts.get_mut().age += 1;
        for e in plan {
            // Its place and its column say nothing about where they were before.
            self.tree.unsettle(e.id);
            self.tree.ports.insert(e.id, number(e.port.0, e.port.1));
            // A positioned box whose containing block lies outside the columns is not laid out yet.
            let waits = self.tree.is_out_of_flow(e.id) && !self.flows.settled.contains_key(&e.id);
            let b = &mut self.tree.boxes[e.id];
            (b.x, b.y) = e.rel;
            let Some(split) = e.split.filter(|_| !waits) else { continue };
            (b.h, b.key) = (split.h, 0);
            if b.kind == Kind::Lines {
                self.move_lines(e.id, &split.lines);
            }
            let pieces: Vec<Piece> = split.pieces.into_iter().map(|p| Piece { port: number(e.port.0, p.port as usize), w: self.tree.boxes[e.id].w, ..p }).collect();
            for p in &pieces {
                let lines = self.tree.boxes[e.id].lines.iter().take(p.lines.1 as usize).skip(p.lines.0 as usize);
                self.tree.ports.extend(lines.flat_map(|l| &l.frags).filter_map(|f| if let Frag::Atomic(a) = f { Some((*a, p.port)) } else { None }));
            }
            if pieces.len() > 1 {
                if let Some(rules) = self.flows.ruled.remove(&e.id) {
                    self.set_rules(e.id, rules);
                }
                self.tree.pieces.insert(e.id, pieces);
            }
        }
        for e in empty {
            self.tree.unsettle(e.id);
            let (b, port, first) = (&self.tree.boxes[e.id], number(e.port.0, e.port.1), self.tree.ports[&e.id]);
            let n = b.lines.len() as u32;
            let whole = || vec![Piece { x: 0.0, y: 0.0, w: b.w, h: b.h, skip: (0.0, 0.0), lines: (0, n), port: first }];
            if port > first && self.tree.pieces.get(&e.id).is_none_or(|p| p.iter().all(|p| p.port != port)) {
                self.tree.pieces.entry(e.id).or_insert_with(whole).push(Piece { x: e.rel.0, y: e.rel.1, w: b.w, h: 0.0, skip: (0.0, b.h), lines: (n, n), port });
            }
        }
        tables.into_iter().for_each(|(id, rows)| self.move_rules(id, &rows));
    }

    /// Wiersze tabeli z miejscem względem niej.
    fn table_rows(&self, id: Id) -> Vec<(Id, Rect)> {
        let of = |id: Id, kind: Kind| self.tree.boxes[id].children.iter().copied().filter(move |&c| self.tree.boxes[c].kind == kind);
        let place = |g: Id, r: Id| {
            let (g, r) = (&self.tree.boxes[g], &self.tree.boxes[r]);
            (g.x + r.x, g.y + r.y, r.w, r.h)
        };
        of(id, Kind::RowGroup).flat_map(|g| of(g, Kind::Row).map(move |r| (r, place(g, r)))).collect()
    }

    /// Przenosi linie przeciętej tabeli za wierszami, których krawędziami są. `rows` podaje miejsca wierszy sprzed cięcia.
    fn move_rules(&mut self, id: Id, rows: &[(Id, Rect)]) {
        let mut parts: Vec<(Rect, Vec<Rect>)> = Vec::new();
        for (&(row, old), (_, new)) in rows.iter().zip(self.table_rows(id)) {
            let whole = vec![new];
            let pieces = self.tree.pieces.get(&row).map(|p| p.iter().map(|p| (new.0 + p.x, new.1 + p.y, p.w, p.h)).collect());
            parts.push((old, pieces.unwrap_or(whole)));
        }
        parts.sort_by(|a, b| a.0.1.total_cmp(&b.0.1));
        let mut out = Vec::new();
        for r in self.tree.rules.remove(&id).unwrap_or_default() {
            if r.horizontal {
                // Krawędź leży między wierszami. Gdy rozdzieliło je cięcie, każdy zachowuje swoją połowę.
                let y = r.y + r.h / 2.0;
                let i = parts.partition_point(|p| p.0.1 <= y - 0.6);
                let above = i.checked_sub(1).map(|i| &parts[i]).map(|(old, new)| (new[new.len() - 1], old)).map(|(p, old)| (p.0 - old.0, p.1 + p.3 - old.1 - old.3));
                let below = parts.get(i).map(|(old, new)| (new[0].0 - old.0, new[0].1 - old.1));
                match (above, below) {
                    (Some(a), Some(b)) if (a.0 - b.0).abs() + (a.1 - b.1).abs() > 0.1 => {
                        let half = r.h / 2.0;
                        out.push(Rule { x: r.x + a.0, y: r.y + a.1, h: half, ..r.clone() });
                        out.push(Rule { x: r.x + b.0, y: r.y + half + b.1, h: half, ..r });
                    }
                    (a, b) => {
                        let (dx, dy) = b.or(a).unwrap_or_default();
                        out.push(Rule { x: r.x + dx, y: r.y + dy, ..r });
                    }
                }
                continue;
            }
            let covers = |old: &Rect| (r.y + r.h).min(old.1 + old.3) - r.y.max(old.1) > old.3 / 2.0;
            let rows: Vec<_> = parts.iter().filter(|p| covers(&p.0)).collect();
            for (i, (old, new)) in rows.iter().enumerate() {
                for (k, p) in new.iter().enumerate() {
                    // Na końcach linia wychodzi poza wiersz o połowę krawędzi poprzecznej.
                    let top = if i == 0 && k == 0 { r.y - old.1 } else { 0.0 };
                    let bottom = if i + 1 == rows.len() && k + 1 == new.len() { r.y + r.h - old.1 - old.3 } else { 0.0 };
                    out.push(Rule { x: r.x + p.0 - old.0, y: p.1 + top, h: p.3 + bottom - top, ..r.clone() });
                }
            }
        }
        self.tree.rules.insert(id, out);
    }

    pub(crate) fn move_lines(&mut self, id: Id, by: &[(f32, f32)]) {
        let mut lines = std::mem::take(&mut self.tree.boxes[id].lines);
        for (l, &(dx, dy)) in lines.iter_mut().zip(by) {
            l.shift(&mut self.tree.boxes, dx, dy);
        }
        self.tree.boxes[id].lines = lines;
    }
}
