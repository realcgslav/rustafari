//! Where a motion path puts an element.

use crate::{
    figure::{box_shape, figure_path},
    list::{IDENTITY, Matrix, mul},
    path::{Path, Point},
    shape::{Rect, Shape},
    space::origin,
};
use rf_css::{
    offset::{OffsetPath, Reach},
    style::{BgBox, Figure, Position, RefBox, Style},
};
use rf_layout::{Id, Kind, Tree};

/// The step of the transform that comes from `offset-path`. It acts around `pivot`, the origin of the transform.
/// `corner` is where the paths of the element itself start, and `container` gives a box of its container.
pub fn motion(s: &Style, area: &Rect, pivot: Point, corner: Point, container: &dyn Fn(RefBox) -> Shape) -> Option<Matrix> {
    let r = &*s.rare;
    let route = r.offset_path.as_deref()?;
    let place = |at: &(rf_css::values::Len, rf_css::values::Len), b: &Rect| (b.x0 + at.0.resolve(b.w()), b.y0 + at.1.resolve(b.h()));
    let start = |b: &Rect| match &r.offset_position {
        None => b.center(),
        Some(None) => corner,
        Some(Some(at)) => place(at, b),
    };
    let (to, direction) = match route {
        OffsetPath::Ray { angle, reach, contain, at, area: which } => {
            let b = container(*which).rect;
            let from = at.as_ref().map_or_else(|| start(&b), |at| place(at, &b));
            let mut length = ray(from, *angle, *reach, &b);
            if *contain {
                length = (length - area.w().max(area.h()) / 2.0).max(0.0);
            }
            let (sin, cos) = angle.to_radians().sin_cos();
            let far = r.offset_distance.resolve(length);
            ((from.0 + sin * far, from.1 - cos * far), angle - 90.0)
        }
        OffsetPath::Figure { figure, placed, area: which } => {
            let path = match figure {
                // Coordinates of `path()` start at the corner of the element.
                Some(Figure::Path { css: false, .. }) => figure_path(figure, Rect::new(corner.0, corner.1, 0.0, 0.0).into()).0,
                Some(Figure::Ellipse { circle, rx, ry, .. }) if !placed => {
                    let shape = container(*which);
                    let (x, y) = start(&shape.rect);
                    let at = (rf_css::values::Len::px(x - shape.rect.x0), rf_css::values::Len::px(y - shape.rect.y0));
                    figure_path(&Some(Figure::Ellipse { circle: *circle, rx: rx.clone(), ry: ry.clone(), at }), shape).0
                }
                _ => figure_path(figure, container(*which)).0,
            };
            let (length, closed) = path.measure();
            let mut far = r.offset_distance.resolve(length);
            far = if closed && length > 0.0 { far.rem_euclid(length) } else { far.clamp(0.0, length) };
            path.along(far)?
        }
    };
    let turn = r.offset_rotate.angle + if r.offset_rotate.auto { direction } else { 0.0 };
    let anchor = r.offset_anchor.as_ref().map_or(pivot, |a| place(a, area));
    let (sin, cos) = turn.to_radians().sin_cos();
    let shift = (anchor.0 - pivot.0, anchor.1 - pivot.1);
    let moved = mul(&[1.0, 0.0, 0.0, 1.0, to.0 - pivot.0, to.1 - pivot.1], &[cos, sin, -sin, cos, 0.0, 0.0]);
    Some(mul(&moved, &[1.0, 0.0, 0.0, 1.0, -shift.0, -shift.1]))
}

/// The length of a ray inside a box.
fn ray((x, y): Point, angle: f32, reach: Reach, b: &Rect) -> f32 {
    let (l, r, t, d) = (x - b.x0, b.x1 - x, y - b.y0, b.y1 - y);
    let far = |a: f32, b: f32| a.abs().max(b.abs());
    let near = |a: f32, b: f32| a.abs().min(b.abs());
    let inside = l >= 0.0 && r >= 0.0 && t >= 0.0 && d >= 0.0;
    match reach {
        Reach::ClosestSide => near(l, r).min(near(t, d)),
        Reach::FarthestSide => far(l, r).max(far(t, d)),
        Reach::ClosestCorner => near(l, r).hypot(near(t, d)),
        Reach::FarthestCorner => far(l, r).hypot(far(t, d)),
        Reach::Sides if !inside => 0.0,
        Reach::Sides => {
            let (sin, cos) = angle.to_radians().sin_cos();
            let one = |v: f32, back: f32, ahead: f32| if v > 1e-6 { ahead / v } else if v < -1e-6 { back / -v } else { f32::INFINITY };
            one(sin, l, r).min(one(-cos, t, d))
        }
    }
}

/// [`motion`] of a box of the page.
pub(crate) fn of_box(tree: &Tree, id: Id, area: &Rect) -> Option<Matrix> {
    let s = &tree.boxes[id].style;
    s.rare.offset_path.as_ref()?;
    let pivot = origin(s, area).unwrap_or(area.center());
    motion(s, area, pivot, (area.x0, area.y0), &|which| {
        let Some(b) = holder(tree, id).map(|h| &tree.boxes[h]) else { return Rect::new(0.0, 0.0, tree.viewport.0, tree.viewport.1).into() };
        let which = match which {
            RefBox::Padding => BgBox::Padding,
            RefBox::Content | RefBox::Fill => BgBox::Content,
            _ => BgBox::Border,
        };
        box_shape(&b.style, Rect::new(b.x, b.y, b.w, b.h), &b.border, &b.padding, which)
    })
}

/// The box whose size a percentage on `id` refers to. Boxes do not know their parents, and only motion paths ask.
fn holder(tree: &Tree, id: Id) -> Option<Id> {
    let position = tree.boxes[id].style.position;
    let mut at = id;
    loop {
        at = tree.boxes.iter().position(|b| b.children.contains(&at))?;
        let b = &tree.boxes[at];
        let holds = match position {
            Position::Fixed => b.style.anchors_fixed(),
            Position::Absolute => b.style.position != Position::Static || b.style.anchors_fixed(),
            _ => !matches!(b.kind, Kind::Inline),
        };
        if holds && b.node.is_some() {
            return Some(at);
        }
    }
}

impl Path {
    /// The length of the outline and whether it ends where it began.
    fn measure(&self) -> (f32, bool) {
        let lines = self.flatten(&IDENTITY, FINE, true);
        (lines.iter().flat_map(|l| l.sides()).map(|(a, b)| distance(a.0, b.0)).sum(), lines.last().is_some_and(|l| l.closed()))
    }

    /// The point `far` along the outline and the direction there, in degrees.
    fn along(&self, mut far: f32) -> Option<(Point, f32)> {
        let lines = self.flatten(&IDENTITY, FINE, true);
        let sides: Vec<Vec<_>> = lines.iter().map(|l| l.sides().filter(|(a, b)| distance(a.0, b.0) > 1e-3).collect()).collect();
        let last = sides.iter().rposition(|s| !s.is_empty());
        for (i, line) in sides.iter().enumerate() {
            for (j, &(a, b)) in line.iter().enumerate() {
                let size = distance(a.0, b.0);
                if far > size && !(Some(i) == last && j + 1 == line.len()) {
                    far -= size;
                    continue;
                }
                let t = (far / size).clamp(0.0, 1.0);
                let heading = |s: (Point, Point)| ((s.1.1 - s.0.1).atan2(s.1.0 - s.0.0)).to_degrees();
                let own = heading((a.0, b.0));
                // Along a curve the direction changes smoothly, not at every point of the polyline. A big change is a corner.
                let half = |other: Option<&((Point, bool), (Point, bool))>| {
                    let turn = other.map_or(0.0, |o| (heading((o.0.0, o.1.0)) - own + 540.0).rem_euclid(360.0) - 180.0);
                    if turn.abs() < 15.0 { turn / 2.0 } else { 0.0 }
                };
                let round = lines[i].closed();
                let before = half(j.checked_sub(1).or(round.then(|| line.len() - 1)).and_then(|j| line.get(j)));
                let after = half(line.get(j + 1).or(line.first().filter(|_| round)));
                let p = (a.0.0 + (b.0.0 - a.0.0) * t, a.0.1 + (b.0.1 - a.0.1) * t);
                return Some((p, own + before * (1.0 - t) + after * t));
            }
        }
        lines.first().and_then(|l| l.points().next()).map(|p| (p, 0.0))
    }
}

/// How far a polyline may be from its curve. The direction needs more points than a filled shape.
const FINE: f32 = 0.01;

fn distance(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_along_a_path() {
        let circle = Path::ellipse(0.0, 0.0, 100.0, 100.0);
        let (length, closed) = circle.measure();
        assert!(closed && (length - 628.3).abs() < 0.2);
        for part in [0.0, 0.1, 0.3, 0.77] {
            let ((x, y), direction) = circle.along(length * part).unwrap();
            let angle = 360.0 * part;
            assert!((x - 100.0 * angle.to_radians().cos()).abs() < 0.1 && (y - 100.0 * angle.to_radians().sin()).abs() < 0.1);
            let off = (direction - angle - 90.0 + 540.0).rem_euclid(360.0) - 180.0;
            assert!(off.abs() < 0.3, "{direction} at {angle}");
        }
        let mut corner = Path::default();
        corner.move_to((0.0, 0.0));
        corner.line_to((10.0, 0.0));
        corner.line_to((10.0, 10.0));
        assert_eq!(corner.along(9.0), Some(((9.0, 0.0), 0.0)));
        assert_eq!(corner.along(15.0), Some(((10.0, 5.0), 90.0)));
        assert_eq!(corner.along(40.0), Some(((10.0, 10.0), 90.0)));
    }

    #[test]
    fn length_of_a_ray() {
        let b = Rect::new(0.0, 0.0, 100.0, 60.0);
        assert_eq!(ray((30.0, 20.0), 90.0, Reach::Sides, &b), 70.0);
        assert_eq!(ray((30.0, 20.0), 0.0, Reach::ClosestSide, &b), 20.0);
        assert_eq!(ray((30.0, 20.0), 0.0, Reach::FarthestCorner, &b), 70f32.hypot(40.0));
    }
}
