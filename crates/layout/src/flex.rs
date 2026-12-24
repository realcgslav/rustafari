//! Układ flex.

use crate::{
    block::{Layout, auto_margins},
    tree::Id,
    turn::under_edge,
};
use std::rc::Rc;

use rf_css::{
    Style,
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
    frozen: bool,
    /// Czy wnętrze jest ułożone, a nie tylko zmierzone.
    laid: bool,
}

/// Przesunięcie pierwszego elementu i dodatkowy odstęp dla wolnego miejsca `free`.
pub fn distribute(align: Align, free: f32, count: usize) -> (f32, f32) {
    let n = count as f32;
    match align {
        Align::SafeCenter => (free.max(0.0) / 2.0, 0.0),
        Align::SafeEnd => (free.max(0.0), 0.0),
        Align::End | Align::FlexEnd | Align::Right => (free, 0.0),
        Align::Center => (free / 2.0, 0.0),
        Align::Between if count > 1 && free > 0.0 => (0.0, free / (n - 1.0)),
        Align::Around if free > 0.0 => (free / n / 2.0, free / n),
        Align::Evenly if free > 0.0 => (free / (n + 1.0), free / (n + 1.0)),
        _ => (0.0, 0.0),
    }
}

/// We flex `flow-start` i `flow-end` znaczą to samo co `flex-start` i `flex-end`.
fn in_flow(a: Align) -> Align {
    match a {
        Align::FlowStart => Align::FlexStart,
        Align::FlowEnd => Align::FlexEnd,
        a => a,
    }
}

pub fn resolve_align(own: Align, parent: Align) -> Align {
    match in_flow(if own == Align::Auto { parent } else { own }) {
        Align::Normal => Align::Stretch,
        Align::LastBaseline => Align::Baseline,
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
        let sizes: Vec<_> = self.ordered(id).into_iter().map(|c| self.outer_intrinsic(c)).collect();
        let largest = |f: fn(&(f32, f32)) -> f32| sizes.iter().map(f).fold(0.0, f32::max);
        if !is_row(&s) {
            return (largest(|s| s.0), largest(|s| s.1));
        }
        let gaps = s.column_gap.as_ref().map_or(0.0, |g| g.resolve(0.0)) * sizes.len().saturating_sub(1) as f32;
        let min = if s.flex_wrap == FlexWrap::Nowrap { sizes.iter().map(|s| s.0).sum::<f32>() + gaps } else { largest(|s| s.0) };
        (min, sizes.iter().map(|s| s.1).sum::<f32>() + gaps)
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
        for (i, it) in items.iter().enumerate() {
            let outer = it.base.clamp(it.min, it.max) + it.margin_main;
            if s.flex_wrap != FlexWrap::Nowrap && i > start && main_size.is_some_and(|m| used + main_gap + outer > m + 0.01) {
                lines.push(start..i);
                (start, used) = (i, 0.0);
            }
            used += outer + if i > start { main_gap } else { 0.0 };
        }
        lines.push(start..items.len());

        // Bez ustalonej wysokości kolumna ma wysokość treści, ale `min-height` nadal daje miejsce do podziału.
        let main_size = main_size.unwrap_or_else(|| {
            let longest = lines.iter().map(|l| content_main(&items[l.clone()], main_gap)).fold(0.0, f32::max);
            self.clamp_height(id, longest + extra_v, None) - extra_v
        });

        let mut line_cross: Vec<f32> = Vec::new();
        let mut line_base: Vec<f32> = Vec::new();
        for l in &lines {
            let line = &mut items[l.clone()];
            resolve_flex(line, main_size, main_gap);
            // Linia bazowa może wypaść poza elementem, więc jedna z tych wartości bywa ujemna.
            let (mut cross, mut above, mut below) = (0.0f32, f32::MIN, f32::MIN);
            for it in line.iter_mut() {
                if row {
                    it.laid = self.measure_forced(it.id, width, height, it.main, None);
                    it.cross = self.tree.boxes[it.id].h;
                } else {
                    self.layout_forced(it.id, width, Some(main_size), it.cross, Some(it.main));
                }
                if row && it.align == Align::Baseline {
                    let b = &self.tree.boxes[it.id];
                    let base = b.margin.top + b.baseline.unwrap_or_else(|| under_edge(&s, true, b.h));
                    above = above.max(base);
                    below = below.max(it.cross + it.margin_cross - base);
                } else {
                    cross = cross.max(it.cross + it.margin_cross);
                }
            }
            line_cross.push(if above > f32::MIN { cross.max(above + below) } else { cross });
            line_base.push(above);
        }

        let definite_cross = if row { height } else { Some(width) };
        let total: f32 = line_cross.iter().sum::<f32>() + cross_gap * lines.len().saturating_sub(1) as f32;
        let cross_size = definite_cross.unwrap_or_else(|| self.clamp_height(id, total + extra_v, None) - extra_v);
        let (mut cross_at, mut cross_step) = (0.0, 0.0);
        if s.flex_wrap == FlexWrap::Nowrap {
            line_cross[0] = cross_size;
        } else {
            let free = cross_size - total;
            if matches!(s.align_content, Align::Normal | Align::Stretch) {
                let add = free.max(0.0) / lines.len() as f32;
                line_cross.iter_mut().for_each(|l| *l += add);
            } else {
                (cross_at, cross_step) = distribute(in_flow(s.align_content), free, lines.len());
            }
        }

        let reverse = matches!(s.flex_direction, FlexDirection::RowReverse | FlexDirection::ColumnReverse) != (row && s.rtl);
        let wrap_reverse = s.flex_wrap == FlexWrap::WrapReverse;
        // W kolumnach pisma od prawej poprzeczna oś biegnie od prawej, więc liczymy ją jak zwykle i odbijamy.
        let mirror = !row && s.rtl;
        for (li, l) in lines.iter().enumerate() {
            let line = &mut items[l.clone()];
            let free = main_size - content_main_final(line, main_gap);
            let autos = line.iter().map(|i| i.auto[0] as usize + i.auto[1] as usize).sum::<usize>();
            let auto_share = if autos > 0 { free.max(0.0) / autos as f32 } else { 0.0 };
            // `start` i `end` zależą od kierunku pisma, a nie od odwróconej osi.
            let justify = match in_flow(s.justify_content) {
                Align::Start | Align::Left if reverse => Align::FlexEnd,
                Align::End | Align::Right if reverse => Align::FlexStart,
                a => a,
            };
            let (mut at, step) = if autos > 0 { (0.0, 0.0) } else { distribute(justify, free, line.len()) };
            for it in line.iter_mut() {
                let stretch = it.align == Align::Stretch && !it.auto[2] && !it.auto[3];
                if row {
                    let tall = (stretch && self.tree.boxes[it.id].style.height == Size::Auto).then(|| self.clamp_height(it.id, line_cross[li] - it.margin_cross, height));
                    let tall = tall.filter(|h| (h - it.cross).abs() > 0.01);
                    if tall.is_some() || !it.laid {
                        self.layout_forced(it.id, width, height, it.main, tall);
                    }
                    it.cross = tall.unwrap_or(it.cross);
                }
                if !row && stretch && s.flex_wrap != FlexWrap::Nowrap && self.tree.boxes[it.id].style.width == Size::Auto {
                    let w = self.clamp_width(it.id, line_cross[li] - it.margin_cross, width);
                    if (w - it.cross).abs() > 0.01 {
                        self.layout_forced(it.id, width, Some(main_size), w, Some(it.main));
                        it.cross = w;
                    }
                }
                let b = &self.tree.boxes[it.id];
                let (m_main, m_cross) = if row { (b.margin.left, b.margin.top) } else { (b.margin.top, if mirror { b.margin.right } else { b.margin.left }) };
                let free_cross = line_cross[li] - it.cross - it.margin_cross;
                let cross = match if mirror { (it.auto[3], it.auto[2]) } else { (it.auto[2], it.auto[3]) } {
                    (true, true) => free_cross.max(0.0) / 2.0,
                    (true, false) => free_cross.max(0.0),
                    (false, true) => 0.0,
                    _ => match it.align {
                        Align::Center => free_cross / 2.0,
                        Align::SafeCenter => free_cross.max(0.0) / 2.0,
                        Align::SafeEnd => free_cross.max(0.0),
                        Align::End | Align::SelfEnd => free_cross,
                        Align::FlexEnd if !wrap_reverse => free_cross,
                        Align::FlexStart if wrap_reverse => free_cross,
                        Align::Baseline if row => line_base[li] - m_cross - b.baseline.unwrap_or_else(|| under_edge(&s, true, b.h)),
                        _ => 0.0,
                    },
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
            cross_at += line_cross[li] + cross_gap + cross_step;
        }
        if self.flows.inside {
            self.note_bands(id, lines.iter().map(|l| items[l.clone()].iter().map(|i| i.id).collect()).collect(), row);
        }
        let (content_w, content_h) = if row { (main_size, cross_size) } else { (cross_size, main_size) };
        // Wyjęte z przepływu ustawiamy tak, jakby były jedynym elementem kontenera.
        for c in self.tree.boxes[id].children.clone() {
            if self.tree.is_out_of_flow(c) {
                let flipped = |a: Align, flip: bool| match a {
                    Align::Normal | Align::Stretch | Align::FlexStart | Align::Between if flip => Align::End,
                    Align::FlexEnd if flip => Align::Start,
                    a => a,
                };
                let main = flipped(in_flow(s.justify_content), reverse);
                let cross = flipped(resolve_align(self.tree.boxes[c].style.align_self, s.align_items), wrap_reverse != mirror);
                self.anchor(id, c, Default::default(), (off_x, off_y, content_w, content_h), if row { (main, cross) } else { (cross, main) });
            }
        }
        content_h
    }

    fn flex_item(&mut self, c: Id, s: &Style, row: bool, width: f32, height: Option<f32>) -> Item {
        let st = self.tree.boxes[c].style.clone();
        let margin = self.tree.boxes[c].margin;
        let [top, right, bottom, left] = auto_margins(&st);
        let auto = if row { [left, right, top, bottom] } else { [top, bottom, left, right] };
        let align = resolve_align(st.align_self, s.align_items);
        let hidden = |o: Overflow| !matches!(o, Overflow::Visible | Overflow::Clip);
        let mut item = Item { id: c, base: 0.0, min: 0.0, max: f32::MAX, main: 0.0, cross: 0.0, margin_main: 0.0, margin_cross: 0.0, grow: st.flex_grow, shrink: st.flex_shrink, auto, align, frozen: false, laid: false };
        let basis = |base: Option<f32>, extra: f32| match &st.flex_basis {
            Size::Len(l) => l.resolve_opt(base).map(|v| if st.border_box { v.max(extra) } else { v + extra }),
            _ => None,
        };
        let (extra_h, extra_v) = {
            let b = &self.tree.boxes[c];
            (b.border.h() + b.padding.h(), b.border.v() + b.padding.v())
        };
        if row {
            (item.margin_main, item.margin_cross) = (margin.h(), margin.v());
            let specified = self.specified_width(c, width);
            let ratio = self.width_from_ratio(c, height);
            item.base = match basis(Some(width), extra_h) {
                Some(b) => b,
                None if st.flex_basis == Size::Auto && specified.is_some() => specified.unwrap(),
                None => ratio.unwrap_or_else(|| self.max_content(c)),
            };
            item.min = if st.min_width == Size::Auto && !hidden(st.overflow_x) {
                let content = self.min_content(c);
                self.clamp_width(c, specified.map_or(content, |w| content.min(w)), width)
            } else {
                self.clamp_width(c, 0.0, width)
            };
            item.max = self.clamp_width(c, f32::MAX, width);
        } else {
            (item.margin_main, item.margin_cross) = (margin.v(), margin.h());
            let avail = width - margin.h();
            let stretch = align == Align::Stretch && !auto[2] && !auto[3] && s.flex_wrap == FlexWrap::Nowrap;
            let w = self.specified_width(c, width).unwrap_or_else(|| if stretch { avail } else { self.fit_content(c, avail) });
            item.cross = self.clamp_width(c, w, width);
            let specified = self.specified_height(c, height);
            let own = self.tree.boxes[c].style.clone();
            if !matches!(own.flex_basis, Size::Auto | Size::Len(_)) && specified.is_some() {
                // `flex-basis: content` pyta o wysokość treści, a nie o `height`.
                self.tree.boxes[c].style = Rc::new(Style { height: Size::Auto, ..(*own).clone() });
                self.layout(c, width, height, item.cross, None, None);
                self.tree.boxes[c].style = own;
            } else {
                self.measure_forced(c, width, height, item.cross, None);
            }
            let content = self.tree.boxes[c].h;
            item.base = basis(height, extra_v).or(specified.filter(|_| st.flex_basis == Size::Auto)).unwrap_or(content);
            item.min = if st.min_height == Size::Auto && !hidden(st.overflow_y) { content.min(specified.unwrap_or(f32::MAX)) } else { self.clamp_height(c, 0.0, height) };
            item.max = self.clamp_height(c, f32::MAX, height);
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
