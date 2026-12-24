//! Linie w odstępach (CSS Gaps 1): wspólne dla kolumn, siatki, `grid-lanes` i flexa.
//!
//! Każdy układ podaje tylko swoje odstępy pocięte skrzyżowaniami na odcinki. Tu powstają z nich linie.
//! Położenie liczymy od początku pisma, a pismo od prawej odbija gotowy wynik.

use crate::{
    block::Layout,
    fragment::{At, EPS},
    tree::{Id, Rule},
};
use rf_css::{
    gaps::{Beside, Cut},
    style::BorderStyle,
};


/// Kawałek odstępu między dwoma skrzyżowaniami.
#[derive(Clone, Debug)]
pub(crate) struct Segment {
    pub from: f32,
    pub to: f32,
    /// Czy przez odstęp przechodzi tu jakiś element.
    pub covered: bool,
    /// Czy po obu stronach coś leży.
    pub beside: [bool; 2],
    /// Czy przy skrzyżowaniu za tym kawałkiem elementy po obu stronach ciągną się dalej.
    pub flanked: bool,
}

impl Segment {
    pub fn plain(from: f32, to: f32) -> Segment {
        Segment { from, to, covered: false, beside: [true; 2], flanked: false }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Gap {
    /// Między wierszami, a więc z poziomą linią.
    pub row: bool,
    /// Który to odstęp i z ilu: według tego dostaje wartości z list.
    pub nth: (usize, usize),
    /// Początek i koniec w poprzek linii.
    pub across: (f32, f32),
    pub segments: Vec<Segment>,
    /// Ciągi, między którymi leży, gdy kolumny flexa dzielą się niezależnie. Odstęp wewnątrz ciągu ma dwa razy ten sam.
    pub lanes: (usize, usize),
}

/// Odstępy kontenera razem z tym, co potrzebne, żeby zrobić z nich linie.
#[derive(Clone)]
pub(crate) struct Gaps {
    pub list: Vec<Gap>,
    /// Co przy liniach między kolumnami i między wierszami znaczą `rule-break` i `rule-visibility-items` równe `normal`.
    pub normal: [(Cut, Beside); 2],
    /// Początek treści względem rogu pudełka.
    pub corner: (f32, f32),
    /// Szerokość treści w piśmie od prawej.
    pub mirrored: Option<f32>,
}

/// Rząd elementów przed podziałem na kolumny i miejsca, w których zaczyna się i kończy po nim. `y` liczy się od góry pudełka.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark {
    pub y: f32,
    pub h: f32,
    pub at: At,
    pub end: At,
}

/// Skrzyżowanie na końcu linii.
struct Joint {
    size: f32,
    /// Szerokość linii, która je przecina, o ile coś je w ogóle rysuje.
    crossing: Option<f32>,
}

fn touch(a: (f32, f32), b: (f32, f32)) -> bool {
    a.0 <= b.1 + EPS && b.0 <= a.1 + EPS
}

impl Gap {
    /// Odstęp przecięty innymi w podanych miejscach. Miejsca mogą na siebie zachodzić.
    pub fn crossed(row: bool, nth: (usize, usize), across: (f32, f32), length: f32, mut cuts: Vec<(f32, f32)>) -> Gap {
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut segments = vec![Segment::plain(0.0, length)];
        for (from, to) in cuts {
            let inner = segments.len() > 1;
            let last = segments.last_mut().unwrap();
            if inner && from <= last.from {
                last.from = last.from.max(to);
            } else {
                last.to = from;
                segments.push(Segment::plain(to, length));
            }
        }
        Gap { row, nth, across, segments, lanes: (0, 0) }
    }

    fn whole(&self) -> (f32, f32) {
        self.segments.first().map_or((0.0, 0.0), |s| (s.from, self.segments[self.segments.len() - 1].to))
    }
}

impl Layout<'_> {
    /// Zamienia odstępy kontenera na linie.
    pub(crate) fn draw_gaps(&mut self, id: Id, gaps: Gaps) {
        let rules = self.gap_rules(id, &gaps);
        self.set_rules(id, rules);
        if self.flows.inside {
            self.flows.gaps.insert(id, gaps);
        }
    }

    pub(crate) fn set_rules(&mut self, id: Id, rules: Vec<Rule>) {
        if rules.is_empty() {
            self.tree.rules.remove(&id);
        } else {
            self.tree.rules.insert(id, rules);
        }
    }

    /// Linie kontenera, którego rzędy trafiły do różnych kolumn. `x` to jego lewa krawędź w kolumnie, `corner` róg pierwszej części,
    /// a `ends` początek i koniec jego treści.
    pub(crate) fn cut_gaps(&self, id: Id, gaps: &Gaps, marks: &[Vec<Mark>], x: f32, corner: (f32, f32), ends: (At, At)) -> Vec<Rule> {
        // Miejsce, w którym zaczyna się to, co w pasku zaczynało się w `y`.
        let top = gaps.corner.1;
        // Miejsce za rzędem `m`, a bez niego od początku treści. Puste ścieżki siatki nie mają swojego rzędu.
        let after = |m: Option<&Mark>, y: f32| m.map_or_else(|| self.follow(ends.0, y - top), |m| self.follow(m.end, y - m.y - m.h));
        let start = |lane: usize, y: f32| {
            let i = marks[lane].partition_point(|m| y >= m.y + m.h - EPS);
            let own = marks[lane].get(i).map(|m| (m.at.y + y - m.y, m)).filter(|o| o.0 >= 0.0);
            match own {
                Some((_, m)) if y >= m.y => self.follow(m.at, y - m.y),
                Some((y, m)) => At { y, ..m.at },
                None => self.top_after(after(i.checked_sub(1).map(|i| &marks[lane][i]), y)),
            }
        };
        let end = |lane: usize, y: f32| match marks[lane].iter().rev().find(|m| y > m.y + EPS) {
            Some(m) if y < m.y + m.h - EPS => self.follow(m.at, y - m.y),
            m => after(m, y),
        };
        let mut out = Vec::new();
        for port in ends.0.port..=ends.1.port {
            // Część odcinka, która trafiła do tej kolumny.
            let part = |from: At, to: At| {
                let from = if from.port < port { 0.0 } else { from.y };
                let to = if to.port > port { self.follow(At { port, y: 0.0 }, f32::INFINITY).y } else { to.y };
                (from, to)
            };
            let here = |from: At, to: At| from.port <= port && to.port >= port;
            let mut list: Vec<Gap> = Vec::new();
            for g in &gaps.list {
                let lane = g.lanes.0;
                if g.row {
                    let (from, to) = (end(lane, g.across.0 + top), start(lane, g.across.1 + top));
                    if from.port == port && to.port == port {
                        list.push(Gap { across: (from.y, to.y), ..g.clone() });
                    }
                } else if g.lanes.0 != g.lanes.1 {
                    if !here(ends.0, ends.1) {
                        continue;
                    }
                    let (from, to) = part(ends.0, ends.1);
                    let near = list.iter().filter(|o| o.row && (o.lanes.0 == g.lanes.0 || o.lanes.0 == g.lanes.1)).map(|o| (o.across.0 - from, o.across.1 - from)).collect();
                    let mut cut = Gap { lanes: g.lanes, ..Gap::crossed(false, g.nth, g.across, to - from, near) };
                    cut.segments.iter_mut().for_each(|s| (s.from, s.to) = (s.from + from, s.to + from));
                    list.push(cut);
                } else {
                    let place = |(k, s): (usize, &Segment)| {
                        let (a, b) = (start(lane, s.from + top), end(lane, s.to + top));
                        // Odstęp urwany za ostatnim rzędem kolumny ciągnie się do jej końca.
                        let next = g.segments.get(k + 1).map(|n| start(lane, n.from + top)).filter(|n| n.port > b.port);
                        let (from, to) = part(a, next.unwrap_or(b));
                        (here(a, b) && to > from).then(|| Segment { from, to, ..s.clone() })
                    };
                    let segments: Vec<Segment> = g.segments.iter().enumerate().filter_map(place).collect();
                    if !segments.is_empty() {
                        list.push(Gap { segments, ..g.clone() });
                    }
                }
            }
            let origin = self.point(self.flows.cx.flow, At { port, y: 0.0 });
            let corner = (origin.0 + x - corner.0 + gaps.corner.0, origin.1 - corner.1);
            out.extend(self.gap_rules(id, &Gaps { list, normal: gaps.normal, corner, mirrored: gaps.mirrored }));
        }
        out
    }

    pub(crate) fn gap_rules(&self, id: Id, gaps: &Gaps) -> Vec<Rule> {
        let Gaps { list: gaps, normal, corner, mirrored } = gaps;
        let s = self.tree.boxes[id].style.clone();
        let lines = [s.rare.rule_lines(false), s.rare.rule_lines(true)];
        let looks: Vec<_> = gaps.iter().map(|g| lines[g.row as usize].nth(g.nth.0, g.nth.1)).collect();
        let cuts = [0, 1].map(|a| if lines[a].cut == Cut::Normal { normal[a].0 } else { lines[a].cut });
        let painted: Vec<Vec<bool>> = gaps
            .iter()
            .zip(&looks)
            .map(|(g, look)| {
                let (cut, beside) = (cuts[g.row as usize], if lines[g.row as usize].beside == Beside::Normal { normal[g.row as usize].1 } else { lines[g.row as usize].beside });
                let shown = look.0 > 0.0 && !matches!(look.1, BorderStyle::None | BorderStyle::Hidden);
                let near = |s: &Segment| match beside {
                    Beside::Normal | Beside::All => true,
                    Beside::Around => s.beside[0] || s.beside[1],
                    Beside::Between => s.beside[0] && s.beside[1],
                };
                g.segments.iter().map(|s| shown && near(s) && (cut == Cut::None || !s.covered)).collect()
            })
            .collect();
        // Skrzyżowanie za końcem kawałka `k` albo przed jego początkiem.
        let joint = |i: usize, k: usize, end: bool| {
            let g = &gaps[i];
            let crossings = || gaps.iter().enumerate().filter(|(_, o)| o.row != g.row && touch(o.whole(), g.across));
            let next = if end { k + 1 } else { k.wrapping_sub(1) };
            let place = match g.segments.get(next) {
                Some(n) => if end { (g.segments[k].to, n.from) } else { (n.to, g.segments[k].from) },
                None if end => {
                    let at = g.segments[k].to;
                    (at, crossings().filter(|(_, o)| (o.across.0 - at).abs() < EPS).map(|(_, o)| o.across.1).fold(at, f32::max))
                }
                None => {
                    let at = g.segments[k].from;
                    (crossings().filter(|(_, o)| (o.across.1 - at).abs() < EPS).map(|(_, o)| o.across.0).fold(at, f32::min), at)
                }
            };
            // Przerwa bez odstępu w poprzek, np. na element na całą szerokość kolumn, nie jest skrzyżowaniem.
            let real = crossings().any(|(_, o)| touch(o.across, place)) && (place.1 > place.0 + EPS || g.segments.get(next).is_some());
            let size = if real { place.1 - place.0 } else { 0.0 };
            let drawn = |j: usize| gaps[j].segments.iter().zip(&painted[j]).any(|(s, p)| *p && touch((s.from, s.to), g.across));
            let over = crossings().filter(|(j, o)| touch(o.across, place) && drawn(*j)).map(|(j, _)| looks[j].0).reduce(f32::max);
            let ahead = (painted[i].get(next) == Some(&true)).then_some(0.0);
            Joint { size, crossing: over.or(ahead).filter(|_| real) }
        };
        let mut out = [Vec::new(), Vec::new()];
        for (i, g) in gaps.iter().enumerate() {
            let (cut, line, (w, style, color)) = (cuts[g.row as usize], &lines[g.row as usize], looks[i]);
            let color = color.resolve(s.color);
            let joined = |k: usize| painted[i][k] && painted[i][k + 1] && (cut != Cut::Intersection || g.segments[k].flanked);
            let mut k = 0;
            while k < g.segments.len() {
                let first = k;
                k += 1;
                if !painted[i][first] {
                    continue;
                }
                while k < g.segments.len() && joined(k - 1) {
                    k += 1;
                }
                let short = |k: usize, end: bool| {
                    let j = joint(i, k, end);
                    match (line.insets[j.crossing.is_some() as usize][end as usize], j.crossing) {
                        (Some(l), _) => l.resolve(j.size),
                        (None, Some(over)) => -(j.size + over) / 2.0,
                        (None, None) => 0.0,
                    }
                };
                let (from, to) = (g.segments[first].from + short(first, false), g.segments[k - 1].to - short(k - 1, true));
                if to <= from {
                    continue;
                }
                let at = (g.across.0 + g.across.1 - w) / 2.0;
                let (x, y, w, h) = if g.row { (from, at, to - from, w) } else { (at, from, w, to - from) };
                let x = mirrored.map_or(x, |m| m - x - w);
                out[(g.row != s.rare.rule_overlap) as usize].push(Rule { x: corner.0 + x, y: corner.1 + y, w, h, horizontal: g.row, style, color });
            }
        }
        out.concat()
    }
}
