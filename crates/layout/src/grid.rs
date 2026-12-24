//! Układ grid i grid-lanes: CSS Grid 2 z podsiatkami i CSS Grid 3.
//!
//! Osie mają numery: `COL` to kolumny, `ROW` to wiersze. Ścieżki po policzeniu to pary (początek, rozmiar)
//! względem wnętrza kontenera. Podsiatka dostaje od rodzica gotowe linie, a potem gotowe ścieżki.

mod lanes;
mod lines;
mod tracks;

use crate::{
    block::{Layout, auto_margins},
    flex::{distribute, stand},
    gaps::{Gap, Gaps, Segment},
    tree::{Edges, Id, Kind},
    turn::under_edge,
};
use lines::{Lines, Place, named_span};
use rf_css::{
    Style,
    gaps::{Beside, Cut},
    style::{Align, Display, GridLine, Overflow, Part, Position, Size, Track, Tracks},
};
use std::{
    array::from_fn,
    collections::{HashMap, hash_map::Entry},
    rc::Rc,
};
use tracks::{Contribution, Room, Spanned, fixed, size_tracks, total};

const COL: usize = 0;
const ROW: usize = 1;
const AUTO: Track = Track::Size(Size::Auto);

/// Początek i rozmiar każdej ścieżki.
type Tracked = Vec<(f32, f32)>;

/// Gotowe ścieżki siatki, o które pytają skrypty i przewijanie.
#[derive(Debug, Default)]
pub struct Laid {
    /// Miejsce wszystkich ścieżek względem rogu pudełka, gdy wystają poza nie. Też należą do treści, którą można przewinąć.
    pub reach: Option<(f32, f32, f32, f32)>,
    /// Kolumny i wiersze.
    pub axes: [LaidAxis; 2],
}

#[derive(Debug, Default)]
pub struct LaidAxis {
    names: Vec<(Rc<str>, usize)>,
    /// Liczba ścieżek przed jawną siatką.
    lead: usize,
    sub: bool,
    sizes: Vec<f32>,
}

impl LaidAxis {
    /// Wartość `grid-template-columns` albo `-rows` dla `getComputedStyle`.
    pub fn css(&self) -> String {
        let named = |line: usize| {
            let names: Vec<&str> = self.names.iter().filter(|n| line.checked_sub(self.lead) == Some(n.1)).map(|n| &*n.0).collect();
            (self.sub || !names.is_empty()).then(|| format!("[{}]", names.join(" ")))
        };
        if self.sizes.is_empty() {
            return "none".into();
        }
        let sizes = |i: usize| self.sizes.get(i).filter(|_| !self.sub).map(|s| rf_css::px(*s));
        let parts = (0..=self.sizes.len()).flat_map(|i| [named(i), sizes(i)]).flatten();
        self.sub.then(|| "subgrid".to_owned()).into_iter().chain(parts).collect::<Vec<_>>().join(" ")
    }
}

/// Oś, którą podsiatka dzieli z rodzicem.
#[derive(Clone, Default)]
struct Shared {
    lines: Lines,
    /// Odstęp rodzica: obowiązuje, gdy podsiatka ma `normal`.
    gap: f32,
    tracks: Tracked,
}

/// Co rodzic mówi siatce leżącej w siatce.
#[derive(Clone, Default)]
struct Role {
    shared: [Option<Shared>; 2],
    /// Oś, w której rodzic układa elementy swobodnie, więc podsiatka też.
    stacked: Option<usize>,
}

/// Stan siatek całego układu.
#[derive(Default)]
pub(crate) struct Grids {
    roles: HashMap<Id, Role>,
    /// Dla elementów wyrównanych do wspólnej linii bazowej w danej osi: czy liczy się ona od końca obszaru i ile się odsuwają.
    shims: HashMap<(Id, usize), (bool, f32)>,
}

impl Grids {
    /// Whether the grid shares lines with the one it lies in.
    pub fn shares(&self, id: Id) -> bool {
        self.roles.contains_key(&id)
    }
}

/// Element i zajęte ścieżki, liczone już bez zwiniętych.
#[derive(Clone, Copy)]
struct Placed {
    id: Id,
    at: [(usize, usize); 2],
    /// Element `grid-lanes`, który jeszcze nie ma miejsca: `at` podaje tylko jego rozpiętość.
    auto: bool,
}

/// Oś po rozmieszczeniu elementów.
struct Axis {
    lines: Lines,
    /// Liczba ścieżek przed jawną siatką.
    lead: usize,
    /// Puste ścieżki `auto-fit`, które znikają razem z odstępem.
    collapsed: Vec<bool>,
    tracks: Vec<Track>,
    gap: f32,
}

impl Axis {
    fn new(lines: Lines, lead: usize, gap: f32, auto: Option<&[Track]>, items: impl Iterator<Item = (usize, usize)> + Clone) -> Self {
        let count = if lines.closed { lines.count } else { items.clone().map(|i| i.1).fold(lead + lines.count, usize::max) };
        let mut collapsed = vec![false; count];
        if lines.repeated.1 {
            collapsed[lead + lines.repeated.0.start..lead + lines.repeated.0.end].fill(true);
            items.for_each(|(a, b)| collapsed[a..b].fill(false));
        }
        let auto = auto.unwrap_or(&[AUTO]);
        let own = lines.tracks.len();
        let track = |i: usize| match i.checked_sub(lead) {
            Some(i) => lines.tracks.get(i).unwrap_or_else(|| &auto[(i - own) % auto.len()]).clone(),
            None => auto[auto.len() - 1 - (lead - 1 - i) % auto.len()].clone(),
        };
        let tracks = if lines.closed { Vec::new() } else { (0..count).filter(|i| !collapsed[*i]).map(track).collect() };
        Self { lines, lead, collapsed, tracks, gap }
    }

    /// Numer linii po usunięciu zwiniętych ścieżek.
    fn line(&self, i: usize) -> usize {
        i - self.collapsed[..i].iter().filter(|c| **c).count()
    }

    fn count(&self) -> usize {
        self.line(self.collapsed.len())
    }
}

/// Rozmieszczone elementy i obie osie.
struct Plan {
    items: Vec<Placed>,
    axes: [Axis; 2],
    /// Oś ze ścieżkami, jeśli to `grid-lanes`.
    lanes: Option<usize>,
    /// Miejsce w poziomie: elementy `grid-lanes` w wierszach same wybierają szerokość.
    room: Room,
    /// Czy siatka biegnie od prawej. Do końca liczymy ją od lewej, a odbija ją dopiero `mirror`.
    rtl: bool,
}

impl Plan {
    /// Odstępy zwykłej siatki pocięte na kawałki długości jednej ścieżki.
    fn gaps(&self, tracks: [&[(f32, f32)]; 2]) -> Vec<Gap> {
        let (cols, rows) = (tracks[COL].len(), tracks[ROW].len());
        // Co leży w polu: cokolwiek, element sięgający następnej kolumny, element sięgający następnego wiersza.
        let mut cells = vec![[false; 3]; cols * rows];
        for p in &self.items {
            for r in p.at[ROW].0..p.at[ROW].1.min(rows) {
                for c in p.at[COL].0..p.at[COL].1.min(cols) {
                    let cell = &mut cells[r * cols + c];
                    *cell = [true, cell[1] || c + 1 < p.at[COL].1, cell[2] || r + 1 < p.at[ROW].1];
                }
            }
        }
        let mut out = Vec::new();
        for a in [COL, ROW] {
            let (t, other) = (tracks[a], tracks[1 - a]);
            let cell = |i: usize, k: usize| if a == COL { cells[k * cols + i] } else { cells[i * cols + k] };
            for i in 1..t.len() {
                let segment = |(k, o): (usize, &(f32, f32))| {
                    let near = [cell(i - 1, k), cell(i, k)];
                    Segment { from: o.0, to: o.0 + o.1, covered: near[0][1 + a], beside: near.map(|c| c[0]), flanked: near[0][2 - a] && near[1][2 - a] }
                };
                let segments = other.iter().enumerate().map(segment).collect();
                out.push(Gap { row: a == ROW, nth: (i - 1, t.len() - 1), across: (t[i - 1].0 + t[i - 1].1, t[i].0), segments, lanes: (0, 0) });
            }
        }
        out
    }
}

/// Dodatkowe marginesy, które elementom podsiatki narzucają jej ramki i odstępy.
#[derive(Clone, Copy, Default)]
struct Frame {
    start: f32,
    end: f32,
    /// Połowa różnicy odstępów podsiatki i jej rodziców.
    half: f32,
    /// Czy podsiatka nie ma jeszcze miejsca.
    loose: bool,
}

impl Frame {
    fn edges(&self, from: usize, to: usize, count: usize) -> (f32, f32) {
        (if from == 0 { self.start } else { self.half }, if to == count { self.end } else { self.half })
    }
}

/// Wkład elementu i to, czego trzeba do wyrównania linii bazowych.
#[derive(Clone)]
struct Raw {
    part: Contribution,
    /// Element, oś w jego własnej siatce i czy biegnie ona przeciwnie do tej, w której liczy się wkład.
    id: Option<(Id, usize, bool)>,
    /// Czy linia bazowa liczy się od końca obszaru i jak daleko leży od tej krawędzi.
    base: Option<(bool, f32)>,
    /// Element, który dopiero znajdzie sobie miejsce, więc liczy się na każdej możliwej pozycji.
    loose: bool,
}

impl Raw {
    /// Kopia stojąca na ścieżce `at` dalej, z marginesami podsiatki po obu stronach.
    fn moved(&self, at: usize, (start, end): (f32, f32), loose: bool) -> Raw {
        let c = &self.part;
        let more = start + end;
        Raw {
            part: Contribution { span: c.span.start + at..c.span.end + at, least: c.least + more, min: c.min + more, max: c.max + more },
            id: self.id,
            base: self.base.map(|(last, v)| (last, v + if last { end } else { start })),
            loose: self.loose || loose,
        }
    }
}

fn template(s: &Style, a: usize) -> &Tracks {
    if a == COL { &s.grid_columns } else { &s.grid_rows }
}

fn edges_of(s: &Style, a: usize) -> (&GridLine, &GridLine) {
    if a == COL { (&s.grid_column_start, &s.grid_column_end) } else { (&s.grid_row_start, &s.grid_row_end) }
}

/// Czy element wskazuje linie siatki.
pub(crate) fn in_grid(s: &Style) -> bool {
    [COL, ROW].iter().any(|&a| edges_of(s, a) != (&GridLine::Auto, &GridLine::Auto))
}

/// Krawędzie na początku i na końcu osi siatki o kierunku `rtl`.
fn ends(e: &Edges, a: usize, rtl: bool) -> (f32, f32) {
    match (a == COL, rtl) {
        (true, false) => (e.left, e.right),
        (true, true) => (e.right, e.left),
        _ => (e.top, e.bottom),
    }
}

fn is_lanes(s: &Style) -> bool {
    matches!(s.display, Display::GridLanes | Display::InlineGridLanes)
}

/// Rozmiar wnętrza podany wprost, bez procentów.
fn inner_size(s: &Size, border_box: bool, extra: f32) -> Option<f32> {
    let Size::Len(l) = s else { return None };
    l.resolve_opt(None).map(|v| if border_box { (v - extra).max(0.0) } else { v })
}

/// Początek i rozmiar obszaru złożonego ze ścieżek `a..b`.
fn area(t: &[(f32, f32)], (a, b): (usize, usize)) -> (f32, f32) {
    match (t.get(a), t.get(b.wrapping_sub(1))) {
        (Some(x), Some(y)) => (x.0, y.0 + y.1 - x.0),
        _ => (0.0, 0.0),
    }
}

/// Ustawia ścieżki obok siebie i rozdziela wolne miejsce.
fn positions(sizes: &[f32], gap: f32, align: Align, room: f32) -> Tracked {
    let (mut at, step) = distribute(align, room - total(sizes, gap), sizes.len(), false);
    sizes
        .iter()
        .map(|t| {
            let start = at;
            at += t + gap + step;
            (start, *t)
        })
        .collect()
}

/// `flow-start` i `flow-end` idą za kolejnością ścieżek, także odwróconą.
fn in_lanes(s: &Style, a: Align) -> Align {
    match a {
        Align::FlowStart | Align::FlowEnd => {
            let back = is_lanes(s) && s.grid_lanes.track_reverse;
            if (a == Align::FlowEnd) == back { Align::Start } else { Align::End }
        }
        a => a,
    }
}

/// Wyrównanie elementu wzdłuż wierszy. `self-start` liczy się od jego własnego kierunku pisma.
pub(crate) fn justified(own: &Style, grid: &Style) -> Align {
    match pick(own.justify_self, grid.justify_items) {
        Align::SelfStart if own.rtl != grid.rtl => Align::End,
        Align::SelfEnd if own.rtl != grid.rtl => Align::Start,
        a => a,
    }
}

fn pick(own: Align, parent: Align) -> Align {
    if own == Align::Auto { parent } else { own }
}

/// Część wolnego miejsca przed elementem. `margins` mówi, które marginesy są automatyczne.
/// Wyrównanie w poziomie i automatyczne marginesy (początek, koniec), zanim `mirror` odbije siatkę w piśmie od prawej.
fn before_mirror(rtl: bool, justify: Align, auto: &[bool; 4]) -> (Align, (bool, bool)) {
    match justify {
        _ if !rtl => (justify, (auto[3], auto[1])),
        Align::Left => (Align::End, (auto[1], auto[3])),
        Align::Right => (Align::Start, (auto[1], auto[3])),
        _ => (justify, (auto[1], auto[3])),
    }
}

fn offset(free: f32, align: Align, margins: (bool, bool)) -> f32 {
    match margins {
        (true, true) => free.max(0.0) / 2.0,
        (true, false) => free.max(0.0),
        (false, true) => 0.0,
        _ => distribute(align, free, 1, false).0,
    }
}

impl Plan {
    /// Wysokość obszaru elementu, jeśli wszystkie jego wiersze mają stały rozmiar.
    fn fixed_rows(&self, p: &Placed) -> Option<f32> {
        let (from, to) = p.at[ROW];
        let sum = self.axes[ROW].tracks.get(from..to)?.iter().map(|t| tracks::exact(t)).sum::<Option<f32>>()?;
        Some(sum + self.axes[ROW].gap * (to - from).saturating_sub(1) as f32)
    }
}

/// Wkłady o tych samych ścieżkach łączą się w jeden, największy.
fn merged(raws: Vec<Raw>) -> Vec<Contribution> {
    let mut groups: HashMap<(usize, usize), Contribution> = HashMap::new();
    for Raw { part, .. } in raws {
        match groups.entry((part.span.start, part.span.end)) {
            Entry::Vacant(e) => drop(e.insert(part)),
            Entry::Occupied(mut e) => {
                let g = e.get_mut();
                (g.least, g.min, g.max) = (g.least.max(part.least), g.min.max(part.min), g.max.max(part.max));
            }
        }
    }
    let mut out: Vec<_> = groups.into_values().collect();
    out.sort_by_key(|c| (c.span.start, c.span.end));
    out
}

impl Layout<'_> {
    // --- Linie i rozmieszczenie ---

    /// Oś ścieżek w `grid-lanes`.
    fn lanes_axis(&self, id: Id) -> Option<usize> {
        let s = &self.tree.boxes[id].style;
        if let Some(a) = self.grids.roles.get(&id).and_then(|r| r.stacked) {
            return Some(1 - a);
        }
        let none = |a| template(s, a).parts.is_empty() && !template(s, a).subgrid;
        is_lanes(s).then(|| s.grid_lanes.rows.unwrap_or(none(COL) && !none(ROW)) as usize)
    }

    fn shared(&self, id: Id, a: usize) -> Option<&Shared> {
        self.grids.roles.get(&id)?.shared[a].as_ref()
    }

    /// Siatka w elemencie `c` i jej oś leżąca wzdłuż osi `a` otoczenia.
    /// Różni się od samego `c` tylko wtedy, gdy element ma inny kierunek pisma.
    fn within(&self, c: Id, a: usize) -> (Id, usize) {
        match self.tree.boxes[c].kind {
            Kind::Turn(t) => (self.tree.boxes[c].children[0], if t.swap { 1 - a } else { a }),
            _ => (c, a),
        }
    }

    /// Czy ta oś biegnie w przeciwną stronę niż oś `a` siatki, w której leży `c`. `rtl` to kierunek tej siatki.
    fn opposed(&self, c: Id, a: usize, rtl: bool) -> bool {
        let (inner, along) = self.within(c, a);
        let flips = if let Kind::Turn(t) = self.tree.boxes[c].kind { t.flips(a == COL) } else { false };
        flips != ((a == COL && rtl) != (along == COL && self.tree.boxes[inner].style.rtl))
    }

    /// Ścieżki, które element dostaje w osi `a` od siatki, w której leży.
    fn given(&self, c: Id, a: usize) -> Option<&Shared> {
        let (g, own) = self.within(c, a);
        self.shared(g, own)
    }

    /// Odstęp między ścieżkami. `normal` podsiatki to odstęp rodzica.
    fn grid_gap(&self, id: Id, a: usize, base: Option<f32>) -> f32 {
        let s = &self.tree.boxes[id].style;
        let own = if a == COL { &s.column_gap } else { &s.row_gap };
        own.as_ref().map_or_else(|| self.shared(id, a).map_or(0.0, |p| p.gap), |l| l.resolve(base.unwrap_or(0.0)))
    }

    /// Najmniejszy i największy rozmiar wnętrza z `min-*` i `max-*`, o ile nie zależą od kontenera.
    fn limits(&self, id: Id, a: usize) -> (f32, f32) {
        if let Some(limits) = self.turned_limits(id, a == COL) {
            return limits;
        }
        let b = &self.tree.boxes[id];
        let (border, padding, _) = self.edges(id, 0.0);
        let (min, max, extra) = if a == COL { (&b.style.min_width, &b.style.max_width, border.h() + padding.h()) } else { (&b.style.min_height, &b.style.max_height, border.v() + padding.v()) };
        let inner = |s: &Size| inner_size(s, b.style.border_box, extra);
        let min = inner(min).unwrap_or(0.0);
        (min, inner(max).unwrap_or(f32::INFINITY).max(min))
    }

    fn fixed_height(&self, id: Id) -> Option<f32> {
        let (border, padding, _) = self.edges(id, 0.0);
        let s = &self.tree.boxes[id].style;
        inner_size(&s.height, s.border_box, border.v() + padding.v())
    }

    /// Czy element w osi `a` korzysta ze ścieżek siatki `parent`.
    fn wants_shared(&self, parent_lanes: Option<usize>, c: Id, a: usize) -> bool {
        let (id, along) = self.within(c, a);
        let b = &self.tree.boxes[id];
        let own = if is_lanes(&b.style) { self.lanes_axis(id) } else { None };
        // Odcięte wnętrze ma własny kontekst, więc nie dzieli ścieżek z rodzicem.
        let apart = b.style.rare.contain.layout || b.style.rare.contain.paint;
        b.kind == Kind::Grid && !apart && template(&b.style, along).subgrid && parent_lanes.is_none_or(|g| g == a) && own.is_none_or(|g| g == along)
    }

    /// Jawne linie osi.
    fn explicit(&mut self, id: Id, a: usize, size: [Option<f32>; 2], lanes: Option<usize>, gap: f32) -> Lines {
        if let Some(shared) = self.shared(id, a) {
            return shared.lines.clone();
        }
        if lanes.is_some_and(|g| g != a) {
            // W osi układania cały kontener jest jedną ścieżką.
            return Lines::single();
        }
        let s = self.tree.boxes[id].style.clone();
        let (areas, across) = Lines::areas(s.grid_areas.as_deref().unwrap_or_default(), a == COL);
        let limits = self.limits(id, a);
        let hint = if lanes.is_some() { self.repeated_sizes(id, a, size, gap) } else { None };
        Lines::new(template(&s, a), areas, across, |all, inner| {
            // Ścieżka powtarzana ma co najmniej 1 px, więc liczba powtórzeń jest skończona.
            let sum = |l: &[Part]| l.iter().filter_map(|p| if let Part::Track(t) = p { Some(fixed(t, size[a]).unwrap_or(0.0)) } else { None }).fold(0.0, |s, v| s + v + gap);
            let (rest, one) = hint.unwrap_or_else(|| (sum(all), sum(inner)));
            let one = one.max(1.0);
            let fits = |room: f32| (room + gap - rest + 0.01) / one;
            let n = match size[a] {
                Some(v) => fits(v).floor(),
                None if limits.1.is_finite() => fits(limits.1).floor(),
                None if limits.0 > 0.0 => (fits(limits.0) - 0.02 / one).ceil(),
                None => 1.0,
            };
            n.clamp(1.0, 1000.0) as usize
        })
    }

    /// Rozmieszcza elementy i mówi podsiatkom, które linie dzielą.
    fn plan(&mut self, id: Id, size: [Option<f32>; 2]) -> Plan {
        let s = self.tree.boxes[id].style.clone();
        let lanes = self.lanes_axis(id);
        let gaps: [f32; 2] = from_fn(|a| self.grid_gap(id, a, size[a]));
        let items = self.ordered(id);
        for &c in &items {
            // Role zależą od tej siatki, więc liczymy je od nowa przy każdym rozmieszczeniu.
            let (inner, along) = self.within(c, lanes.map_or(COL, |g| 1 - g));
            let b = &self.tree.boxes[inner];
            let stacked = lanes.map(|_| along).filter(|&k| b.kind == Kind::Grid && template(&b.style, k).subgrid);
            self.grids.roles.insert(inner, Role { shared: [None, None], stacked });
        }
        let lines: [Lines; 2] = [self.explicit(id, COL, size, lanes, gaps[COL]), self.explicit(id, ROW, size, lanes, gaps[ROW])];
        let places: Vec<[Place; 2]> = items
            .iter()
            .map(|&c| {
                let st = &self.tree.boxes[c].style;
                from_fn(|a| {
                    if lanes.is_some_and(|g| g != a) {
                        return (Some(0), 1);
                    }
                    let (from, to) = edges_of(st, a);
                    let (inner, along) = self.within(c, a);
                    lines[a].place(from, to, if self.wants_shared(lanes, c, a) { named_span(template(&self.tree.boxes[inner].style, along)) } else { 1 })
                })
            })
            .collect();
        let lead: [usize; 2] = from_fn(|a| places.iter().filter_map(|p| p[a].0).fold(0, i32::min).unsigned_abs() as usize);
        let want: Vec<[(Option<usize>, usize); 2]> = places.iter().map(|p| from_fn(|a| (p[a].0.map(|v| (v + lead[a] as i32) as usize), p[a].1))).collect();
        let cells = match lanes {
            Some(_) => want.iter().map(|w| w.map(|(at, span)| (at.unwrap_or(0), at.unwrap_or(0) + span))).collect(),
            None => auto_place(&want, from_fn(|a| lead[a] + lines[a].count), &lines, s.grid_flow),
        };
        let taken: [Vec<(usize, usize)>; 2] = from_fn(|a| match lanes {
            Some(g) if g == a => lanes::filled(&want, g, lead[a] + lines[a].count),
            _ => cells.iter().map(|c| c[a]).collect(),
        });
        let [cols, rows] = lines;
        let axes = [
            Axis::new(cols, lead[COL], gaps[COL], s.grid_auto_columns.as_deref(), taken[COL].iter().copied()),
            Axis::new(rows, lead[ROW], gaps[ROW], s.grid_auto_rows.as_deref(), taken[ROW].iter().copied()),
        ];
        let mut out = Vec::new();
        for ((&c, cell), want) in items.iter().zip(&cells).zip(&want) {
            let auto = lanes.is_some_and(|g| want[g].0.is_none());
            for a in [COL, ROW] {
                if self.wants_shared(lanes, c, a) {
                    let ((inner, along), back) = (self.within(c, a), self.opposed(c, a, s.rtl));
                    let st = self.tree.boxes[inner].style.clone();
                    let own = Lines::areas(st.grid_areas.as_deref().unwrap_or_default(), along == COL).0;
                    let parent = (!auto).then_some((&axes[a].lines, cell[a].0 as i32 - axes[a].lead as i32));
                    let lines = Lines::sub(template(&st, along), own, cell[a].1 - cell[a].0, parent, back);
                    self.grids.roles.get_mut(&inner).unwrap().shared[along] = Some(Shared { lines, gap: axes[a].gap, tracks: Vec::new() });
                }
            }
            let at = from_fn(|a| if auto && lanes == Some(a) { (0, (cell[a].1 - cell[a].0).min(axes[a].count())) } else { (axes[a].line(cell[a].0), axes[a].line(cell[a].1)) });
            out.push(Placed { id: c, at, auto });
        }
        Plan { items: out, axes, lanes, rtl: s.rtl, room: size[COL].map_or(Room::Max, Room::Px) }
    }

    // --- Wkłady elementów ---

    /// Szerokość elementu w obszarze o szerokości `area`. Krawędzie muszą być już ustawione.
    fn item_width(&mut self, id: Id, justify: Align, area: f32, row: Option<f32>) -> f32 {
        self.within_height(row, |l| l.width_in_area(id, justify, area, row))
    }

    fn width_in_area(&mut self, id: Id, justify: Align, area: f32, row: Option<f32>) -> f32 {
        let st = self.tree.boxes[id].style.clone();
        let margin = self.tree.boxes[id].margin.h();
        if self.given(id, COL).is_some() {
            return area - margin;
        }
        let auto = auto_margins(&st);
        let free = area - margin;
        let w = match self.specified_width(id, area) {
            Some(w) => w,
            // Znana wysokość elementu z proporcjami wyznacza mu szerokość.
            None if justify == Align::Normal && st.aspect_ratio.is_some() => self.width_from_ratio(id, row).unwrap_or(free),
            None if matches!(justify, Align::Normal | Align::Stretch) && !auto[1] && !auto[3] => free,
            None => self.width_from_ratio(id, row).unwrap_or_else(|| {
                if row.is_some() {
                    // Wiersze elementu, który pisze w poprzek siatki, znają już swoje miejsce.
                    self.measure_turned(id, row);
                }
                self.fit_content(id, free)
            }),
        };
        self.clamp_width(id, w, area)
    }

    /// Układa element w kolumnie, zanim znana jest wysokość wiersza. Zwraca wysokość z marginesami.
    fn measure(&mut self, id: Id, justify: Align, width: f32, plan: &Plan, last: bool) -> f32 {
        self.set_edges(id, width);
        if self.tree.boxes[id].kind == Kind::Replaced {
            self.layout_atomic(id, width, None);
        } else {
            let w = match plan.room {
                _ if plan.lanes != Some(ROW) => self.item_width(id, justify, width, None),
                Room::Px(_) => self.item_width(id, Align::Start, width, None),
                room => {
                    let (min, max) = self.within_height(None, |l| l.outer_intrinsic(id));
                    let wide = if room == Room::Min { min } else { max };
                    wide - self.tree.boxes[id].margin.h()
                }
            };
            if last {
                self.recall_last(id, width, w);
            } else {
                self.recall(id, width, None, w, None, false);
            }
        }
        let b = &self.tree.boxes[id];
        b.h + b.margin.v()
    }

    /// Czy element rozciąga się na cały wiersz, więc jego wysokość wynika z wiersza.
    fn fills_row(&self, id: Id, align: Align) -> bool {
        let b = &self.tree.boxes[id];
        let auto = auto_margins(&b.style);
        let plain = align == Align::Normal && b.style.aspect_ratio.is_none() && b.kind != Kind::Replaced;
        (align == Align::Stretch || plain) && b.style.height == Size::Auto && !auto[0] && !auto[2]
    }

    /// Czy element rozciągnięty na cały wiersz dostaje przez proporcje szerokość.
    fn keeps_ratio(&self, id: Id, align: Align) -> bool {
        self.tree.boxes[id].style.aspect_ratio.is_some() && self.fills_row(id, align)
    }

    /// Najmniejszy, minimalny i maksymalny wkład w szerokość kolumn.
    fn width_parts(&mut self, id: Id, align: Align, tracks: &[Track], base: Option<f32>, gap: f32, row: Option<f32>) -> (f32, f32, f32) {
        let s = self.tree.boxes[id].style.clone();
        // Szerokość w procentach kolumny nic jeszcze nie mówi, a wysokość `auto` wypełnia wiersz. Przez proporcje daje szerokość.
        let fills = s.height == Size::Auto && matches!(&s.width, Size::Len(l) if l.has_percent()) && self.tree.boxes[id].kind != Kind::Replaced;
        let known = row.filter(|_| fills || self.fills_row(id, align)).map(|h| h - self.edges(id, 0.0).2.v());
        let (min, max) = self.within_height(row, |l| l.with_height(id, known, |l| l.outer_intrinsic(id)));
        let depends = match &s.width {
            Size::Auto => true,
            Size::Len(l) => l.has_percent(),
            _ => false,
        };
        if !depends {
            return (min, min, max);
        }
        let (border, padding, margin) = self.edges(id, 0.0);
        let extra = border.h() + padding.h();
        let least = match &s.min_width {
            Size::Len(l) => {
                let v = l.resolve(0.0);
                if s.border_box { v.max(extra) } else { v + extra }
            }
            Size::Auto => {
                let spanned = Spanned::new(tracks, base, gap);
                let scrolls = !matches!(s.overflow_x, Overflow::Visible | Overflow::Clip);
                // Siatka mierzona po treści ma ją pomieścić także pod elementem, który obejmuje ścieżkę `fr`.
                if (spanned.automatic || base.is_none()) && !scrolls { (min - margin.h()).min(spanned.cap.map_or(f32::INFINITY, |c| c - margin.h())).max(extra) } else { extra }
            }
            _ => min - margin.h(),
        };
        ((least + margin.h()).min(min), min, max)
    }

    /// Wysokość obszaru elementu, jeśli jest znana przed kolumnami.
    fn known_row(&self, id: Id, plan: &Plan, p: &Placed) -> Option<f32> {
        match self.shared(id, ROW) {
            Some(shared) => (!shared.tracks.is_empty()).then(|| area(&shared.tracks, p.at[ROW]).1),
            None => plan.fixed_rows(p).or_else(|| {
                // Jedyny wiersz bierze całą znaną wysokość kontenera.
                let align = self.tree.boxes[id].style.align_content;
                let whole = |t: &Track| matches!(t, Track::Fr(f) if *f >= 1.0) || *t == AUTO && matches!(align, Align::Normal | Align::Stretch);
                matches!(&plan.axes[ROW].tracks[..], [t] if whole(t)).then(|| self.fixed_height(id)).flatten()
            }),
        }
    }

    /// Wkład jednego elementu w ścieżki `tracks`, na których leży, bez marginesów podsiatek.
    fn own_part(&mut self, id: Id, grid: &Style, plan: &Plan, a: usize, width: f32, row: Option<f32>, tracks: &[Track], base: Option<f32>) -> Raw {
        let gap = plan.axes[a].gap;
        if a == COL {
            let (least, min, max) = self.width_parts(id, pick(self.tree.boxes[id].style.align_self, grid.align_items), tracks, base, gap, row);
            let base = self.item_baseline(id, grid, COL, min);
            return Raw { part: Contribution { span: 0..tracks.len(), least, min, max }, id: Some((id, a, false)), base, loose: false };
        }
        let justify = justified(&self.tree.boxes[id].style, grid);
        let last = pick(self.tree.boxes[id].style.align_self, grid.align_items) == Align::LastBaseline;
        let h = self.measure(id, justify, width, plan, last);
        let base = self.item_baseline(id, grid, ROW, h);
        let b = &self.tree.boxes[id];
        let cyclic = matches!(&b.style.height, Size::Len(l) if l.has_percent());
        let scrolls = !matches!(b.style.overflow_y, Overflow::Visible | Overflow::Clip);
        // Jawna najmniejsza wysokość zastępuje tę wynikającą z treści.
        let least = if (scrolls || b.style.min_height != Size::Auto) && (b.style.height == Size::Auto || cyclic) { self.clamp_height(id, 0.0, None) + b.margin.v() } else { h };
        Raw { part: Contribution { span: 0..tracks.len(), least: least.min(h), min: h, max: h }, id: Some((id, a, false)), base, loose: false }
    }

    /// Linia bazowa elementu, który wyrównuje się do niej w osi `a`. `size` to jego rozmiar w tej osi z marginesami.
    fn item_baseline(&self, id: Id, grid: &Style, a: usize, size: f32) -> Option<(bool, f32)> {
        let b = &self.tree.boxes[id];
        let own = if a == COL { justified(&b.style, grid) } else { pick(b.style.align_self, grid.align_items) };
        let last = match own {
            Align::Baseline => false,
            Align::LastBaseline => true,
            _ => return None,
        };
        let auto = auto_margins(&b.style);
        let length = if a == COL { &b.style.width } else { &b.style.height };
        // Element, którego rozmiar zależy od obszaru, nie wyznacza wspólnej linii.
        if auto[if a == COL { 3 } else { 0 }] || auto[if a == COL { 1 } else { 2 }] || matches!(length, Size::Len(l) if l.has_percent()) {
            return None;
        }
        let ((inner, along), back) = (self.within(id, a), self.opposed(id, a, grid.rtl));
        let line = if along == COL {
            None
        } else if last {
            let line = if self.memo.last.0 == inner { self.memo.last.1 } else { self.last_line(inner, false) };
            Some(line.unwrap_or(self.tree.boxes[inner].h))
        } else {
            self.tree.boxes[inner].baseline
        };
        // Przed policzeniem kolumn pudełko nie ma jeszcze ustawionych krawędzi.
        let (border, padding, margin) = if a == COL { self.edges(id, 0.0) } else { (b.border, b.padding, b.margin) };
        let edges = [margin, border, padding].map(|e| ends(&e, a, grid.rtl));
        let size = size - edges[0].0 - edges[0].1;
        // Linia elementu, którego bloki biegną przeciwnie, liczy się od drugiej krawędzi.
        let far = last != (back && line.is_some());
        let near = |e: (f32, f32)| if back { e.1 } else { e.0 };
        let v = match line {
            Some(v) if inner != id => near(edges[1]) + near(edges[2]) + v,
            Some(v) => v,
            None if a == COL && grid.rtl => size - under_edge(grid, false, size),
            None => under_edge(grid, a == ROW, size),
        };
        let margin = if far { edges[0].1 } else { edges[0].0 };
        Some((far, margin + if last { size - v } else { v }))
    }

    /// Wyrównanie do linii bazowej jako wyrównanie do krawędzi i odsunięcie od niej.
    fn on_baseline(&self, id: Id, a: usize, align: Align) -> (Align, f32) {
        match self.grids.shims.get(&(id, a)) {
            Some(&(true, v)) if matches!(align, Align::Baseline | Align::LastBaseline) => (Align::LastBaseline, -v),
            Some(&(false, v)) if matches!(align, Align::Baseline | Align::LastBaseline) => (Align::Baseline, v),
            _ => (align, 0.0),
        }
    }

    /// Wkłady elementów siatki `id` w jej ścieżki osi `a`, razem z wnętrzem podsiatek.
    /// `cols` to policzone kolumny, potrzebne do wysokości elementów, a `tracks` ścieżki, na których leży siatka.
    fn gather(&mut self, id: Id, plan: &Plan, a: usize, cols: &[(f32, f32)], frame: Frame, tracks: &[Track], base: Option<f32>) -> Vec<Raw> {
        let s = self.tree.boxes[id].style.clone();
        let count = plan.axes[a].count();
        let mut out = Vec::new();
        for p in &plan.items {
            let (from, to) = p.at[a];
            let len = to - from;
            let width = if a == ROW { area(cols, p.at[COL]).1 } else { 0.0 };
            let spanned = tracks.get(from..to).unwrap_or_default();
            let row = if a == COL && plan.lanes.is_none() { self.known_row(id, plan, p) } else { None };
            if row.is_some() && self.within(p.id, a).1 != a && self.given(p.id, ROW).is_some() {
                // Wiersze o stałej wysokości to dla podsiatki w poprzek gotowe kolumny.
                let rows = match self.shared(id, ROW) {
                    Some(shared) => shared.tracks.clone(),
                    None => positions(&plan.axes[ROW].tracks.iter().map(|t| tracks::exact(t).unwrap_or(0.0)).collect::<Vec<_>>(), plan.axes[ROW].gap, Align::Start, 0.0),
                };
                self.share_one(p, plan, ROW, &rows, &[]);
            }
            let own = if self.given(p.id, a).is_none() {
                vec![self.own_part(p.id, &s, plan, a, width, row, spanned, base)]
            } else {
                self.nested(p.id, &s, plan, a, (width, row), frame, spanned, base)
            };
            let places = if p.auto { 0..=count.saturating_sub(len) } else { from..=from };
            for at in places {
                let (start, end) = frame.edges(at, at + len, count);
                for r in &own {
                    let span = &r.part.span;
                    let extra = (if span.start == 0 { start } else { 0.0 }, if span.end == len { end } else { 0.0 });
                    out.push(r.moved(at, extra, p.auto || frame.loose));
                }
            }
        }
        out
    }

    /// Podsiatka sama jest pusta, a jej elementy leżą na ścieżkach rodzica.
    #[allow(clippy::too_many_arguments)]
    fn nested(&mut self, id: Id, grid: &Style, plan: &Plan, a: usize, (width, row): (f32, Option<f32>), frame: Frame, tracks: &[Track], base: Option<f32>) -> Vec<Raw> {
        self.set_edges(id, width);
        let ((own, along), back) = (self.within(id, a), self.opposed(id, a, grid.rtl));
        let b = &self.tree.boxes[id];
        let rim = |a: usize| [&b.margin, &b.border, &b.padding].map(|e| ends(e, a, grid.rtl)).iter().fold((0.0, 0.0), |s, e| (s.0 + e.0, s.1 + e.1));
        let ((start, end), inline, across) = (rim(a), rim(COL), rim(ROW));
        let (sub, cols) = if along == ROW {
            let justify = justified(&b.style, grid);
            // Kolumny podsiatki w poprzek leżą wzdłuż wierszy rodzica, których wysokość może być jeszcze nieznana.
            let inner = if a == ROW {
                let w = self.item_width(id, justify, width, None);
                Some((w + self.tree.boxes[id].margin.h() - inline.0 - inline.1).max(0.0))
            } else {
                row.map(|h| (h - across.0 - across.1).max(0.0))
            };
            let sub = self.plan(own, [inner, None]);
            let cols = self.columns(own, &sub, inner.map_or(Room::Max, Room::Px));
            (sub, cols)
        } else {
            (self.plan(own, [None, None]), Vec::new())
        };
        let half = frame.half + (sub.axes[along].gap - plan.axes[a].gap) / 2.0;
        let len = tracks.len();
        let mut out = if back {
            let turned: Vec<Track> = tracks.iter().rev().cloned().collect();
            let mut out = self.gather(own, &sub, along, &cols, Frame { start: end, end: start, half, loose: frame.loose }, &turned, base);
            for r in &mut out {
                r.part.span = len.saturating_sub(r.part.span.end)..len.saturating_sub(r.part.span.start);
                r.base = r.base.map(|(last, v)| (!last, v));
                r.id = r.id.map(|(id, a, back)| (id, a, !back));
            }
            out
        } else {
            self.gather(own, &sub, along, &cols, Frame { start, end, half, loose: frame.loose }, tracks, base)
        };
        if out.is_empty() {
            let v = start + end;
            return vec![Raw { part: Contribution { span: 0..len, least: v, min: v, max: v }, id: None, base: None, loose: false }];
        }
        // Ramki podsiatki liczą się także wtedy, gdy przy jej krawędzi nic nie leży.
        let first = out.iter().map(|r| r.part.span.start).min().unwrap();
        let last = out.iter().map(|r| r.part.span.end).max().unwrap();
        let mut ghosts = Vec::new();
        let mut ghost = |r: &Raw, span, add: f32| {
            let c = &r.part;
            ghosts.push(Raw { part: Contribution { span, least: c.least + add, min: c.min + add, max: c.max + add }, id: None, base: None, loose: false });
        };
        for r in &out {
            if first > 0 && r.part.span.start == first {
                ghost(r, 0..r.part.span.end, start - half);
            }
            if last < len && r.part.span.end == last {
                ghost(r, r.part.span.start..len, end - half);
            }
        }
        out.extend(ghosts);
        out
    }

    /// Wyrównuje linie bazowe elementów, które zaczynają się albo kończą w tym samym wierszu.
    fn share_baselines(&mut self, raws: &mut [Raw]) {
        let key = |r: &Raw| r.base.map(|(last, _)| (last, if r.loose { usize::MAX } else if last { r.part.span.end } else { r.part.span.start }));
        let mut top: HashMap<(bool, usize), f32> = HashMap::new();
        for r in raws.iter() {
            if let (Some(k), Some((_, v))) = (key(r), r.base) {
                let t = top.entry(k).or_insert(v);
                *t = t.max(v);
            }
        }
        for r in raws {
            let shim = key(r).map_or(0.0, |k| top[&k] - r.base.unwrap().1);
            match (r.id, r.base) {
                (Some((id, a, back)), Some((last, _))) => drop(self.grids.shims.insert((id, a), (last != back, shim))),
                (Some((id, a, _)), None) if !self.grids.shims.is_empty() => drop(self.grids.shims.remove(&(id, a))),
                _ => {}
            }
            (r.part.least, r.part.min, r.part.max) = (r.part.least + shim, r.part.min + shim, r.part.max + shim);
        }
    }

    // --- Rozmiary ścieżek ---

    /// Ścieżki osi, której siatka z nikim nie dzieli.
    fn sizes(&mut self, id: Id, plan: &Plan, a: usize, cols: &[(f32, f32)], room: Room) -> Vec<f32> {
        let axis = &plan.axes[a];
        let base = if let Room::Px(v) = room { Some(v) } else { None };
        let mut raws = self.gather(id, plan, a, cols, Frame::default(), &axis.tracks, base);
        self.share_baselines(&mut raws);
        let s = &self.tree.boxes[id].style;
        let align = if a == COL { s.justify_content } else { s.align_content };
        let parts = merged(raws);
        size_tracks(&axis.tracks, axis.gap, room, base, self.limits(id, a), &parts, matches!(align, Align::Normal | Align::Stretch))
    }

    /// Kolumny gotowe do użycia: własne albo wzięte od rodzica. Przekazuje je dalej podsiatkom.
    fn columns(&mut self, id: Id, plan: &Plan, room: Room) -> Tracked {
        let tracks = match self.shared(id, COL) {
            // Podsiatka w poprzek poznaje swoje kolumny dopiero po wierszach rodzica. Do tego czasu nic jej nie ogranicza.
            Some(shared) if self.tree.vertical && shared.tracks.is_empty() => vec![(0.0, self.viewport.1); shared.lines.count],
            Some(shared) => shared.tracks.clone(),
            None if plan.lanes == Some(ROW) => vec![(0.0, if let Room::Px(v) = room { v } else { 0.0 })],
            None => {
                let sizes = self.sizes(id, plan, COL, &[], room);
                let gap = plan.axes[COL].gap;
                let width = if let Room::Px(v) = room { v } else { total(&sizes, gap) };
                positions(&sizes, gap, in_lanes(&self.tree.boxes[id].style, self.tree.boxes[id].style.justify_content), width)
            }
        };
        self.share(plan, COL, &tracks, &tracks);
        tracks
    }

    /// Daje podsiatkom ich część ścieżek osi `a`, w ich własnych współrzędnych.
    fn share(&mut self, plan: &Plan, a: usize, tracks: &[(f32, f32)], cols: &[(f32, f32)]) {
        for p in plan.items.iter().filter(|p| !(p.auto && plan.lanes == Some(a))) {
            self.share_one(p, plan, a, tracks, cols);
        }
    }

    fn share_one(&mut self, p: &Placed, plan: &Plan, a: usize, tracks: &[(f32, f32)], cols: &[(f32, f32)]) {
        let ((inner, along), back) = (self.within(p.id, a), self.opposed(p.id, a, plan.rtl));
        if self.shared(inner, along).is_none() {
            return;
        }
        self.set_edges(p.id, area(cols, p.at[COL]).1);
        let half = (self.grid_gap(inner, along, None) - plan.axes[a].gap) / 2.0;
        let b = &self.tree.boxes[p.id];
        let rim = [&b.margin, &b.border, &b.padding].map(|e| ends(e, a, plan.rtl)).iter().fold((0.0, 0.0), |s, e| (s.0 + e.0, s.1 + e.1));
        let (from, to) = p.at[a];
        let origin = area(tracks, p.at[a]).0 + rim.0;
        let mut own: Tracked = (from..to.min(tracks.len()))
            .map(|i| {
                let (start, size) = tracks[i];
                let start_at = if i == from { origin } else { start + half };
                let end_at = start + size - if i + 1 == to { rim.1 } else { half };
                (start_at - origin, (end_at - start_at).max(0.0))
            })
            .collect();
        if back {
            let end = own.last().map_or(0.0, |t| t.0 + t.1);
            own = own.iter().rev().map(|t| (end - t.0 - t.1, t.1)).collect();
        }
        self.grids.roles.get_mut(&inner).unwrap().shared[along].as_mut().unwrap().tracks = own;
        if inner != p.id {
            self.forget_turned(p.id);
        } else if a == ROW {
            // Szerokość treści podsiatki może zależeć od wysokości jej wierszy.
            self.tree.boxes[p.id].intrinsic = None;
        }
    }

    pub(crate) fn grid_intrinsic(&mut self, id: Id) -> (f32, f32) {
        // Liczba powtórzonych wierszy bywa znana, zanim poznamy szerokość.
        let height = self.fixed_height(id);
        if let Some(shared) = self.shared(id, COL).filter(|s| !s.tracks.is_empty()) {
            let w = area(&shared.tracks, (0, shared.tracks.len())).1;
            return (w, w);
        }
        let mut width = |room: Room| {
            let mut plan = self.plan(id, [None, height]);
            plan.room = room;
            if self.shared(id, COL).is_some() {
                // Ścieżki rodzica nie są jeszcze znane, więc liczy się sama treść.
                plan.axes[COL].tracks = vec![AUTO; plan.axes[COL].count()];
            }
            if plan.lanes == Some(ROW) {
                return self.lanes_width(id, &mut plan, height);
            }
            let sizes = self.sizes(id, &plan, COL, &[], room);
            total(&sizes, plan.axes[COL].gap)
        };
        let max = width(Room::Max);
        (width(Room::Min).min(max), max)
    }

    /// Wiersze i wysokość wnętrza dla znanych kolumn.
    fn rows(&mut self, id: Id, plan: &Plan, cols: &[(f32, f32)], height: Option<f32>) -> (Tracked, f32) {
        let gap = plan.axes[ROW].gap;
        let align = in_lanes(&self.tree.boxes[id].style, self.tree.boxes[id].style.align_content);
        if let Some(shared) = self.shared(id, ROW) {
            let tracks = shared.tracks.clone();
            let h = height.unwrap_or_else(|| area(&tracks, (0, tracks.len())).1);
            return (tracks, h);
        }
        let sizes = self.sizes(id, plan, ROW, cols, height.map_or(Room::Max, Room::Px));
        let content = total(&sizes, gap);
        let limits = self.limits(id, ROW);
        let h = height.unwrap_or_else(|| content.min(limits.1).max(limits.0));
        // Procenty wysokości liczą się od wysokości, którą kontener właśnie dostał od treści.
        let percent = |t: &Track| {
            fn of(s: &Size) -> bool {
                matches!(s, Size::Len(l) if l.has_percent())
            }
            match t {
                Track::Size(s) => of(s),
                Track::MinMax(a, b) => of(a) || matches!(&**b, Track::Size(b) if of(b)) || matches!(&**b, Track::Fr(f) if *f < 1.0),
                Track::FitContent(l) => l.has_percent(),
                // Ułamek mniejszy niż 1 zostawia część miejsca wolną, więc też zależy od wysokości.
                Track::Fr(f) => *f < 1.0,
            }
        };
        let again = height.is_none() && plan.axes[ROW].tracks.iter().any(percent);
        let sizes = if again { self.sizes(id, plan, ROW, cols, Room::Px(h)) } else { sizes };
        let gap = if height.is_none() { self.grid_gap(id, ROW, Some(h)) } else { gap };
        (positions(&sizes, gap, align, h), h)
    }

    pub(crate) fn layout_grid(&mut self, id: Id, width: f32, height: Option<f32>) -> f32 {
        self.tree.grids.remove(&id);
        let mut plan = self.plan(id, [Some(width), height]);
        if plan.lanes.is_some() {
            return self.layout_lanes(id, &mut plan, width, height);
        }
        let cols = self.columns(id, &plan, Room::Px(width));
        let (rows, content_h) = self.rows(id, &plan, &cols, height);
        self.share(&plan, ROW, &rows, &cols);
        let off = self.inner_corner(id);
        for p in &plan.items {
            let (x, w) = area(&cols, p.at[COL]);
            let (y, h) = area(&rows, p.at[ROW]);
            self.place_item(id, p.id, (x, y, w, h), off);
        }
        self.mirror(id, &plan, off.0, width);
        self.anchor_absolute(id, &plan, [&cols, &rows], off, (width, content_h));
        self.grid_baseline(id, &plan);
        let s = &self.tree.boxes[id].style;
        let ends = |t: &[(f32, f32)]| (t.first().map_or(0.0, |t| t.0), t.last().map_or(0.0, |t| t.0 + t.1));
        let ((x0, x1), (y0, y1)) = (ends(&cols), ends(&rows));
        let past = x0 < 0.0 || x1 > width || y0 < 0.0 || y1 > content_h;
        let reach = past.then(|| (off.0 + if s.rtl { width - x1 } else { x0 }, off.1 + y0, x1 - x0, y1 - y0));
        let axis = |a: usize, spec: &rf_css::style::Tracks, t: &Tracked| {
            let axis = &plan.axes[a];
            let mut known = t.iter().map(|t| t.1);
            let sizes: Vec<f32> = axis.collapsed.iter().map(|gone| if *gone { 0.0 } else { known.next().unwrap_or(0.0) }).collect();
            let sub = self.shared(id, a).is_some();
            let names = if sub { Lines::sub(spec, vec![], axis.lines.count, None, false).names } else { axis.lines.names.clone() };
            LaidAxis { names, lead: axis.lead, sub, sizes }
        };
        let laid = Laid { reach, axes: [axis(COL, &s.grid_columns, &cols), axis(ROW, &s.grid_rows, &rows)] };
        self.tree.grids.insert(id, laid);
        if self.tree.boxes[id].style.rare.ruled() {
            let list = plan.gaps([&cols, &rows]);
            self.draw_gaps(id, Gaps { list, normal: [(Cut::Normal, Beside::All); 2], corner: off, mirrored: plan.rtl.then_some(width) });
        }
        content_h
    }

    pub(crate) fn inner_corner(&self, id: Id) -> (f32, f32) {
        let b = &self.tree.boxes[id];
        (b.border.left + b.padding.left, b.border.top + b.padding.top)
    }

    /// Obraz rozciąga się tylko przy jawnym `stretch`, a drugi wymiar wynika wtedy z jego proporcji.
    fn lay_replaced(&mut self, id: Id, w: f32, h: Option<f32>, (wide, tall): (bool, bool)) {
        // Zmiana jednego wymiaru nie rusza drugiego, jeśli autor go podał.
        self.layout_atomic(id, w, h);
        let b = &self.tree.boxes[id];
        let (st, margin, auto) = (b.style.clone(), b.margin, auto_margins(&b.style));
        let mut size = (b.w, b.h);
        let free = (st.width == Size::Auto, st.height == Size::Auto);
        let wide = wide && free.0 && !auto[1] && !auto[3];
        let tall = tall && free.1 && !auto[0] && !auto[2];
        if wide {
            size.0 = self.clamp_width(id, w - margin.h(), w);
        }
        if let (true, Some(h)) = (tall, h) {
            size.1 = self.clamp_height(id, h - margin.v(), Some(h));
        }
        if wide && !tall && free.1 {
            size.1 = self.ratio_height(id, size.0).map_or(size.1, |v| self.clamp_height(id, v, h));
        } else if tall && !wide && free.0 {
            size.0 = self.ratio_width(id, size.1).map_or(size.0, |v| self.clamp_width(id, v, w));
        }
        if wide || tall {
            self.layout_forced(id, w, h, size.0, Some(size.1));
        }
    }

    /// Pismo od prawej odbija gotową siatkę w poziomie.
    fn mirror(&mut self, id: Id, plan: &Plan, off: f32, width: f32) {
        if self.tree.boxes[id].style.rtl {
            for p in &plan.items {
                let b = &mut self.tree.boxes[p.id];
                b.x = 2.0 * off + width - (b.x - b.margin.left) - b.w - b.margin.h() + b.margin.left;
            }
        }
    }

    /// Ostateczny układ elementu w jego obszarze.
    fn place_item(&mut self, grid: Id, id: Id, (x, y, w, h): (f32, f32, f32, f32), off: (f32, f32)) {
        let s = self.tree.boxes[grid].style.clone();
        let st = self.tree.boxes[id].style.clone();
        let auto = auto_margins(&st);
        let (justify, align) = (justified(&st, &s), pick(st.align_self, s.align_items));
        let (justify, sides) = before_mirror(s.rtl, justify, &auto);
        self.set_edges(id, w);
        if self.tree.boxes[id].kind == Kind::Replaced {
            self.lay_replaced(id, w, Some(h), (justify == Align::Stretch, align == Align::Stretch));
        } else {
            let known = Some(h - self.tree.boxes[id].margin.v()).filter(|_| self.keeps_ratio(id, align));
            let own = self.with_height(id, known, |l| l.item_width(id, justify, w, Some(h)));
            let margin = self.tree.boxes[id].margin.v();
            let forced = if self.given(id, ROW).is_some() {
                Some(h - margin)
            } else {
                let stretch = align == Align::Stretch || align == Align::Normal && st.aspect_ratio.is_none();
                (stretch && !auto[0] && !auto[2] && st.height == Size::Auto).then(|| self.clamp_height(id, h - margin, Some(h)))
            };
            self.layout_forced(id, w, Some(h), own, forced);
        }
        let ((justify, dx), (align, dy)) = (self.on_baseline(id, COL, justify), self.on_baseline(id, ROW, align));
        let b = &mut self.tree.boxes[id];
        b.x = off.0 + x + b.margin.left + offset(w - b.w - b.margin.h(), justify, sides) + dx;
        b.y = off.1 + y + b.margin.top + offset(h - b.h - b.margin.v(), align, (auto[0], auto[2])) + dy;
    }

    /// Wyjęte z przepływu: linie siatki wyznaczają im obszar, a bez krawędzi decyduje wyrównanie.
    fn anchor_absolute(&mut self, id: Id, plan: &Plan, tracks: [&[(f32, f32)]; 2], off: (f32, f32), size: (f32, f32)) {
        let s = self.tree.boxes[id].style.clone();
        // Przy odwróconym układaniu miejsce bez krawędzi jest po stronie, od której zaczynają się elementy.
        let place = |a: usize, align: Align| {
            let back = plan.lanes.is_some_and(|g| if g == a { s.grid_lanes.track_reverse } else { s.grid_lanes.fill_reverse });
            let back = back != (a == COL && s.rtl && !matches!(align, Align::Left | Align::Right));
            stand(align, false, back)
        };
        let sides = |st: &Style| {
            let side = |a: usize| {
                let (axis, t) = (&plan.axes[a], tracks[a]);
                let (from, to) = edges_of(st, a);
                let (from, to) = axis.lines.sides(from, to);
                // Linia spoza siatki działa jak `auto`, czyli krawędź kontenera.
                let line = |n: Option<i32>| usize::try_from(n? + axis.lead as i32).ok().filter(|&i| i <= axis.collapsed.len()).map(|i| axis.line(i));
                let edge = if a == COL { off.0 } else { off.1 };
                let end = |i: usize| t[i].0 + t[i].1;
                let from = line(from).filter(|_| !t.is_empty()).map(|i| edge + t.get(i).map_or_else(|| end(t.len() - 1), |t| t.0));
                let to = line(to).filter(|_| !t.is_empty()).map(|i| edge + if i == 0 { t[0].0 } else { end(i.min(t.len()) - 1) });
                (from, to)
            };
            let (l, r) = side(COL);
            let far = |v: f32| 2.0 * off.0 + size.0 - v;
            (if s.rtl { (r.map(far), l.map(far)) } else { (l, r) }, side(ROW))
        };
        for c in self.tree.boxes[id].children.clone() {
            if !self.tree.is_out_of_flow(c) {
                continue;
            }
            let st = self.tree.boxes[c].style.clone();
            let align = (place(COL, justified(&st, &s)), place(ROW, pick(st.align_self, s.align_items)));
            self.anchor(id, c, sides(&st), (off.0, off.1, size.0, size.1), align);
        }
        if !s.anchors() {
            return;
        }
        // Linie siatki dotyczą też dalszych potomków, jeśli to ona jest ich punktem odniesienia.
        let border = self.tree.boxes[id].border;
        let mut rest: Vec<Id> = self.tree.boxes[id].children.clone();
        while let Some(c) = rest.pop() {
            let b = &self.tree.boxes[c];
            if !b.style.anchors() {
                rest.extend(&b.children);
            }
            for &c in &b.children {
                let st = &self.tree.boxes[c].style;
                if !b.style.anchors() && st.position == Position::Absolute && in_grid(st) {
                    let ((l, r), (t, b)) = sides(st);
                    let (x, y) = (|v: Option<f32>| v.map(|v| v - border.left), |v: Option<f32>| v.map(|v| v - border.top));
                    self.tree.notes.areas.insert(c, (id, ((x(l), x(r)), (y(t), y(b)))));
                }
            }
        }
    }

    /// Linia bazowa siatki: wspólna linia pierwszego wiersza albo linia jego pierwszego elementu.
    fn grid_baseline(&mut self, id: Id, plan: &Plan) {
        let first = plan.items.iter().map(|p| p.at[ROW].0).min();
        let row = || plan.items.iter().filter(|p| Some(p.at[ROW].0) == first);
        let s = &self.tree.boxes[id].style;
        let shared = |p: &&Placed| pick(self.tree.boxes[p.id].style.align_self, s.align_items) == Align::Baseline;
        let known = |p: &&Placed| self.tree.boxes[p.id].baseline.is_some();
        let chosen = row().find(shared).or_else(|| row().filter(known).min_by_key(|p| p.at[COL].0)).or_else(|| row().min_by_key(|p| p.at[COL].0));
        let line = |p: &Placed| {
            let b = &self.tree.boxes[p.id];
            b.y + b.baseline.unwrap_or_else(|| under_edge(s, true, b.h))
        };
        let lanes = self.lanes_axis(id) == Some(COL);
        // Ścieżki są niezależne jak kolumny tekstu: liczą się skrajne elementy każdej z nich, a najpierw te z tekstem.
        let edges = |items: &mut dyn Iterator<Item = &'_ Placed>| {
            let mut found: HashMap<usize, Id> = HashMap::new();
            for p in items {
                (p.at[COL].0..p.at[COL].0 + p.at[COL].1).for_each(|track| _ = found.entry(track).or_insert(p.id));
            }
            let some = found.values().any(|&i| self.tree.boxes[i].baseline.is_some());
            found.retain(|_, &mut i| !some || self.tree.boxes[i].baseline.is_some());
            found
        };
        let base = if lanes {
            let first = edges(&mut plan.items.iter());
            plan.items.iter().filter(|p| first.values().any(|&i| i == p.id)).map(line).min_by(f32::total_cmp)
        } else {
            chosen.map(line)
        };
        // Ostatnia linia bazowa: elementy, które kończą się w ostatnim wierszu.
        let end = |p: &Placed| p.at[ROW].0 + p.at[ROW].1;
        let bottom = plan.items.iter().map(end).max();
        let row = || plan.items.iter().filter(|p| Some(end(p)) == bottom);
        let shared = |p: &&Placed| pick(self.tree.boxes[p.id].style.align_self, s.align_items) == Align::LastBaseline;
        let line = |p: &Placed| self.tree.boxes[p.id].y + self.last_line(p.id, false).unwrap_or(self.tree.boxes[p.id].h);
        let last = if lanes {
            // Elementy ścieżki mogą na siebie zachodzić, więc jej najniższa linia nie musi należeć do ostatniego.
            let last = edges(&mut plan.items.iter().rev());
            plan.items.iter().filter(|p| last.contains_key(&p.at[COL].0)).map(line).max_by(f32::total_cmp)
        } else {
            row().find(shared).or_else(|| row().max_by_key(|p| p.at[COL].0)).map(line)
        };
        match base.zip(last) {
            Some((a, b)) => self.tree.notes.bases.insert(id, (Some(a), Some(b))),
            None => self.tree.notes.bases.remove(&id),
        };
    }
}

/// Automatyczne rozmieszczanie. Układamy zawsze wierszami, a przy `grid-auto-flow: column` zamieniamy osie.
fn auto_place(want: &[[(Option<usize>, usize); 2]], count: [usize; 2], lines: &[Lines; 2], (flip, dense): (bool, bool)) -> Vec<[(usize, usize); 2]> {
    let (major, minor) = if flip { (COL, ROW) } else { (ROW, COL) };
    let mut width = want.iter().map(|w| w[minor].0.unwrap_or(0) + w[minor].1).fold(count[minor].max(1), usize::max);
    let mut used: Vec<Vec<bool>> = Vec::new();
    fn free(used: &[Vec<bool>], r: usize, rs: usize, c: usize, cs: usize) -> bool {
        (r..r + rs).all(|r| used.get(r).is_none_or(|row| !row.iter().skip(c).take(cs).any(|b| *b)))
    }
    let mut placed = vec![(0, 0); want.len()];
    let mut mark = |used: &mut Vec<Vec<bool>>, i: usize, r: usize, c: usize| {
        let (rs, cs) = (want[i][major].1, want[i][minor].1);
        used.resize_with(used.len().max(r + rs), Vec::new);
        for row in &mut used[r..r + rs] {
            row.resize(row.len().max(c + cs), false);
            row[c..c + cs].fill(true);
        }
        placed[i] = (r, c);
    };
    // Najpierw elementy z oboma współrzędnymi, potem z ustalonym wierszem, na końcu reszta.
    for (i, w) in want.iter().enumerate() {
        if let (Some(r), Some(c)) = (w[major].0, w[minor].0) {
            mark(&mut used, i, r, c);
        }
    }
    let mut ends: HashMap<usize, usize> = HashMap::new();
    for (i, w) in want.iter().enumerate() {
        if let (Some(r), None) = (w[major].0, w[minor].0) {
            // Bez `dense` kolejny element tego wiersza nie wraca przed poprzedni.
            let from = if dense { 0 } else { ends.get(&r).copied().unwrap_or(0) };
            let span = w[minor].1;
            let c = (from..).find(|&c| free(&used, r, w[major].1, c, span)).unwrap();
            width = width.max(c + span);
            ends.insert(r, c + span);
            mark(&mut used, i, r, c);
        }
    }
    let (mut cr, mut cc) = (0, 0);
    for (i, w) in want.iter().enumerate() {
        let ((None, rs), (c, cs)) = (w[major], w[minor]) else { continue };
        if dense {
            (cr, cc) = (0, 0); // Gęste układanie szuka luk od początku.
        }
        if let Some(c) = c {
            if c < cc {
                cr += 1;
            }
            while !free(&used, cr, rs, c, cs) {
                cr += 1;
            }
            cc = c;
        } else {
            while cc + cs > width || !free(&used, cr, rs, cc, cs) {
                cc += 1;
                if cc + cs > width {
                    (cr, cc) = (cr + 1, 0);
                }
            }
        }
        mark(&mut used, i, cr, cc);
    }
    want.iter()
        .zip(placed)
        .map(|(w, (r, c))| {
            let at = |a: usize| if a == major { r } else { c };
            from_fn(|a| {
                let (from, span) = if lines[a].closed { lines[a].clamp((Some(at(a) as i32), w[a].1)) } else { (Some(at(a) as i32), w[a].1) };
                (from.unwrap() as usize, from.unwrap() as usize + span)
            })
        })
        .collect()
}
