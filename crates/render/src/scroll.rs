//! Przewijanie wewnątrz strony. Zmienia tylko przesunięcia, więc nie rusza ani układu, ani listy poleceń.

use crate::{
    list::{Draw, List, set},
    shape::{Rect, Shape},
};
use rf_layout::{Follow, Id, Tree};

/// Obszar przycinania i wspólnego przesunięcia. Zerowy to cała strona.
#[derive(Debug)]
pub struct Clip {
    pub shape: Shape,
    pub parent: u32,
    pub motion: Motion,
    /// Przesunięcie treści razem z przesunięciami wszystkich obszarów powyżej.
    pub total: (f32, f32),
    /// Pudełko podzielone między kolumny: przycinają jego części, a `shape` pokazuje je w całości.
    pub sliced: bool,
}

impl Default for Clip {
    fn default() -> Self {
        Clip { shape: Rect::ALL.into(), parent: 0, motion: Motion::None, total: (0.0, 0.0), sliced: false }
    }
}

#[derive(Debug)]
pub enum Motion {
    None,
    Scroll(Scroll),
    Sticky(Box<Sticky>),
    Follow(Box<Follower>),
}

/// Element, który trzyma się kotwicy leżącej w innym przewijanym obszarze.
#[derive(Debug)]
pub struct Follower {
    pub id: Id,
    pub follow: Follow,
    /// Obszary, które przesuwają kotwicę i sam element, od najbliższego. Każda warstwa po drodze dokłada swój.
    pub with: Vec<u32>,
    pub own: Vec<u32>,
    /// Czy przewijanie strony przesuwa kotwicę (1), sam element (-1), czy oba albo żadne.
    pub page: f32,
}

/// Pudełko z `overflow` innym niż `visible`.
#[derive(Debug)]
pub struct Scroll {
    pub id: Id,
    /// Czy użytkownik może przewijać w poziomie i w pionie.
    pub user: (bool, bool),
    pub offset: (f32, f32),
    /// Czy treść rośnie w lewo i w górę. Przesunięcia są wtedy ujemne.
    pub back: (bool, bool),
    /// Róg treści najdalszy od jej początku.
    pub content: (f32, f32),
    pub(crate) thumbs: [Option<usize>; 2],
}

/// Element, który przykleja się do krawędzi przewijanego obszaru `port`, ale nie wychodzi poza `area`.
#[derive(Debug)]
pub struct Sticky {
    pub rect: Rect,
    pub area: Rect,
    /// Odstępy od krawędzi: góra, prawo, dół, lewo.
    pub inset: [Option<f32>; 4],
    pub port: u32,
    /// Obszar, z którym przesuwa się `area`. Element może leżeć głębiej, w innym przyklejonym.
    pub base: u32,
    /// Przycinanie grup między elementem a obszarem `port`.
    pub via: Vec<u32>,
    /// Leży w elemencie stojącym w oknie, więc przewijanie strony go nie dotyczy.
    pub pinned: bool,
    /// Odległość `area` od krawędzi całej treści obszaru `port`, gdy to on jest rodzicem elementu.
    pub whole: Option<[f32; 4]>,
}

impl Sticky {
    /// The area the element stays in, with the rest of the content when that belongs to it too.
    fn room(&self, content: (f32, f32)) -> Rect {
        let a = self.area;
        let Some([t, r, b, l]) = self.whole else { return a };
        Rect { x0: a.x0.min(content.0 + l), y0: a.y0.min(content.1 + t), x1: a.x1.max(content.0 - r), y1: a.y1.max(content.1 - b) }
    }

    /// Where scrolling starts to carry it or stops, and how far it goes, across the page or down it.
    fn reach(&self, port: &Rect, content: (f32, f32), across: bool) -> impl Iterator<Item = (f32, f32)> + use<> {
        let (a, r, i) = (self.room(content), &self.rect, &self.inset);
        let side = |r: &Rect| if across { (r.x0, r.x1) } else { (r.y0, r.y1) };
        let (near, far, a, r, port) = (i[if across { 3 } else { 0 }], i[if across { 1 } else { 2 }], side(&a), side(r), side(port));
        let far = far.map(|i| (r.1 + i - port.1, a.0 - r.0)).filter(|m| m.1 < 0.0);
        far.into_iter().chain(near.map(|i| (r.0 - i - port.0, a.1 - r.1)).filter(|m| m.1 > 0.0))
    }

    /// `port` to widoczna część przewijanej treści, a `content` jej najdalszy róg.
    /// O `by` różni się przesunięcie `area` i miejsca, w którym leży element.
    fn shift(&self, port: &Rect, content: (f32, f32), by: (f32, f32)) -> (f32, f32) {
        let axis = |start: Option<f32>, end: Option<f32>, (a, b): (f32, f32), port: (f32, f32), area: (f32, f32)| {
            let mut d = 0.0f32;
            if let Some(e) = end {
                d = d.min(port.1 - e - b).max((area.0 - a).min(0.0));
            }
            if let Some(s) = start {
                d = d.max((port.0 + s - a).min((area.1 - b).max(0.0)));
            }
            d
        };
        let area = self.room(content).grow([-by.1, by.0, by.1, -by.0]);
        let (r, a, i) = (&self.rect, &area, &self.inset);
        (axis(i[3], i[1], (r.x0, r.x1), (port.x0, port.x1), (a.x0, a.x1)), axis(i[0], i[2], (r.y0, r.y1), (port.y0, port.y1), (a.y0, a.y1)))
    }
}

/// Położenie i długość suwaka w torze o długości `view`, gdy przesunięcie mieści się w `room`.
pub fn thumb(offset: f32, view: f32, room: (f32, f32)) -> (f32, f32) {
    let hidden = room.1 - room.0;
    let long = (view * view / (view + hidden)).max(24.0).min(view);
    ((offset - room.0) / hidden.max(1.0) * (view - long - 4.0) + 2.0, long)
}

/// Czy jest co przewijać. Ułamek piksela to błąd zaokrągleń, a nie treść.
pub fn wide(room: (f32, f32)) -> bool {
    room.1 - room.0 > 1.0
}

impl List {
    pub(crate) fn clip(&mut self, shape: Shape, parent: u32, motion: Motion) -> u32 {
        self.clips.push(Clip { shape, parent, motion, total: (0.0, 0.0), sliced: false });
        self.clips.len() as u32 - 1
    }

    /// Przesunięcie najbliższego przyklejonego elementu, w którym leży `clip`.
    pub fn glue(&self, mut clip: u32) -> (f32, f32) {
        while clip != 0 && !matches!(self.clips[clip as usize].motion, Motion::Sticky(_)) {
            clip = self.clips[clip as usize].parent;
        }
        let c = &self.clips[clip as usize];
        let from = self.clips[c.parent as usize].total;
        (c.total.0 - from.0, c.total.1 - from.1)
    }

    /// Najbliższy przewijany obszar nad `clip`. Zero to okno.
    pub fn scroller(&self, mut clip: u32) -> u32 {
        while clip != 0 && !matches!(self.clips[clip as usize].motion, Motion::Scroll(_)) {
            clip = self.clips[clip as usize].parent;
        }
        clip
    }

    /// The movements of the sticky boxes on the way from a box to its scroller, which is seen in `port`.
    pub fn sticks(&self, tree: &Tree, id: Id, port: &Rect, across: bool) -> Vec<(f32, f32)> {
        let mut out = Vec::new();
        for start in std::iter::once(self.clip_of(tree, id)).chain(self.groups(tree, id).map(|g| self.plan.clip_of[g])) {
            let mut at = start as usize;
            while at != 0 {
                match &self.clips[at].motion {
                    Motion::Scroll(_) => return out,
                    Motion::Sticky(s) => {
                        let content = if let Motion::Scroll(p) = &self.clips[s.port as usize].motion { p.content } else { (0.0, 0.0) };
                        out.extend(s.reach(port, content, across));
                    }
                    _ => {}
                }
                at = self.clips[at].parent as usize;
            }
        }
        out
    }

    /// The nearest area that scrolls around a box, also when it lies in groups of its own. Zero is the window.
    pub fn scroller_of(&self, tree: &Tree, id: Id) -> u32 {
        let own = self.scroller(self.clip_of(tree, id));
        if own != 0 {
            return own;
        }
        for g in self.groups(tree, id) {
            let at = self.scroller(self.plan.clip_of[g]);
            if at != 0 || self.still(tree, g) {
                return at;
            }
        }
        0
    }

    /// Powiększa przewijaną treść tak, by objęła prostokąt.
    /// Oddaje część, która sięga poza wszystkie obszary, aż do zera, a jeśli nic nie zostało, to obszar, w którym się zatrzymała.
    pub(crate) fn extend(&mut self, mut clip: u32, mut r: Rect) -> Result<Rect, Option<(u32, Rect)>> {
        let far = |r: &Rect, (x, y): (f32, f32), back: (bool, bool)| (if back.0 { x.min(r.x0) } else { x.max(r.x1) }, if back.1 { y.min(r.y0) } else { y.max(r.y1) });
        while clip != 0 {
            let c = &mut self.clips[clip as usize];
            match &mut c.motion {
                Motion::Sticky(_) | Motion::Follow(_) => clip = c.parent,
                Motion::Scroll(s) => {
                    s.content = far(&r, s.content, s.back);
                    return Err(Some((clip, r)));
                }
                Motion::None => {
                    // Za przycięciem nic już nie zajmuje miejsca, ale samo może sięgać poza pudełko (`overflow-clip-margin`).
                    r = r.and(&c.shape.rect);
                    if r.is_empty() || c.sliced {
                        return Err(None);
                    }
                    clip = c.parent;
                }
            }
        }
        Ok(r)
    }

    /// Powiększa treść całej strony.
    pub(crate) fn widen(&mut self, r: &Rect) {
        (self.width, self.height) = (self.width.max(r.x1), self.height.max(r.y1));
        self.start = (self.start.0.min(r.x0), self.start.1.min(r.y0));
    }

    /// Najmniejsze i największe przesunięcie obszaru w poziomie i w pionie.
    pub fn room(&self, clip: usize) -> [(f32, f32); 2] {
        let c = &self.clips[clip];
        let Motion::Scroll(s) = &c.motion else { return [(0.0, 0.0); 2] };
        let axis = |back: bool, far: f32, (a, b): (f32, f32)| if back { ((far - a).min(0.0), 0.0) } else { (0.0, (far - b).max(0.0)) };
        let r = &c.shape.rect;
        [axis(s.back.0, s.content.0, (r.x0, r.x1)), axis(s.back.1, s.content.1, (r.y0, r.y1))]
    }

    /// Ustawia przewinięcie obszaru w dozwolonych granicach. Zwraca, czy coś się ruszyło.
    pub fn scroll(&mut self, clip: usize, to: (f32, f32)) -> bool {
        let room = self.room(clip);
        let Motion::Scroll(s) = &mut self.clips[clip].motion else { return false };
        let to = (to.0.clamp(room[0].0, room[0].1), to.1.clamp(room[1].0, room[1].1));
        std::mem::replace(&mut s.offset, to) != to
    }

    /// Computes where all areas are for the visible part of the page. Only when something moved is the list a new one for `damage`.
    /// Returns whether an element with fallback places moved away from the place it was laid out in.
    pub fn settle(&mut self, view: &Rect) -> bool {
        // An anchor may come later in the list than the element that follows it, and a chain of anchors takes a few passes.
        let chain = self.clips.iter().filter(|c| matches!(c.motion, Motion::Follow(_))).count().min(4);
        let mut moved = false;
        for _ in 0..=chain {
            moved |= self.settle_once(view);
        }
        if moved {
            self.renew();
        }
        self.clips.iter().any(|c| {
            let base = self.clips[c.parent as usize].total;
            matches!(&c.motion, Motion::Follow(f) if f.follow.picky && ((c.total.0 - base.0).abs() > 0.5 || (c.total.1 - base.1).abs() > 0.5))
        })
    }

    /// Przesunięcie elementu za kotwicą i czy kotwicę w ogóle widać.
    fn follow(&self, f: &Follower, view: &Rect) -> ((f32, f32), bool) {
        let sum = |l: &[u32]| l.iter().map(|&c| self.clips[c as usize].total).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        let (a, b) = (sum(&f.with), sum(&f.own));
        let from = f.follow.from;
        let by = (a.0 - b.0 - f.page * view.x0 - from.0, a.1 - b.1 - f.page * view.y0 - from.1);
        let chain = |c: u32| std::iter::successors(Some(c), |&c| (c != 0).then(|| self.clips[c as usize].parent));
        let own: Vec<u32> = f.own.iter().flat_map(|&c| chain(c)).collect();
        let seen = !f.follow.visible || f.with.iter().flat_map(|&c| chain(c)).filter(|c| !own.contains(c)).all(|c| {
            let clip = &self.clips[c as usize];
            let base = self.clips[clip.parent as usize].total;
            let (x, y, w, h) = f.follow.rect;
            let (x, y) = (x - from.0, y - from.1);
            // Kotwica w tym samym układzie, w którym zapisano obszar.
            let (dx, dy) = (self.clips[f.with[0] as usize].total.0 - base.0, self.clips[f.with[0] as usize].total.1 - base.1);
            let (r, p) = (Rect::new(x + dx, y + dy, w, h), &clip.shape.rect);
            r.x0 < p.x1 && r.x1 > p.x0 && r.y0 < p.y1 && r.y1 > p.y0
        });
        ((if f.follow.x { by.0 } else { 0.0 }, if f.follow.y { by.1 } else { 0.0 }), seen)
    }

    /// Returns whether anything moved.
    fn settle_once(&mut self, view: &Rect) -> bool {
        let mut moved = false;
        for i in 1..self.clips.len() {
            // Obszar nadrzędny ma zawsze niższy numer, więc jest już policzony.
            let base = self.clips[self.clips[i].parent as usize].total;
            if let Motion::Follow(f) = &self.clips[i].motion {
                let (by, seen) = self.follow(f, view);
                moved |= set(&mut self.clips[i].total, (base.0 + by.0, base.1 + by.1));
                moved |= set(&mut self.clips[i].shape, if seen { Rect::ALL } else { Rect::NONE }.into());
                continue;
            }
            let c = &self.clips[i];
            let above = self.clips[c.parent as usize].total;
            let own = match &c.motion {
                Motion::None | Motion::Follow(_) => (0.0, 0.0),
                Motion::Scroll(s) => (-s.offset.0, -s.offset.1),
                Motion::Sticky(s) => {
                    let (port, content) = match &self.clips[s.port as usize] {
                        Clip { shape, motion: Motion::Scroll(p), .. } => (shape.rect.grow([-p.offset.1, p.offset.0, p.offset.1, -p.offset.0]), p.content),
                        _ if s.pinned => (Rect::new(0.0, 0.0, view.w(), view.h()), (0.0, 0.0)),
                        _ => (*view, (0.0, 0.0)),
                    };
                    // Element w innym przyklejonym elemencie jedzie razem z nim.
                    let port_at = self.clips[s.port as usize].total;
                    let (dx, dy) = s.via.iter().map(|&c| self.clips[c as usize].total).fold((above.0 - port_at.0, above.1 - port_at.1), |a, t| (a.0 + t.0, a.1 + t.1));
                    let from = self.clips[s.base as usize].total;
                    let (ax, ay) = (from.0 - above.0, from.1 - above.1);
                    s.shift(&port.grow([dy, -dx, -dy, dx]), content, (ax, ay))
                }
            };
            moved |= set(&mut self.clips[i].total, (base.0 + own.0, base.1 + own.1));
            let room = self.room(i);
            let c = &self.clips[i];
            let Motion::Scroll(s) = &c.motion else { continue };
            let r = c.shape.rect;
            let bars = [
                s.thumbs[0].map(|t| (t, thumb(s.offset.0, r.w(), room[0]))).map(|(t, (a, l))| (t, Rect::new(r.x0 + a, r.y1 - 8.0, l, 5.0))),
                s.thumbs[1].map(|t| (t, thumb(s.offset.1, r.h(), room[1]))).map(|(t, (a, l))| (t, Rect::new(r.x1 - 8.0, r.y0 + a, 5.0, l))),
            ];
            for (at, rect) in bars.into_iter().flatten() {
                if let Draw::Fill(shape, _) = &mut self.items[at].draw {
                    moved |= set(shape, Shape { rect, radii: [(2.5, 2.5); 4] });
                }
            }
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn przyklejanie() {
        let s = Sticky { rect: Rect::new(0.0, 100.0, 50.0, 20.0), area: Rect::new(0.0, 80.0, 50.0, 300.0), inset: [Some(10.0), None, None, None], port: 0, base: 0, via: vec![], pinned: false, whole: None };
        let at = |y: f32| s.shift(&Rect::new(0.0, y, 800.0, 600.0), (0.0, 0.0), (0.0, 0.0)).1;
        assert_eq!((at(0.0), at(90.0), at(150.0)), (0.0, 0.0, 60.0));
        // Element nie wychodzi poza dolną krawędź rodzica (80 + 300 - 20).
        assert_eq!(at(1000.0), 260.0);
        let s = Sticky { inset: [None, None, Some(0.0), None], ..s };
        // Okno kończy się nad elementem, więc element podjeżdża, ale nie wyżej niż początek rodzica.
        assert_eq!((s.shift(&Rect::new(0.0, 0.0, 800.0, 110.0), (0.0, 0.0), (0.0, 0.0)).1, s.shift(&Rect::new(0.0, 0.0, 800.0, 50.0), (0.0, 0.0), (0.0, 0.0)).1), (-10.0, -20.0));
    }

    #[test]
    fn suwak_wstecz() {
        // Treść w `vertical-rl` rośnie w lewo, więc na początku suwak stoi przy prawym końcu toru.
        let (start, end) = (thumb(0.0, 100.0, (-300.0, 0.0)), thumb(-300.0, 100.0, (-300.0, 0.0)));
        assert_eq!((start.0 + start.1, end.0), (98.0, 2.0));
        assert_eq!(thumb(0.0, 100.0, (0.0, 300.0)).0, 2.0);
    }
}
