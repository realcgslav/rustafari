//! Układ tabel.

use crate::{
    block::{Layout, align_block},
    tree::{Id, Kind},
};
use crate::tree::{Box, Edges, Rule};
use rf_css::{
    Color, Paint, Style,
    style::{Align, BorderStyle, Display, Size, VAlign},
};
use std::rc::Rc;

struct Cell {
    id: Id,
    row: usize,
    col: usize,
    rows: usize,
    cols: usize,
}

/// Krawędź, która wygrała na jednym odcinku siatki.
#[derive(Clone, Copy, PartialEq)]
struct Line {
    width: f32,
    style: BorderStyle,
    color: Color,
}

/// Wspólne krawędzie tabeli: pionowe (`cols + 1` na wiersz) i poziome (`cols` na linię).
pub(crate) struct Rules {
    cols: usize,
    vertical: Vec<Option<Line>>,
    horizontal: Vec<Option<Line>>,
}

impl Rules {
    fn width(l: Option<Line>) -> f32 {
        l.filter(|l| l.style != BorderStyle::Hidden).map_or(0.0, |l| l.width)
    }

    /// Wygrywa `hidden`, potem szerokość, potem styl. Przy remisie zostaje źródło podane wcześniej.
    fn offer(slot: &mut Option<Line>, new: Option<Line>) {
        let rank = |l: &Line| {
            let style = match l.style {
                BorderStyle::Double => 8,
                BorderStyle::Solid => 7,
                BorderStyle::Dashed => 6,
                BorderStyle::Dotted => 5,
                BorderStyle::Ridge => 4,
                BorderStyle::Outset => 3,
                BorderStyle::Groove => 2,
                _ => 1,
            };
            (l.style == BorderStyle::Hidden, l.width, style)
        };
        if let Some(n) = new
            && slot.as_ref().is_none_or(|old| rank(&n) > rank(old))
        {
            *slot = Some(n);
        }
    }
}

/// Krawędzie stylu w kolejności: góra, prawo, dół, lewo.
fn sides(s: &Style) -> [Option<Line>; 4] {
    let line = |width: f32, style: BorderStyle, color: Paint| match style {
        BorderStyle::None => None,
        BorderStyle::Hidden => Some(Line { width: 0.0, style, color: Color::TRANSPARENT }),
        _ => (width > 0.0).then(|| Line { width, style, color: color.resolve(s.color) }),
    };
    [
        line(s.border_top_width, s.border_top_style, s.border_top_color),
        line(s.border_right_width, s.border_right_style, s.border_right_color),
        line(s.border_bottom_width, s.border_bottom_style, s.border_bottom_color),
        line(s.border_left_width, s.border_left_style, s.border_left_color),
    ]
}

struct Grid {
    /// Wiersz i jego grupa.
    rows: Vec<(Id, Option<Id>)>,
    cells: Vec<Cell>,
    cols: usize,
    /// Zakres kolumn, które opisuje `<col>` albo `<colgroup>`.
    columns: Vec<(Id, usize, usize)>,
    /// Odstęp poziomy i pionowy.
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
    /// Kolumna ma własną komórkę albo `<col>`, a nie tylko leży pod szerszą komórką.
    own: bool,
}

/// Linia bazowa komórki o wysokości `h`. Bez żadnego wiersza jest nią dolna krawędź treści, chyba że tabelę potną kolumny.
fn cell_base(b: &Box, h: f32, cut: bool) -> f32 {
    b.baseline.unwrap_or(if cut { 0.0 } else { h - b.border.bottom - b.padding.bottom })
}

/// Rozdziela wolne miejsce między wiersze: najpierw do wysokości podanych w procentach, potem wierszom o wysokości z treści,
/// a tym z podaną wysokością dopiero, gdy innych nie ma.
fn stretch_rows(heights: &mut [f32], given: &[(bool, f32)], mut extra: f32, whole: f32) {
    let missing: Vec<f32> = heights.iter().zip(given).map(|(h, g)| (g.1 * whole - h).max(0.0)).collect();
    let sum: f32 = missing.iter().sum();
    if sum > 0.0 {
        let part = (extra / sum).min(1.0);
        heights.iter_mut().zip(&missing).for_each(|(h, m)| *h += m * part);
        extra -= sum * part;
    }
    let loose: Vec<bool> = heights.iter().zip(given).map(|(h, g)| *h > 0.0 && *g == (false, 0.0)).collect();
    let all = !loose.contains(&true);
    let sum: f32 = heights.iter().zip(&loose).filter(|h| all || *h.1).map(|h| h.0).sum();
    let n = heights.len() as f32;
    for (h, _) in heights.iter_mut().zip(&loose).filter(|h| all || *h.1) {
        *h += extra * if sum > 0.0 { *h / sum } else { 1.0 / n };
    }
}

impl Layout<'_> {
    fn table_grid(&mut self, id: Id) -> Grid {
        let s = self.tree.boxes[id].style.clone();
        let mut groups: Vec<Id> = self.tree.boxes[id].children.iter().copied().filter(|&c| self.tree.boxes[c].kind == Kind::RowGroup).collect();
        // Pierwszy nagłówek idzie na górę, a pierwsza stopka na dół. Kolejne to zwykłe grupy.
        for (display, top) in [(Display::HeaderGroup, true), (Display::FooterGroup, false)] {
            if let Some(i) = groups.iter().position(|&g| self.tree.boxes[g].style.display == display) {
                let g = groups.remove(i);
                groups.insert(if top { 0 } else { groups.len() }, g);
            }
        }
        let mut rows = Vec::new();
        for g in groups {
            rows.extend(self.tree.boxes[g].children.iter().filter(|&&r| self.tree.boxes[r].kind == Kind::Row).map(|&r| (r, Some(g))));
        }
        let mut cells = Vec::new();
        let mut taken: Vec<Vec<bool>> = vec![Vec::new(); rows.len()];
        for (ri, (r, group)) in rows.iter().enumerate() {
            // Komórka nie wychodzi poza swoją grupę wierszy.
            let left = rows[ri..].iter().take_while(|r| r.1 == *group).count();
            let mut col = 0;
            for &c in &self.tree.boxes[*r].children {
                let Kind::Cell { colspan, rowspan } = self.tree.boxes[c].kind else { continue };
                while taken[ri].get(col) == Some(&true) {
                    col += 1;
                }
                let span = rowspan.min(left);
                for row in &mut taken[ri..ri + span] {
                    if row.len() < col + colspan {
                        row.resize(col + colspan, false);
                    }
                    row[col..col + colspan].fill(true);
                }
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
        let gap = if s.border_collapse { (0.0, 0.0) } else { s.border_spacing };
        Grid { rows, cells, cols, columns, gap, edge: gap }
    }

    /// Rozstrzyga wspólne krawędzie tabel, których pudełka leżą w tablicy od `from`. Nie zależą one od rozmiarów.
    pub(crate) fn merge_borders(&mut self, from: Id) {
        for id in from..self.tree.boxes.len() {
            if self.tree.boxes[id].kind == Kind::Table && self.tree.boxes[id].style.border_collapse && self.origins.get(id).is_none() {
                self.merge_table(id);
            }
        }
    }

    fn merge_table(&mut self, id: Id) {
        let g = self.table_grid(id);
        let (rows, cols) = (g.rows.len(), g.cols);
        let mut r = Rules { cols, vertical: vec![None; rows * (cols + 1)], horizontal: vec![None; (rows + 1) * cols] };
        let rtl = self.tree.boxes[id].style.rtl;
        // Obwód prostokąta: wiersze `a..b`, kolumny `c..d`. Od najważniejszego źródła do najmniej ważnego.
        let mut around = |style: &Rc<Style>, (a, b): (usize, usize), (c, d): (usize, usize)| {
            let [top, mut right, bottom, mut left] = sides(style);
            // Pierwsza kolumna pisma od prawej leży z prawej.
            if rtl {
                std::mem::swap(&mut left, &mut right);
            }
            for row in a..b {
                Rules::offer(&mut r.vertical[row * (cols + 1) + c], left);
                Rules::offer(&mut r.vertical[row * (cols + 1) + d], right);
            }
            for col in c..d {
                Rules::offer(&mut r.horizontal[a * cols + col], top);
                Rules::offer(&mut r.horizontal[b * cols + col], bottom);
            }
        };
        let style = |id: Id| &self.tree.boxes[id].style;
        g.cells.iter().for_each(|c| around(style(c.id), (c.row, c.row + c.rows), (c.col, c.col + c.cols)));
        g.rows.iter().enumerate().for_each(|(i, (row, _))| around(style(*row), (i, i + 1), (0, cols)));
        let mut from = 0;
        for group in g.rows.chunk_by(|a, b| a.1 == b.1) {
            if let Some(gr) = group[0].1 {
                around(style(gr), (from, from + group.len()), (0, cols));
            }
            from += group.len();
        }
        g.columns.iter().filter(|c| c.1 < c.2).for_each(|&(c, a, b)| around(style(c), (0, rows), (a, b)));
        around(style(id), (0, rows), (0, cols));
        // Wewnątrz komórki rozciągniętej na kilka pól nie ma krawędzi.
        for c in &g.cells {
            for row in c.row..c.row + c.rows {
                (c.col + 1..c.col + c.cols).for_each(|line| r.vertical[row * (cols + 1) + line] = None);
            }
            for line in c.row + 1..c.row + c.rows {
                (c.col..c.col + c.cols).for_each(|col| r.horizontal[line * cols + col] = None);
            }
        }
        // Każda strona dostaje połowę najszerszego odcinka, który do niej przylega.
        let widest = |l: &mut dyn Iterator<Item = Option<Line>>| l.map(Rules::width).fold(0.0, f32::max) / 2.0;
        let half = |(a, b): (usize, usize), (c, d): (usize, usize)| Edges {
            top: widest(&mut (c..d).map(|i| r.horizontal[a * cols + i])),
            bottom: widest(&mut (c..d).map(|i| r.horizontal[b * cols + i])),
            left: widest(&mut (a..b).map(|i| r.vertical[i * (cols + 1) + if rtl { d } else { c }])),
            right: widest(&mut (a..b).map(|i| r.vertical[i * (cols + 1) + if rtl { c } else { d }])),
        };
        let mut edges: Vec<(Id, Edges)> = g.cells.iter().map(|c| (c.id, half((c.row, c.row + c.rows), (c.col, c.col + c.cols)))).collect();
        edges.push((id, half((0, rows), (0, cols))));
        for (id, e) in edges {
            let b = &mut self.tree.boxes[id];
            if b.merged && b.border != e {
                (b.intrinsic, b.key, b.border) = (None, 0, Edges::default());
            }
            b.merged = true;
            self.merged.insert(id, e);
        }
        self.rules.insert(id, r);
    }

    /// Zamienia krawędzie na odcinki o znanym położeniu. `xs` i `ys` to linie siatki od rogu tabeli.
    fn place_rules(&mut self, id: Id, xs: &[f32], ys: &[f32]) {
        let Some(r) = self.rules.get(&id) else { return };
        let (cols, rows) = (r.cols, ys.len() - 1);
        let vertical = |row: usize, line: usize| r.vertical[row * (cols + 1) + line];
        let mut out: Vec<Rule> = Vec::new();
        let visible = |l: Option<Line>| l.filter(|l| l.style != BorderStyle::Hidden);
        for line in 0..=cols {
            let mut row = 0;
            while row < rows {
                let (l, from) = (vertical(row, line), row);
                while row < rows && vertical(row, line) == l {
                    row += 1;
                }
                if let Some(l) = visible(l) {
                    out.push(Rule { x: xs[line] - l.width / 2.0, y: ys[from], w: l.width, h: ys[row] - ys[from], horizontal: false, style: l.style, color: l.color });
                }
            }
        }
        for line in 0..=rows {
            // Na skrzyżowaniu linia pozioma sięga do zewnętrznej krawędzi najszerszej pionowej.
            let reach = |c: usize| {
                let near = [line.checked_sub(1), (line < rows).then_some(line)].into_iter().flatten();
                near.map(|row| Rules::width(vertical(row, c))).fold(0.0, f32::max) / 2.0
            };
            let mut col = 0;
            while col < cols {
                let (l, from) = (r.horizontal[line * cols + col], col);
                while col < cols && r.horizontal[line * cols + col] == l {
                    col += 1;
                }
                if let Some(l) = visible(l) {
                    let (x0, x1) = (xs[from] - reach(from), xs[col] + reach(col));
                    out.push(Rule { x: x0, y: ys[line] - l.width / 2.0, w: x1 - x0, h: l.width, horizontal: true, style: l.style, color: l.color });
                }
            }
        }
        // Na skrzyżowaniu szersza krawędź leży nad węższą.
        let width = |r: &Rule| if r.horizontal { r.h } else { r.w };
        out.sort_by(|a, b| width(a).total_cmp(&width(b)));
        self.tree.rules.insert(id, out);
    }

    fn table_cols(&mut self, g: &Grid) -> Vec<Col> {
        let mut cols = vec![Col::default(); g.cols];
        // Kolumna ma pierwszeństwo przed swoją grupą, a na liście stoi przed nią.
        for (id, from, to) in g.columns.iter().rev() {
            if let Size::Len(l) = &self.tree.boxes[*id].style.width {
                for c in &mut cols[*from..*to] {
                    *c = if l.has_percent() { Col { pct: l.resolve(1.0), own: true, ..Col::default() } } else { Col { max: l.resolve(0.0), fixed: true, own: true, ..Col::default() } };
                }
            }
        }
        for (id, from, to) in &g.columns {
            if let Some(least) = self.border_size(*id, &self.tree.boxes[*id].style.min_width, None, false) {
                cols[*from..*to].iter_mut().for_each(|c| (c.min, c.max) = (c.min.max(least), c.max.max(least)));
            }
        }
        g.cells.iter().for_each(|c| cols[c.col].own = true);
        let mut order: Vec<&Cell> = g.cells.iter().collect();
        order.sort_by_key(|c| c.cols);
        for c in order {
            let s = self.tree.boxes[c.id].style.clone();
            let (min, max) = self.outer_intrinsic(c.id);
            let content = self.min_content(c.id).min(self.border_size(c.id, &s.max_width, None, false).unwrap_or(f32::INFINITY));
            // Podana szerokość to cel, a nie minimum: ciasna tabela zwęża kolumnę do treści.
            let least = self.border_size(c.id, &s.min_width, None, false).unwrap_or(0.0);
            let given = matches!(&s.width, Size::Len(l) if !l.has_percent());
            // `calc()` z procentem i długością działa jak `auto`.
            let mixed = matches!(&s.width, Size::Len(l) if l.has_percent() && l.resolve(0.0) != 0.0);
            let (min, max) = (if given { content.max(least) } else { min.max(content) }, max.max(content));
            let span = &mut cols[c.col..c.col + c.cols];
            if let Size::Len(l) = &s.width
                && !mixed
            {
                if l.has_percent() {
                    let have: f32 = span.iter().map(|c| c.pct).sum();
                    let add = (l.resolve(1.0) - have).max(0.0) / span.len() as f32;
                    span.iter_mut().for_each(|c| c.pct += add);
                } else if c.cols == 1 {
                    span[0].fixed = true;
                }
            }
            let gaps = g.gap.0 * (c.cols - 1) as f32;
            let any_own = span.iter().any(|c| c.own);
            for (want, field) in [(min, 0), (max, 1)] {
                let get = |c: &Col| if field == 0 { c.min } else { c.max };
                let have: f32 = span.iter().map(get).sum::<f32>() + gaps;
                if want > have {
                    let mut extra = want - have;
                    let auto = |c: &Col| c.pct == 0.0 && !c.fixed && (c.own || !any_own);
                    let (any_auto, any_fixed) = (span.iter().any(auto), span.iter().any(|c| c.fixed));
                    // Resztę biorą kolumny automatyczne, bez nich te o stałej szerokości, a na końcu procentowe.
                    let rest = |c: &Col| match (any_auto, any_fixed) {
                        _ if any_own && !c.own => 0.0,
                        (true, _) if !auto(c) => 0.0,
                        (false, true) if c.pct > 0.0 => 0.0,
                        (false, false) => c.pct,
                        _ => c.max.max(0.01),
                    };
                    // Najpierw kolumny procentowe rosną do swojej części komórki.
                    for percent in [true, false] {
                        let weight: Vec<f32> = span
                            .iter()
                            .map(|c| if percent { (c.pct * want - get(c)).max(0.0) } else { rest(c) })
                            .collect();
                        let total: f32 = weight.iter().sum();
                        if total <= 0.0 {
                            continue;
                        }
                        let k = if percent { (extra / total).min(1.0) } else { extra / total };
                        for (c, w) in span.iter_mut().zip(weight) {
                            if field == 0 { c.min += w * k } else { c.max += w * k }
                        }
                        extra -= total * k;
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
        // Reszta kolumn ma dostać to, czego nie zajęły procentowe. Gdy zajęły wszystko, tabela chce być jak najszersza.
        let (percent, rest) = cols.iter().fold((0.0, 0.0), |a, c| if c.pct > 0.0 { (a.0 + c.pct, a.1) } else { (a.0, a.1 + c.max) });
        let wide = if percent > 0.0 && rest > 0.0 && !self.packed { wide.max(rest / (1.0 - percent).max(1e-4)).min(1e6) } else { wide };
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

    /// Linia bazowa tabeli to linia bazowa jej pierwszego wiersza, a bez niej dolna krawędź treści jego komórek.
    pub(crate) fn table_baseline(&self, id: Id) -> Option<f32> {
        let at = |c: Id| &self.tree.boxes[c];
        for &c in &at(id).children {
            match at(c).kind {
                Kind::RowGroup => {
                    if let Some(v) = self.table_baseline(c) {
                        return Some(v + at(c).y);
                    }
                }
                Kind::Row => {
                    let cells = at(c).children.iter().map(|&c| at(c)).filter(|b| matches!(b.kind, Kind::Cell { .. }));
                    let aligned = cells.clone().filter(|b| b.style.vertical_align == VAlign::Baseline).find_map(|b| Some(b.y + b.baseline?));
                    let bottom = cells.map(|b| b.y + b.h - b.border.bottom - b.padding.bottom).reduce(f32::max);
                    return aligned.or(bottom).map(|v| v + at(c).y);
                }
                _ => {}
            }
        }
        None
    }

    pub(crate) fn layout_table(&mut self, id: Id, width: f32, height: Option<f32>) -> f32 {
        let g = self.table_grid(id);
        if g.rows.is_empty() {
            return 0.0;
        }
        let widths = self.column_widths(id, &g, width);
        // Zwinięte wiersze i kolumny oddają miejsce razem z odstępem, ale reszta tabeli układa się jak z nimi.
        let folded = |l: &Self, id: Id| l.tree.boxes[id].style.folded;
        let gone: Vec<bool> = (0..g.cols).map(|i| g.columns.iter().any(|c| (c.1..c.2).contains(&i) && folded(self, c.0))).collect();
        let shut: Vec<bool> = g.rows.iter().map(|(r, _)| folded(self, *r)).collect();
        let (border, padding) = (self.tree.boxes[id].border, self.tree.boxes[id].padding);
        let (off_x, off_y) = (border.left + padding.left + g.edge.0, border.top + padding.top + g.edge.1);
        let mut heights: Vec<f32> = g.rows.iter().map(|(r, _)| self.specified_height(*r, None).unwrap_or(0.0)).collect();
        let mut above = vec![0.0f32; g.rows.len()];
        let mut content = Vec::new();
        let across = widths.iter().sum::<f32>() + g.gap.0 * g.cols.saturating_sub(1) as f32;
        for c in &g.cells {
            let w = widths[c.col..c.col + c.cols].iter().sum::<f32>() + g.gap.0 * (c.cols - 1) as f32;
            // Procent dopełnienia liczy się od szerokości wszystkich kolumn.
            self.layout_forced(c.id, across, None, w, None);
            content.push(self.tree.boxes[c.id].h);
            if self.tree.boxes[c.id].style.vertical_align == VAlign::Baseline {
                above[c.row] = above[c.row].max(cell_base(&self.tree.boxes[c.id], self.tree.boxes[c.id].h, self.flows.inside));
            }
        }
        for multi in [false, true] {
            for (c, h) in g.cells.iter().zip(&content).filter(|(c, _)| (c.rows > 1) == multi) {
                let least = self.specified_height(c.id, None).unwrap_or(0.0);
                let b = &self.tree.boxes[c.id];
                let shift = if b.style.vertical_align == VAlign::Baseline { above[c.row] - cell_base(b, *h, self.flows.inside) } else { 0.0 };
                let have: f32 = heights[c.row..c.row + c.rows].iter().sum::<f32>() + g.gap.1 * (c.rows - 1) as f32;
                heights[c.row + c.rows - 1] += ((h + shift).max(least) - have).max(0.0);
            }
        }
        let lost: f32 = widths.iter().zip(&gone).filter(|c| *c.1).map(|c| c.0 + g.gap.0).sum();
        let widths: Vec<f32> = widths.iter().zip(&gone).map(|(w, g)| if *g { 0.0 } else { *w }).collect();
        if lost > 0.0 {
            self.tree.boxes[id].w -= lost;
        }
        let col_at: Vec<f32> = (0..g.cols)
            .scan(0.0, |at, i| {
                let x = *at;
                *at += widths[i] + if gone[i] { 0.0 } else { g.gap.0 };
                Some(x)
            })
            .collect();
        let gaps = 2.0 * g.edge.1 + g.gap.1 * (g.rows.len() - 1) as f32;
        let total: f32 = heights.iter().sum::<f32>() + gaps;
        let least = self.clamp_height(id, 0.0, None) - self.extra(id).1;
        let extra = height.unwrap_or(0.0).max(least) - total;
        if extra > 0.0 {
            // Wysokość wiersza: podana w pikselach, w procentach albo wynikająca z treści.
            let mut given = vec![(false, 0.0f32); heights.len()];
            let single = g.cells.iter().filter(|c| c.rows == 1).map(|c| (c.row, c.id));
            for (row, id) in g.rows.iter().enumerate().map(|(i, r)| (i, r.0)).chain(single) {
                if let Size::Len(l) = &self.tree.boxes[id].style.height {
                    if l.has_percent() { given[row].1 = given[row].1.max(l.resolve(1.0)) } else { given[row].0 = true }
                }
            }
            stretch_rows(&mut heights, &given, extra, total + extra - gaps);
        }
        heights.iter_mut().zip(&shut).filter(|r| *r.1).for_each(|r| *r.0 = 0.0);
        let row_w = widths.iter().sum::<f32>() + g.gap.0 * gone.iter().filter(|g| !**g).count().saturating_sub(1) as f32;
        // Pismo od prawej układa kolumny od prawej.
        let rtl = self.tree.boxes[id].style.rtl;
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
            y += heights[i] + if shut[i] { 0.0 } else { g.gap.1 };
        }
        if self.tree.boxes[id].merged {
            if !self.rules.contains_key(&id) {
                self.merge_table(id);
            }
            let xs: Vec<f32> = col_at.iter().map(|x| off_x + x).chain([off_x + row_w]).collect();
            let ys: Vec<f32> = std::iter::once(off_y).chain(heights.iter().scan(off_y, |y, h| {
                *y += h;
                Some(*y)
            })).collect();
            self.place_rules(id, &xs, &ys);
            if rtl && let Some(rules) = self.tree.rules.get_mut(&id) {
                rules.iter_mut().for_each(|r| r.x = 2.0 * off_x + row_w - r.x - r.w);
            }
        }
        let place = |from: usize, to: usize| {
            let w = col_at[to - 1] + widths[to - 1] - col_at[from];
            (off_x + if rtl { row_w - col_at[from] - w } else { col_at[from] }, w)
        };
        for &(c, from, to) in g.columns.iter().filter(|c| c.1 < c.2) {
            // Kolumna leży w swojej grupie, więc jej położenie liczymy względem niej.
            let base = g.columns.iter().find(|p| self.tree.boxes[p.0].children.contains(&c)).map(|p| (place(p.1, p.2).0, off_y));
            let base = base.unwrap_or_default();
            let b = &mut self.tree.boxes[c];
            let (x, w) = place(from, to);
            (b.x, b.y) = (x - base.0, off_y - base.1);
            (b.w, b.h) = (w, y - g.gap.1 - off_y);
        }
        for (c, natural) in g.cells.iter().zip(content) {
            let open = shut[c.row..c.row + c.rows].iter().filter(|s| !**s).count();
            let h = heights[c.row..c.row + c.rows].iter().sum::<f32>() + g.gap.1 * open.saturating_sub(1) as f32;
            let unseen = open == 0 || gone[c.col..c.col + c.cols].iter().all(|g| *g);
            // `line-clamp` may have hidden the whole table.
            self.tree.boxes[c.id].clamped = unseen || self.tree.boxes[id].clamped;
            if unseen {
                (self.tree.boxes[c.id].h, self.tree.boxes[c.id].w) = (0.0, 0.0);
                continue;
            }
            // Procent wysokości liczy się od komórki, jeśli wysokość podano jej, wierszowi albo tabeli.
            let firm = |l: &Self, id: Id| l.specified_height(id, None).is_some();
            let firm = height.is_some() || firm(self, c.id) || (c.row..c.row + c.rows).any(|r| firm(self, g.rows[r].0));
            let percent = firm && self.tree.boxes[c.id].children.iter().any(|&k| matches!(&self.tree.boxes[k].style.height, Size::Len(l) if l.has_percent()));
            if percent {
                // Dziecko z `height: 100%` liczy się od ostatecznej wysokości komórki.
                let w = self.tree.boxes[c.id].w;
                self.layout_forced(c.id, across, None, w, Some(h));
            }
            let b = &self.tree.boxes[c.id];
            let dy = match b.style.vertical_align {
                _ if percent => 0.0,
                _ if b.style.align_content != Align::Normal => align_block(b.style.align_content, h - natural),
                VAlign::Middle => (h - natural) / 2.0,
                VAlign::Bottom => h - natural,
                VAlign::Baseline => above[c.row] - cell_base(b, natural, self.flows.inside),
                _ => 0.0,
            }
            .max(0.0);
            let empty = natural <= b.border.v() + b.padding.v() && b.style.vertical_align == VAlign::Baseline;
            let kids = if empty { Vec::new() } else { b.children.clone() };
            let turned = self.align_turned(c.id, h);
            for k in kids.into_iter().filter(|_| !turned) {
                self.tree.boxes[k].y += dy;
            }
            let narrow = place(c.col, c.col + c.cols).1;
            let b = &mut self.tree.boxes[c.id];
            if lost > 0.0 {
                b.w = narrow;
            }
            let x = if rtl { row_w - col_at[c.col] - b.w } else { col_at[c.col] };
            (b.x, b.y, b.h) = (x, 0.0, h);
            b.baseline = b.baseline.map(|v| v + dy);
        }
        y - g.gap.1 + g.edge.1 - border.top - padding.top
    }
}
