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

/// Rozwija `repeat(auto-fill, ...)` do liczby powtórzeń, które się mieszczą.
fn expand(t: &Tracks, avail: Option<f32>, gap: f32, items: usize) -> (Vec<Track>, usize, usize) {
    let mut list = t.list.clone();
    let Some((at, repeat, fit)) = &t.auto_repeat else { return (list, 0, 0) };
    let size = |l: &[Track]| l.iter().map(|t| track_px(t, avail).unwrap_or(0.0) + gap).sum::<f32>();
    let (fixed, one) = (size(&list), size(repeat));
    let mut n = avail.map_or(1, |a| if one > 0.0 { ((a + gap - fixed + 0.01) / one).floor().max(1.0) as usize } else { 1 }).min(1000);
    if *fit {
        // Puste ścieżki `auto-fit` znikają.
        n = n.min(items.div_ceil(repeat.len()).max(1));
    }
    let extra: Vec<Track> = std::iter::repeat_n(repeat, n).flatten().cloned().collect();
    let added = extra.len();
    list.splice(at..at, extra);
    (list, *at, added)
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

/// Numer linii (od zera) i ewentualna rozpiętość.
enum Pos {
    Line(usize),
    Span(usize),
}

impl Layout<'_> {
    fn placements(&self, s: &Style, items: &[Id], cols: &mut usize, rows: &mut usize, tracks: (&Tracks, usize, usize)) -> Vec<Placed> {
        let areas = s.grid_areas.as_deref().unwrap_or_default();
        *cols = (*cols).max(areas.iter().map(Vec::len).max().unwrap_or(0)).max(1);
        *rows = (*rows).max(areas.len());
        let area = |name: &str, col: bool| -> Option<(usize, usize)> {
            let cells = areas.iter().enumerate().flat_map(|(r, row)| row.iter().enumerate().filter(|(_, c)| ***c == *name).map(move |(c, _)| if col { c } else { r }));
            let (lo, hi) = cells.fold((usize::MAX, 0), |(lo, hi), v| (lo.min(v), hi.max(v + 1)));
            (hi > 0).then_some((lo, hi))
        };
        let resolve = |l: &GridLine, col: bool, end: bool, count: usize| -> Option<Pos> {
            match l {
                GridLine::Auto => None,
                GridLine::Span(n) => Some(Pos::Span(*n as usize)),
                GridLine::Line(n) => Some(Pos::Line(if *n > 0 { *n as usize - 1 } else { (count as i32 + 1 + n).max(0) as usize })),
                GridLine::Named(name) => {
                    if let Some((a, b)) = area(name, col) {
                        return Some(Pos::Line(if end { b } else { a }));
                    }
                    let t = if col { &s.grid_columns } else { &s.grid_rows };
                    let (base, suffix) = name.strip_suffix("-start").map(|n| (n, false)).or_else(|| name.strip_suffix("-end").map(|n| (n, true))).unwrap_or((name, end));
                    if let Some((a, b)) = area(base, col) {
                        return Some(Pos::Line(if suffix { b } else { a }));
                    }
                    let shift = |i: usize| if col && i > tracks.1 { i + tracks.2 } else { i };
                    let find = |n: &str| t.names.iter().find(|x| *x.0 == *n).map(|x| Pos::Line(shift(x.1)));
                    find(name).or_else(|| find(&format!("{name}-{}", if end { "end" } else { "start" })))
                }
            }
        };
        // Zakres w jednej osi: ustalony początek i rozpiętość albo sama rozpiętość.
        let range = |a: &GridLine, b: &GridLine, col: bool, count: usize| match (resolve(a, col, false, count), resolve(b, col, true, count)) {
            (Some(Pos::Line(a)), Some(Pos::Line(b))) => (Some(a.min(b)), a.abs_diff(b).max(1)),
            (Some(Pos::Line(a)), Some(Pos::Span(n))) => (Some(a), n),
            (Some(Pos::Line(a)), None) => (Some(a), 1),
            (Some(Pos::Span(n)), Some(Pos::Line(b))) => (Some(b.saturating_sub(n)), n.min(b.max(1))),
            (None, Some(Pos::Line(b))) => (Some(b.saturating_sub(1)), 1),
            (Some(Pos::Span(n)), _) | (None, Some(Pos::Span(n))) => (None, n),
            (None, None) => (None, 1),
        };
        // Układamy zawsze wierszami. Przy `grid-auto-flow: column` zamieniamy osie na wejściu i wyjściu.
        let flip = s.grid_flow_column;
        let want: Vec<_> = items
            .iter()
            .map(|&id| {
                let st = &self.tree.boxes[id].style;
                let c = range(&st.grid_column_start, &st.grid_column_end, true, *cols);
                let r = range(&st.grid_row_start, &st.grid_row_end, false, *rows);
                if flip { (id, c, r) } else { (id, r, c) }
            })
            .collect();
        let mut minor = if flip { (*rows).max(1) } else { *cols };
        minor = want.iter().map(|w| w.2.0.unwrap_or(0) + w.2.1).fold(minor, usize::max);
        let mut used: Vec<Vec<bool>> = Vec::new();
        fn free(used: &[Vec<bool>], r: usize, rs: usize, c: usize, cs: usize) -> bool {
            (r..r + rs).all(|r| used.get(r).is_none_or(|row| !row[c..c + cs].iter().any(|b| *b)))
        }
        let mut placed: Vec<Option<(usize, usize)>> = vec![None; want.len()];
        let mut mark = |used: &mut Vec<Vec<bool>>, i: usize, r: usize, c: usize, rs: usize, cs: usize| {
            while used.len() < r + rs {
                used.push(vec![false; minor]);
            }
            used[r..r + rs].iter_mut().for_each(|row| row[c..c + cs].fill(true));
            placed[i] = Some((r, c));
        };
        // Najpierw elementy z oboma współrzędnymi, potem z ustalonym wierszem, na końcu reszta.
        for (i, (_, r, c)) in want.iter().enumerate() {
            if let (Some(r0), Some(c0)) = (r.0, c.0) {
                mark(&mut used, i, r0, c0, r.1, c.1);
            }
        }
        for (i, (_, r, c)) in want.iter().enumerate() {
            if let (Some(r0), None) = (r.0, c.0) {
                let c0 = (0..=minor - c.1).find(|&c0| free(&used, r0, r.1, c0, c.1)).unwrap_or(0);
                mark(&mut used, i, r0, c0, r.1, c.1);
            }
        }
        let (mut cr, mut cc) = (0, 0);
        for (i, (_, r, c)) in want.iter().enumerate() {
            if r.0.is_some() {
                continue;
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
            mark(&mut used, i, cr, cc, r.1, c.1);
        }
        let out: Vec<Placed> = want
            .iter()
            .zip(placed)
            .map(|((id, r, c), at)| {
                let (r0, c0) = at.unwrap();
                let (a, b) = ((r0, r0 + r.1), (c0, c0 + c.1));
                if flip { Placed { id: *id, row: b, col: a } } else { Placed { id: *id, row: a, col: b } }
            })
            .collect();
        *cols = out.iter().map(|p| p.col.1).fold(*cols, usize::max);
        *rows = out.iter().map(|p| p.row.1).fold(*rows, usize::max);
        out
    }

    /// Ścieżki kolumn i rozmieszczenie elementów dla danej szerokości.
    fn grid_columns(&mut self, id: Id, width: Option<f32>) -> (Vec<Placed>, Vec<f32>, usize, f32) {
        let s = self.tree.boxes[id].style.clone();
        let items = self.ordered(id);
        let gap = s.column_gap.resolve(width.unwrap_or(0.0));
        let (mut tracks, at, added) = expand(&s.grid_columns, width, gap, items.len());
        let (mut cols, mut rows) = (tracks.len(), s.grid_rows.list.len());
        let placed = self.placements(&s, &items, &mut cols, &mut rows, (&s.grid_columns, at, added));
        let implicit = s.grid_auto_columns.as_deref().unwrap_or(&[AUTO]);
        while tracks.len() < cols {
            tracks.push(implicit[(tracks.len() - at.min(tracks.len())) % implicit.len()].clone());
        }
        let mut parts: Vec<Contribution> = placed
            .iter()
            .map(|p| {
                let (min, max) = self.outer_intrinsic(p.id);
                let clipped = self.tree.boxes[p.id].style.overflow_hidden();
                Contribution { from: p.col.0, to: p.col.1, min: if clipped { 0.0 } else { min }, max }
            })
            .collect();
        let stretch = matches!(s.justify_content, Align::Normal | Align::Stretch);
        (placed, size_tracks(&tracks, gap, width, &mut parts, stretch), rows, gap)
    }

    pub(crate) fn grid_intrinsic(&mut self, id: Id) -> (f32, f32) {
        let (_, max, _, gap) = self.grid_columns(id, None);
        let total = |v: &[f32]| v.iter().sum::<f32>() + gap * v.len().saturating_sub(1) as f32;
        // Dla minimum pozwalamy każdej ścieżce zejść do najmniejszej treści.
        let (_, min, _, _) = self.grid_columns(id, Some(0.0));
        (total(&min).min(total(&max)), total(&max))
    }

    pub(crate) fn layout_grid(&mut self, id: Id, width: f32, height: Option<f32>) -> f32 {
        let s = self.tree.boxes[id].style.clone();
        let (border, padding) = (self.tree.boxes[id].border, self.tree.boxes[id].padding);
        let (off_x, off_y) = (border.left + padding.left, border.top + padding.top);
        for c in self.tree.boxes[id].children.clone() {
            if self.tree.is_out_of_flow(c) {
                (self.tree.boxes[c].x, self.tree.boxes[c].y) = (off_x, off_y);
            }
        }
        let (placed, cols, row_count, col_gap) = self.grid_columns(id, Some(width));
        let row_gap = match &s.row_gap {
            Len::Linear { px, pct: 0.0 } => *px,
            l => l.resolve(height.unwrap_or(0.0)),
        };
        let span = |v: &[f32], gap: f32, (a, b): (usize, usize)| v[a..b].iter().sum::<f32>() + gap * (b - a - 1) as f32;

        let mut parts = Vec::new();
        let mut widths = Vec::new();
        for p in &placed {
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
        let (mut tracks, ..) = expand(&s.grid_rows, height, row_gap, placed.len());
        let implicit = s.grid_auto_rows.as_deref().unwrap_or(&[AUTO]);
        let explicit = tracks.len();
        while tracks.len() < row_count {
            tracks.push(implicit[(tracks.len() - explicit) % implicit.len()].clone());
        }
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
            b.x = off_x + col_at[p.col.0] + margin.left + offset(area_w - b.w - margin.h(), justify, auto[3], auto[1]);
            b.y = off_y + row_at[p.row.0] + margin.top + offset(area_h - b.h - margin.v(), align, auto[0], auto[2]);
        }
        content_h
    }
}
