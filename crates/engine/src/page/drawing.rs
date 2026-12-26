//! Parts of an `<svg>`: their places in the window and what lies under the pointer. They have no boxes, so the drawing is asked.

use super::{Asks, Page};
use rf_css::Style;
use rf_dom::{NodeId, Ns};
use rf_layout::Kind;
use rf_render::{Matrix, Rect, Scene, mul};
use rf_svg::{Builder, Letter, Place, Spots};
use std::rc::Rc;

/// What may be under the pointer in the drawing it was last over. Goes out of use with the scene.
pub(super) struct Pointed {
    svg: NodeId,
    scene: Rc<Scene>,
    spots: Rc<Spots>,
}

impl Page {
    /// The `<svg>` with a box that the element is a part of. For anything else, and for that `<svg>` itself, there is none.
    pub(crate) fn drawing_of(&self, n: NodeId) -> Option<NodeId> {
        let svg = |n: NodeId| self.doc.ns(n) == Some(Ns::Svg);
        let up = |n: NodeId| self.doc.parent(n).filter(|&p| svg(p));
        up(n).filter(|_| svg(n)).and_then(|p| std::iter::successors(Some(p), |&n| up(n)).last())
    }

    /// Asks the drawing in `svg`, which has to have a box.
    fn ask_drawing<T>(&mut self, svg: NodeId, f: impl FnOnce(&mut Builder, &Rc<Style>, (f32, f32)) -> T) -> Option<T> {
        let id = self.box_id(svg)?;
        let b = &self.view.as_ref()?.0.boxes[id];
        if b.kind != Kind::Replaced {
            return None;
        }
        let (style, size) = (b.style.clone(), (b.w - b.border.h() - b.padding.h(), b.h - b.border.v() - b.padding.v()));
        let fonts = self.fonts.clone()?;
        let mut cascade = self.cascade.take()?;
        let known = cascade.known.take();
        // Everything it needs was asked for when the scene was made.
        let asks = Asks::default();
        let image = |src: &str| self.image(src, &fonts, true, &asks);
        let sprites = |src: &str| self.sprite(src, &asks);
        let mut builder = Builder::new(&self.doc, &mut cascade, &self.state, &fonts, &image);
        builder.sprites = &sprites;
        let answer = f(&mut builder, &style, size);
        cascade.known = known;
        self.cascade = Some(cascade);
        Some(answer)
    }

    /// The place of a part of a drawing or of the drawing itself, and the way from the units of the part to the window.
    pub(crate) fn place_in_drawing(&mut self, n: NodeId) -> Option<(Place, Matrix)> {
        let svg = self.drawing_of(n).unwrap_or(n);
        let place = self.ask_drawing(svg, |b, style, size| b.place(svg, style, size, n))??;
        let id = self.box_id(svg)?;
        let b = &self.view.as_ref()?.0.boxes[id];
        let corner = (b.x + b.border.left + b.padding.left, b.y + b.border.top + b.padding.top);
        let out = self.outward(svg, id, None)?;
        Some((place, mul(&mul(&out, &[1.0, 0.0, 0.0, 1.0, corner.0, corner.1]), &place.matrix)))
    }

    pub(crate) fn letters(&mut self, n: NodeId) -> Vec<Letter> {
        let Some(svg) = self.drawing_of(n) else { return vec![] };
        self.ask_drawing(svg, |b, style, size| b.letters(svg, style, size, n)).unwrap_or_default()
    }

    pub(crate) fn touches(&mut self, n: NodeId, at: (f32, f32), stroke: bool) -> bool {
        let Some(svg) = self.drawing_of(n) else { return false };
        self.ask_drawing(svg, |b, style, size| b.touches(svg, style, size, n, at, stroke)).unwrap_or(false)
    }

    /// The parts of a drawing under a point given as in the layout, from the top. With `one` only the first.
    pub(crate) fn drawn_at(&mut self, svg: NodeId, at: (f32, f32), one: bool) -> Vec<NodeId> {
        let Some(scene) = self.drawings.get(&svg).map(|d| d.0.clone()).filter(|s| !s.nodes.is_empty()) else { return vec![] };
        let Some(id) = self.box_id(svg) else { return vec![] };
        let b = &self.view.as_ref().expect("a box").0.boxes[id];
        let p = (at.0 - b.x - b.border.left - b.padding.left, at.1 - b.y - b.border.top - b.padding.top);
        let kept = self.pointed.as_ref().filter(|k| k.svg == svg && Rc::ptr_eq(&k.scene, &scene)).map(|k| k.spots.clone());
        let spots = match kept {
            Some(s) => s,
            None => {
                let Some(s) = self.ask_drawing(svg, |b, style, size| Rc::new(b.spots(svg, style, size))) else { return vec![] };
                self.pointed = Some(Pointed { svg, scene, spots: s.clone() });
                s
            }
        };
        self.ask_drawing(svg, |b, style, size| b.under(svg, style, size, &spots, p, one)).unwrap_or_default()
    }

    /// The box of a rectangle after a transform.
    pub(crate) fn turned(r: &Rect, m: &Matrix) -> [f32; 4] {
        let p = [(r.x0, r.y0), (r.x1, r.y0), (r.x0, r.y1), (r.x1, r.y1)].map(|p| rf_render::apply(m, p));
        let min = p.iter().fold((f32::MAX, f32::MAX), |a, p| (a.0.min(p.0), a.1.min(p.1)));
        let max = p.iter().fold((f32::MIN, f32::MIN), |a, p| (a.0.max(p.0), a.1.max(p.1)));
        [min.0, min.1, max.0 - min.0, max.1 - min.1]
    }
}
