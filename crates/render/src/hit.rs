//! Co leży pod punktem. Korzysta z tej samej kolejności co malowanie, więc wygrywa to, co widać na wierzchu.

use crate::{
    list::{Draw, List, part_of},
    shape::Rect,
    space::Plane,
};
use rf_layout::{Frag, Id, Tree};
use std::collections::{HashMap, HashSet};

/// Pudełko lub wiersze, które mogą złapać wskaźnik, w kolejności malowania.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Target {
    Box { id: u32, clip: u32 },
    Lines { id: u32, clip: u32 },
    /// Przezroczysta lub przekształcona grupa do elementu `end`, opisana poleceniem `item`.
    Layer { end: u32, item: u32 },
}

/// A box in the list: the area it scrolls with, and the layers around it from the innermost.
#[derive(Clone, Debug, Default)]
pub struct Place {
    clip: u32,
    layers: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// Trafione pudełko. Dla tekstu jest to pudełko tekstu.
    pub id: Id,
    /// Kontener wierszy, gdy trafiliśmy w tekst lub tło elementu śródliniowego.
    pub lines: Option<Id>,
    /// Punkt we współrzędnych układu trafionego pudełka.
    pub at: (f32, f32),
    /// Obszar przewijania, w którym leży pudełko.
    pub clip: u32,
}

impl List {
    /// `at` to punkt okna, a `scroll` przewinięcie strony. Wcześniej trzeba wywołać `settle`.
    pub fn hit(&self, tree: &Tree, at: (f32, f32), scroll: (f32, f32)) -> Option<Hit> {
        self.hit_in(tree, 0..self.targets.len(), (at.0 + scroll.0, at.1 + scroll.1), at)
    }

    fn hit_in(&self, tree: &Tree, range: std::ops::Range<usize>, p: (f32, f32), screen: (f32, f32)) -> Option<Hit> {
        let mut best = None;
        let mut i = range.start;
        while i < range.end {
            let target = self.targets[i];
            i += 1;
            let local = |clip: u32| {
                let t = self.clips[clip as usize].total;
                (p.0 - t.0, p.1 - t.1)
            };
            match target {
                Target::Box { id, clip } => {
                    let (b, at) = (&tree.boxes[id as usize], local(clip));
                    let inside = || match tree.pieces.get(&(id as Id)) {
                        Some(pieces) => pieces.iter().any(|p| part_of(b, p).holds(at)),
                        None => Rect::new(b.x, b.y, b.w, b.h).holds(at),
                    };
                    if b.seen() && b.style.pointer_events && inside() && self.uncovered(clip, p) {
                        best = Some(Hit { id: id as Id, lines: None, at, clip });
                    }
                }
                Target::Lines { id, clip } => {
                    let at = local(clip);
                    let across = tree.turn(id as Id).inverse().point(at);
                    let lines = tree.boxes[id as usize].lines.iter().filter(|l| across.1 >= l.y && across.1 < l.y + l.h);
                    let found = lines.flat_map(|l| l.frags.iter().map(move |f| (l, f))).filter_map(|(l, f)| match f {
                        Frag::Text { owner, x, w, .. } => Rect::new(*x, l.y, *w, l.h).holds(across).then_some(*owner),
                        Frag::Box { owner, x, y, w, h, .. } => Rect::new(*x, *y, *w, *h).holds(across).then_some(*owner),
                        Frag::Atomic(_) => None,
                    });
                    // Kawałki w przyklejonym elemencie śródliniowym mają osobne wpisy, przesunięte razem z nim.
                    let own = self.stuck.values().any(|c| *c == clip);
                    let found = found.filter(|o| self.stuck.get(o).map_or(!own, |c| *c == clip));
                    let shown = |o: &Id| tree.boxes[*o].seen() && tree.boxes[*o].style.pointer_events;
                    if let Some(owner) = found.filter(shown).last()
                        && self.uncovered(clip, p)
                    {
                        best = Some(Hit { id: owner, lines: Some(id as Id), at, clip });
                    }
                }
                Target::Layer { end, item } => {
                    let item = &self.items[item as usize];
                    if let Draw::Layer { matrix, fixed, .. } = &item.draw
                        && self.uncovered(item.clip, p)
                    {
                        let t = self.clips[item.clip as usize].total;
                        let base = if *fixed { (screen.0 - t.0, screen.1 - t.1) } else { local(item.clip) };
                        let inside = if *matrix == Plane::IDENTITY { Some(base) } else { matrix.invert().and_then(|m| m.apply(base)) };
                        best = inside.and_then(|q| self.hit_in(tree, i..end as usize, q, screen)).or(best);
                    }
                    i = end as usize;
                }
            }
        }
        best
    }

    /// Where the boxes `ids` are in the list. Those that aren't painted have no place.
    pub fn places(&self, ids: &HashSet<Id>) -> HashMap<Id, Place> {
        let (mut found, mut around) = (HashMap::new(), Vec::<(usize, u32)>::new());
        for (i, t) in self.targets.iter().enumerate() {
            while around.last().is_some_and(|l| l.0 <= i) {
                around.pop();
            }
            match *t {
                Target::Layer { end, item } => around.push((end as usize, item)),
                Target::Box { id, clip } if ids.contains(&(id as Id)) => {
                    found.insert(id as Id, Place { clip, layers: around.iter().rev().map(|l| l.1).collect() });
                    if found.len() == ids.len() {
                        break;
                    }
                }
                _ => {}
            }
        }
        found
    }

    /// The rectangle of a box as the window shows it when the page is scrolled by `scroll`, with everything that has moved it.
    pub fn in_window(&self, place: &Place, r: Rect, scroll: (f32, f32)) -> Rect {
        let by = |r: Rect, t: (f32, f32)| Rect { x0: r.x0 + t.0, y0: r.y0 + t.1, x1: r.x1 + t.0, y1: r.y1 + t.1 };
        let mut r = by(r, self.clips[place.clip as usize].total);
        for &item in &place.layers {
            let item = &self.items[item as usize];
            let Draw::Layer { matrix, fixed, .. } = &item.draw else { continue };
            r = by(matrix.bounds(&r), self.clips[item.clip as usize].total);
            if *fixed {
                return r;
            }
        }
        by(r, (-scroll.0, -scroll.1))
    }

    /// Obszar przewijania, w którym leży pudełko.
    pub fn clip_of(&self, id: Id) -> u32 {
        self.targets.iter().find_map(|t| if let Target::Box { id: i, clip } = t { (*i as Id == id).then_some(*clip) } else { None }).unwrap_or(0)
    }

    /// How far the layers around a box have moved it, and whether one of them stands still in the window.
    /// `clip_of` tells only what happens inside the innermost layer.
    pub fn carried(&self, id: Id) -> ((f32, f32), bool) {
        let mut by = (0.0, 0.0);
        for item in self.places(&HashSet::from([id])).remove(&id).into_iter().flat_map(|p| p.layers) {
            let item = &self.items[item as usize];
            let t = self.clips[item.clip as usize].total;
            by = (by.0 + t.0, by.1 + t.1);
            if matches!(item.draw, Draw::Layer { fixed: true, .. }) {
                return (by, true);
            }
        }
        (by, false)
    }

    /// In which directions a fixed box goes with the page all the same, because it follows an anchor there.
    pub fn follows_page(&self, id: Id) -> (bool, bool) {
        let clips = |c: u32| std::iter::successors(Some(c), |&c| (c != 0).then(|| self.clips[c as usize].parent));
        let layers = self.places(&HashSet::from([id])).remove(&id).into_iter().flat_map(|p| p.layers);
        layers.flat_map(|item| clips(self.items[item as usize].clip)).fold((false, false), |on, c| match &self.clips[c as usize].motion {
            crate::Motion::Follow(f) if f.page > 0.0 => (on.0 || f.follow.x, on.1 || f.follow.y),
            _ => on,
        })
    }

    /// Obszar przewijania, w którym leżą wiersze kontenera.
    pub fn clip_of_lines(&self, id: Id) -> u32 {
        self.targets.iter().find_map(|t| if let Target::Lines { id: i, clip } = t { (*i as Id == id).then_some(*clip) } else { None }).unwrap_or(0)
    }

    /// Czy punktu nie odcina żaden obszar przycinania.
    fn uncovered(&self, mut clip: u32, p: (f32, f32)) -> bool {
        while clip != 0 {
            let c = &self.clips[clip as usize];
            let t = self.clips[c.parent as usize].total;
            if !c.shape.rect.holds((p.0 - t.0, p.1 - t.1)) {
                return false;
            }
            clip = c.parent;
        }
        true
    }
}
