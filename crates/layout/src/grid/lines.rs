//! Linie jednej osi siatki: nazwy, obszary, powtórzenia i miejsce wskazane przez element.

use rf_css::style::{GridLine, Part, Track, Tracks};
use std::{ops::Range, rc::Rc};

type Name = Rc<str>;

/// Dalej niż tyle linii od początku siatka nie sięga.
const FAR: i32 = 1000;

/// Jawna siatka w jednej osi.
#[derive(Clone, Default, Debug)]
pub struct Lines {
    /// Liczba ścieżek, także tych, które wynikają tylko z `grid-template-areas`.
    pub count: usize,
    pub tracks: Vec<Track>,
    /// Ścieżki z automatycznego powtórzenia. Prawda oznacza `auto-fit`.
    pub repeated: (Range<usize>, bool),
    pub names: Vec<(Name, usize)>,
    areas: Vec<(Name, usize, usize)>,
    /// Podsiatka nie ma ścieżek poza jawnymi.
    pub closed: bool,
}

/// Położenie w jednej osi: ustalony początek i rozpiętość albo sama rozpiętość.
pub type Place = (Option<i32>, usize);

fn is_names(p: &&Part) -> bool {
    matches!(p, Part::Names(_))
}

/// Ile linii nazywa podsiatka w swojej osi. Tyle bez jednej zajmuje ścieżek, gdy nic innego tego nie mówi.
pub fn named_span(t: &Tracks) -> usize {
    let auto = t.parts.iter().map(|p| if let Part::Auto(_, inner) = p { inner.iter().filter(is_names).count() } else { 0 }).sum::<usize>();
    (t.parts.iter().filter(is_names).count() + auto).saturating_sub(1).max(1)
}

impl Lines {
    /// Oś z jedną ścieżką na cały kontener.
    pub fn single() -> Lines {
        Lines { count: 1, closed: true, ..Lines::default() }
    }

    /// Zwykła siatka. `repeat` podaje liczbę automatycznych powtórzeń.
    pub fn new(spec: &Tracks, areas: Vec<(Name, usize, usize)>, across: usize, repeat: impl FnOnce(&[Part], &[Part]) -> usize) -> Lines {
        fn walk(parts: &[Part], out: &mut Lines, repeat: &mut dyn FnMut(&[Part]) -> usize) {
            for p in parts {
                match p {
                    Part::Names(n) => out.names.extend(n.iter().map(|n| (n.clone(), out.tracks.len()))),
                    Part::Track(t) => out.tracks.push(t.clone()),
                    Part::Auto(fit, inner) => {
                        let from = out.tracks.len();
                        (0..repeat(inner)).for_each(|_| walk(inner, out, &mut |_| 0));
                        out.repeated = (from..out.tracks.len(), *fit);
                    }
                }
            }
        }
        let mut out = Lines { areas, ..Lines::default() };
        let mut repeat = Some(repeat);
        if !spec.subgrid {
            walk(&spec.parts, &mut out, &mut |inner| repeat.take().map_or(0, |f| f(&spec.parts, inner)));
        }
        out.count = out.tracks.len().max(across);
        out
    }

    /// Podsiatka o `count` ścieżkach. `parent` to linie rodzica i numer tej, od której się zaczyna.
    /// Bez rodzica zna tylko własne nazwy. `back` mówi, że biegnie w przeciwną stronę niż rodzic.
    pub fn sub(spec: &Tracks, areas: Vec<(Name, usize, usize)>, count: usize, parent: Option<(&Lines, i32)>, back: bool) -> Lines {
        let fixed = spec.parts.iter().filter(is_names).count();
        let mut names = Vec::new();
        let mut line = 0;
        let mut add = |p: &Part| {
            if let Part::Names(n) = p {
                names.extend(n.iter().map(|n| (n.clone(), line)));
                line += 1;
            }
        };
        for p in &spec.parts {
            match p {
                Part::Auto(_, inner) => (0..(count + 1).saturating_sub(fixed) / inner.len().max(1)).for_each(|_| inner.iter().for_each(&mut add)),
                p => add(p),
            }
        }
        let mut areas = areas;
        if let Some((lines, from)) = parent {
            let turned = |i: usize| if back { count - i } else { i };
            let own = |i: usize| usize::try_from(i as i32 - from).ok().filter(|i| *i <= count).map(turned);
            names.extend(lines.names.iter().filter_map(|(n, i)| Some((n.clone(), own(*i)?))));
            let edge = |i: usize| turned((i as i32 - from).clamp(0, count as i32) as usize);
            let inside = lines.areas.iter().map(|(n, a, b)| (n.clone(), edge(*a).min(edge(*b)), edge(*a).max(edge(*b))));
            areas.extend(inside.filter(|a| a.1 < a.2));
        }
        names.retain(|n| n.1 <= count);
        areas.retain(|a| a.1 < count);
        areas.iter_mut().for_each(|a| a.2 = a.2.min(count));
        Lines { count, names, areas, closed: true, ..Lines::default() }
    }

    /// Obszary z `grid-template-areas` widziane w jednej osi.
    pub fn areas(rows: &[Vec<Box<str>>], column: bool) -> (Vec<(Name, usize, usize)>, usize) {
        let mut out: Vec<(Name, usize, usize)> = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            for (c, name) in row.iter().enumerate().filter(|c| **c.1 != *".") {
                let at = if column { c } else { r };
                match out.iter_mut().find(|a| *a.0 == **name) {
                    Some(a) => (a.1, a.2) = (a.1.min(at), a.2.max(at + 1)),
                    None => out.push((Rc::from(&**name), at, at + 1)),
                }
            }
        }
        (out, if column { rows.first().map_or(0, Vec::len) } else { rows.len() })
    }

    /// Wszystkie linie o tej nazwie, także te, które nazywa obszar.
    fn named(&self, name: &str) -> Vec<usize> {
        let edge = |suffix: &str| name.strip_suffix(suffix);
        let start = edge("-start").into_iter().flat_map(|n| self.areas.iter().filter(move |a| *a.0 == *n).map(|a| a.1));
        let end = edge("-end").into_iter().flat_map(|n| self.areas.iter().filter(move |a| *a.0 == *n).map(|a| a.2));
        let mut out: Vec<usize> = self.names.iter().filter(|n| *n.0 == *name).map(|n| n.1).chain(start).chain(end).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Linia o podanym numerze wśród linii o tej nazwie. Poza jawną siatką nazwę mają umownie wszystkie.
    fn nth(&self, name: &str, n: i32) -> i32 {
        let all = self.named(name);
        let (len, k) = (all.len() as i32, n.abs());
        let known = |i: i32| all[i as usize] as i32;
        match (n > 0, k <= len) {
            (true, true) => known(k - 1),
            (true, false) => self.count as i32 + k - len,
            (false, true) => known(len - k),
            (false, false) => len - k,
        }
    }

    /// Linia oddalona o `n` linii o podanej nazwie od `from`, w przód albo w tył.
    fn step(&self, from: i32, n: u32, name: Option<&str>, forward: bool) -> i32 {
        let n = n.min(FAR as u32) as i32;
        let Some(name) = name else { return if forward { from + n } else { from - n } };
        let all = self.named(name);
        let mut ahead: Vec<i32> = all.iter().map(|&i| i as i32).filter(|&i| if forward { i > from } else { i < from }).collect();
        if !forward {
            ahead.reverse();
        }
        let rest = n - ahead.len() as i32;
        match ahead.get(n as usize - 1) {
            Some(&i) => i,
            None if forward => from.max(self.count as i32) + rest,
            None => from.min(0) - rest,
        }
    }

    fn line(&self, l: &GridLine, end: bool) -> Option<i32> {
        let line = match l {
            GridLine::Auto | GridLine::Span(..) => return None,
            GridLine::Line(n) => if *n > 0 { n - 1 } else { self.count as i32 + 1 + n },
            GridLine::Named(name, Some(n)) => self.nth(name, *n),
            GridLine::Named(name, None) => {
                let edge = self.named(&format!("{name}-{}", if end { "end" } else { "start" }));
                edge.first().map_or_else(|| self.nth(name, 1), |&i| i as i32)
            }
        };
        Some(line.clamp(-FAR, FAR))
    }

    /// Obszar wskazany przez obie krawędzie, bez poprawek dla podsiatki. `None` to krawędź automatyczna.
    pub fn sides(&self, a: &GridLine, b: &GridLine) -> (Option<i32>, Option<i32>) {
        match (self.line(a, false), self.line(b, true), a, b) {
            (Some(a), Some(b), ..) if a > b => (Some(b), Some(a)),
            (Some(a), Some(b), ..) if a == b => (Some(a), None),
            (Some(a), None, _, GridLine::Span(n, name)) => (Some(a), Some(self.step(a, *n, name.as_deref(), true))),
            (None, Some(b), GridLine::Span(n, name), _) => (Some(self.step(b, *n, name.as_deref(), false)), Some(b)),
            (a, b, ..) => (a, b),
        }
    }

    /// Miejsce elementu. `span` to rozpiętość elementu, który sam jej nie podaje.
    pub fn place(&self, a: &GridLine, b: &GridLine, span: usize) -> Place {
        let own = |l: &GridLine| if let GridLine::Span(n, None) = l { Some((*n).min(FAR as u32) as usize) } else { None };
        let named = |l: &GridLine| matches!(l, GridLine::Span(_, Some(_))).then_some(1);
        let place = match self.sides(a, b) {
            (Some(a), Some(b)) => (Some(a), (b - a) as usize),
            (Some(a), None) => (Some(a), if *b == GridLine::Auto { span } else { 1 }),
            (None, Some(b)) => (Some(b - span as i32), span),
            (None, None) => (None, own(a).or(named(a)).or(own(b)).or(named(b)).unwrap_or(span)),
        };
        if self.closed { self.clamp(place) } else { place }
    }

    /// Przycina miejsce do istniejących ścieżek. Element spoza nich trafia na skrajną.
    pub fn clamp(&self, (at, span): Place) -> Place {
        let count = self.count.max(1) as i32;
        match at {
            None => (None, span.min(count as usize)),
            Some(a) => {
                let from = a.clamp(0, count - 1);
                (Some(from), ((a + span as i32).clamp(from + 1, count) - from) as usize)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(spec: &str) -> Lines {
        let mut names = Vec::new();
        let count = spec.split('|').enumerate().map(|(i, n)| names.extend(n.split_whitespace().map(|n| (Name::from(n), i)))).count() - 1;
        Lines { count, names, areas: vec![("mid".into(), 1, 2)], ..Lines::default() }
    }

    #[test]
    fn nazwy_i_rozpietosci() {
        let l = lines("a|b|a|c a");
        let name = |n: &str, i| GridLine::Named(n.into(), i);
        let span = |n, name: &str| GridLine::Span(n, Some(name.into()));
        assert_eq!(l.sides(&name("a", Some(2)), &name("a", Some(-1))), (Some(2), Some(3)));
        // Obszar daje nazwy swoim krawędziom.
        assert_eq!(l.sides(&name("mid", None), &name("mid", None)), (Some(1), Some(2)));
        // Brakujące linie leżą za jawną siatką.
        assert_eq!(l.sides(&name("a", Some(5)), &GridLine::Auto), (Some(5), None));
        assert_eq!(l.sides(&name("a", None), &span(2, "a")), (Some(0), Some(3)));
        assert_eq!(l.sides(&name("a", None), &span(4, "a")), (Some(0), Some(5)));
        assert_eq!(l.sides(&span(2, "a"), &GridLine::Line(2)), (Some(-1), Some(1)));
        assert_eq!(l.place(&span(2, "a"), &GridLine::Auto, 1), (None, 1));
    }

    #[test]
    fn podsiatka_dziedziczy_nazwy() {
        let l = Lines::sub(&Tracks::default(), vec![], 2, Some((&lines("a|b|c|d"), 1)), false);
        assert_eq!((l.named("b"), l.named("d"), l.named("mid-end")), (vec![0], vec![2], vec![1]));
        assert_eq!(l.place(&GridLine::Line(2), &GridLine::Span(3, None), 1), (Some(1), 1));
        assert_eq!(l.place(&GridLine::Line(7), &GridLine::Auto, 1), (Some(1), 1));
    }
}
