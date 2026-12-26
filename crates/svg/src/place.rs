//! Where a part of a drawing lies and what lies under a point, for scripts and for the pointer.
//!
//! Parts of a drawing have no boxes. Nothing is written down while the scene is made; each answer is worked out from the element
//! and those around it, so a page that never asks pays nothing.

use crate::{Builder, Cx, DEPTH, Mode, Spots, covers, fit, paint, unzoomed, view_box, within};
use rf_css::{
    Style,
    style::{Display, Fill, Overflow, Pointing},
};
use rf_dom::{NodeId, Ns};
use rf_render::{IDENTITY, Matrix, Rect, invert, apply, mul};
use std::rc::Rc;

/// The place of an element of a drawing.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// Its box in its own units, without the stroke.
    pub area: Rect,
    /// From its own units to those of the nearest `<svg>` around it (`getCTM`).
    pub near: Matrix,
    /// From its own units to the corner of the content of the outer `<svg>`.
    pub matrix: Matrix,
    /// Whether it is drawn. What stands in `<defs>` has a box, but no place on the page.
    pub shown: bool,
}

/// One unit of UTF-16 in a text, in the units of the text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Letter {
    pub x: f32,
    /// The line it stands on.
    pub y: f32,
    pub width: f32,
    pub top: f32,
    pub height: f32,
    /// The second half of a letter of two units has the place of the first and takes no room.
    pub half: bool,
}

/// The way from the outer `<svg>` down to an element.
struct Reached {
    style: Rc<Style>,
    cx: Cx,
    near: Matrix,
    shown: bool,
    /// The `<text>` it is in or is itself.
    text: Option<(NodeId, Rc<Style>)>,
}

const SPANS: [&str; 3] = ["tspan", "a", "textPath"];

impl Builder<'_> {
    /// The style and the size of the outer `<svg>` in its own pixels, and what surrounds its content.
    fn root(&mut self, svg: NodeId, style: &Rc<Style>, size: (f32, f32)) -> (Rc<Style>, Cx) {
        let (style, size) = unzoomed(style, size);
        let view = view_box(self.doc, svg);
        let matrix = view.map_or(IDENTITY, |v| fit(self.doc, svg).matrix(&v, size.0, size.1));
        (style, within(view, size, matrix, Mode::Measure))
    }

    /// Goes from the outer `<svg>` to `n`. With a point it also asks whether some clip on the way hides it.
    fn reach(&mut self, svg: NodeId, style: &Rc<Style>, size: (f32, f32), n: NodeId, at: Option<(f32, f32)>) -> Option<Reached> {
        let doc = self.doc;
        let mut chain: Vec<NodeId> = std::iter::successors(Some(n), |&n| doc.parent(n)).take_while(|&n| n != svg).take(DEPTH + 1).collect();
        chain.reverse();
        if chain.len() > DEPTH || n != svg && doc.parent(*chain.first()?) != Some(svg) {
            return None;
        }
        let (style, cx) = self.root(svg, style, size);
        let mut r = Reached { style, cx, near: cx.matrix, shown: true, text: None };
        for c in chain {
            let tag = doc.tag(c).filter(|_| doc.ns(c) == Some(Ns::Svg))?;
            r.style = self.style(c, &r.style);
            let span = r.text.is_some() && SPANS.contains(&tag);
            r.shown &= r.style.display != Display::None && (span || r.text.is_none() && drawn(tag));
            if span {
                continue;
            }
            if let Some(own) = self.own_transform(c, tag, &r.style, &r.cx) {
                r.cx.matrix = mul(&r.cx.matrix, &own);
                r.near = mul(&r.near, &own);
            }
            if let Some(p) = at
                && r.style.rare.clip_path.is_some()
                && let Some(shapes) = self.cut(Some((c, tag)), &r.style.clone(), &[], &Cx { mode: Mode::Paint, ..r.cx })
            {
                r.shown &= covers(&shapes, p);
            }
            match tag {
                "text" => r.text = Some((c, r.style.clone())),
                "svg" => {
                    let (corner, size) = self.frame(c, &r.style, &r.cx);
                    let own = self.inner(c, corner, size, &Cx { matrix: IDENTITY, ..r.cx }).1.matrix;
                    r.near = if c == n { mul(&r.near, &own) } else { own };
                    let (place, inner) = self.inner(c, corner, size, &r.cx);
                    if let Some(p) = at.filter(|_| r.style.overflow_x != Overflow::Visible) {
                        r.shown &= invert(&place).is_some_and(|m| Rect::new(0.0, 0.0, size.0, size.1).holds(apply(&m, p)));
                    }
                    r.cx = inner;
                }
                "symbol" if c != n => r.near = IDENTITY,
                _ => {}
            }
        }
        r.shown &= r.cx.matrix.iter().all(|v| v.is_finite());
        Some(r)
    }

    /// The place of `n`, which is `svg` or something in it. `size` is that of the content of `svg`.
    pub fn place(&mut self, svg: NodeId, style: &Rc<Style>, size: (f32, f32), n: NodeId) -> Option<Place> {
        let k = style.rare.zoomed;
        self.scope = self.doc.scope(svg);
        let r = self.reach(svg, style, size, n, None)?;
        let area = if r.style.display == Display::None { None } else { self.area(n, &r) };
        Some(Place { area: area.unwrap_or_default(), near: r.near, matrix: mul(&[k, 0.0, 0.0, k, 0.0, 0.0], &r.cx.matrix), shown: r.shown })
    }

    fn area(&mut self, n: NodeId, r: &Reached) -> Option<Rect> {
        let tag = self.doc.tag(n)?;
        if let Some((text, style)) = r.text.as_ref().filter(|t| t.0 != n) {
            let pieces = self.pieces(*text, style, &r.cx);
            return pieces.iter().filter(|p| self.holds(n, p.owner)).map(|p| self.cell(p)).reduce(|a, b| a.or(&b));
        }
        let cx = Cx { matrix: IDENTITY, mode: Mode::Measure, ..r.cx };
        if !drawn(tag) || tag == "svg" {
            let mut nodes = vec![];
            self.children(n, &r.style, &cx, &mut nodes);
            return paint::bounds(&nodes, &IDENTITY);
        }
        // A shape without a width or a height isn't drawn, but it has a place.
        self.measure(n, tag, &r.style, &cx, false).or_else(|| {
            let get = |name, axis| self.geometry(n, name, &r.style, &cx, axis).unwrap_or(0.0);
            match tag {
                "rect" => Some(Rect::new(get("x", 0), get("y", 1), get("width", 0).max(0.0), get("height", 1).max(0.0))),
                "circle" | "ellipse" => {
                    let (rx, ry) = self.radii(n, tag, &r.style, &cx);
                    Some(Rect::new(get("cx", 0) - rx, get("cy", 1) - ry, 2.0 * rx, 2.0 * ry))
                }
                _ => None,
            }
        })
    }

    fn holds(&self, n: NodeId, mut inner: NodeId) -> bool {
        while inner != n {
            let Some(p) = self.doc.parent(inner) else { return false };
            inner = p;
        }
        true
    }

    /// The letters of a text or of a part of it, one for each unit of UTF-16.
    pub fn letters(&mut self, svg: NodeId, style: &Rc<Style>, size: (f32, f32), n: NodeId) -> Vec<Letter> {
        let Some(r) = self.reach(svg, style, size, n, None).filter(|r| r.shown) else { return vec![] };
        let Some((text, style)) = &r.text else { return vec![] };
        let mut out = vec![];
        for p in self.pieces(*text, style, &r.cx) {
            if !self.holds(n, p.owner) {
                continue;
            }
            let cell = self.cell(&p);
            // Where each group of glyphs starts, by its place in the text. It ends where the next one to the right starts.
            let mut starts: Vec<(usize, f32)> = p.runs.iter().flat_map(|r| &r.glyphs).map(|g| (g.cluster as usize, g.x)).collect();
            starts.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
            starts.dedup_by_key(|s| s.0);
            let mut edges: Vec<f32> = starts.iter().map(|s| s.1).collect();
            edges.sort_by(f32::total_cmp);
            for (i, &(from, x)) in starts.iter().enumerate() {
                let to = starts.get(i + 1).map_or(p.text.len(), |s| s.0);
                let Some(part) = p.text.get(from..to) else { continue };
                let right = edges.get(edges.partition_point(|e| *e <= x)).copied().unwrap_or(p.width);
                let width = (right - x) / part.chars().count().max(1) as f32;
                for (j, c) in part.chars().enumerate() {
                    let one = Letter { x: p.x + x + width * j as f32, y: p.y + p.style.rare.baseline * p.style.font_size, width, top: cell.y0, height: cell.h(), half: false };
                    out.push(one);
                    out.extend((c.len_utf16() == 2).then_some(Letter { half: true, ..one }));
                }
            }
        }
        out
    }

    /// Whether the point, in the units of the shape, is in its fill or on its stroke.
    pub fn touches(&mut self, svg: NodeId, style: &Rc<Style>, size: (f32, f32), n: NodeId, at: (f32, f32), stroke: bool) -> bool {
        let Some(r) = self.reach(svg, style, size, n, None) else { return false };
        self.on_shape(n, &r.style, &r.cx, &IDENTITY, at, [!stroke, stroke])
    }

    fn on_shape(&mut self, n: NodeId, style: &Rc<Style>, cx: &Cx, matrix: &Matrix, at: (f32, f32), [fill, stroke]: [bool; 2]) -> bool {
        let tag = self.doc.tag(n).unwrap_or_default();
        let Some(path) = drawn(tag).then(|| self.shape(n, tag, style, cx)).flatten() else { return false };
        let total = self.attr(n, "pathLength").and_then(|v| v.trim().parse().ok());
        fill && path.holds(matrix, at, style.rare.fill_even_odd) || stroke && self.pen(&path, style, cx, total).is_some_and(|s| path.stroke_holds(&s, matrix, at))
    }

    /// Everything in the drawing that may be under the pointer, in the order of painting, with the area it reaches. Kept by whoever
    /// asks for as long as the drawing stays the same, so a pointer that moves doesn't go through all of it each time.
    pub fn spots(&mut self, svg: NodeId, style: &Rc<Style>, size: (f32, f32)) -> Spots {
        self.scope = self.doc.scope(svg);
        let (style, cx) = self.root(svg, style, size);
        let mut out = vec![];
        for c in self.doc.children(svg) {
            self.scan(c, &style, &Cx { mode: Mode::Outline, ..cx }, &mut out);
        }
        out
    }

    fn scan(&mut self, n: NodeId, parent: &Rc<Style>, cx: &Cx, out: &mut Spots) {
        let tag = self.doc.tag(n).unwrap_or_default();
        if self.doc.ns(n) != Some(Ns::Svg) || !drawn(tag) || self.depth >= DEPTH {
            return;
        }
        let style = self.style(n, parent);
        if style.display == Display::None {
            return;
        }
        let own = self.own_transform(n, tag, &style, cx);
        let mut cx = Cx { matrix: own.map_or(cx.matrix, |m| mul(&cx.matrix, &m)), ..*cx };
        self.depth += 1;
        match tag {
            "g" | "a" | "svg" => {
                if tag == "svg" {
                    let (corner, size) = self.frame(n, &style, &cx);
                    cx = self.inner(n, corner, size, &cx).1;
                }
                for c in self.doc.children(n) {
                    self.scan(c, &style, &cx, out);
                }
            }
            "switch" => {
                if let Some(c) = self.chosen(n) {
                    self.scan(c, &style, &cx, out);
                }
            }
            // The letters of a text may answer the pointer even when the text doesn't.
            _ if style.pointer_events != Pointing::None || tag == "text" => {
                let mut nodes = vec![];
                self.content(n, tag, &style, &cx, &mut nodes);
                out.extend(paint::bounds(&nodes, &IDENTITY).map(|r| (n, r)));
            }
            _ => {}
        }
        self.depth -= 1;
    }

    /// What of `spots` lies under a point of the content of `svg`, from the top. With `one` only the first.
    pub fn under(&mut self, svg: NodeId, style: &Rc<Style>, size: (f32, f32), spots: &Spots, at: (f32, f32), one: bool) -> Vec<NodeId> {
        self.scope = self.doc.scope(svg);
        let k = style.rare.zoomed;
        let at = (at.0 / k, at.1 / k);
        let near = spots.iter().rev().filter(|(_, r)| r.grow([1e-3; 4]).holds(at));
        near.filter_map(|&(n, _)| self.struck(svg, style, size, n, at)).take(if one { 1 } else { usize::MAX }).collect()
    }

    /// The element that answers the pointer at this point of `n`: `n` itself or the part of its text.
    fn struck(&mut self, svg: NodeId, style: &Rc<Style>, size: (f32, f32), n: NodeId, at: (f32, f32)) -> Option<NodeId> {
        let r = self.reach(svg, style, size, n, Some(at)).filter(|r| r.shown)?;
        let tag = self.doc.tag(n)?;
        let back = invert(&r.cx.matrix)?;
        if let Some((text, style)) = &r.text {
            let p = apply(&back, at);
            let pieces = self.pieces(*text, style, &r.cx);
            let hit = pieces.iter().rev().find(|c| answers(&c.style).iter().any(|a| *a) && self.cell(c).holds(p))?;
            return Some(hit.owner);
        }
        let [fill, stroke] = answers(&r.style);
        let hit = match tag {
            _ if r.style.pointer_events == Pointing::Bounds => self.area(n, &r).is_some_and(|a| a.holds(apply(&back, at))),
            "use" => {
                let mut nodes = vec![];
                self.content(n, tag, &r.style, &Cx { mode: Mode::Paint, ..r.cx }, &mut nodes);
                r.style.pointer_events != Pointing::None && covers(&nodes, at)
            }
            "image" => (r.style.visible || !needs_sight(&r.style)) && r.style.pointer_events != Pointing::None && self.area(n, &r).is_some_and(|a| a.holds(apply(&back, at))),
            _ => self.on_shape(n, &r.style, &r.cx, &r.cx.matrix, at, [fill, stroke]),
        };
        hit.then_some(n)
    }
}

/// The elements that show something by themselves or by what is in them.
pub(crate) fn drawn(tag: &str) -> bool {
    matches!(tag, "g" | "a" | "svg" | "switch" | "use" | "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "text" | "image")
}

fn needs_sight(s: &Style) -> bool {
    matches!(s.pointer_events, Pointing::Auto | Pointing::Visible | Pointing::VisiblePainted | Pointing::VisibleFill | Pointing::VisibleStroke)
}

/// Whether the fill and the stroke of a shape answer the pointer.
fn answers(s: &Style) -> [bool; 2] {
    let painted = [&s.rare.fill, &s.rare.stroke].map(|f| *f != Fill::None);
    let which = match s.pointer_events {
        Pointing::None => [false; 2],
        Pointing::Auto | Pointing::VisiblePainted | Pointing::Painted => painted,
        Pointing::VisibleFill | Pointing::Fill => [true, false],
        Pointing::VisibleStroke | Pointing::Stroke => [false, true],
        Pointing::Visible | Pointing::All | Pointing::Bounds => [true; 2],
    };
    which.map(|w| w && (s.visible || !needs_sight(s)))
}
