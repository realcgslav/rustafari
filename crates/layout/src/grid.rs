//! Układ grid.

use crate::{
    block::{Layout, auto_margins},
    flex::{distribute, resolve_align},
    tree::{Id, Kind},
};
use rf_css::{
    Len, Style,
    style::{Align, GridLine, Size, Track, Tracks},
};
use std::rc::Rc;

#[derive(Clone, Copy)]
struct Placed {
    id: Id,
    row: (usize, usize),
    col: (usize, usize),
}

/// Wkład elementu w ścieżki `from..to`: rozmiar minimalny i maksymalny.
struct Contribution {
    from: usize,
    to: usize,
    min: f32,
    max: f32,
}

const AUTO: Track = Track::Size(Size::Auto);

fn track_px(t: &Track, base: Option<f32>) -> Option<f32> {
    match t {
        Track::Size(Size::Len(l)) => l.resolve_opt(base),
        Track::MinMax(min, max) => track_px(max, base).or_else(|| if let Size::Len(l) = min { l.resolve_opt(base) } else { None }),
        _ => None,
    }
}

/// Jawne ścieżki jednej osi z rozwiniętym `repeat(auto-fill, ...)`.
struct Explicit<'a> {
    spec: &'a Tracks,
    list: Vec<Track>,
    /// Liczba jawnych ścieżek, także tych, które wynikają tylko z `grid-template-areas`.
    count: usize,
    /// Ścieżki z automatycznego powtórzenia: początek i liczba.
    repeated: (usize, usize),
}

impl<'a> Explicit<'a> {
    fn new(spec: &'a Tracks, areas: usize, avail: Option<f32>, gap: f32) -> Self {
        let mut list = spec.list.clone();
        let mut repeated = (0, 0);
        if let Some((at, repeat, _)) = &spec.auto_repeat {
            let size = |l: &[Track]| l.iter().map(|t| track_px(t, avail).unwrap_or(0.0) + gap).sum::<f32>();
            let (fixed, one) = (size(&list), size(repeat));
            let n = avail.map_or(1, |a| if one > 0.0 { ((a + gap - fixed + 0.01) / one).floor().max(1.0) as usize } else { 1 }).min(1000);
            repeated = (*at, n * repeat.len());
            list.splice(at..at, std::iter::repeat_n(repeat, n).flatten().cloned());
        }
        Self { spec, count: list.len().max(areas), list, repeated }
    }

    /// Wszystkie ścieżki osi. `lead` z nich leży przed jawną siatką.
    fn tracks(&self, axis: &Axis, auto: &Option<Rc<[Track]>>) -> Vec<Track> {
        let auto = auto.as_deref().unwrap_or(&[AUTO]);
        let own = self.list.len();
        (0..axis.count)
            .filter(|i| !axis.collapsed[*i])
            .map(|i| match i.checked_sub(axis.lead) {
                Some(i) => self.list.get(i).unwrap_or_else(|| &auto[(i - own) % auto.len()]),
                None => &auto[auto.len() - 1 - (axis.lead - 1 - i) % auto.len()],
            })
            .cloned()
            .collect()
    }
}

/// Oś po rozmieszczeniu elementów.
struct Axis {
    lead: usize,
    count: usize,
    /// Puste ścieżki `auto-fit`, które znikają razem z odstępem.
    collapsed: Vec<bool>,
}

impl Axis {
    fn new(e: &Explicit, lead: usize, items: impl Iterator<Item = (usize, usize)> + Clone) -> Self {
        let count = items.clone().map(|i| i.1).fold(lead + e.count, usize::max);
        let mut collapsed = vec![false; count];
        if e.spec.auto_repeat.as_ref().is_some_and(|r| r.2) {
            let from = lead + e.repeated.0;
            collapsed[from..from + e.repeated.1].fill(true);
            items.for_each(|(a, b)| collapsed[a..b].fill(false));
        }
        Self { lead, count, collapsed }
    }

    /// Numer linii po usunięciu zwiniętych ścieżek.
    fn line(&self, i: usize) -> usize {
        i - self.collapsed[..i].iter().filter(|c| **c).count()
    }
}

/// Rozmieszczone elementy i obie osie: kolumny i wiersze.
struct Placement {
    items: Vec<Placed>,
    cols: Axis,
    rows: Axis,
}

/// Rozmiary ścieżek jednej osi.
fn size_tracks(tracks: &[Track], gap: f32, avail: Option<f32>, items: &mut [Contribution], stretch: bool) -> Vec<f32> {
    let n = tracks.len();
    let mut base = vec![0.0f32; n];
    let mut limit = vec![f32::INFINITY; n];
    #[derive(Clone, Copy, PartialEq)]
    enum K {
        Fixed(f32),
        Min,
        Max,
        Auto,
    }
    let of = |s: &Size| match s {
        Size::Len(l) => l.resolve_opt(avail).map_or(K::Auto, K::Fixed),
        Size::MinContent => K::Min,
        Size::MaxContent => K::Max,
        _ => K::Auto,
    };
    let split = |t: &Track| match t {
        Track::Size(s) => (of(s), of(s), 0.0),
        Track::Fr(f) => (K::Auto, K::Auto, *f),
        Track::FitContent(_) => (K::Auto, K::Max, 0.0),
        Track::MinMax(a, b) => match &**b {
            Track::Fr(f) => (of(a), K::Auto, *f),
            Track::Size(b) => (of(a), of(b), 0.0),
            _ => (of(a), K::Auto, 0.0),
        },
    };
    let kinds: Vec<(K, K, f32)> = tracks.iter().map(split).collect();
    for (i, (min, max, _)) in kinds.iter().enumerate() {
        if let K::Fixed(v) = min {
            base[i] = *v;
        }
        limit[i] = if let K::Fixed(v) = max { v.max(base[i]) } else { base[i] };
    }
    items.sort_by_key(|c| c.to - c.from);
    for c in items.iter() {
        let span = c.from..c.to;
        let gaps = gap * (c.to - c.from - 1) as f32;
        // Elastyczne ścieżki przejmują całe rozciąganie, jeśli element na nie zachodzi.
        let flexible: Vec<usize> = span.clone().filter(|&i| kinds[i].2 > 0.0 && !matches!(kinds[i].0, K::Fixed(_))).collect();
        let grow_min: Vec<usize> = if flexible.is_empty() { span.clone().filter(|&i| !matches!(kinds[i].0, K::Fixed(_))).collect() } else { flexible };
        let want = |k: K| if k == K::Max { c.max } else { c.min };
        if !grow_min.is_empty() && !(c.to - c.from > 1 && span.clone().any(|i| kinds[i].2 > 0.0)) {
            let need = grow_min.iter().map(|&i| want(kinds[i].0)).fold(0.0, f32::max);
            let have: f32 = span.clone().map(|i| base[i]).sum::<f32>() + gaps;
            let add = (need - have).max(0.0) / grow_min.len() as f32;
            grow_min.iter().for_each(|&i| base[i] += add);
        }
        let grow_max: Vec<usize> = span.clone().filter(|&i| !matches!(kinds[i].1, K::Fixed(_))).collect();
        if !grow_max.is_empty() {
            let need = grow_max.iter().map(|&i| if kinds[i].1 == K::Min { c.min } else { c.max }).fold(0.0, f32::max);
            let have: f32 = span.clone().map(|i| limit[i]).sum::<f32>() + gaps;
            let add = (need - have).max(0.0) / grow_max.len() as f32;
            grow_max.iter().for_each(|&i| limit[i] += add);
        }
        span.for_each(|i| limit[i] = limit[i].max(base[i]));
    }
    for (i, t) in tracks.iter().enumerate() {
        if let Track::FitContent(l) = t {
            limit[i] = limit[i].min(l.resolve(avail.unwrap_or(0.0))).max(base[i]);
        }
    }
    let gaps = gap * n.saturating_sub(1) as f32;
    let fr_total: f32 = kinds.iter().map(|k| k.2).sum();
    let Some(avail) = avail else {
        // Bez ograniczenia każda ścieżka dostaje tyle, ile chce treść.
        let fr = (0..n).filter(|&i| kinds[i].2 > 0.0).map(|i| limit[i] / kinds[i].2.max(1.0)).fold(0.0, f32::max);
        return (0..n).map(|i| if kinds[i].2 > 0.0 { (fr * kinds[i].2).max(base[i]) } else { limit[i] }).collect();
    };
    // Rozciąganie do maksimów, po równo między ścieżki, które mają jeszcze zapas.
    let mut free = avail - gaps - base.iter().sum::<f32>();
    while free > 0.01 {
        let open: Vec<usize> = (0..n).filter(|&i| kinds[i].2 == 0.0 && limit[i] > base[i] + 0.001).collect();
        if open.is_empty() {
            break;
        }
        let share = open.iter().map(|&i| limit[i] - base[i]).fold(free / open.len() as f32, f32::min);
        open.iter().for_each(|&i| base[i] += share);
        free -= share * open.len() as f32;
    }
    if fr_total > 0.0 {
        let mut fixed: Vec<bool> = kinds.iter().map(|k| k.2 == 0.0).collect();
        loop {
            let used: f32 = (0..n).filter(|&i| fixed[i]).map(|i| base[i]).sum::<f32>() + gaps;
            let sum: f32 = (0..n).filter(|&i| !fixed[i]).map(|i| kinds[i].2).sum();
            let fr = (avail - used).max(0.0) / sum.max(1.0);
            // Ścieżka, której treść jest szersza niż jej udział, przestaje być elastyczna.
            match (0..n).find(|&i| !fixed[i] && base[i] > fr * kinds[i].2 + 0.001) {
                Some(i) => fixed[i] = true,
                None => {
                    (0..n).filter(|&i| !fixed[i]).for_each(|i| base[i] = fr * kinds[i].2);
                    break;
                }
            }
        }
    } else if stretch && free > 0.01 {
        let auto: Vec<usize> = (0..n).filter(|&i| kinds[i].1 == K::Auto).collect();
        auto.iter().for_each(|&i| base[i] += free / auto.len() as f32);
    }
    base
}

/// Numer linii liczony od początku jawnej siatki albo rozpiętość.
enum Pos {
    Line(i32),
    Span(usize),
}

/// Położenie w jednej osi: ustalony początek i rozpiętość albo sama rozpiętość.
type Range = (Option<i32>, usize);

fn resolve(s: &Style, e: &Explicit, l: &GridLine, col: bool, end: bool) -> Option<Pos> {
    let areas = s.grid_areas.as_deref().unwrap_or_default();
    let area = |name: &str| -> Option<(i32, i32)> {
        let cells = areas.iter().enumerate().flat_map(|(r, row)| row.iter().enumerate().filter(|(_, c)| ***c == *name).map(move |(c, _)| if col { c } else { r } as i32));
        let (lo, hi) = cells.fold((i32::MAX, 0), |(lo, hi), v| (lo.min(v), hi.max(v + 1)));
        (hi > 0).then_some((lo, hi))
    };
    let line = match l {
        GridLine::Auto => return None,
        GridLine::Span(n) => return Some(Pos::Span((*n as usize).min(1000))),
        GridLine::Line(n) => (if *n > 0 { n - 1 } else { e.count as i32 + 1 + n }).clamp(-1000, 1000),
        GridLine::Named(name) => {
            let (base, suffix) = name.strip_suffix("-start").map(|n| (n, false)).or_else(|| name.strip_suffix("-end").map(|n| (n, true))).unwrap_or((name, end));
            let find = |n: &str| e.spec.names.iter().find(|x| *x.0 == *n).map(|x| (x.1 + if x.1 > e.repeated.0 { e.repeated.1 } else { 0 }) as i32);
            area(name)
                .map(|a| if end { a.1 } else { a.0 })
                .or_else(|| area(base).map(|a| if suffix { a.1 } else { a.0 }))
                .or_else(|| find(name))
                .or_else(|| find(&format!("{name}-{}", if end { "end" } else { "start" })))
                // Nieznaną nazwę mają umownie wszystkie linie za jawną siatką.
                .unwrap_or(e.count as i32 + 1)
        }
    };
    Some(Pos::Line(line))
}

fn range(s: &Style, e: &Explicit, (a, b): (&GridLine, &GridLine), col: bool) -> Range {
    match (resolve(s, e, a, col, false), resolve(s, e, b, col, true)) {
        (Some(Pos::Line(a)), Some(Pos::Line(b))) => (Some(a.min(b)), a.abs_diff(b).max(1) as usize),
        (Some(Pos::Line(a)), Some(Pos::Span(n))) => (Some(a), n),
        (Some(Pos::Line(a)), None) => (Some(a), 1),
        (Some(Pos::Span(n)), Some(Pos::Line(b))) => (Some(b - n as i32), n),
        (None, Some(Pos::Line(b))) => (Some(b - 1), 1),
        (Some(Pos::Span(n)), _) | (None, Some(Pos::Span(n))) => (None, n),
        (None, None) => (None, 1),
    }
}

fn lines(s: &Style, col: bool) -> (&GridLine, &GridLine) {
    if col { (&s.grid_column_start, &s.grid_column_end) } else { (&s.grid_row_start, &s.grid_row_end) }
}

impl Layout<'_> {
    fn placements(&self, s: &Style, items: &[Id], cols: &Explicit, rows: &Explicit) -> Placement {
        // Układamy zawsze wierszami. Przy `grid-auto-flow: column` zamieniamy osie na wejściu i wyjściu.
        let (flip, dense) = s.grid_flow;
        let ranges: Vec<(Range, Range)> = items
            .iter()
            .map(|&id| {
                let st = &self.tree.boxes[id].style;
                (range(s, cols, lines(st, true), true), range(s, rows, lines(st, false), false))
            })
            .collect();
        let lead = |f: fn(&(Range, Range)) -> Range| ranges.iter().filter_map(|r| f(r).0).fold(0, i32::min).unsigned_abs() as usize;
        let (lead_c, lead_r) = (lead(|r| r.0), lead(|r| r.1));
        let shift = |r: Range, lead: usize| (r.0.map(|a| (a + lead as i32) as usize), r.1);
        let want: Vec<_> = ranges
            .iter()
            .map(|(c, r)| {
                let (c, r) = (shift(*c, lead_c), shift(*r, lead_r));
                if flip { (c, r) } else { (r, c) }
            })
            .collect();
        let minor = if flip { lead_r + rows.count } else { lead_c + cols.count }.max(1);
        let minor = want.iter().map(|w| w.1.0.unwrap_or(0) + w.1.1).fold(minor, usize::max);
        let mut used: Vec<Vec<bool>> = Vec::new();
        fn free(used: &[Vec<bool>], r: usize, rs: usize, c: usize, cs: usize) -> bool {
            (r..r + rs).all(|r| used.get(r).is_none_or(|row| !row[c..c + cs].iter().any(|b| *b)))
        }
        let mut placed: Vec<(usize, usize)> = vec![(0, 0); want.len()];
        let mut mark = |used: &mut Vec<Vec<bool>>, i: usize, r: usize, c: usize| {
            let (rs, cs) = (want[i].0.1, want[i].1.1);
            while used.len() < r + rs {
                used.push(vec![false; minor]);
            }
            used[r..r + rs].iter_mut().for_each(|row| row[c..c + cs].fill(true));
            placed[i] = (r, c);
        };
        // Najpierw elementy z oboma współrzędnymi, potem z ustalonym wierszem, na końcu reszta.
        for (i, (r, c)) in want.iter().enumerate() {
            if let (Some(r0), Some(c0)) = (r.0, c.0) {
                mark(&mut used, i, r0, c0);
            }
        }
        for (i, (r, c)) in want.iter().enumerate() {
            if let (Some(r0), None) = (r.0, c.0) {
                let c0 = (0..=minor - c.1).find(|&c0| free(&used, r0, r.1, c0, c.1)).unwrap_or(0);
                mark(&mut used, i, r0, c0);
            }
        }
        let (mut cr, mut cc) = (0, 0);
        for (i, (r, c)) in want.iter().enumerate() {
            if r.0.is_some() {
                continue;
            }
            if dense {
                (cr, cc) = (0, 0); // Gęste układanie szuka luk od początku.
            }
            if let Some(c0) = c.0 {
                if c0 < cc {
                    cr += 1;
                }
                while !free(&used, cr, r.1, c0, c.1) {
                    cr += 1;
                }
                cc = c0;
            } else {
                while cc + c.1 > minor || !free(&used, cr, r.1, cc, c.1) {
                    cc += 1;
                    if cc + c.1 > minor {
                        (cr, cc) = (cr + 1, 0);
                    }
                }
            }
            mark(&mut used, i, cr, cc);
        }
        let cells = want.iter().zip(placed).map(|((r, c), (r0, c0))| {
            let (a, b) = ((r0, r0 + r.1), (c0, c0 + c.1));
            if flip { (b, a) } else { (a, b) }
        });
        let cells: Vec<_> = cells.collect();
        let cols = Axis::new(cols, lead_c, cells.iter().map(|c| c.1));
        let rows = Axis::new(rows, lead_r, cells.iter().map(|c| c.0));
        let compact = |a: &Axis, (from, to): (usize, usize)| (a.line(from), a.line(to));
        let items = items.iter().zip(cells).map(|(&id, (r, c))| Placed { id, row: compact(&rows, r), col: compact(&cols, c) }).collect();
        Placement { items, cols, rows }
    }

    /// Jawne ścieżki obu osi. Bez podanej wysokości `repeat(auto-fill)` wierszy daje jedno powtórzenie.
    fn explicit<'s>(&self, s: &'s Style, width: Option<f32>, height: Option<f32>) -> (Explicit<'s>, Explicit<'s>) {
        let areas = s.grid_areas.as_deref().unwrap_or_default();
        let gap = |l: &Len, base: Option<f32>| l.resolve(base.unwrap_or(0.0));
        (
            Explicit::new(&s.grid_columns, areas.iter().map(Vec::len).max().unwrap_or(0), width, gap(&s.column_gap, width)),
            Explicit::new(&s.grid_rows, areas.len(), height, gap(&s.row_gap, height)),
        )
    }

    /// Rozmieszczenie elementów i szerokości kolumn dla danej szerokości.
    fn grid_columns(&mut self, id: Id, width: Option<f32>, height: Option<f32>) -> (Placement, Vec<f32>, f32) {
        let s = self.tree.boxes[id].style.clone();
        let items = self.ordered(id);
        let gap = s.column_gap.resolve(width.unwrap_or(0.0));
        let (cols, rows) = self.explicit(&s, width, height);
        let placement = self.placements(&s, &items, &cols, &rows);
        let mut parts: Vec<Contribution> = placement
            .items
            .iter()
            .map(|p| {
                let (min, max) = self.outer_intrinsic(p.id);
                let clipped = self.tree.boxes[p.id].style.overflow_hidden();
                Contribution { from: p.col.0, to: p.col.1, min: if clipped { 0.0 } else { min }, max }
            })
            .collect();
        let stretch = matches!(s.justify_content, Align::Normal | Align::Stretch);
        let sizes = size_tracks(&cols.tracks(&placement.cols, &s.grid_auto_columns), gap, width, &mut parts, stretch);
        (placement, sizes, gap)
    }

    pub(crate) fn grid_intrinsic(&mut self, id: Id) -> (f32, f32) {
        let (_, max, gap) = self.grid_columns(id, None, None);
        let total = |v: &[f32]| v.iter().sum::<f32>() + gap * v.len().saturating_sub(1) as f32;
        // Dla minimum pozwalamy każdej ścieżce zejść do najmniejszej treści.
        let (_, min, _) = self.grid_columns(id, Some(0.0), None);
        (total(&min).min(total(&max)), total(&max))
    }

    pub(crate) fn layout_grid(&mut self, id: Id, width: f32, height: Option<f32>) -> f32 {
        let s = self.tree.boxes[id].style.clone();
        let (border, padding) = (self.tree.boxes[id].border, self.tree.boxes[id].padding);
        let (off_x, off_y) = (border.left + padding.left, border.top + padding.top);
        let (placement, cols, col_gap) = self.grid_columns(id, Some(width), height);
        let placed = &placement.items;
        let row_gap = match &s.row_gap {
            Len::Linear { px, pct: 0.0 } => *px,
            l => l.resolve(height.unwrap_or(0.0)),
        };
        let span = |v: &[f32], gap: f32, (a, b): (usize, usize)| v[a..b].iter().sum::<f32>() + gap * (b - a - 1) as f32;

        let mut parts = Vec::new();
        let mut widths = Vec::new();
        for p in placed {
            self.set_edges(p.id, width);
            let area = span(&cols, col_gap, p.col);
            let st = self.tree.boxes[p.id].style.clone();
            let margin = self.tree.boxes[p.id].margin;
            let auto = auto_margins(&st);
            let justify = resolve_align(st.justify_self, s.justify_items);
            let replaced = self.tree.boxes[p.id].kind == Kind::Replaced;
            if replaced {
                self.layout_atomic(p.id, area, None);
            } else {
                let w = match self.specified_width(p.id, area) {
                    Some(w) => w,
                    None if justify == Align::Stretch && !auto[1] && !auto[3] => area - margin.h(),
                    None => self.fit_content(p.id, area - margin.h()),
                };
                let w = self.clamp_width(p.id, w, area);
                self.layout_forced(p.id, area, None, w, None);
            }
            let b = &self.tree.boxes[p.id];
            widths.push((b.w, justify, replaced));
            let h = b.h + margin.v();
            parts.push(Contribution { from: p.row.0, to: p.row.1, min: h, max: h });
        }
        let (explicit_cols, explicit_rows) = self.explicit(&s, Some(width), height);
        let tracks = explicit_rows.tracks(&placement.rows, &s.grid_auto_rows);
        // `min-height` działa jak ustalona wysokość, gdy treść jest niższa.
        let extra_v = border.v() + padding.v();
        let natural = size_tracks(&tracks, row_gap, None, &mut parts, false);
        let total = |v: &[f32], gap: f32| v.iter().sum::<f32>() + gap * v.len().saturating_sub(1) as f32;
        let content = total(&natural, row_gap);
        let clamped = self.clamp_height(id, content + extra_v, None) - extra_v;
        let target = height.or((clamped > content + 0.01).then_some(clamped));
        let stretch_rows = matches!(s.align_content, Align::Normal | Align::Stretch);
        let rows = match target {
            Some(h) => size_tracks(&tracks, row_gap, Some(h), &mut parts, stretch_rows),
            None => natural,
        };
        let content_h = target.unwrap_or(content);

        let starts = |v: &[f32], gap: f32, align: Align, size: f32| {
            let (mut at, step) = distribute(align, size - total(v, gap), v.len());
            v.iter()
                .map(|t| {
                    let start = at;
                    at += t + gap + step;
                    start
                })
                .collect::<Vec<f32>>()
        };
        let col_at = starts(&cols, col_gap, s.justify_content, width);
        let row_at = starts(&rows, row_gap, s.align_content, content_h);
        for (p, (w, justify, replaced)) in placed.iter().zip(widths) {
            let area_w = col_at[p.col.1 - 1] + cols[p.col.1 - 1] - col_at[p.col.0];
            // Pismo od prawej odbija siatkę w poziomie.
            let area_x = if s.rtl { width - col_at[p.col.0] - area_w } else { col_at[p.col.0] };
            let area_h = row_at[p.row.1 - 1] + rows[p.row.1 - 1] - row_at[p.row.0];
            let st = self.tree.boxes[p.id].style.clone();
            let margin = self.tree.boxes[p.id].margin;
            let auto = auto_margins(&st);
            let align = resolve_align(st.align_self, s.align_items);
            if replaced {
                self.layout_atomic(p.id, area_w, Some(area_h));
            } else {
                let stretch = align == Align::Stretch && !auto[0] && !auto[2] && st.height == Size::Auto && st.aspect_ratio.is_none();
                let forced = stretch.then(|| self.clamp_height(p.id, area_h - margin.v(), Some(area_h)));
                self.layout_forced(p.id, area_w, Some(area_h), w, forced);
            }
            let b = &mut self.tree.boxes[p.id];
            let offset = |free: f32, align: Align, start: bool, end: bool| match (start, end) {
                (true, true) => free.max(0.0) / 2.0,
                (true, false) => free.max(0.0),
                (false, true) => 0.0,
                _ => match align {
                    Align::Center => free / 2.0,
                    Align::End | Align::FlexEnd | Align::SelfEnd | Align::Right => free,
                    _ => 0.0,
                },
            };
            let free = area_w - b.w - margin.h();
            let at = offset(free, justify, auto[3], auto[1]);
            b.x = off_x + area_x + margin.left + if s.rtl && !auto[1] && !auto[3] && !matches!(justify, Align::Left | Align::Right) { free - at } else { at };
            b.y = off_y + row_at[p.row.0] + margin.top + offset(area_h - b.h - margin.v(), align, auto[0], auto[2]);
        }
        // Wyjęte z przepływu: linie siatki wyznaczają im obszar, a bez krawędzi decyduje wyrównanie.
        for c in self.tree.boxes[id].children.clone() {
            if !self.tree.is_out_of_flow(c) {
                continue;
            }
            let st = self.tree.boxes[c].style.clone();
            let side = |col: bool| {
                let (e, axis) = if col { (&explicit_cols, &placement.cols) } else { (&explicit_rows, &placement.rows) };
                let (at, sizes, off) = if col { (&col_at, &cols, off_x) } else { (&row_at, &rows, off_y) };
                let (a, b) = lines(&st, col);
                let find = |l, end| match resolve(&s, e, l, col, end) {
                    Some(Pos::Line(n)) => Some(n),
                    _ => None,
                };
                let (mut from, mut to) = (find(a, false), find(b, true));
                match (from, to, resolve(&s, e, a, col, false), resolve(&s, e, b, col, true)) {
                    (Some(a), Some(b), ..) if a > b => (from, to) = (to, from),
                    (Some(a), Some(b), ..) if a == b => to = None,
                    (Some(a), None, _, Some(Pos::Span(n))) => to = Some(a + n as i32),
                    (None, Some(b), Some(Pos::Span(n)), _) => from = Some(b - n as i32),
                    _ => {}
                }
                // Linia spoza siatki działa jak `auto`, czyli krawędź kontenera.
                let line = |n: Option<i32>| usize::try_from(n? + axis.lead as i32).ok().filter(|&i| i <= axis.count).map(|i| axis.line(i));
                let end_of = |i: usize| at[i] + sizes[i];
                let from = line(from).filter(|_| !at.is_empty()).map(|i| off + at.get(i).copied().unwrap_or_else(|| end_of(i - 1)));
                let to = line(to).filter(|_| !at.is_empty()).map(|i| off + if i == 0 { at[0] } else { end_of(i - 1) });
                (from, to)
            };
            let area = (side(true), side(false));
            let align = (resolve_align(st.justify_self, s.justify_items), resolve_align(st.align_self, s.align_items));
            self.anchor(c, area, (off_x, off_y, width, content_h), align);
        }
        content_h
    }
}
