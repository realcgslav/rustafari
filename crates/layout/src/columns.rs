//! Kontener kolumn (css-multicol): szerokość i liczba kolumn, wyrównywanie wysokości, elementy na całą szerokość i kreski.

use crate::{
    block::{Floats, Layout, auto_margins},
    fragment::{At, Cx, EPS, Entry, Halt, Res, Why},
    gaps::{Gap, Gaps, Segment},
    tree::{Id, Kind},
};
use rf_css::{
    gaps::{Beside, Cut},
     style::Size,
};

/// Najwięcej kolumn w jednym ciągu. Chroni przed stroną, która wysoką treść wkłada w kolumny o wysokości piksela.
const MOST: usize = 5000;

/// Wymiary kolumn jednego kontenera.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Strip {
    cols: usize,
    width: f32,
    gap: f32,
    row_gap: f32,
    /// Szerokość całego obszaru treści.
    whole: f32,
    /// Wysokość obszaru treści, jeśli jest ustalona, i największa dozwolona.
    height: Option<f32>,
    max: f32,
    /// Wysokość rzędu kolumn z `column-height`.
    row: Option<f32>,
    wrap: bool,
    fill: bool,
    rtl: bool,
}

/// Jedna kolumna. Położenie jest względem obszaru treści najwyższego kontenera kolumn.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Port {
    pub x: f32,
    pub y: f32,
    pub h: f32,
    pub row: usize,
    pub col: usize,
    /// Dokąd sięga treść.
    pub end: f32,
    /// Miejsce, w którym kolumnę urwał element na całą szerokość.
    pub cut: Option<f32>,
    /// Pusta kolumna za takim miejscem. Mogą do niej trafić tylko elementy pozycjonowane.
    pub spare: bool,
    /// Czy trafiła tu tylko treść ucięta przez `overflow: clip`.
    pub idle: bool,
}

/// Rząd kolumn: między elementami na całą szerokość albo w jednej kolumnie kontenera wyżej.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Row {
    /// Góra rzędu: w ciągu wyżej, a bez niego w kontenerze.
    at: At,
    h: f32,
    /// Najwięcej, ile rząd może mieć.
    limit: f32,
    /// Tyle zostaje z rzędu o stałej wysokości na następną kolumnę kontenera wyżej.
    left: f32,
    /// Czy po zapełnieniu rzędu treść przechodzi do następnego, zamiast tworzyć kolumny obok.
    wraps: bool,
    /// Whether only the column of the container above keeps the row from being taller.
    pub bound: bool,
}

/// Jak dobieramy wysokość rzędu, którego jeszcze nie znamy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Trial {
    /// Bez ograniczenia, żeby zmierzyć treść.
    Measure,
    /// Tyle, ile jest miejsca.
    Fill,
    Try(f32),
}

impl Strip {
    /// Stała wysokość rzędu.
    fn unit(&self) -> Option<f32> {
        self.row.or(self.height.filter(|_| self.wrap))
    }
}

impl Trial {
    pub fn measures(self) -> bool {
        self == Trial::Measure
    }
}

struct Outer {
    /// Ciąg, w którym leży kontener, i jego miejsce w nim.
    cx: Cx,
    x: f32,
}

/// Ciąg kolumn jednego kontenera.
pub(crate) struct Flow {
    id: Id,
    strip: Strip,
    outer: Option<Outer>,
    start: At,
    /// Róg kontenera, we współrzędnych kolumn.
    corner: (f32, f32),
    pub ports: Vec<Port>,
    pub rows: Vec<Row>,
    /// Wysokości rzędów, które są już ustalone.
    pub decided: Vec<f32>,
    pub trial: Trial,
    /// Czy treść jest już podzielona i dochodzą tylko elementy pozycjonowane.
    done: bool,
    /// O ile co najmniej trzeba podnieść rząd, żeby coś się w nim zmieniło.
    pub short: f32,
    /// To samo z prób przerwanych cofnięciem.
    carry: f32,
    /// Czy to właściwe układanie, a nie pomiar paska, który potnie ktoś wyżej.
    last: bool,
    /// Czy jakiś podział wypadł w miejscu, którego lepiej unikać.
    pub violated: bool,
    /// Whether a taller column in the container above would help: a row that has no more room there ran out of columns,
    /// or broke in a place better avoided.
    pub starved: bool,
    /// Najwyższa rzecz, której nie da się przeciąć.
    pub tallest: f32,
    /// Dolny margines elementu na całą szerokość, za którym nic jeszcze nie stoi.
    pub margin: f32,
    /// Ile wysokości zajęły elementy na wszystkie kolumny.
    spanned: f32,
    /// Skąd odliczamy rzędy o stałej wysokości.
    grid: At,
}

impl Layout<'_> {
    /// Czy treść pudełka układa się w kolumnach.
    pub(crate) fn is_columns(&self, id: Id) -> bool {
        self.tree.boxes[id].is_columns()
    }

    fn column_gap(&self, id: Id, base: f32) -> f32 {
        let s = &self.tree.boxes[id].style;
        s.column_gap.as_ref().map_or(s.font_size, |g| g.resolve(base))
    }

    fn strip(&self, id: Id, width: f32, height: Option<f32>) -> Strip {
        let b = &self.tree.boxes[id];
        let (s, r) = (&b.style, &b.style.rare);
        let gap = self.column_gap(id, width);
        let count = r.column_count.map(|n| n.max(1) as usize);
        let fits = |w: f32| (((width + gap) / (w.max(1.0) + gap) + EPS).floor() as usize).max(1);
        let cols = match (r.column_width, count) {
            (Some(w), Some(n)) => n.min(fits(w)),
            (Some(w), None) => fits(w),
            (None, n) => n.unwrap_or(1),
        };
        let extra = b.border.v() + b.padding.v();
        let limit = |z: &Size, none: f32| match z {
            Size::Len(l) if !l.has_percent() => (l.resolve(0.0) - if s.border_box { extra } else { 0.0 }).max(0.0),
            _ => none,
        };
        let (min, max) = (limit(&s.min_height, 0.0), limit(&s.max_height, f32::INFINITY));
        Strip {
            cols,
            width: ((width - gap * (cols - 1) as f32) / cols as f32).max(0.0),
            gap,
            row_gap: s.row_gap.as_ref().map_or(0.0, |g| g.resolve(height.unwrap_or(0.0))),
            whole: width,
            // Wysokość komórki to tylko minimum, które zna dopiero tabela.
            height: height.filter(|_| !matches!(b.kind, Kind::Cell { .. })),
            max: max.max(min),
            row: r.column_height,
            wrap: r.column_wrap.unwrap_or(r.column_height.is_some()),
            fill: r.column_fill_auto,
            rtl: s.rtl,
        }
    }

    pub(crate) fn columns_intrinsic(&self, id: Id, (min, max): (f32, f32)) -> (f32, f32) {
        let r = &self.tree.boxes[id].style.rare;
        let gap = self.column_gap(id, 0.0);
        let n = r.column_count.unwrap_or(1).max(1) as f32;
        let gaps = gap * (n - 1.0);
        match r.column_width {
            Some(w) if r.column_count.is_none() => (min.min(w), max.max(w)),
            Some(w) => (min.min(w), max.max(w) * n + gaps),
            None => (min * n + gaps, max * n + gaps),
        }
    }

    /// Układa treść w kolumnach. Zwraca jej wysokość.
    pub(crate) fn layout_columns(&mut self, id: Id, width: f32, height: Option<f32>) -> f32 {
        let strip = self.strip(id, width, height);
        if !self.flows.inside {
            self.purge(id);
        }
        let nested = std::mem::replace(&mut self.flows.inside, true);
        // A box in one piece, such as a button, has columns of its own in the middle of the columns around it.
        let around = if nested { None } else { Some(std::mem::take(&mut self.flows.strips)) };
        let cut = std::mem::replace(&mut self.flows.cut, true);
        let span = self.flows.span.replace(width);
        let mut own = Floats::default();
        if self.tree.boxes[id].kind == Kind::Lines {
            self.layout_lines(id, strip.width, height, &mut own, (0.0, 0.0));
            let b = &self.tree.boxes[id];
            let (dx, dy) = (b.border.left + b.padding.left, b.border.top + b.padding.top);
            self.shift_lines(id, dx, dy);
        } else {
            self.layout_blocks(id, strip.width, height, &mut own, (0.0, 0.0));
        }
        (self.flows.inside, self.flows.span) = (nested, span);
        self.flows.strips.insert(id, strip);
        self.flows.probes.clear();
        let root = self.flows.list.len();
        let b = &self.tree.boxes[id];
        let corner = (-b.border.left - b.padding.left, -b.border.top - b.padding.top);
        let mut flow = Flow::new(id, strip, corner, None);
        flow.last = !nested;
        flow.start.y = self.under_legend(id);
        self.flows.list.push(flow);
        // Pomiar może wypaść w środku dzielenia kogoś wyżej, gdy układa się tam element pozycjonowany.
        let saved = std::mem::replace(&mut self.flows.cx, Cx::of(root));
        let jobs = std::mem::take(&mut self.flows.jobs);
        let (plan, spots, pending) = (std::mem::take(&mut self.flows.plan), std::mem::take(&mut self.flows.spots), std::mem::take(&mut self.flows.pending));
        let lines = match self.solve(root) {
            Ok((_, lines)) => lines,
            Err(h) => unreachable!("nikt wyżej nie obsłuży {h:?}"),
        };
        if !nested {
            let jobs = std::mem::take(&mut self.flows.jobs);
            // Wszystkie kolumny są już ustalone, więc nic tego nie przerwie.
            let _ = self.settle_jobs(jobs);
        }
        self.flows.cx = saved;
        self.flows.cut = cut;
        (self.flows.spots, self.flows.pending, self.flows.jobs) = (spots, pending, jobs);
        let f = &self.flows.list[root];
        let tall = f.rows.last().map_or(0.0, |r| r.at.y) + f.tail();
        if nested {
            // Potnie go kontener wyżej, więc tu liczy się tylko wysokość.
            self.flows.list.truncate(root);
            self.flows.plan = plan;
        } else {
            self.commit(root);
            self.flows.plan = plan;
            self.move_lines(id, &lines);
            for f in root..self.flows.list.len() {
                self.column_rules(f);
            }
        }
        if let Some(strips) = around {
            self.flows.strips = strips;
        }
        tall
    }

    /// Usuwa ślady poprzedniego układania tej samej treści.
    fn purge(&mut self, id: Id) {
        if !self.tree.ports.is_empty() {
            for i in 0..self.tree.boxes[id].children.len() {
                self.uncut(self.tree.boxes[id].children[i]);
            }
        }
        if self.tree.ports.is_empty() {
            self.tree.columns.clear();
        }
    }

    /// A box that loses its place in columns has to be laid out again, with everything it is in.
    fn uncut(&mut self, id: Id) -> bool {
        let mut some = self.tree.pieces.remove(&id).is_some() | self.tree.ports.remove(&id).is_some();
        for i in 0..self.tree.boxes[id].children.len() {
            some |= self.uncut(self.tree.boxes[id].children[i]);
        }
        if some {
            self.tree.boxes[id].key = 0;
        }
        some
    }

    /// Kontener kolumn wewnątrz innych kolumn. `start` to początek jego treści w ciągu wyżej.
    pub(crate) fn nested_columns(&mut self, id: Id, start: At, x: f32, corner: (f32, f32)) -> Res<(At, Vec<(f32, f32)>)> {
        let b = &self.tree.boxes[id];
        let x = x + b.border.left + b.padding.left;
        let flow = self.flows.list.len();
        let outer = Outer { cx: self.flows.cx.clone(), x };
        let mut f = Flow::new(id, self.flows.strips[&id], corner, Some(outer));
        f.last = false;
        f.start = At { y: start.y + self.under_legend(id), ..start };
        self.flows.list.push(f);
        let saved = std::mem::replace(&mut self.flows.cx, Cx::of(flow));
        let spots = std::mem::take(&mut self.flows.spots);
        let r = self.solve(flow);
        (self.flows.cx, self.flows.spots) = (saved, spots);
        let (_, lines) = r?;
        let (up, f) = (self.flows.cx.flow, &self.flows.list[flow]);
        let last = f.rows.last().unwrap();
        let end = At { y: last.at.y + f.tail(), ..last.at };
        // Without `starved` the one above would grow for ever when forced breaks give it more columns than it wants.
        let (tallest, short) = (f.tallest, if f.starved { f.short } else { f32::INFINITY });
        let up = &mut self.flows.list[up];
        up.tallest = up.tallest.max(tallest);
        if short.is_finite() && up.ports[end.port].row == up.decided.len() {
            up.short = up.short.min(short);
        }
        Ok((end, lines))
    }

    // --- Dobieranie wysokości ---

    /// Ustala wysokości rzędów po kolei i zostawia w planie gotowy podział.
    fn solve(&mut self, f: usize) -> Res<(At, Vec<(f32, f32)>)> {
        let mark = (self.flows.plan.len(), self.flows.pending.len(), self.flows.jobs.len());
        loop {
            let r = self.flows.list[f].decided.len();
            let mut out = Err(Halt { flow: f, why: Why::Span });
            if self.flows.list[f].strip.fill {
                out = self.pass(f, mark, Trial::Fill)?;
            }
            let height = self.flows.list[f].rows.get(r).map_or(f32::INFINITY, |r| r.h);
            if out.is_ok() && height.is_infinite() && self.flows.list[f].last {
                // Bez ograniczenia wysokości `column-fill: auto` mieści wszystko w jednej kolumnie.
                let h = self.flows.list[f].ports.iter().filter(|p| p.row == r).map(|p| p.end).fold(0.0, f32::max);
                out = self.pass(f, mark, Trial::Try(h))?;
            } else if matches!(out, Err(Halt { why: Why::Span, .. })) || height.is_infinite() {
                let measured = self.pass(f, mark, Trial::Measure)?;
                let flow = &mut self.flows.list[f];
                if let (true, Ok(_)) = (flow.rows.len() == r, &measured) {
                    // The rows decided earlier hold everything after all.
                    flow.done = true;
                    return measured;
                }
                let limit = flow.rows[r].limit;
                let mut h = self.flows.list[f].guess(r).min(limit);
                // Wystające elementy pozycjonowane też nie powinny tworzyć kolumn ponad liczbę.
                let mut more = h;
                if !matches!(measured, Err(Halt { why: Why::Full, .. })) {
                    let _ = self.rehearse(mark.2);
                    more = self.flows.list[f].guess(r).min(limit);
                }
                for step in 0.. {
                    out = self.pass(f, mark, Trial::Try(h))?;
                    let known = (self.flows.list[f].ports.len(), self.flows.list[f].rows.len());
                    let fits = self.flows.list[f].ports.iter().filter(|p| p.row == r).count() <= self.flows.list[f].strip.cols;
                    if !matches!(out, Err(Halt { why: Why::Full, .. })) {
                        let _ = self.rehearse(mark.2);
                    }
                    let flow = &mut self.flows.list[f];
                    let used = flow.ports.iter().filter(|p| p.row == r).count();
                    flow.ports.truncate(known.0);
                    flow.rows.truncate(known.1);
                    // A row that nothing gets to at this height can't be too low, and what is noted there comes from the one before.
                    if used == 0 || used <= flow.strip.cols && !flow.violated || h >= limit - EPS || flow.short.is_infinite() {
                        break;
                    }
                    if fits && h < more - EPS {
                        h = more;
                        continue;
                    }
                    // Po wielu próbach przyspiesza, żeby drobne różnice nie ciągnęły się bez końca.
                    h = (h + flow.short * (1 + step / 32) as f32).min(limit);
                }
            }
            // Podział kontenera w środku bywa wyższy, niż trzeba, bo próby podnoszą rząd skokami.
            let flow = &self.flows.list[f];
            let tight = flow.ports.iter().filter(|p| p.row == r).map(|p| p.end).fold(0.0, f32::max);
            if matches!(flow.trial, Trial::Try(h) if tight > 0.0 && tight < h - EPS && h < flow.rows[r].limit - EPS) {
                let h = flow.rows[r].h;
                let again = self.pass(f, mark, Trial::Try(tight))?;
                let flow = &self.flows.list[f];
                let fits = !matches!(again, Err(Halt { why: Why::Full, .. })) && !flow.violated && flow.ports.iter().filter(|p| p.row == r && !p.spare).count() <= flow.strip.cols;
                out = if fits { again } else { self.pass(f, mark, Trial::Try(h))? };
            }
            let flow = &mut self.flows.list[f];
            flow.decided.extend(flow.rows.get(r).map(|r| r.h));
            if let Ok(done) = out {
                flow.done = true;
                return Ok(done);
            }
            debug_assert!(flow.decided.len() > r, "a row that doesn't exist can't end early");
        }
    }

    /// Jedno przejście po treści. Błąd zewnętrzny należy do kogoś wyżej, a wewnętrzny kończy próbę.
    #[allow(clippy::type_complexity)]
    fn pass(&mut self, f: usize, mark: (usize, usize, usize), trial: Trial) -> Res<Res<(At, Vec<(f32, f32)>)>> {
        self.flows.spots.clear();
        self.flows.stubborn = false;
        self.flows.list[f].carry = f32::INFINITY;
        loop {
            self.flows.list.truncate(f + 1);
            self.flows.plan.truncate(mark.0);
            self.flows.pending.truncate(mark.1);
            self.flows.jobs.truncate(mark.2);
            let flow = &mut self.flows.list[f];
            flow.trial = trial;
            (flow.ports, flow.rows, flow.margin, flow.spanned, flow.starved) = (Vec::new(), Vec::new(), 0.0, 0.0, false);
            let (id, start, corner) = (flow.id, flow.start, flow.corner);
            let b = &self.tree.boxes[id];
            let x = -b.border.left - b.padding.left;
            let owner = (At { port: 0, y: -b.border.top - b.padding.top }, x);
            self.flows.cx = Cx { owner, ..Cx::of(f) };
            let run = self.row(f, start).and_then(|_| self.contents_at(id, At::default(), x, corner, 0.0));
            match run {
                Err(h) if h.flow != f => return Err(h),
                Err(Halt { why: Why::Rewind(spot), .. }) => {
                    let flow = &mut self.flows.list[f];
                    flow.carry = flow.carry.min(flow.short);
                    // Ten sam podział drugi raz niczego nie poprawi.
                    self.flows.stubborn = !self.flows.spots.insert(spot);
                }
                r => return Ok(r),
            }
        }
    }

    /// Dokłada rząd kolumn od miejsca `at`: w ciągu wyżej, a bez niego w kontenerze.
    fn row(&mut self, f: usize, at: At) -> Res<()> {
        let flow = &mut self.flows.list[f];
        let (r, s) = (flow.rows.len(), flow.strip);
        if r == 0 || flow.grid.port != at.port {
            flow.grid = at;
        }
        let (at, cell) = flow.cell(at);
        let flow = &self.flows.list[f];
        if r > flow.decided.len() && !flow.done {
            return Err(Halt { flow: f, why: Why::Row });
        }
        let (corner, room) = match &flow.outer {
            Some(o) => {
                let p = self.point(o.cx.flow, at);
                ((p.0 + o.x, p.1), self.room_in(&o.cx, at))
            }
            None => ((0.0, at.y), f32::INFINITY),
        };
        // Ile z ustalonej wysokości kontenera zużyły poprzednie rzędy.
        let spent = if flow.outer.is_some() { flow.rows.iter().map(|r| r.h).sum::<f32>() + flow.spanned } else { at.y };
        let own = (s.height.unwrap_or(f32::INFINITY).min(s.max) - spent).max(0.0);
        let mut limit = own.min(room);
        if s.wrap && cell.is_finite() {
            limit = cell.min(room);
        } else if let Some(h) = s.row {
            limit = h.min(room);
        }
        let short = room < own - EPS;
        let flow = &mut self.flows.list[f];
        let h = match flow.decided.get(r) {
            Some(h) => *h,
            // Element pozycjonowany sięga dalej niż reszta treści.
            None if flow.done => if limit.is_finite() { limit } else { flow.decided[r - 1] },
            None => {
                (flow.short, flow.tallest, flow.violated) = (flow.carry, 0.0, false);
                match flow.trial {
                    Trial::Measure => f32::INFINITY,
                    Trial::Fill => limit,
                    Trial::Try(h) => h.min(limit),
                }
            }
        };
        flow.rows.push(Row { at, h, limit, left: (cell - limit).max(0.0), wraps: s.wrap || short && h >= limit - EPS, bound: room <= limit && h >= limit - EPS });
        let x = corner.0 + if s.rtl { s.whole - s.width } else { 0.0 };
        // W kolumnie bez wysokości treść nie posuwałaby się naprzód.
        flow.ports.push(Port { x, y: corner.1, h: h.max(1.0), row: r, col: 0, end: 0.0, cut: None, spare: false, idle: false });
        Ok(())
    }

    /// Czy w którejś z dalszych kolumn będzie więcej miejsca, bo tę skrócił koniec kolumny kontenera wyżej.
    pub(crate) fn squeezed(&self, f: usize, port: usize) -> bool {
        self.flows.list[f].cramped(port).is_some_and(|(cx, at)| cx.last != Some(at.port) && (at.y > cx.top + EPS || self.squeezed(cx.flow, at.port)))
    }

    /// Dokłada następną kolumnę.
    pub(crate) fn grow(&mut self, f: usize) -> Res<()> {
        let flow = &mut self.flows.list[f];
        if flow.ports.len() >= MOST {
            // Dalej już nie dzielimy: reszta treści zostaje w ostatniej kolumnie.
            let last = *flow.ports.last().unwrap();
            flow.ports.push(Port { h: f32::INFINITY, ..last });
            return Ok(());
        }
        let flow = &mut self.flows.list[f];
        let (last, s) = (*flow.ports.last().unwrap(), flow.strip);
        let row = flow.rows[last.row];
        if last.col + 1 >= s.cols {
            flow.starved |= row.bound;
            if let Trial::Try(h) = flow.trial
                && last.row == flow.decided.len()
                && h < row.limit - EPS
                && flow.short.is_finite()
            {
                // Ta kolumna tylko zaznacza, że zabrakło miejsca.
                self.flows.list[f].ports.push(Port { col: last.col + 1, ..last });
                return Err(Halt { flow: f, why: Why::Full });
            }
            if row.wraps {
                let next = self.next_row(f, row)?;
                return self.row(f, next);
            }
        }
        let step = (s.width + s.gap) * if s.rtl { -1.0 } else { 1.0 };
        self.flows.list[f].ports.push(Port { x: last.x + step, col: last.col + 1, end: 0.0, cut: None, idle: false, ..last });
        Ok(())
    }

    /// Miejsce na rząd pod rzędem `row`: w tej samej kolumnie kontenera wyżej albo na górze następnej.
    fn next_row(&mut self, f: usize, row: Row) -> Res<At> {
        let flow = &self.flows.list[f];
        let s = flow.strip;
        let size = s.unit().unwrap_or(0.0);
        if s.wrap && (row.left <= EPS || row.left.is_infinite()) {
            let mut below = At { y: row.at.y + row.h + s.row_gap, ..row.at };
            if s.unit().is_some() {
                let done = ((row.at.y - flow.grid.y + EPS) / (size + s.row_gap)).floor() + 1.0;
                below.y = flow.grid.y + done * (size + s.row_gap);
            }
            let Some(o) = &flow.outer else { return Ok(below) };
            if below.y + size.max(EPS) <= self.flows.list[o.cx.flow].ports[row.at.port].h - o.cx.bottom + EPS {
                return Ok(below);
            }
        }
        let Some(o) = &flow.outer else { return Ok(row.at) };
        let saved = std::mem::replace(&mut self.flows.cx, o.cx.clone());
        let next = self.next_port(row.at);
        self.flows.cx = saved;
        let next = next?;
        // Rząd wyższy niż kolumna wyżej ciągnie się dalej w następnej.
        let begun = if row.left > EPS && row.left.is_finite() { size - row.left } else { 0.0 };
        self.flows.list[f].grid = At { y: next.y - begun, ..next };
        Ok(next)
    }

    /// Układa element na wszystkie kolumny od miejsca `y` paska. Zwraca jego wysokość.
    pub(crate) fn layout_spanner(&mut self, id: Id, height: Option<f32>, y: f32) -> f32 {
        let width = self.flows.span.unwrap_or(0.0);
        self.flows.spanners.insert(id);
        self.set_edges(id, width);
        let margin = self.tree.boxes[id].margin;
        let auto = auto_margins(&self.tree.boxes[id].style);
        if self.tree.boxes[id].kind == Kind::Replaced {
            self.layout_atomic(id, width, height);
        } else {
            let own = self.specified_width(id, width);
            let w = own.unwrap_or_else(|| if self.tree.boxes[id].kind == Kind::Table { self.fit_content(id, width - margin.h()) } else { width - margin.h() });
            let w = self.clamp_width(id, w, width);
            self.layout(id, width, height, w, None, None);
        }
        let b = &mut self.tree.boxes[id];
        let free = (width - b.w - margin.h()).max(0.0);
        // Wolne miejsce z marginesów `auto` trafia do zwykłego marginesu, bo podział patrzy tylko na niego.
        b.margin.left += if auto[3] && auto[1] { free / 2.0 } else if auto[3] { free } else { 0.0 };
        (b.x, b.y) = (0.0, y);
        b.h
    }

    /// Ustawia element na wszystkie kolumny i zaczyna pod nim nowy rząd.
    pub(crate) fn span(&mut self, id: Id, cur: At, corner: (f32, f32), forced: bool) -> Res<At> {
        let f = self.flows.cx.flow;
        let flow = &mut self.flows.list[f];
        if flow.trial == Trial::Fill && flow.rows.len() > flow.decided.len() {
            return Err(Halt { flow: f, why: Why::Span });
        }
        let port = flow.ports[cur.port];
        let mut row = *flow.rows.last().unwrap();
        flow.ports[cur.port].end = port.end.max(cur.y);
        flow.ports[cur.port].cut = Some(cur.y);
        // Pusty rząd nie zajmuje miejsca.
        let empty = port.col == 0 && port.end <= 0.0 && cur.y <= 0.0 && cur.port + 1 == flow.ports.len();
        if !empty && flow.rows.len() > flow.decided.len() && flow.trial.measures() {
            return Err(Halt { flow: f, why: Why::Row });
        }
        let r = flow.rows.len() - 1;
        if empty {
            flow.rows[r].h = 0.0;
            flow.ports[cur.port].h = 0.0;
        }
        if !empty {
            for col in flow.ports.last().unwrap().col + 1..flow.strip.cols {
                let step = (flow.strip.width + flow.strip.gap) * if flow.strip.rtl { -1.0 } else { 1.0 };
                let last = *flow.ports.last().unwrap();
                flow.ports.push(Port { x: last.x + step, col, end: 0.0, cut: None, spare: true, idle: false, ..last });
            }
        }
        let mut used = if empty { 0.0 } else { row.h };
        let m = self.tree.boxes[id].margin;
        let h = self.tree.boxes[id].h;
        let flow = &mut self.flows.list[f];
        // Margines poprzedniego takiego elementu wlicza się już w położenie pustego rzędu, więc łączymy z nim nasz.
        let known = if empty { std::mem::take(&mut flow.margin) } else { 0.0 };
        let above = known.max(m.top).max(0.0) + known.min(m.top).min(0.0) - known;
        if let Some(size) = flow.strip.unit().filter(|_| flow.strip.wrap) {
            let (at, rest) = flow.cell(At { y: row.at.y + used, ..row.at });
            if above + h > rest + EPS && rest < size - EPS {
                // Nie mieści się w reszcie rzędu o stałej wysokości.
                (row.at, used) = (self.next_row(f, row)?, 0.0);
            } else if at.y > row.at.y + used {
                (row.at, used) = (at, 0.0);
            }
        }
        let y = row.at.y + used + above;
        let end = match &self.flows.list[f].outer {
            None => {
                let left = self.span_left(f);
                self.flows.plan.push(Entry::whole(id, f, cur, (left + m.left - corner.0, y - corner.1)));
                At { port: 0, y: y + h }
            }
            Some(o) => {
                let (cx, x) = (o.cx.clone(), o.x);
                let saved = std::mem::replace(&mut self.flows.cx, cx);
                let at = At { y: row.at.y + used, ..row.at };
                let at = if forced { self.next_port(at) } else { self.settle_single(id, at, above) };
                let end = at.and_then(|at| self.place(id, at, x + m.left, corner, 0.0));
                self.flows.cx = saved;
                end?
            }
        };
        let flow = &mut self.flows.list[f];
        (flow.margin, flow.spanned) = (m.bottom, flow.spanned + above + h + m.bottom);
        self.row(f, At { y: end.y + m.bottom, ..end })?;
        Ok(At { port: self.flows.list[f].ports.len() - 1, y: 0.0 })
    }

    /// Zaczyna nowy rząd w następnej kolumnie kontenera wyżej. Bieżący jest jeszcze pusty.
    pub(crate) fn skip_row(&mut self, cur: At) -> Res<At> {
        let f = self.flows.cx.flow;
        let flow = &self.flows.list[f];
        let (row, Some(o)) = (flow.rows[flow.ports[cur.port].row], &flow.outer) else { return Ok(cur) };
        let saved = std::mem::replace(&mut self.flows.cx, o.cx.clone());
        let next = self.next_port(row.at);
        self.flows.cx = saved;
        self.row(f, next?)?;
        Ok(At { port: self.flows.list[f].ports.len() - 1, y: 0.0 })
    }

    fn span_left(&self, f: usize) -> f32 {
        let flow = &self.flows.list[f];
        let b = &self.tree.boxes[flow.id];
        flow.corner.0 + b.border.left + b.padding.left
    }

    // --- Kreski ---

    /// Kreski między kolumnami, które mają treść.
    fn column_rules(&mut self, f: usize) {
        let flow = &self.flows.list[f];
        let s = self.tree.boxes[flow.id].style.clone();
        if !s.rare.ruled() {
            return;
        }
        let (id, corner) = (flow.id, self.inner_corner(flow.id));
        let full = flow.strip.cols as f32 * (flow.strip.width + flow.strip.gap) - flow.strip.gap;
        let height = |r: usize| {
            let row = &flow.rows[r];
            // Pod ostatnim rzędem kreski sięgają końca kontenera o ustalonej wysokości.
            if r + 1 == flow.rows.len() && flow.strip.height.is_some() && row.limit.is_finite() { row.limit } else { row.h }
        };
        let outside = |r: usize| flow.ports.iter().position(|p| p.row == r).and_then(|p| flow.outside(p)).map(|o| o.1.port);
        // Rzędy rozdzielone elementem na całą szerokość nie mają między sobą odstępu, a te z różnych kolumn wyżej go straciły.
        let top = |r: usize| flow.ports.iter().find(|p| p.row == r).map_or(0.0, |p| p.y - flow.corner.1 - corner.1);
        let gapped = |r: usize| flow.strip.wrap && if outside(r) == outside(r - 1) { (top(r) - top(r - 1) - height(r - 1) - flow.strip.row_gap).abs() < EPS } else { flow.rows[r - 1].h >= flow.rows[r - 1].limit - EPS };
        let count = (1..flow.rows.len()).filter(|&r| gapped(r)).count();
        let cols = flow.ports.iter().map(|p| p.col + 1).fold(flow.strip.cols, usize::max);
        let step = flow.strip.width + flow.strip.gap;
        let mut rules = Vec::new();
        let (mut first, mut passed) = (0, 0);
        while first < flow.rows.len() {
            let end = (first + 1..flow.rows.len()).find(|&r| outside(r) != outside(first)).unwrap_or(flow.rows.len());
            // Czy pole zawiera treść. Pierwsza kolumna rzędu liczy się zawsze.
            let filled = |r: usize, col: usize| col == 0 || flow.ports.iter().any(|p| p.row == r && p.col == col && !p.idle && (!p.spare || p.end > 0.0));
            let Some(port) = flow.ports.iter().find(|p| p.row == first) else { break };
            let across = |col: usize| ((col + 1) as f32 * step - flow.strip.gap, (col + 1) as f32 * step);
            let mut list = Vec::new();
            for col in 0..cols - 1 {
                let segment = |r: usize| Segment { beside: [filled(r, col), filled(r, col + 1)], ..Segment::plain(top(r), top(r) + height(r)) };
                list.push(Gap { row: false, nth: (col, cols - 1), across: across(col), segments: (first..end).map(segment).collect(), lanes: (0, 0) });
            }
            for r in first + 1..end {
                if gapped(r) {
                    let segment = |col: usize| Segment { beside: [filled(r - 1, col), filled(r, col)], ..Segment::plain(col as f32 * step, across(col).0) };
                    list.push(Gap { row: true, nth: (passed, count), across: (top(r - 1) + height(r - 1), top(r)), segments: (0..flow.strip.cols).map(segment).collect(), lanes: (0, 0) });
                    passed += 1;
                }
            }
            passed += usize::from(end < flow.rows.len() && gapped(end));
            // Od miejsca pierwszej kolumny, które w piśmie od prawej jest po prawej.
            let left = if s.rtl { port.x + flow.strip.width - full } else { port.x } - flow.corner.0;
            let normal = [(Cut::Intersection, Beside::Between), (Cut::None, Beside::All)];
            rules.extend(self.gap_rules(id, &Gaps { list, normal, corner: (left, corner.1), mirrored: s.rtl.then_some(full) }));
            first = end;
        }
        self.set_rules(id, rules);
    }
}

impl Flow {
    fn new(id: Id, strip: Strip, corner: (f32, f32), outer: Option<Outer>) -> Flow {
        Flow {
            id,
            strip,
            outer,
            start: At::default(),
            corner,
            ports: Vec::new(),
            rows: Vec::new(),
            decided: Vec::new(),
            trial: Trial::Measure,
            done: false,
            short: f32::INFINITY,
            carry: f32::INFINITY,
            last: true,
            violated: false,
            starved: false,
            tallest: 0.0,
            margin: 0.0,
            spanned: 0.0,
            grid: At::default(),
        }
    }

    /// Rzędy o stałej wysokości stoją co tyle samo. Zwraca miejsce, od którego można zacząć w `at`, i ile zostało tam do końca rzędu.
    fn cell(&self, at: At) -> (At, f32) {
        let Some(size) = self.strip.unit().filter(|_| self.strip.wrap) else { return (at, f32::INFINITY) };
        let step = (size + self.strip.row_gap).max(1.0);
        let begun = (at.y - self.grid.y + EPS).max(0.0) % step - EPS;
        if begun >= size - EPS && size > EPS { (At { y: at.y + step - begun, ..at }, size) } else { (at, size - begun) }
    }

    /// Wysokość ostatniego rzędu.
    fn tail(&self) -> f32 {
        let Some(last) = self.rows.last() else { return 0.0 };
        let mut ends = self.ports.iter().filter(|p| p.row + 1 == self.rows.len()).map(|p| p.end);
        let count = ends.clone().count();
        if self.strip.wrap && self.strip.unit().is_some() {
            return if ends.all(|e| e <= 0.0) { 0.0 } else { last.limit };
        }
        // Bez ustalonej wysokości ostatni rząd kończy się razem z treścią, chyba że zapełniła całą kolumnę.
        if self.strip.fill && self.strip.height.is_none() && count < 2 { ends.fold(0.0, f32::max).min(last.h) } else { last.h }
    }

    /// Miejsce w ciągu wyżej, od którego zaczyna się rząd danej kolumny.
    pub(crate) fn outside(&self, port: usize) -> Option<(usize, At)> {
        self.outer.as_ref().map(|o| (o.cx.flow, self.rows[self.ports[port].row].at))
    }

    /// Czy kolumnę skrócił brak miejsca w kontenerze wyżej, który w następnej kolumnie będzie miał go więcej.
    fn cramped(&self, port: usize) -> Option<(&Cx, At)> {
        let row = &self.rows[self.ports[port].row];
        self.outer.as_ref().filter(|_| row.wraps && row.h >= row.limit - EPS).map(|o| (&o.cx, row.at))
    }

    /// Najmniejsza wysokość rzędu, od której warto zacząć: treść między wymuszonymi podziałami rozdzielona po równo.
    fn guess(&self, row: usize) -> f32 {
        let runs: Vec<f32> = self.ports.iter().filter(|p| p.row == row).map(|p| p.end).collect();
        let mut parts = vec![1.0f32; runs.len()];
        for _ in runs.len()..self.strip.cols {
            let tallest = (0..runs.len()).max_by(|&a, &b| (runs[a] / parts[a]).total_cmp(&(runs[b] / parts[b])));
            tallest.into_iter().for_each(|i| parts[i] += 1.0);
        }
        runs.iter().zip(&parts).map(|(r, p)| r / p).fold(self.tallest, f32::max)
    }
}
