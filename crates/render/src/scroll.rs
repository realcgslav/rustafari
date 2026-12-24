//! Przewijanie wewnątrz strony. Zmienia tylko przesunięcia, więc nie rusza ani układu, ani listy poleceń.

use crate::{
    list::{Draw, List},
    shape::{Rect, Shape},
};
use rf_layout::Id;

/// Obszar przycinania i wspólnego przesunięcia. Zerowy to cała strona.
#[derive(Debug)]
pub struct Clip {
    pub shape: Shape,
    pub parent: u32,
    pub motion: Motion,
    /// Przesunięcie treści razem z przesunięciami wszystkich obszarów powyżej.
    pub total: (f32, f32),
}

impl Default for Clip {
    fn default() -> Self {
        Clip { shape: Rect::ALL.into(), parent: 0, motion: Motion::None, total: (0.0, 0.0) }
    }
}

#[derive(Debug)]
pub enum Motion {
    None,
    Scroll(Scroll),
    Sticky(Box<Sticky>),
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
}

impl Sticky {
    fn shift(&self, port: &Rect) -> (f32, f32) {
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
        let (r, a, i) = (&self.rect, &self.area, &self.inset);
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
        self.clips.push(Clip { shape, parent, motion, total: (0.0, 0.0) });
        self.clips.len() as u32 - 1
    }

    /// Najbliższy przewijany obszar nad `clip`. Zero to okno.
    pub fn scroller(&self, mut clip: u32) -> u32 {
        while clip != 0 && !matches!(self.clips[clip as usize].motion, Motion::Scroll(_)) {
            clip = self.clips[clip as usize].parent;
        }
        clip
    }

    /// Powiększa przewijaną treść tak, by objęła prostokąt.
    pub(crate) fn extend(&mut self, mut clip: u32, r: Rect) {
        let far = |(x, y): (f32, f32), back: (bool, bool)| (if back.0 { x.min(r.x0) } else { x.max(r.x1) }, if back.1 { y.min(r.y0) } else { y.max(r.y1) });
        while clip != 0 {
            let c = &mut self.clips[clip as usize];
            match &mut c.motion {
                Motion::Sticky(_) => clip = c.parent,
                Motion::Scroll(s) => return s.content = far(s.content, s.back),
                Motion::None => return,
            }
        }
        (self.width, self.height) = (self.width.max(r.x1), self.height.max(r.y1));
        self.start = far(self.start, (true, true));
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

    /// Wylicza przesunięcia wszystkich obszarów dla widocznego fragmentu strony.
    pub fn settle(&mut self, view: &Rect) {
        self.renew();
        for i in 1..self.clips.len() {
            // Obszar nadrzędny ma zawsze niższy numer, więc jest już policzony.
            let base = self.clips[self.clips[i].parent as usize].total;
            let c = &self.clips[i];
            let own = match &c.motion {
                Motion::None => (0.0, 0.0),
                Motion::Scroll(s) => (-s.offset.0, -s.offset.1),
                Motion::Sticky(s) => {
                    let port = match &self.clips[s.port as usize] {
                        Clip { shape, motion: Motion::Scroll(p), .. } => shape.rect.grow([-p.offset.1, p.offset.0, p.offset.1, -p.offset.0]),
                        _ => *view,
                    };
                    s.shift(&port)
                }
            };
            self.clips[i].total = (base.0 + own.0, base.1 + own.1);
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
                    *shape = Shape { rect, radii: [(2.5, 2.5); 4] };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn przyklejanie() {
        let s = Sticky { rect: Rect::new(0.0, 100.0, 50.0, 20.0), area: Rect::new(0.0, 80.0, 50.0, 300.0), inset: [Some(10.0), None, None, None], port: 0 };
        let at = |y: f32| s.shift(&Rect::new(0.0, y, 800.0, 600.0)).1;
        assert_eq!((at(0.0), at(90.0), at(150.0)), (0.0, 0.0, 60.0));
        // Element nie wychodzi poza dolną krawędź rodzica (80 + 300 - 20).
        assert_eq!(at(1000.0), 260.0);
        let s = Sticky { inset: [None, None, Some(0.0), None], ..s };
        // Okno kończy się nad elementem, więc element podjeżdża, ale nie wyżej niż początek rodzica.
        assert_eq!((s.shift(&Rect::new(0.0, 0.0, 800.0, 110.0)).1, s.shift(&Rect::new(0.0, 0.0, 800.0, 50.0)).1), (-10.0, -20.0));
    }

    #[test]
    fn suwak_wstecz() {
        // Treść w `vertical-rl` rośnie w lewo, więc na początku suwak stoi przy prawym końcu toru.
        let (start, end) = (thumb(0.0, 100.0, (-300.0, 0.0)), thumb(-300.0, 100.0, (-300.0, 0.0)));
        assert_eq!((start.0 + start.1, end.0), (98.0, 2.0));
        assert_eq!(thumb(0.0, 100.0, (0.0, 300.0)).0, 2.0);
    }
}
