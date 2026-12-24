//! Tekst wokół kształtu: `shape-outside` i `shape-margin`.

use crate::{
    block::Layout,
    tree::{Edges, Id},
    turn::{Space, Turn},
};
use rf_css::{Style, style::Float};
use rf_dom::NodeId;

/// Pudełko elementu pływającego na ekranie: rozmiar razem z marginesami i krawędzie.
pub struct Outlined {
    pub size: (f32, f32),
    pub margin: Edges,
    pub border: Edges,
    pub padding: Edges,
    /// Czy wiersze obok biegną na ekranie w pionie.
    pub vertical: bool,
}

/// Odcinki konturu `shape-outside`, liczone od rogu pudełka z marginesami, albo `None`, gdy kształtu nie ma.
pub type OutlineOf<'a> = &'a dyn Fn(Option<NodeId>, &Style, &Outlined) -> Option<Vec<[f32; 4]>>;

/// Kontur we współrzędnych kontekstu blokowego, powiększony o `margin`.
#[derive(Debug)]
pub(crate) struct Contour {
    edges: Vec<[f32; 4]>,
    margin: f32,
}

impl Contour {
    /// Jak daleko w bok sięga kształt na wysokości `y..y + h`: prawy brzeg dla elementu z lewej, a lewy dla elementu z prawej.
    pub fn reach(&self, y: f32, h: f32, side: Float) -> Option<f32> {
        let sign = if side == Float::Left { 1.0 } else { -1.0 };
        let (top, bottom, m) = (y, y + h.max(0.01), self.margin);
        // Kontur powiększony o margines to odcinki odsunięte w obie strony i koła wokół ich końców.
        let along = |[x0, y0, x1, y1]: [f32; 4]| {
            let (low, high) = (y0.min(y1).max(top), y0.max(y1).min(bottom));
            let flat = y0 == y1 && y0 > top && y0 < bottom;
            if low >= high && !flat {
                return None;
            }
            let at = |y: f32| x0 + (x1 - x0) * (y - y0) / (y1 - y0);
            Some(if flat { x0.max(x1) } else { at(low).max(at(high)) })
        };
        let round = |x: f32, y: f32| {
            let d = (top - y).max(y - bottom).max(0.0);
            (d < m).then(|| x + (m * m - d * d).sqrt())
        };
        let one = |&[x0, y0, x1, y1]: &[f32; 4]| {
            let (x0, x1) = (x0 * sign, x1 * sign);
            if m <= 0.0 {
                return along([x0, y0, x1, y1]);
            }
            let k = m / (x1 - x0).hypot(y1 - y0).max(1e-6);
            let (dx, dy) = ((y1 - y0) * k, (x0 - x1) * k);
            let moved = |s: f32| along([x0 + dx * s, y0 + dy * s, x1 + dx * s, y1 + dy * s]);
            [moved(1.0), moved(-1.0), round(x0, y0), round(x1, y1)].into_iter().flatten().reduce(f32::max)
        };
        self.edges.iter().filter_map(one).reduce(f32::max).map(|x| x * sign)
    }
}

impl Layout<'_> {
    /// Kontur elementu pływającego, którego pudełko z marginesami ma róg w `at`. Kontener ma szerokość `width`.
    pub(crate) fn contour(&self, id: Id, at: (f32, f32), width: f32) -> Option<Contour> {
        let b = &self.tree.boxes[id];
        b.style.rare.shape_outside.as_ref()?;
        // Kształt zna tylko osie ekranu, więc pudełko idzie na ekran, a kontur z powrotem do obszaru pisma.
        let turn = Turn::of(b.style.writing_mode);
        let (_, _, w, h) = turn.rect((0.0, 0.0, b.w + b.margin.h(), b.h + b.margin.v()));
        let real = Outlined { size: (w, h), margin: turn.edges(b.margin), border: turn.edges(b.border), padding: turn.edges(b.padding), vertical: turn.swap };
        let back = Space::filling(turn, (0.0, 0.0, w, h)).inverse();
        let edges = (self.outline)(b.node, &b.style, &real)?.into_iter().map(|[x0, y0, x1, y1]| {
            let (p, q) = (back.point((x0, y0)), back.point((x1, y1)));
            [p.0 + at.0, p.1 + at.1, q.0 + at.0, q.1 + at.1]
        });
        Some(Contour { edges: edges.collect(), margin: b.style.rare.shape_margin.resolve(width) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kontur_z_marginesem() {
        // Trójkąt o wierzchołkach (0, 0), (100, 50), (0, 100).
        let edges = vec![[0.0, 0.0, 100.0, 50.0], [100.0, 50.0, 0.0, 100.0], [0.0, 100.0, 0.0, 0.0]];
        let at = |margin: f32, y: f32, h: f32, side| Contour { edges: edges.clone(), margin }.reach(y, h, side);
        assert_eq!(at(0.0, 0.0, 10.0, Float::Left), Some(20.0));
        assert_eq!(at(0.0, 40.0, 20.0, Float::Left), Some(100.0));
        assert_eq!(at(0.0, 40.0, 20.0, Float::Right), Some(0.0));
        assert_eq!(at(0.0, 100.0, 10.0, Float::Left), None, "sam styk to jeszcze nie przeszkoda");
        assert_eq!(at(10.0, 40.0, 20.0, Float::Left), Some(110.0));
        assert_eq!(at(10.0, 45.0, 20.0, Float::Right), Some(-10.0));
        // Tuż pod kształtem jest już tylko łuk koła o promieniu marginesu.
        assert!((at(10.0, 109.0, 10.0, Float::Left).unwrap() - 19f32.sqrt()).abs() < 1e-3);
        assert_eq!(at(10.0, 110.0, 10.0, Float::Left), None);
    }
}
