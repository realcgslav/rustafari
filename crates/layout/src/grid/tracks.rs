//! Rozmiary ścieżek jednej osi siatki: algorytm z CSS Grid 2, § 12.3–12.8.

use rf_css::style::{Size, Track};
use std::ops::Range;

/// Miejsce, na które liczymy ścieżki.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Room {
    Px(f32),
    /// Najmniejszy rozmiar, w którym mieści się treść.
    Min,
    /// Rozmiar treści bez żadnego ściskania.
    Max,
}

/// Wkład elementu w ścieżki, na których leży, razem z marginesami.
#[derive(Clone, Debug)]
pub struct Contribution {
    pub span: Range<usize>,
    /// Najmniejszy rozmiar, jaki element może przyjąć.
    pub least: f32,
    pub min: f32,
    pub max: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Fun {
    Px(f32),
    Min,
    Max,
    Auto,
    Fr(f32),
    /// `fit-content()` jako górna granica.
    Fit(f32),
}

impl Fun {
    fn of(s: &Size, base: Option<f32>) -> Fun {
        match s {
            Size::Len(l) => l.resolve_opt(base).map_or(Fun::Auto, |v| Fun::Px(v.max(0.0))),
            Size::MinContent => Fun::Min,
            Size::MaxContent => Fun::Max,
            _ => Fun::Auto,
        }
    }

    /// Dolna i górna funkcja rozmiaru ścieżki.
    fn pair(t: &Track, base: Option<f32>) -> (Fun, Fun) {
        match t {
            Track::Size(s) => (Fun::of(s, base), Fun::of(s, base)),
            Track::Fr(f) => (Fun::Auto, Fun::Fr(*f)),
            Track::FitContent(l) => (Fun::Auto, l.resolve_opt(base).map_or(Fun::Auto, Fun::Fit)),
            Track::MinMax(a, b) => (Fun::of(a, base), Fun::pair(b, base).1),
        }
    }

    fn intrinsic(self) -> bool {
        !matches!(self, Fun::Px(_) | Fun::Fr(_))
    }
}

/// Rozmiar ścieżki, który nie zależy od treści: na tyle liczy ją `repeat(auto-fill)`.
pub fn fixed(t: &Track, base: Option<f32>) -> Option<f32> {
    match Fun::pair(t, base) {
        (Fun::Px(a), Fun::Px(b)) => Some(a.max(b)),
        (Fun::Px(v), _) | (_, Fun::Px(v)) => Some(v),
        _ => None,
    }
}

/// Rozmiar ścieżki, która nigdy się nie zmieni.
pub fn exact(t: &Track) -> Option<f32> {
    match Fun::pair(t, None) {
        (Fun::Px(a), Fun::Px(b)) if a >= b => Some(a),
        _ => None,
    }
}

/// Cechy ścieżek, od których zależy najmniejszy rozmiar elementu.
pub struct Spanned {
    /// Czy obowiązuje automatyczne minimum, czyli rozmiar treści.
    pub automatic: bool,
    /// Suma górnych granic, jeśli wszystkie są stałe.
    pub cap: Option<f32>,
}

impl Spanned {
    pub fn new(tracks: &[Track], base: Option<f32>, gap: f32) -> Spanned {
        let kinds: Vec<_> = tracks.iter().map(|t| Fun::pair(t, base)).collect();
        let flexible = kinds.iter().any(|k| matches!(k.1, Fun::Fr(_)));
        let cap = kinds.iter().map(|k| if let Fun::Px(v) = k.1 { Some(v) } else { None }).sum::<Option<f32>>();
        Spanned { automatic: kinds.iter().any(|k| k.0 == Fun::Auto) && !(kinds.len() > 1 && flexible), cap: cap.map(|c| c + gap * kinds.len().saturating_sub(1) as f32) }
    }
}

struct Sizing {
    kinds: Vec<(Fun, Fun)>,
    base: Vec<f32>,
    limit: Vec<f32>,
    /// Granice, które właśnie przestały być nieskończone, mogą rosnąć dalej.
    growable: Vec<bool>,
    gap: f32,
}

/// Dzieli miejsce między ścieżki według wag, nie przekraczając zapasu żadnej z nich.
fn spread(tracks: &[usize], space: &mut f32, inc: &mut [f32], weight: impl Fn(usize) -> f32, cap: impl Fn(usize) -> f32) {
    let mut open: Vec<usize> = tracks.iter().copied().filter(|&i| cap(i) - inc[i] > 0.001).collect();
    while *space > 0.001 && !open.is_empty() {
        let sum: f32 = open.iter().map(|&i| weight(i)).sum();
        let unit = open.iter().filter(|&&i| weight(i) > 0.0).map(|&i| (cap(i) - inc[i]) / weight(i)).fold(*space / sum, f32::min);
        if sum <= 0.0 || !unit.is_finite() {
            return;
        }
        for &i in &open {
            inc[i] += unit * weight(i);
        }
        *space -= unit * sum;
        open.retain(|&i| cap(i) - inc[i] > 0.001);
    }
}

impl Sizing {
    /// § 12.5.1: rozkłada brakujące miejsce na ścieżki. `limits` znaczy, że rosną górne granice, a nie rozmiary.
    fn grow(&mut self, limits: bool, items: &[(Range<usize>, f32)], affected: &dyn Fn(Fun, Fun) -> bool, beyond: &dyn Fn(Fun) -> bool, flexible: bool) {
        let n = self.base.len();
        let mut planned: Vec<Option<f32>> = vec![None; n];
        for (span, size) in items {
            let now = |i: usize| if limits && self.limit[i].is_finite() { self.limit[i] } else { self.base[i] };
            let hit: Vec<usize> = span.clone().filter(|&i| affected(self.kinds[i].0, self.kinds[i].1)).collect();
            if hit.is_empty() {
                continue;
            }
            let mut space = size - span.clone().map(now).sum::<f32>() - self.gap * (span.len() - 1) as f32;
            let mut inc = vec![0.0f32; n];
            let fit = |i: usize| if let Fun::Fit(v) = self.kinds[i].1 { v } else { f32::INFINITY };
            let cap = |i: usize| (if limits { if self.limit[i].is_finite() && !self.growable[i] { self.limit[i] } else { fit(i) } } else { self.limit[i].min(fit(i).max(self.base[i])) }) - now(i);
            if space > 0.0 && flexible {
                let factor = |i: usize| if let Fun::Fr(f) = self.kinds[i].1 { f } else { 0.0 };
                let sum: f32 = hit.iter().map(|&i| factor(i)).sum();
                let even = 1.0 / hit.len() as f32;
                for &i in &hit {
                    // Ułamki o sumie mniejszej niż 1 dzielą tylko tę część miejsca, resztę dzielimy po równo.
                    inc[i] = space * if sum >= 1.0 { factor(i) / sum } else { factor(i) + (1.0 - sum) * even };
                }
            } else if space > 0.0 {
                spread(&hit, &mut space, &mut inc, |_| 1.0, cap);
                if !limits {
                    let rest: Vec<usize> = span.clone().filter(|i| !hit.contains(i)).collect();
                    let mut other = vec![0.0f32; n];
                    spread(&rest, &mut space, &mut other, |_| 1.0, cap);
                    rest.iter().for_each(|&i| inc[i] = other[i]);
                }
                let mut open: Vec<usize> = hit.iter().copied().filter(|&i| beyond(self.kinds[i].1) && now(i) + inc[i] < fit(i)).collect();
                if open.is_empty() && !limits {
                    open.clone_from(&hit);
                }
                if space > 0.001 && !open.is_empty() {
                    let share = space / open.len() as f32;
                    open.iter().for_each(|&i| inc[i] += share);
                }
            }
            for i in span.clone().filter(|i| inc[*i] > 0.0 || hit.contains(i)) {
                planned[i] = Some(planned[i].unwrap_or(0.0).max(inc[i]));
            }
        }
        for (i, p) in planned.into_iter().enumerate() {
            let Some(p) = p else { continue };
            if !limits {
                self.base[i] += p;
            } else if self.limit[i].is_finite() {
                self.limit[i] += p;
            } else {
                (self.limit[i], self.growable[i]) = (self.base[i] + p, true);
            }
        }
    }

    /// Kroki 2–4 z § 12.5 dla elementów, które rozpatrujemy razem.
    fn accommodate(&mut self, items: &[&Contribution], room: Room, flexible: bool) {
        let limited: Vec<(f32, f32)> = items
            .iter()
            .map(|c| {
                let cap = c.span.clone().map(|i| if let Fun::Px(v) | Fun::Fit(v) = self.kinds[i].1 { Some(v) } else { None }).sum::<Option<f32>>();
                let cap = cap.map_or(f32::INFINITY, |v| v + self.gap * (c.span.len() - 1) as f32);
                (c.min.min(cap).max(c.least), c.max.min(cap).max(c.least))
            })
            .collect();
        let sizes = |f: &dyn Fn(usize) -> f32| items.iter().enumerate().map(|(i, c)| (c.span.clone(), f(i))).collect::<Vec<_>>();
        let of = move |max: Fun| !flexible || matches!(max, Fun::Fr(_));
        let any = Fun::intrinsic;
        let large = |f: Fun| matches!(f, Fun::Max | Fun::Auto | Fun::Fit(_));
        self.grow(false, &sizes(&|i| if let Room::Px(_) = room { items[i].least } else { limited[i].0 }), &|a, b| of(b) && a.intrinsic(), &any, flexible);
        self.grow(false, &sizes(&|i| items[i].min), &|a, b| of(b) && matches!(a, Fun::Min | Fun::Max), &any, flexible);
        if room == Room::Max {
            self.grow(false, &sizes(&|i| limited[i].1), &|a, b| of(b) && matches!(a, Fun::Auto | Fun::Max), &large, flexible);
        }
        self.grow(false, &sizes(&|i| items[i].max), &|a, b| of(b) && a == Fun::Max, &large, flexible);
        self.settle();
        if flexible {
            return;
        }
        self.grow(true, &sizes(&|i| items[i].min), &|_, b| b.intrinsic(), &any, false);
        self.grow(true, &sizes(&|i| items[i].max), &|_, b| large(b), &any, false);
        self.growable.fill(false);
        for (l, k) in self.limit.iter_mut().zip(&self.kinds) {
            if let Fun::Fit(v) = k.1 {
                *l = l.min(v);
            }
        }
        self.settle();
    }

    fn settle(&mut self) {
        self.limit.iter_mut().zip(&self.base).for_each(|(l, b)| *l = l.max(*b));
    }

    /// § 12.7.1: ile wynosi `fr`, żeby ścieżki wypełniły `space`.
    fn fraction(&self, span: Range<usize>, space: f32) -> f32 {
        let factor = |i: usize| if let Fun::Fr(f) = self.kinds[i].1 { Some(f) } else { None };
        let mut stiff: Vec<bool> = span.clone().map(|i| factor(i).is_none()).collect();
        let gaps = self.gap * span.len().saturating_sub(1) as f32;
        loop {
            let (mut used, mut sum) = (gaps, 0.0);
            for (i, stiff) in span.clone().zip(&stiff) {
                if *stiff { used += self.base[i] } else { sum += factor(i).unwrap() }
            }
            let fr = (space - used).max(0.0) / sum.max(1.0);
            // Ścieżka, której treść jest większa niż jej udział, przestaje być elastyczna.
            let mut again = false;
            for (i, stiff) in span.clone().zip(&mut stiff) {
                if !*stiff && self.base[i] > fr * factor(i).unwrap() + 0.001 {
                    (*stiff, again) = (true, true);
                }
            }
            if !again {
                return fr;
            }
        }
    }

    fn total(&self) -> f32 {
        total(&self.base, self.gap)
    }
}

pub fn total(sizes: &[f32], gap: f32) -> f32 {
    sizes.iter().sum::<f32>() + gap * sizes.len().saturating_sub(1) as f32
}

/// Rozmiary ścieżek. `base` to podstawa procentów, `range` granice kontenera o nieznanym rozmiarze,
/// a `stretch` mówi, czy ścieżki `auto` wypełniają resztę miejsca.
pub fn size_tracks(tracks: &[Track], gap: f32, room: Room, base: Option<f32>, range: (f32, f32), items: &[Contribution], stretch: bool) -> Vec<f32> {
    let kinds: Vec<_> = tracks.iter().map(|t| Fun::pair(t, base)).collect();
    let n = kinds.len();
    let start: Vec<f32> = kinds.iter().map(|k| if let Fun::Px(v) = k.0 { v } else { 0.0 }).collect();
    let limit = kinds.iter().map(|k| if let Fun::Px(v) = k.1 { v } else { f32::INFINITY }).collect();
    let mut s = Sizing { kinds, base: start, limit, growable: vec![false; n], gap };
    s.settle();
    let flexible = |c: &Contribution, s: &Sizing| c.span.clone().any(|i| matches!(s.kinds[i].1, Fun::Fr(_)));
    let (across, mut plain): (Vec<_>, Vec<_>) = items.iter().filter(|c| !c.span.is_empty()).partition(|c| flexible(c, &s));
    plain.sort_by_key(|c| c.span.len());
    for group in plain.chunk_by(|a, b| a.span.len() == b.span.len()) {
        s.accommodate(group, room, false);
    }
    if !across.is_empty() {
        s.accommodate(&across, room, true);
    }
    for i in 0..n {
        if s.limit[i].is_infinite() {
            s.limit[i] = s.base[i];
        }
    }

    // Rozciąganie do górnych granic.
    let all: Vec<usize> = (0..n).collect();
    match room {
        Room::Max => s.base.clone_from(&s.limit),
        Room::Min => {}
        Room::Px(v) => {
            let mut free = v - s.total();
            let mut inc = vec![0.0f32; n];
            spread(&all, &mut free, &mut inc, |_| 1.0, |i| s.limit[i] - s.base[i]);
            s.base.iter_mut().zip(inc).for_each(|(b, i)| *b += i);
        }
    }
    if s.kinds.iter().any(|k| matches!(k.1, Fun::Fr(_))) {
        let set = |s: &Sizing, fr: f32| s.base.iter().zip(&s.kinds).map(|(b, k)| if let Fun::Fr(f) = k.1 { b.max(fr * f) } else { *b }).collect::<Vec<f32>>();
        let fr = match room {
            Room::Min => 0.0,
            Room::Px(v) => s.fraction(0..n, v),
            Room::Max => {
                let own = s.base.iter().zip(&s.kinds).filter_map(|(b, k)| if let Fun::Fr(f) = k.1 { Some(b / f.max(1.0)) } else { None });
                let items = across.iter().map(|c| s.fraction(c.span.clone(), c.max));
                own.chain(items).fold(0.0, f32::max)
            }
        };
        let mut sizes = set(&s, fr);
        if !matches!(room, Room::Px(_)) {
            let t = total(&sizes, gap);
            let want = t.min(range.1).max(range.0);
            if want != t {
                sizes = set(&s, s.fraction(0..n, want));
            }
        }
        s.base = sizes;
    }
    if stretch {
        let free = if let Room::Px(v) = room { v } else { range.0 } - s.total();
        let auto: Vec<usize> = all.into_iter().filter(|&i| s.kinds[i].1 == Fun::Auto).collect();
        if free > 0.0 {
            auto.iter().for_each(|&i| s.base[i] += free / auto.len() as f32);
        }
    }
    s.base
}

#[cfg(test)]
mod tests {
    use super::*;
    use rf_css::Len;

    const AUTO: Track = Track::Size(Size::Auto);
    fn px(v: f32) -> Size {
        Size::Len(Len::px(v))
    }
    fn item(span: Range<usize>, min: f32, max: f32) -> Contribution {
        Contribution { span, least: min, min, max }
    }
    fn run(tracks: &[Track], room: Room, items: &[Contribution]) -> Vec<f32> {
        size_tracks(tracks, 0.0, room, None, (0.0, f32::INFINITY), items, false)
    }

    /// Przykład ze specyfikacji: druga ścieżka przejmuje całą nadwyżkę, bo pierwsza mieści już swój element.
    #[test]
    fn granice_rosna_tam_gdzie_brakuje() {
        assert_eq!(run(&[AUTO, AUTO], Room::Max, &[item(0..1, 10.0, 10.0), item(0..2, 30.0, 100.0)]), [10.0, 90.0]);
    }

    #[test]
    fn ulamki() {
        assert_eq!(run(&[Track::Fr(1.0), Track::Fr(3.0)], Room::Px(100.0), &[]), [25.0, 75.0]);
        assert_eq!(run(&[Track::Fr(0.5)], Room::Px(100.0), &[]), [50.0]);
        assert_eq!(run(&[Track::Fr(1.0), Track::Fr(1.0)], Room::Px(100.0), &[item(0..1, 80.0, 80.0)]), [80.0, 20.0]);
        assert_eq!(run(&[Track::Fr(1.0), Track::Fr(2.0)], Room::Max, &[item(0..1, 10.0, 30.0)]), [30.0, 60.0]);
    }

    #[test]
    fn granice_stale_i_dopasowane() {
        let fit = Track::FitContent(Len::px(50.0));
        assert_eq!(run(&[fit.clone()], Room::Px(500.0), &[item(0..1, 20.0, 200.0)]), [50.0]);
        assert_eq!(run(&[fit], Room::Px(500.0), &[item(0..1, 70.0, 200.0)]), [70.0]);
        let range = Track::MinMax(px(10.0), Box::new(Track::Size(px(40.0))));
        assert_eq!(run(&[range.clone(), range], Room::Px(60.0), &[]), [30.0, 30.0]);
    }
}
