//! `grid-lanes`: w jednej osi zwykłe ścieżki siatki, w drugiej elementy jeden za drugim, zawsze na najkrótszej ścieżce.

use super::*;
use rf_css::style::Lanes;

/// Ścieżki, których `auto-fit` nie zwija: zajęte wprost i tyle pierwszych, ile zajmą pozostałe elementy.
pub(super) fn filled(want: &[[(Option<usize>, usize); 2]], g: usize, count: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = want.iter().filter_map(|w| w[g].0.map(|a| (a, a + w[g].1))).collect();
    let loose = || want.iter().filter(|w| w[g].0.is_none()).map(|w| w[g].1);
    let count = out.iter().map(|c| c.1).chain(loose()).fold(count, usize::max);
    out.extend((0..count.min(loose().sum())).map(|i| (i, i + 1)));
    // Ostatnia ścieżka istnieje, nawet gdy nic na niej nie leży.
    out.push((count, count));
    out
}

/// Gdzie w osi układania leży element i ile zajmuje razem z marginesami.
type Slot = (f32, f32);

struct Packing<'a> {
    sizes: &'a [f32],
    gap: f32,
    tolerance: f32,
    dense: bool,
    reverse: bool,
}

impl Packing<'_> {
    /// Pierwsza linia o najlepszym położeniu, zaczynając od `cursor`. Różnice mniejsze niż próg nie liczą się.
    fn choose(&self, spots: &[(usize, f32)], cursor: usize) -> (usize, f32) {
        let best = spots.iter().map(|s| s.1).fold(f32::INFINITY, f32::min);
        let mut tied = spots.iter().filter(|s| s.1 <= best + self.tolerance + 0.001);
        *tied.clone().find(|s| s.0 >= cursor).or_else(|| tied.next()).unwrap()
    }

    /// Układa elementy po kolei. `outer` układa element i podaje jego rozmiar w osi układania.
    fn run(&self, items: &mut [Placed], g: usize, mut outer: impl FnMut(&Placed) -> f32) -> Vec<Slot> {
        let n = self.sizes.len().max(1);
        let mut running = vec![0.0f32; n];
        let mut busy: Vec<Vec<Slot>> = vec![Vec::new(); n];
        let mut cursor = 0;
        let mut out = Vec::new();
        // Przy odwróconych ścieżkach wszystko dzieje się w lustrze.
        let flip = |i: usize, span: usize| if self.reverse { n - i - span } else { i };
        for p in items {
            let span = (p.at[g].1 - p.at[g].0).min(n);
            let tracks = |i: usize| (0..span).map(move |k| flip(i + k, 1));
            let top = |running: &[f32], i: usize| tracks(i).map(|t| running[t]).fold(0.0, f32::max);
            let auto = p.auto;
            let fixed = flip(p.at[g].0.min(n - span), span);
            let mut line = if auto {
                let spots: Vec<_> = (0..=n - span).map(|i| (i, top(&running, i))).collect();
                self.choose(&spots, cursor).0
            } else {
                fixed
            };
            let seat = |line: usize| (flip(line, span), flip(line, span) + span);
            p.at[g] = seat(line);
            p.auto = false;
            let mut at = top(&running, line);
            let size = outer(p);
            let mut moved = false;
            if self.dense {
                // Luka musi mieć tę samą szerokość, bo element jest już ułożony.
                let wide = |i: usize| tracks(i).map(|t| self.sizes[t]).sum::<f32>();
                let holes: Vec<_> = (0..=n - span)
                    .filter(|&i| if auto { (wide(i) - wide(line)).abs() < 0.01 } else { i == fixed })
                    .filter_map(|i| {
                        let ends = tracks(i).flat_map(|t| busy[t].iter().map(|b| b.1));
                        let fits = |y: f32| tracks(i).all(|t| busy[t].iter().all(|b| y > b.1 - 0.01 || b.0 > y + size.max(0.0) + self.gap - 0.01));
                        let y = [0.0].into_iter().chain(ends).filter(|&y| y + size + self.gap <= top(&running, i) + 0.01 && fits(y)).fold(f32::INFINITY, f32::min);
                        y.is_finite().then_some((i, y))
                    })
                    .collect();
                if !holes.is_empty() {
                    (line, at) = self.choose(&holes, 0);
                    p.at[g] = seat(line);
                    moved = true;
                }
            }
            for t in tracks(line) {
                running[t] = running[t].max(at + size + self.gap);
                busy[t].push((at, at + size + self.gap));
            }
            if auto && !moved {
                cursor = line + span;
            }
            out.push((at, size));
        }
        out
    }
}

/// Wolne miejsce za każdym elementem: do następnego na jego ścieżkach albo do `end`.
fn slack(items: &[Placed], g: usize, slots: &[Slot], gap: f32, end: f32) -> Vec<f32> {
    let after = |i: usize| {
        let ((a, b), (at, size)) = (items[i].at[g], slots[i]);
        let next = items.iter().zip(slots).enumerate().filter(|(j, (p, s))| *j != i && p.at[g].0 < b && p.at[g].1 > a && s.0 >= at + size - 0.01);
        next.map(|(_, (_, s))| s.0 - gap).fold(end, f32::min) - at - size
    };
    (0..items.len()).map(after).collect()
}

pub(super) fn mirrored(a: Align) -> Align {
    match a {
        Align::Start | Align::SelfStart | Align::FlexStart | Align::Left | Align::Baseline => Align::End,
        Align::End | Align::SelfEnd | Align::FlexEnd | Align::Right | Align::LastBaseline => Align::Start,
        Align::SafeEnd => Align::Start,
        a => a,
    }
}

fn extent(slots: &[Slot]) -> f32 {
    slots.iter().map(|s| s.0 + s.1).fold(0.0, f32::max)
}

impl Layout<'_> {
    /// Rozmiar jednego powtórzenia i reszty ścieżek, gdy `repeat(auto-fill)` zawiera ścieżki zależne od treści.
    pub(super) fn repeated_sizes(&mut self, id: Id, a: usize, size: [Option<f32>; 2], gap: f32) -> Option<(f32, f32)> {
        let s = self.tree.boxes[id].style.clone();
        let parts = &template(&s, a).parts;
        let inner = parts.iter().find_map(|p| if let Part::Auto(_, inner) = p { Some(inner) } else { None })?;
        let count = |l: &[Part]| l.iter().filter(|p| matches!(p, Part::Track(_))).count();
        if !parts.iter().chain(inner).any(|p| matches!(p, Part::Track(t) if fixed(t, size[a]).is_none())) {
            return None;
        }
        let ids = self.ordered(id);
        let spans: Vec<usize> = ids
            .iter()
            .map(|&c| {
                let (from, to) = edges_of(&self.tree.boxes[c].style, a);
                Lines::default().place(from, to, 1).1
            })
            .collect();
        let each = count(inner).max(1);
        let times = 2 + spans.iter().copied().max().unwrap_or(1).saturating_sub(2) / each;
        let lines = Lines::new(template(&s, a), Vec::new(), 0, |_, _| times);
        let from = lines.repeated.0.start;
        let n = lines.tracks.len();
        let items = ids.iter().zip(spans).map(|(&id, span)| Placed { id, at: from_fn(|k| (0, if k == a { span.min(n) } else { 1 })), auto: true }).collect();
        let stack = Lines::single();
        let axis = |l: Lines| Axis::new(l, 0, gap, None, [(0, 0)].into_iter());
        let axes = if a == COL { [axis(lines), axis(stack)] } else { [axis(stack), axis(lines)] };
        let mut plan = Plan { items, axes, lanes: Some(a), rtl: s.rtl, room: size[COL].map_or(Room::Max, Room::Px) };
        plan.axes[a].collapsed.fill(false);
        plan.axes[a].tracks.clone_from(&plan.axes[a].lines.tracks);
        let sizes = self.sizes(id, &plan, a, &[(0.0, size[COL].unwrap_or(0.0))], Room::Max);
        let one = (0..each).map(|i| (0..times).map(|t| sizes[from + t * each + i]).fold(0.0, f32::max) + gap).sum();
        let rest = sizes.iter().enumerate().filter(|(i, _)| !(from..from + times * each).contains(i)).map(|(_, v)| v + gap).sum();
        Some((rest, one))
    }

    fn pack(&mut self, id: Id, plan: &mut Plan, g: usize, sizes: &[f32], base: Option<f32>, mut outer: impl FnMut(&mut Self, &Placed, &Plan) -> f32) -> Vec<Slot> {
        let s = self.tree.boxes[id].style.clone();
        let packing = Packing {
            sizes,
            gap: plan.axes[1 - g].gap,
            tolerance: s.fit_tolerance.as_ref().map_or(s.font_size, |l| if l.resolve(1.0).is_infinite() { f32::MAX } else { l.resolve(base.unwrap_or(0.0)) }),
            dense: s.lanes_dense || s.grid_flow.1,
            reverse: s.grid_lanes.track_reverse,
        };
        let mut items = std::mem::take(&mut plan.items);
        let out = packing.run(&mut items, g, |p| outer(self, p, plan));
        plan.items = items;
        out
    }

    /// Szerokość `grid-lanes` układanego w wierszach przy najmniejszych albo największych szerokościach elementów.
    pub(super) fn lanes_width(&mut self, id: Id, plan: &mut Plan, height: Option<f32>) -> f32 {
        let (rows, _) = self.rows(id, plan, &[(0.0, 0.0)], height);
        // Ścieżki podsiatki mogą być jeszcze nieznane, ale ich liczba już jest.
        let sizes: Vec<f32> = (0..plan.axes[ROW].count().max(1)).map(|i| rows.get(i).map_or(0.0, |r| r.1)).collect();
        let slots = self.pack(id, plan, ROW, &sizes, height, |l, p, plan| {
            let row = (!rows.is_empty()).then(|| area(&rows, p.at[ROW]).1);
            if row.is_some() {
                l.share_one(p, plan, ROW, &rows, &[(0.0, 0.0)]);
            }
            let ratio = if l.tree.boxes[p.id].style.width == Size::Auto { l.width_from_ratio(p.id, row) } else { None };
            if let Some(w) = ratio {
                return w + l.edges(p.id, 0.0).2.h();
            }
            let (min, max) = l.within_height(row, |l| l.outer_intrinsic(p.id));
            if plan.room == Room::Min { min } else { max }
        });
        extent(&slots)
    }

    pub(super) fn layout_lanes(&mut self, id: Id, plan: &mut Plan, width: f32, height: Option<f32>) -> f32 {
        let s = self.tree.boxes[id].style.clone();
        let g = plan.lanes.unwrap();
        let cols = self.columns(id, plan, Room::Px(width));
        let (rows, row_h) = if g == ROW { self.rows(id, plan, &cols, height) } else { (Tracked::new(), 0.0) };
        let tracks = if g == COL { &cols } else { &rows };
        let sizes: Vec<f32> = tracks.iter().map(|t| t.1).collect();
        let base = if g == COL { Some(width) } else { height };
        let slots = self.pack(id, plan, g, &sizes, base, |l, p, plan| {
            l.share_one(p, plan, g, tracks, &cols);
            if g == COL {
                l.lay_in_lane(id, p, plan, area(&cols, p.at[COL]).1, height, None, 0.0);
                let b = &l.tree.boxes[p.id];
                return b.h + b.margin.v();
            }
            let row = Some(area(&rows, p.at[ROW]).1);
            if l.tree.boxes[p.id].kind == Kind::Replaced || l.given(p.id, ROW).is_some() {
                l.lay_in_lane(id, p, plan, width, height, row, 0.0);
                let b = &l.tree.boxes[p.id];
                return b.w + b.margin.h();
            }
            l.set_edges(p.id, width);
            l.item_width(p.id, Align::Start, width, row) + l.tree.boxes[p.id].margin.h()
        });
        let content = extent(&slots);
        let limits = self.limits(id, ROW);
        let content_h = if g == ROW { row_h } else { height.unwrap_or_else(|| content.min(limits.1).max(limits.0)) };
        let room = if g == ROW { width } else { content_h };
        let whole = match if g == ROW { s.justify_content } else { s.align_content } {
            Align::Around | Align::Evenly => (room - content).max(0.0) / 2.0,
            align => offset(room - content, if s.grid_lanes.fill_reverse { mirrored(align) } else { align }, (false, false)),
        };
        // Za ostatnim elementem ścieżki jest wolne całe miejsce, o ile nie rozdziela go kontener.
        let content_align = if g == ROW { s.justify_content } else { s.align_content };
        let end = if matches!(content_align, Align::Normal | Align::Stretch) { room.max(content) } else { content };
        let loose = slack(&plan.items, g, &slots, plan.axes[1 - g].gap, end);
        let off = self.inner_corner(id);
        let Lanes { fill_reverse, .. } = s.grid_lanes;
        for ((p, &(at, _)), loose) in plan.items.iter().zip(&slots).zip(loose) {
            let st = self.tree.boxes[p.id].style.clone();
            let auto = auto_margins(&st);
            let (mut justify, mut align) = (pick(st.justify_self, s.justify_items), pick(st.align_self, s.align_items));
            if g == ROW { align = in_lanes(&s, align) } else { justify = in_lanes(&s, justify) }
            let (justify, sides) = before_mirror(s.rtl, justify, &auto);
            let (along, margins) = if g == ROW { (justify, sides) } else { (align, (auto[0], auto[2])) };
            let (from, span) = area(tracks, p.at[g]);
            // W osi układania element rozciąga się na wolne miejsce tylko na wyraźne życzenie.
            let length = if g == ROW { &st.width } else { &st.height };
            let more = if along == Align::Stretch && *length == Size::Auto && margins == (false, false) { loose.max(0.0) } else { 0.0 };
            if g == ROW {
                self.lay_in_lane(id, p, plan, width, height, Some(span), more);
            } else if more > 0.0 {
                self.lay_in_lane(id, p, plan, span, height, None, more);
            }
            // Przy odwróconym układaniu `start` jest po przeciwnej stronie niż początek układania.
            let along = if fill_reverse { mirrored(along) } else { along };
            let start = at + offset(loose, along, margins);
            let b = &self.tree.boxes[p.id];
            let real = if g == ROW { b.w + b.margin.h() } else { b.h + b.margin.v() };
            let start = if fill_reverse { room - start - real - whole } else { start + whole };
            let ((justify, dx), (align, dy)) = (self.on_baseline(p.id, COL, justify), self.on_baseline(p.id, ROW, align));
            let b = &mut self.tree.boxes[p.id];
            let (x, y) = if g == COL {
                (from + offset(span - b.w - b.margin.h(), justify, sides) + dx, start)
            } else {
                (start, from + offset(span - b.h - b.margin.v(), align, (auto[0], auto[2])) + dy)
            };
            (b.x, b.y) = (off.0 + x + b.margin.left, off.1 + y + b.margin.top);
        }
        if s.rare.ruled() {
            let list = self.lane_gaps(&s, plan, g, tracks, &slots, (whole, room, end), off);
            self.draw_gaps(id, Gaps { list, normal: [(Cut::Normal, Beside::All); 2], corner: off, mirrored: s.rtl.then_some(width) });
        }
        self.mirror(id, plan, off.0, width);
        let stack = [(0.0, room)];
        let both: [&[(f32, f32)]; 2] = if g == COL { [&cols, &stack] } else { [&stack, &rows] };
        self.anchor_absolute(id, plan, both, off, (width, content_h));
        self.grid_baseline(id, plan);
        content_h
    }

    /// Odstępy `grid-lanes`: na każdej ścieżce przed kolejnymi elementami i między ścieżkami, na całej długości kontenera.
    /// `whole` to przesunięcie całej treści w osi układania, która ma `room` miejsca, a `length` długość samej treści.
    fn lane_gaps(&self, s: &Style, plan: &Plan, g: usize, tracks: &[(f32, f32)], slots: &[Slot], (whole, room, length): (f32, f32, f32), off: (f32, f32)) -> Vec<Gap> {
        let gutter = plan.axes[1 - g].gap;
        let on = |i: usize, t: usize| (plan.items[i].at[g].0..plan.items[i].at[g].1).contains(&t);
        let reverse = s.grid_lanes.fill_reverse;
        let ends = if reverse { (room - whole - length, room - whole) } else { (whole, whole + length) };
        // Odstępy przed elementami ścieżki, o ile coś nad nimi jest. Wyrównanie elementu ich nie rusza.
        let gutters = |t: usize| {
            let mut from: Vec<f32> = (0..slots.len()).filter(|&i| on(i, t) && slots[i].0 > 0.0).map(|i| slots[i].0 + whole).collect();
            from.sort_by(f32::total_cmp);
            from.into_iter().map(|at| if reverse { (room - at, room - at + gutter) } else { (at - gutter, at) }).collect::<Vec<_>>()
        };
        let own: Vec<Vec<(f32, f32)>> = (0..tracks.len()).map(gutters).collect();
        let extent = |i: usize| {
            let b = &self.tree.boxes[plan.items[i].id];
            if g == COL { (b.y - b.margin.top - off.1, b.y + b.h + b.margin.bottom - off.1) } else { (b.x - b.margin.left - off.0, b.x + b.w + b.margin.right - off.0) }
        };
        // `between` kończy linię tam, gdzie element, a `around` pokazuje cały kawałek, przy którym cokolwiek leży.
        let trims = s.rare.rule_lines(g == ROW).beside == Beside::Between;
        let mut out = Vec::new();
        for (track, own) in tracks.iter().zip(&own) {
            for (i, &across) in own.iter().enumerate() {
                out.push(Gap { row: g == COL, nth: (i, own.len()), across, segments: vec![Segment::plain(track.0, track.0 + track.1)], lanes: (0, 0) });
            }
        }
        for t in 1..tracks.len() {
            // Linię przerywają odstępy na obu ścieżkach i elementy leżące na obu naraz, razem z odstępem wokół nich.
            let near = |t: usize| (0..slots.len()).filter(move |&i| on(i, t)).map(extent);
            let across: Vec<(f32, f32)> = (0..slots.len()).filter(|&i| on(i, t - 1) && on(i, t)).map(extent).collect();
            let wide = across.iter().map(|e| (e.0 - gutter, e.1 + gutter));
            let cuts = Gap::crossed(g == ROW, (0, 1), (0.0, 0.0), room, own[t - 1].iter().chain(&own[t]).copied().chain(wide).collect());
            let mut segments: Vec<Segment> = Vec::new();
            for whole in &cuts.segments {
                let whole = (whole.from.max(ends.0), whole.to.min(ends.1));
                if whole.1 <= whole.0 {
                    continue;
                }
                // Tam, gdzie kończy się element, może się zmienić widoczność linii, ale nie jest to skrzyżowanie.
                let mut edges: Vec<f32> = near(t - 1).chain(near(t)).flat_map(|e| [e.0, e.1]).filter(|e| trims && *e > whole.0 && *e < whole.1).collect();
                edges.push(whole.1);
                edges.sort_by(f32::total_cmp);
                let mut from = whole.0;
                for to in edges {
                    let beside = [t - 1, t].map(|t| near(t).any(|e| if trims { e.0 <= from + 0.01 && e.1 >= to - 0.01 } else { e.1 > from + 0.01 && e.0 < to - 0.01 }));
                    segments.push(Segment { from, to, covered: false, beside, flanked: to < whole.1 });
                    from = to;
                }
            }
            segments.extend(across.iter().map(|e| Segment { covered: true, ..Segment::plain(e.0, e.1) }));
            segments.sort_by(|a, b| a.from.total_cmp(&b.from));
            let i = if s.grid_lanes.track_reverse { tracks.len() - 1 - t } else { t - 1 };
            out.push(Gap { row: g == ROW, nth: (i, tracks.len() - 1), across: (tracks[t - 1].0 + tracks[t - 1].1, tracks[t].0), segments, lanes: (0, 0) });
        }
        out
    }

    /// Układa element w `grid-lanes`. `row` to wysokość jego ścieżek, gdy leżą one w wierszach,
    /// a `more` to miejsce, o które ma urosnąć w osi układania.
    #[allow(clippy::too_many_arguments)]
    fn lay_in_lane(&mut self, grid: Id, p: &Placed, plan: &Plan, area: f32, height: Option<f32>, row: Option<f32>, more: f32) {
        let s = self.tree.boxes[grid].style.clone();
        let st = self.tree.boxes[p.id].style.clone();
        let auto = auto_margins(&st);
        self.set_edges(p.id, area);
        let base = row.or(height);
        if self.tree.boxes[p.id].kind == Kind::Replaced {
            let (justify, align) = (pick(st.justify_self, s.justify_items), pick(st.align_self, s.align_items));
            let wide = row.is_none() && justify == Align::Stretch;
            let tall = row.is_some() && align == Align::Stretch;
            return self.lay_replaced(p.id, area, base, (wide, tall));
        }
        let justify = if plan.lanes == Some(ROW) { Align::Start } else { pick(st.justify_self, s.justify_items) };
        let mut w = self.item_width(p.id, justify, area, row);
        if row.is_some() && more > 0.0 {
            w = self.clamp_width(p.id, w + more, area);
        }
        let margin = self.tree.boxes[p.id].margin.v();
        let forced = row.and_then(|h| {
            let align = pick(st.align_self, s.align_items);
            let stretch = align == Align::Stretch || align == Align::Normal && st.aspect_ratio.is_none();
            let fills = self.given(p.id, ROW).is_some();
            (fills || stretch && !auto[0] && !auto[2] && st.height == Size::Auto).then(|| if fills { h - margin } else { self.clamp_height(p.id, h - margin, Some(h)) })
        });
        let forced = forced.or_else(|| (row.is_none() && more > 0.0).then(|| self.clamp_height(p.id, self.tree.boxes[p.id].h + more, base)));
        self.layout_forced(p.id, area, base, w, forced);
    }
}
