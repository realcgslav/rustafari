//! Układ tabel.

use crate::{
    block::Layout,
    tree::{Id, Kind},
};
use rf_css::style::{Display, Size, VAlign};

struct Cell {
    id: Id,
    row: usize,
    col: usize,
    rows: usize,
    cols: usize,
}

struct Grid {
    /// Wiersz i jego grupa.
    rows: Vec<(Id, Option<Id>)>,
    cells: Vec<Cell>,
    cols: usize,
    /// Zakres kolumn, które opisuje `<col>` albo `<colgroup>`.
    columns: Vec<(Id, usize, usize)>,
    /// Odstęp poziomy i pionowy. Przy wspólnych krawędziach jest ujemny, żeby obramowania się pokryły.
    gap: (f32, f32),
    /// Odstęp od krawędzi tabeli.
    edge: (f32, f32),
}

#[derive(Clone, Copy, Default)]
struct Col {
    min: f32,
    max: f32,
    pct: f32,
    fixed: bool,
}

impl Layout<'_> {
    fn table_grid(&mut self, id: Id) -> Grid {
        let s = self.tree.boxes[id].style.clone();
        let mut groups: Vec<Id> = self.tree.boxes[id].children.iter().copied().filter(|&c| self.tree.boxes[c].kind == Kind::RowGroup).collect();
        // Nagłówek jest zawsze na górze, a stopka na dole.
        groups.sort_by_key(|&g| match self.tree.boxes[g].style.display {
            Display::HeaderGroup => 0,
            Display::FooterGroup => 2,
            _ => 1,
        });
        let mut rows = Vec::new();
        for g in groups {
            rows.extend(self.tree.boxes[g].children.iter().filter(|&&r| self.tree.boxes[r].kind == Kind::Row).map(|&r| (r, Some(g))));
        }
        let mut cells = Vec::new();
        let mut taken: Vec<Vec<bool>> = vec![Vec::new(); rows.len()];
        let mut border = (0.0f32, 0.0f32);
        for (ri, (r, _)) in rows.iter().enumerate() {
            let mut col = 0;
            for &c in &self.tree.boxes[*r].children {
                let Kind::Cell { colspan, rowspan } = self.tree.boxes[c].kind else { continue };
                while taken[ri].get(col) == Some(&true) {
                    col += 1;
                }
                let span = rowspan.min(rows.len() - ri);
                for row in &mut taken[ri..ri + span] {
                    if row.len() < col + colspan {
                        row.resize(col + colspan, false);
                    }
                    row[col..col + colspan].fill(true);
                }
                let st = &self.tree.boxes[c].style;
                border.0 = border.0.max(st.border_left_width).max(st.border_right_width);
                border.1 = border.1.max(st.border_top_width).max(st.border_bottom_width);
                cells.push(Cell { id: c, row: ri, col, rows: span, cols: colspan });
                col += colspan;
            }
        }
        let mut columns = Vec::new();
        let mut at = 0;
        for &c in &self.tree.boxes[id].children {
            let Kind::Column { span } = self.tree.boxes[c].kind else { continue };
            let from = at;
            for &k in &self.tree.boxes[c].children {
                let Kind::Column { span } = self.tree.boxes[k].kind else { continue };
                columns.push((k, at, at + span));
                at += span;
            }
            // `span` grupy działa tylko wtedy, gdy nie ma ona własnych kolumn.
            at = if at == from { at + span } else { at };
            columns.push((c, from, at));
        }
        let used = taken.iter().map(Vec::len).max().unwrap_or(0);
        // Kolumny bez komórek liczą się tylko przy `table-layout: fixed`.
        let cols = if s.table_fixed && s.width != Size::Auto { used.max(at) } else { used };
        columns.iter_mut().for_each(|c| (c.1, c.2) = (c.1.min(cols), c.2.min(cols)));
        let (gap, edge) = if s.border_collapse {
            ((-border.0, -border.1), (-border.0.min(s.border_left_width), -border.1.min(s.border_top_width)))
        } else {
            (s.border_spacing, s.border_spacing)
        };
        Grid { rows, cells, cols, columns, gap, edge }
    }

    fn table_cols(&mut self, g: &Grid) -> Vec<Col> {
        let mut cols = vec![Col::default(); g.cols];
        // Kolumna ma pierwszeństwo przed swoją grupą, a na liście stoi przed nią.
        for (id, from, to) in g.columns.iter().rev() {
            if let Size::Len(l) = &self.tree.boxes[*id].style.width {
                for c in &mut cols[*from..*to] {
                    *c = if l.has_percent() { Col { pct: l.resolve(1.0), ..Col::default() } } else { Col { max: l.resolve(0.0), fixed: true, ..Col::default() } };
                }
            }
        }
        let mut order: Vec<&Cell> = g.cells.iter().collect();
        order.sort_by_key(|c| c.cols);
        for c in order {
            let s = self.tree.boxes[c.id].style.clone();
            let (min, max) = self.outer_intrinsic(c.id);
            let content = self.min_content(c.id);
            let (min, max) = (min.max(content), max.max(content));
            let span = &mut cols[c.col..c.col + c.cols];
            if let Size::Len(l) = &s.width {
                if l.has_percent() {
                    let have: f32 = span.iter().map(|c| c.pct).sum();
                    let add = (l.resolve(1.0) - have).max(0.0) / span.len() as f32;
                    span.iter_mut().for_each(|c| c.pct += add);
                } else if c.cols == 1 {
                    span[0].fixed = true;
                }
            }
            let gaps = g.gap.0 * (c.cols - 1) as f32;
            for (want, field) in [(min, 0), (max, 1)] {
                let get = |c: &Col| if field == 0 { c.min } else { c.max };
                let have: f32 = span.iter().map(get).sum::<f32>() + gaps;
                if want > have {
                    let total: f32 = span.iter().map(|c| c.max).sum();
                    let n = span.len() as f32;
                    for c in span.iter_mut() {
                        let add = (want - have) * if total > 0.0 { c.max / total } else { 1.0 / n };
                        if field == 0 { c.min += add } else { c.max += add }
                    }
                }
            }
            span.iter_mut().for_each(|c| c.max = c.max.max(c.min));
        }
        cols
    }

    fn table_gaps(g: &Grid) -> f32 {
        2.0 * g.edge.0 + g.gap.0 * g.cols.saturating_sub(1) as f32
    }

    pub(crate) fn table_intrinsic(&mut self, id: Id) -> (f32, f32) {
        let g = self.table_grid(id);
        let cols = self.table_cols(&g);
        let gaps = Self::table_gaps(&g);
        let max = cols.iter().map(|c| c.max).sum::<f32>();
        // Kolumna procentowa rozciąga tabelę tak, by jej treść się zmieściła.
        let wide = cols.iter().filter(|c| c.pct > 0.0).map(|c| c.max / c.pct.min(1.0)).fold(max, f32::max);
        ((cols.iter().map(|c| c.min).sum::<f32>() + gaps).max(0.0), (wide + gaps).max(0.0))
    }

    fn column_widths(&mut self, id: Id, g: &Grid, width: f32) -> Vec<f32> {
        let avail = (width - Self::table_gaps(g)).max(0.0);
        let s = self.tree.boxes[id].style.clone();
        if s.table_fixed && s.width != Size::Auto {
            let mut w: Vec<Option<f32>> = vec![None; g.cols];
            for (c, from, to) in g.columns.iter().rev() {
                if let Size::Len(l) = &self.tree.boxes[*c].style.width {
                    w[*from..*to].fill(Some(l.resolve(avail)));
                }
            }
            for c in g.cells.iter().filter(|c| c.row == 0) {
                self.set_edges(c.id, avail);
                if let Some(v) = self.specified_width(c.id, avail) {
                    let span = &mut w[c.col..c.col + c.cols];
                    let gaps = g.gap.0 * (c.cols - 1) as f32;
                    span.iter_mut().filter(|w| w.is_none()).for_each(|w| *w = Some((v - gaps).max(0.0) / c.cols as f32));
                }
            }
            let used: f32 = w.iter().flatten().sum();
            let open = w.iter().filter(|w| w.is_none()).count();
            // Bez kolumn automatycznych nadmiar dzieli się proporcjonalnie.
            let grow = if open == 0 && used > 0.0 { (avail / used).max(1.0) } else { 1.0 };
            return w.into_iter().map(|w| w.map_or((avail - used).max(0.0) / open.max(1) as f32, |w| w * grow)).collect();
        }
        let cols = self.table_cols(g);
        let mut w: Vec<f32> = cols.iter().map(|c| if c.pct > 0.0 { c.min.max(c.pct * avail) } else { c.min }).collect();
        // Kolumny o ustalonej szerokości rosną przed automatycznymi.
        for fixed in [true, false] {
            let free = avail - w.iter().sum::<f32>();
            let room: Vec<f32> = cols.iter().zip(&w).map(|(c, w)| if c.fixed == fixed && c.pct == 0.0 { (c.max - w).max(0.0) } else { 0.0 }).collect();
            let total: f32 = room.iter().sum();
            if free > 0.0 && total > 0.0 {
                let k = (free / total).min(1.0);
                w.iter_mut().zip(&room).for_each(|(w, r)| *w += r * k);
            }
        }
        let free = avail - w.iter().sum::<f32>();
        if free > 0.01 {
            let auto = |c: &Col| !c.fixed && c.pct == 0.0;
            let any_auto = cols.iter().any(auto);
            let weight: Vec<f32> = cols.iter().map(|c| if any_auto && !auto(c) { 0.0 } else { c.max.max(0.01) }).collect();
            let total: f32 = weight.iter().sum();
            w.iter_mut().zip(weight).for_each(|(w, k)| *w += free * k / total);
        } else if free < -0.01 {
            // Procenty zajęły za dużo: oddajemy nadmiar ponad minimum.
            let room: f32 = cols.iter().zip(&w).map(|(c, w)| w - c.min).sum();
            if room > 0.0 {
                let k = (-free / room).min(1.0);
                w.iter_mut().zip(&cols).for_each(|(w, c)| *w -= (*w - c.min) * k);
            }
        }
        w
    }

    pub(crate) fn layout_table(&mut self, id: Id, width: f32, height: Option<f32>) -> f32 {
        let g = self.table_grid(id);
        if g.rows.is_empty() {
            return 0.0;
        }
        let widths = self.column_widths(id, &g, width);
        let (border, padding) = (self.tree.boxes[id].border, self.tree.boxes[id].padding);
        let (off_x, off_y) = (border.left + padding.left + g.edge.0, border.top + padding.top + g.edge.1);
        let col_at: Vec<f32> = widths
            .iter()
            .scan(0.0, |at, w| {
                let x = *at;
                *at += w + g.gap.0;
                Some(x)
            })
            .collect();
        let mut heights: Vec<f32> = g.rows.iter().map(|(r, _)| self.specified_height(*r, None).unwrap_or(0.0)).collect();
        let mut above = vec![0.0f32; g.rows.len()];
        let mut content = Vec::new();
        for c in &g.cells {
            let w = widths[c.col..c.col + c.cols].iter().sum::<f32>() + g.gap.0 * (c.cols - 1) as f32;
            self.layout_forced(c.id, w, None, w, None);
            content.push(self.tree.boxes[c.id].h);
            if self.tree.boxes[c.id].style.vertical_align == VAlign::Baseline {
                above[c.row] = above[c.row].max(self.tree.boxes[c.id].baseline.unwrap_or(0.0));
            }
        }
        for multi in [false, true] {
            for (c, h) in g.cells.iter().zip(&content).filter(|(c, _)| (c.rows > 1) == multi) {
                let b = &self.tree.boxes[c.id];
                let shift = if b.style.vertical_align == VAlign::Baseline { above[c.row] - b.baseline.unwrap_or(0.0) } else { 0.0 };
                let have: f32 = heights[c.row..c.row + c.rows].iter().sum::<f32>() + g.gap.1 * (c.rows - 1) as f32;
                heights[c.row + c.rows - 1] += (h + shift - have).max(0.0);
            }
        }
        let gaps = 2.0 * g.edge.1 + g.gap.1 * (g.rows.len() - 1) as f32;
        let total: f32 = heights.iter().sum::<f32>() + gaps;
        if let Some(extra) = height.map(|h| h - total).filter(|e| *e > 0.0) {
            let n = heights.len() as f32;
            let sum: f32 = heights.iter().sum();
            heights.iter_mut().for_each(|h| *h += extra * if sum > 0.0 { *h / sum } else { 1.0 / n });
        }
        let row_w = widths.iter().sum::<f32>() + g.gap.0 * g.cols.saturating_sub(1) as f32;
        let mut y = off_y;
        let mut group_y = 0.0;
        for (i, (r, group)) in g.rows.iter().enumerate() {
            if let Some(gr) = group {
                if i == 0 || g.rows[i - 1].1 != *group {
                    group_y = y;
                    let b = &mut self.tree.boxes[*gr];
                    (b.x, b.y, b.w) = (off_x, y, row_w);
                }
                self.tree.boxes[*gr].h = y + heights[i] - group_y;
            }
            let b = &mut self.tree.boxes[*r];
            (b.x, b.y, b.w, b.h) = (0.0, y - group_y, row_w, heights[i]);
            y += heights[i] + g.gap.1;
        }
        for &(c, from, to) in g.columns.iter().filter(|c| c.1 < c.2) {
            // Kolumna leży w swojej grupie, więc jej położenie liczymy względem niej.
            let base = g.columns.iter().find(|p| self.tree.boxes[p.0].children.contains(&c)).map(|p| (off_x + col_at[p.1], off_y));
            let base = base.unwrap_or_default();
            let b = &mut self.tree.boxes[c];
            (b.x, b.y) = (off_x + col_at[from] - base.0, off_y - base.1);
            (b.w, b.h) = (col_at[to - 1] + widths[to - 1] - col_at[from], y - g.gap.1 - off_y);
        }
        for (c, natural) in g.cells.iter().zip(content) {
            let h = heights[c.row..c.row + c.rows].iter().sum::<f32>() + g.gap.1 * (c.rows - 1) as f32;
            let percent = self.tree.boxes[c.id].children.iter().any(|&k| matches!(&self.tree.boxes[k].style.height, Size::Len(l) if l.has_percent()));
            if percent {
                // Dziecko z `height: 100%` liczy się od ostatecznej wysokości komórki.
                let w = self.tree.boxes[c.id].w;
                self.layout_forced(c.id, w, None, w, Some(h));
            }
            let b = &self.tree.boxes[c.id];
            let dy = match b.style.vertical_align {
                _ if percent => 0.0,
                VAlign::Middle => (h - natural) / 2.0,
                VAlign::Bottom => h - natural,
                VAlign::Baseline => above[c.row] - b.baseline.unwrap_or(0.0),
                _ => 0.0,
            }
            .max(0.0);
            for k in self.tree.boxes[c.id].children.clone() {
                self.tree.boxes[k].y += dy;
            }
            let b = &mut self.tree.boxes[c.id];
            (b.x, b.y, b.h) = (col_at[c.col], 0.0, h);
            b.baseline = b.baseline.map(|v| v + dy);
        }
        y - g.gap.1 + g.edge.1 - border.top - padding.top
    }
}
