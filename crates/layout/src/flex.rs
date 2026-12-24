//! Układ flex.

use crate::{
    block::{Layout, auto_margins},
    gaps::{Gap, Gaps, Segment},
    tree::{Id, Kind},
    turn::under_edge,
};
use std::rc::Rc;

use rf_css::{
    Style,
    gaps::{Beside, Cut},
    style::{Align, FlexDirection, FlexWrap, Overflow, Size},
};

/// Element flex. Wymiary „główne” dotyczą całego obramowania.
struct Item {
    id: Id,
    base: f32,
    min: f32,
    max: f32,
    main: f32,
    cross: f32,
    margin_main: f32,
    margin_cross: f32,
    grow: f32,
    shrink: f32,
    /// Automatyczne marginesy: początek i koniec osi głównej, początek i koniec poprzecznej.
    auto: [bool; 4],
    align: Align,
    /// Rozciągnięty na całą ustaloną wysokość kontenera w wierszu.
    stretched: bool,
    /// Szerokość w kolumnie wynika z proporcji, więc zmienia się razem z wysokością.
    loose: bool,
    /// Wysokość z ostatniego układu, który nie zależał od wysokości kontenera, i to, czy coś jej w środku zabrakło.
    measured: Option<f32>,
    missed: bool,
    frozen: bool,
}

impl Item {
    /// Czy stoi na linii bazowej, i to, czy na ostatniej.
    fn on_baseline(&self) -> Option<bool> {
        let aligned = matches!(self.align, Align::Baseline | Align::LastBaseline) && !self.auto[2] && !self.auto[3];
        aligned.then_some(self.align == Align::LastBaseline)
    }
}

/// Przesunięcie pierwszego elementu i dodatkowy odstęp dla wolnego miejsca `free`.
/// Przy `back` oś biegnie przeciwnie do pisma, a przesunięcie liczy się od jej początku.
pub fn distribute(align: Align, free: f32, count: usize, back: bool) -> (f32, f32) {
    let n = count as f32;
    let (align, safe) = align.unguarded();
    match align {
        // Treść, która się nie mieści, wystaje za koniec, a nie przed początek.
        _ if safe && free < 0.0 => (if back { free } else { 0.0 }, 0.0),
        Align::Between if count > 1 && free > 0.0 => (0.0, free / (n - 1.0)),
        Align::Around if free > 0.0 => (free / n / 2.0, free / n),
        Align::Evenly if free > 0.0 => (free / (n + 1.0), free / (n + 1.0)),
        Align::Between | Align::Around | Align::Evenly => (0.0, 0.0),
        a => (part(a, back) * free, 0.0),
    }
}

/// Część wolnego miejsca przed elementem, liczona od początku osi. Przy `back` oś biegnie przeciwnie do pisma.
fn part(a: Align, back: bool) -> f32 {
    match a {
        Align::Center | Align::AnchorCenter | Align::Around | Align::Evenly => 0.5,
        Align::FlexEnd | Align::FlowEnd => 1.0,
        Align::End | Align::SelfEnd | Align::Right | Align::LastBaseline => f32::from(u8::from(!back)),
        Align::Start | Align::SelfStart | Align::Left => f32::from(u8::from(back)),
        _ => 0.0,
    }
}

/// Część wolnego miejsca po lewej albo nad elementem i to samo, gdy miejsca brakuje.
pub(crate) type Stand = (f32, f32);

/// Miejsce elementu wyjętego z przepływu. `back`: oś biegnie przeciwnie do pisma, `mirrored`: pismo biegnie od prawej.
pub(crate) fn stand(align: Align, back: bool, mirrored: bool) -> Stand {
    let (a, safe) = align.unguarded();
    let at = part(a, back);
    let at = if back != mirrored { 1.0 - at } else { at };
    (at, if safe { f32::from(u8::from(mirrored)) } else { at })
}

pub fn resolve_align(own: Align, parent: Align) -> Align {
    match if own == Align::Auto { parent } else { own } {
        Align::Normal => Align::Stretch,
        a => a,
    }
}

fn is_row(s: &Style) -> bool {
    matches!(s.flex_direction, FlexDirection::Row | FlexDirection::RowReverse)
}

impl Layout<'_> {
    /// Dzieci w kolejności `order`, bez wyjętych z przepływu.
    pub(crate) fn ordered(&self, id: Id) -> Vec<Id> {
        let mut v: Vec<Id> = self.tree.boxes[id].children.iter().copied().filter(|&c| !self.tree.is_out_of_flow(c)).collect();
        v.sort_by_key(|&c| self.tree.boxes[c].style.order);
        v
    }

    pub(crate) fn flex_intrinsic(&mut self, id: Id) -> (f32, f32) {
        let s = self.tree.boxes[id].style.clone();
        let nowrap = s.flex_wrap == FlexWrap::Nowrap;
        let sizes: Vec<_> = self
            .ordered(id)
            .into_iter()
            .map(|c| {
                let st = &self.tree.boxes[c].style;
                let auto = auto_margins(st);
                let fills = is_row(&s) && nowrap && st.height == Size::Auto && !auto[0] && !auto[2] && resolve_align(st.align_self, s.align_items) == Align::Stretch;
                let known = self.heights.base.filter(|_| fills).map(|h| h - self.edges(c, 0.0).2.v());
                self.with_height(c, known, |l| l.outer_intrinsic(c))
            })
            .collect();
        let largest = |f: fn(&(f32, f32)) -> f32| sizes.iter().map(f).fold(0.0, f32::max);
        if !is_row(&s) {
            return (largest(|s| s.0), largest(|s| s.1));
        }
        let gaps = s.column_gap.as_ref().map_or(0.0, |g| g.resolve(0.0)) * sizes.len().saturating_sub(1) as f32;
        let min = if nowrap { sizes.iter().map(|s| s.0).sum::<f32>() + gaps } else { largest(|s| s.0) };
        (min, sizes.iter().map(|s| s.1).sum::<f32>() + gaps)
    }

    /// Linia bazowa elementu od górnej krawędzi jego marginesu.
    fn item_base(&self, id: Id, s: &Style, last: bool) -> f32 {
        let b = &self.tree.boxes[id];
        let own = if last { self.last_line(id, false).or(b.baseline) } else { b.baseline };
        b.margin.top + own.unwrap_or_else(|| under_edge(s, true, b.h))
    }

    /// Szerokość elementu kolumny, którą proporcje wyznaczają z jego ostatecznej wysokości.
    fn loose_width(&mut self, id: Id, h: f32, base: f32) -> Option<f32> {
        let w = if self.tree.boxes[id].kind == Kind::Replaced { self.ratio_width(id, h) } else { self.ratio_width_with_content(id, h) }?;
        Some(self.limit_width(id, w, base))
    }

    pub(crate) fn layout_flex(&mut self, id: Id, width: f32, height: Option<f32>) -> f32 {
        let s = self.tree.boxes[id].style.clone();
        let row = is_row(&s);
        let (border, padding) = (self.tree.boxes[id].border, self.tree.boxes[id].padding);
        let (off_x, off_y) = (border.left + padding.left, border.top + padding.top);
        let extra_v = border.v() + padding.v();
        let gap = |l: &Option<rf_css::Len>, base: Option<f32>| l.as_ref().map_or(0.0, |l| l.resolve(base.unwrap_or(0.0)));
        let (main_gap, cross_gap) = if row { (gap(&s.column_gap, Some(width)), gap(&s.row_gap, height)) } else { (gap(&s.row_gap, height), gap(&s.column_gap, Some(width))) };
        let main_size = if row { Some(width) } else { height };
        let outer = self.heights.outer;

        let mut items: Vec<Item> = Vec::new();
        for c in self.ordered(id) {
            self.set_edges(c, width);
            let item = self.flex_item(c, &s, row, width, height);
            items.push(item);
        }

        // Podział na wiersze.
        let mut lines: Vec<std::ops::Range<usize>> = Vec::new();
        let mut start = 0;
        let mut used = 0.0;
        // Bez ustalonej wysokości kolumna łamie się na `max-height`.
        let limit = main_size.unwrap_or_else(|| self.clamp_height(id, f32::MAX, outer) - extra_v);
        for (i, it) in items.iter().enumerate() {
            let outer = it.base.clamp(it.min, it.max) + it.margin_main;
            if s.flex_wrap != FlexWrap::Nowrap && i > start && used + main_gap + outer > limit + 0.01 {
                lines.push(start..i);
                (start, used) = (i, 0.0);
            }
            used += outer + if i > start { main_gap } else { 0.0 };
        }
        lines.push(start..items.len());

        // Bez ustalonej wysokości kolumna ma wysokość treści, ale `min-height` nadal daje miejsce do podziału.
        let main_size = main_size.unwrap_or_else(|| {
            let longest = lines.iter().map(|l| content_main(&items[l.clone()], main_gap)).fold(0.0, f32::max);
            self.clamp_height(id, longest + extra_v, outer) - extra_v
        });

        let mut line_cross: Vec<f32> = Vec::new();
        let mut line_base = Vec::new();
        for l in &lines {
            let line = &mut items[l.clone()];
            resolve_flex(line, main_size, main_gap);
            // Linia bazowa może wypaść poza elementem, więc jedna z tych wartości bywa ujemna.
            let mut cross = 0.0f32;
            // Linia bazowa grupy z `baseline` i grupy z `last baseline`: ile miejsca nad nią i pod nią.
            let mut bases = [(f32::MIN, f32::MIN); 2];
            for it in line.iter_mut() {
                if row {
                    let missed = self.heights.missed.replace(false);
                    self.layout_forced(it.id, width, height, it.main, it.stretched.then_some(it.cross));
                    it.missed = self.heights.missed.get();
                    self.heights.missed.set(missed || it.missed);
                    it.cross = self.tree.boxes[it.id].h;
                } else {
                    let w = if it.loose { self.loose_width(it.id, it.main, width).unwrap_or(it.cross) } else { it.cross };
                    if it.measured.is_none_or(|h| (h - it.main).abs() > 0.01) || (w - it.cross).abs() > 0.01 {
                        // Podział wysokości wynikającej z treści nie jest dla dzieci elementu ustaloną wysokością.
                        self.heights.vague = Some(it.id).filter(|&c| height.is_none() && self.specified_height(c, None).is_none() && !(it.grow == 0.0 && it.shrink == 0.0 && self.basis(c, None, true).is_some()));
                        self.layout_forced(it.id, width, height, w, Some(it.main));
                    }
                    it.cross = w;
                }
                if let Some(last) = it.on_baseline().filter(|_| row) {
                    let base = self.item_base(it.id, &s, last);
                    let (above, below) = &mut bases[last as usize];
                    (*above, *below) = (above.max(base), below.max(it.cross + it.margin_cross - base));
                } else {
                    cross = cross.max(it.cross + it.margin_cross);
                }
            }
            line_cross.push(bases.iter().filter(|b| b.0 > f32::MIN).fold(cross, |c, b| c.max(b.0 + b.1)));
            line_base.push(bases);
        }

        let definite_cross = if row { height } else { Some(width) };
        let total: f32 = line_cross.iter().sum::<f32>() + cross_gap * lines.len().saturating_sub(1) as f32;
        let cross_size = definite_cross.unwrap_or_else(|| self.clamp_height(id, total + extra_v, outer) - extra_v);
        let backward = matches!(s.flex_direction, FlexDirection::RowReverse | FlexDirection::ColumnReverse);
        let reverse = backward != (row && s.rtl);
        let wrap_reverse = s.flex_wrap == FlexWrap::WrapReverse;
        // W kolumnach pisma od prawej poprzeczna oś biegnie od prawej, więc liczymy ją jak zwykle i odbijamy.
        let mirror = !row && s.rtl;
        // `left` i `right` to strony wiersza, a w kolumnie strony ekranu. Gdy oś jest do nich prostopadła, znaczą `start`.
        let along = if row { 1.0 } else { self.tree.turn(id).point((0.0, 1.0)).0 };
        let from_left = (along > 0.0) != (row && s.rtl);
        let justify = match s.justify_content {
            Align::Left | Align::Right if along == 0.0 => Align::Start,
            Align::Left | Align::Right => if (s.justify_content == Align::Left) == from_left { Align::Start } else { Align::End },
            a => a,
        };
        let (mut cross_at, mut cross_step) = (0.0, 0.0);
        if s.flex_wrap == FlexWrap::Nowrap {
            line_cross[0] = cross_size;
        } else {
            let free = cross_size - total;
            if matches!(s.align_content, Align::Normal | Align::Stretch) {
                let add = free.max(0.0) / lines.len() as f32;
                line_cross.iter_mut().for_each(|l| *l += add);
            } else {
                (cross_at, cross_step) = distribute(s.align_content, free, lines.len(), wrap_reverse);
            }
        }

        // Początek i koniec każdego wiersza w poprzek, liczone od początku pisma.
        let mut places: Vec<(f32, f32)> = Vec::new();
        for (li, l) in lines.iter().enumerate() {
            let line = &mut items[l.clone()];
            let free = main_size - content_main_final(line, main_gap);
            let autos = line.iter().map(|i| i.auto[0] as usize + i.auto[1] as usize).sum::<usize>();
            let auto_share = if autos > 0 { free.max(0.0) / autos as f32 } else { 0.0 };
            let (mut at, step) = if autos > 0 { (0.0, 0.0) } else { distribute(justify, free, line.len(), backward) };
            for it in line.iter_mut() {
                let stretch = it.align == Align::Stretch && !it.auto[2] && !it.auto[3];
                if row && stretch && self.tree.boxes[it.id].style.height == Size::Auto {
                    let h = self.clamp_height(it.id, line_cross[li] - it.margin_cross, height);
                    if (h - it.cross).abs() > 0.01 || it.missed && !it.stretched {
                        self.layout_forced(it.id, width, height, it.main, Some(h));
                        it.cross = h;
                    }
                }
                if !row && stretch && s.flex_wrap != FlexWrap::Nowrap && self.tree.boxes[it.id].style.width == Size::Auto {
                    let w = self.clamp_width(it.id, line_cross[li] - it.margin_cross, width);
                    if (w - it.cross).abs() > 0.01 {
                        self.layout_forced(it.id, width, height, w, Some(it.main));
                        it.cross = w;
                    }
                }
                let on_base = it.on_baseline().filter(|_| row).map(|last| {
                    let ((above, below), base) = (line_base[li][last as usize], self.item_base(it.id, &s, last));
                    // Grupa trzyma się początku osi poprzecznej, a przy `last baseline` jej końca.
                    if last != wrap_reverse { line_cross[li] - below - base } else { above - base }
                });
                let b = &self.tree.boxes[it.id];
                let (m_main, m_cross) = if row { (b.margin.left, b.margin.top) } else { (b.margin.top, if mirror { b.margin.right } else { b.margin.left }) };
                let free_cross = line_cross[li] - it.cross - it.margin_cross;
                let cross = match if mirror { (it.auto[3], it.auto[2]) } else { (it.auto[2], it.auto[3]) } {
                    (true, true) => free_cross.max(0.0) / 2.0,
                    (true, false) => free_cross.max(0.0),
                    (false, true) => 0.0,
                    _ => on_base.unwrap_or_else(|| {
                        let at = stand(it.align, wrap_reverse, false);
                        free_cross * if free_cross < 0.0 { at.1 } else { at.0 }
                    }),
                };
                let lead = if it.auto[0] { auto_share } else { 0.0 };
                let main = at + lead + m_main;
                at += lead + it.main + it.margin_main + if it.auto[1] { auto_share } else { 0.0 } + main_gap + step;
                let main = if reverse {
                    let end = if row { b.margin.right } else { b.margin.bottom };
                    main_size - (main - m_main) - end - it.main
                } else {
                    main
                };
                let line_at = if wrap_reverse { cross_size - cross_at - line_cross[li] } else { cross_at };
                let cross = line_at + cross + m_cross;
                let cross = if mirror { cross_size - cross - it.cross } else { cross };
                let b = &mut self.tree.boxes[it.id];
                (b.x, b.y) = if row { (off_x + main, off_y + cross) } else { (off_x + cross, off_y + main) };
            }
            let from = if wrap_reverse { cross_size - cross_at - line_cross[li] } else { cross_at };
            places.push((from, from + line_cross[li]));
            cross_at += line_cross[li] + cross_gap + cross_step;
        }
        let base = |l: &std::ops::Range<usize>, last: bool| {
            let line = &items[l.clone()];
            let edge = if last { line.last() } else { line.first() };
            let it = line.iter().find(|i| row && i.on_baseline() == Some(last)).or(edge)?;
            Some(self.tree.boxes[it.id].y - self.tree.boxes[it.id].margin.top + self.item_base(it.id, &s, last))
        };
        match base(&lines[0], false).zip(base(&lines[lines.len() - 1], true)) {
            Some(v) => self.bases.insert(id, v),
            None => self.bases.remove(&id),
        };
        if s.rare.ruled() {
            let (corner, mirrored) = ((off_x, off_y), s.rtl.then_some(if row { main_size } else { cross_size }));
            let list = self.flex_gaps(&items, &lines, &places, row, main_size, mirrored, corner);
            self.draw_gaps(id, Gaps { list, normal: [(Cut::None, Beside::All); 2], corner, mirrored });
        }
        if self.flows.inside {
            self.note_bands(id, lines.iter().map(|l| items[l.clone()].iter().map(|i| i.id).collect()).collect(), row);
        }
        let (content_w, content_h) = if row { (main_size, cross_size) } else { (cross_size, main_size) };
        // Wyjęte z przepływu ustawiamy tak, jakby były jedynym elementem kontenera.
        for c in self.tree.boxes[id].children.clone() {
            if self.tree.is_out_of_flow(c) {
                let main = stand(justify, backward, row && s.rtl);
                let cross = stand(resolve_align(self.tree.boxes[c].style.align_self, s.align_items), wrap_reverse, mirror);
                self.anchor(id, c, Default::default(), (off_x, off_y, content_w, content_h), if row { (main, cross) } else { (cross, main) });
            }
        }
        content_h
    }

    /// Odstępy między elementami i między wierszami elastycznymi. `mirrored` to szerokość treści w piśmie od prawej.
    fn flex_gaps(&self, items: &[Item], lines: &[std::ops::Range<usize>], places: &[(f32, f32)], row: bool, length: f32, mirrored: Option<f32>, off: (f32, f32)) -> Vec<Gap> {
        // Brzegi elementu z marginesami i jego środek, który mówi, co stoi pierwsze, nawet gdy margines jest ujemny.
        let span = |it: &Item| {
            let b = &self.tree.boxes[it.id];
            if !row {
                return (b.y - b.margin.top - off.1, b.y + b.h + b.margin.bottom - off.1, b.y + b.h / 2.0);
            }
            let (from, to, mid) = (b.x - b.margin.left - off.0, b.x + b.w + b.margin.right - off.0, b.x + b.w / 2.0);
            mirrored.map_or((from, to, mid), |m| (m - to, m - from, -mid))
        };
        let between = |a: (f32, f32, f32), b: (f32, f32, f32)| if a.2 <= b.2 { (a.1, b.0) } else { (b.1, a.0) };
        let count = items.len() - lines.len();
        let mut out: Vec<Gap> = Vec::new();
        let mut cuts: Vec<Vec<(f32, f32)>> = Vec::new();
        for (li, (l, &(from, to))) in lines.iter().zip(places).enumerate() {
            cuts.push(items[l.clone()].windows(2).map(|w| between(span(&w[0]), span(&w[1]))).collect());
            for &across in &cuts[cuts.len() - 1] {
                out.push(Gap { row: !row, nth: (out.len(), count), across, segments: vec![Segment::plain(from, to)], lanes: if row { (0, 0) } else { (li, li) } });
            }
        }
        for i in 1..lines.len() {
            let near = [&cuts[i - 1][..], &cuts[i]].concat();
            let place = |i: usize| (places[i].0, places[i].1, places[i].0);
            let lanes = if row { (0, 0) } else { (i - 1, i) };
            out.push(Gap { lanes, ..Gap::crossed(row, (i - 1, lines.len() - 1), between(place(i - 1), place(i)), length, near) });
        }
        out
    }

    /// Element flex: podstawa, granice i wymiar poprzeczny, jeśli jest już znany.
    fn flex_item(&mut self, c: Id, s: &Style, row: bool, width: f32, height: Option<f32>) -> Item {
        let st = self.tree.boxes[c].style.clone();
        let margin = self.tree.boxes[c].margin;
        let [top, right, bottom, left] = auto_margins(&st);
        let auto = if row { [left, right, top, bottom] } else { [top, bottom, left, right] };
        let align = match resolve_align(st.align_self, s.align_items) {
            // W kolumnie nie ma wspólnej linii bazowej.
            Align::Baseline if !row => Align::Start,
            Align::LastBaseline if !row => Align::End,
            a => a,
        };
        let mut item = Item { id: c, base: 0.0, min: 0.0, max: f32::MAX, main: 0.0, cross: 0.0, margin_main: 0.0, margin_cross: 0.0, grow: st.flex_grow.min(1e30), shrink: st.flex_shrink.min(1e30), auto, align, stretched: false, loose: false, measured: None, missed: false, frozen: false };
        let hidden = |o: Overflow| !matches!(o, Overflow::Visible | Overflow::Clip);
        // W kontenerze z jednym wierszem rozciągnięty element zna swój wymiar poprzeczny od razu.
        let fills = align == Align::Stretch && !auto[2] && !auto[3] && s.flex_wrap == FlexWrap::Nowrap;
        if row {
            (item.margin_main, item.margin_cross) = (margin.h(), margin.v());
            let room = width - margin.h();
            let tall = height.filter(|_| fills && st.height == Size::Auto).map(|h| self.clamp_height(c, h - margin.v(), height));
            item.stretched = tall.is_some();
            item.cross = tall.unwrap_or(0.0);
            self.with_height(c, tall, |l| {
                let specified = match &st.width {
                    Size::Len(_) | Size::Stretch => l.specified_width(c, width),
                    _ => None,
                };
                let content = |l: &mut Self, z: &Size| match z {
                    Size::MinContent => l.min_content(c),
                    Size::FitContent => l.fit_content(c, room),
                    _ if l.unsized_image(c) => room,
                    _ => l.max_content(c),
                };
                item.base = match (l.basis(c, Some(width), false), &st.flex_basis) {
                    (Some(b), _) => b,
                    (None, Size::Auto) => specified.unwrap_or_else(|| content(l, &st.width)),
                    (None, z) => content(l, z),
                };
                item.max = l.limit_width(c, f32::MAX, width);
                item.min = l.limit_width(c, 0.0, width);
                if st.min_width == Size::Auto && !hidden(st.overflow_x) {
                    let least = l.min_content(c);
                    item.min = item.min.max(specified.map_or(least, |w| least.min(w)).min(item.max));
                }
            });
        } else {
            (item.margin_main, item.margin_cross) = (margin.v(), margin.h());
            let avail = width - margin.h();
            let fills = fills && st.width == Size::Auto;
            let replaced = self.tree.boxes[c].kind == Kind::Replaced;
            let w = match self.specified_width(c, width) {
                Some(w) => w,
                None if fills => avail,
                None => {
                    // Bez rozciągania szerokość wynika przez proporcje z wysokości.
                    item.loose = st.aspect_ratio.is_some() || replaced;
                    self.fit_content(c, avail)
                }
            };
            item.cross = if fills { self.limit_width(c, w, width) } else { self.clamp_width(c, w, width) };
            let specified = match &st.height {
                Size::Len(_) | Size::Stretch => self.specified_height(c, height),
                _ => None,
            };
            let basis = self.basis(c, height, true).or(specified.filter(|_| st.flex_basis == Size::Auto));
            let least = st.min_height == Size::Auto && !hidden(st.overflow_y);
            item.max = self.clamp_height(c, f32::MAX, height);
            item.min = self.clamp_height(c, 0.0, height);
            // Wysokość treści jest potrzebna jako podstawa albo jako najmniejszy rozmiar.
            if basis.is_none() || least {
                let own = self.tree.boxes[c].style.clone();
                if own.height != Size::Auto {
                    self.tree.boxes[c].style = Rc::new(Style { height: Size::Auto, ..(*own).clone() });
                }
                let missed = self.heights.missed.replace(false);
                self.layout_forced(c, width, None, item.cross, None);
                item.measured = (!self.heights.missed.get()).then_some(self.tree.boxes[c].h);
                self.heights.missed.set(missed || self.heights.missed.get());
                self.tree.boxes[c].style = own;
            }
            let content = self.tree.boxes[c].h;
            item.base = basis.unwrap_or(content);
            if least {
                item.min = item.min.max(specified.map_or(content, |h| content.min(h)).min(item.max));
            }
        }
        item.min = item.min.min(item.max);
        item
    }
}

fn content_main(items: &[Item], gap: f32) -> f32 {
    items.iter().map(|i| i.base.clamp(i.min, i.max) + i.margin_main).sum::<f32>() + gap * items.len().saturating_sub(1) as f32
}

fn content_main_final(items: &[Item], gap: f32) -> f32 {
    items.iter().map(|i| i.main + i.margin_main).sum::<f32>() + gap * items.len().saturating_sub(1) as f32
}

/// Rozdziela wolne miejsce według `flex-grow` i `flex-shrink`, pilnując minimów i maksimów.
fn resolve_flex(items: &mut [Item], size: f32, gap: f32) {
    let grow = content_main(items, gap) < size;
    for i in items.iter_mut() {
        let hypo = i.base.clamp(i.min, i.max);
        i.main = hypo;
        i.frozen = if grow { i.grow == 0.0 || i.base > hypo } else { i.shrink == 0.0 || i.base < hypo };
    }
    while items.iter().any(|i| !i.frozen) {
        let used: f32 = items.iter().map(|i| if i.frozen { i.main } else { i.base } + i.margin_main).sum();
        let mut free = size - used - gap * items.len().saturating_sub(1) as f32;
        let active = || items.iter().filter(|i| !i.frozen);
        // Suma współczynników poniżej 1 oddaje tylko część miejsca.
        let factor: f32 = active().map(|i| if grow { i.grow } else { i.shrink }).sum();
        if factor < 1.0 {
            free *= factor;
        }
        let weight = |i: &Item| if grow { i.grow } else { i.shrink * i.base };
        let total: f32 = active().map(weight).sum();
        let mut violation = 0.0;
        let targets: Vec<(f32, f32)> = items
            .iter()
            .map(|i| {
                let raw = if total > 0.0 { i.base + free * weight(i) / total } else { i.base };
                (raw, raw.clamp(i.min, i.max))
            })
            .collect();
        for (i, (raw, fixed)) in items.iter().zip(&targets) {
            if !i.frozen {
                violation += fixed - raw;
            }
        }
        for (i, (raw, fixed)) in items.iter_mut().zip(targets) {
            if !i.frozen {
                i.main = fixed;
                i.frozen = violation.abs() < 0.001 || violation > 0.0 && fixed > raw || violation < 0.0 && fixed < raw;
            }
        }
    }
}
