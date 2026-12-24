//! Figury z CSS: przycięcie z `clip-path` i kontur `shape-outside`.

use crate::{
    Images,
    data::path_data,
    list::IDENTITY,
    path::Path,
    raster::stretched,
    shape::{Rect, Shape},
};
use rf_css::{
    Len, Style,
    style::{BgBox, ClipPath, Figure, Outside, Radius, Segment, SegmentBase},
};
use rf_layout::{Edges, Outlined};

/// Kształt pudełka elementu, którego krawędzie z ramką wyznacza `rect`.
pub(crate) fn box_shape(s: &Style, rect: Rect, border: &Edges, padding: &Edges, area: BgBox) -> Shape {
    let r = |(x, y): &(Len, Len)| (x.resolve(rect.w()).max(0.0), y.resolve(rect.h()).max(0.0));
    let outer = Shape { rect, radii: [r(&s.radius_tl), r(&s.radius_tr), r(&s.radius_br), r(&s.radius_bl)] }.normalize();
    let less = |s: Shape, e: &Edges| s.grow([-e.top, -e.right, -e.bottom, -e.left]);
    match area {
        BgBox::Border => outer,
        BgBox::Half => {
            let half = |v: f32| v / 2.0;
            less(outer, &Edges { top: half(border.top), right: half(border.right), bottom: half(border.bottom), left: half(border.left) })
        }
        BgBox::Padding => less(outer, border),
        BgBox::Content | BgBox::Text => less(less(outer, border), padding),
    }
}

/// Kształt z `clip-path` we współrzędnych strony. `area` podaje pudełka elementu.
pub(crate) fn clip_path(s: &Style, area: impl Fn(BgBox) -> Shape) -> Option<(Path, bool)> {
    let Some(ClipPath::Shape(figure, which)) = s.rare.clip_path.as_deref() else { return None };
    let base = area(*which);
    Some(figure.as_ref().map_or_else(|| (base.path(), false), |f| path(f, base.rect)))
}

/// Ścieżka figury w pudełku `r` i to, czy wnętrze wyznacza reguła parzystości.
fn path(figure: &Figure, r: Rect) -> (Path, bool) {
    let (w, h) = (r.w(), r.h());
    match figure {
        Figure::Inset([t, right, b, l], radii) => {
            let rect = Rect { x0: r.x0 + l.resolve(w), y0: r.y0 + t.resolve(h), x1: r.x1 - right.resolve(w), y1: r.y1 - b.resolve(h) };
            let radii = radii.clone().map(|(x, y)| (x.resolve(w).max(0.0), y.resolve(h).max(0.0)));
            (if rect.is_empty() { Path::default() } else { Shape { rect, radii }.normalize().path() }, false)
        }
        Figure::Ellipse { circle, rx, ry, at } => {
            let (cx, cy) = (at.0.resolve(w), at.1.resolve(h));
            let (x, y) = ((cx.abs(), (w - cx).abs()), (cy.abs(), (h - cy).abs()));
            let one = |v: &Radius, side: (f32, f32), base: f32| match v {
                Radius::Closest => side.0.min(side.1),
                Radius::Farthest => side.0.max(side.1),
                Radius::Len(l) => l.resolve(base),
            };
            let (rx, ry) = if *circle {
                // Procent promienia koła liczy się od znormalizowanej przekątnej.
                let r = one(rx, (x.0.min(y.0).min(x.1).min(y.1), x.0.max(y.0).max(x.1).max(y.1)), w.hypot(h) / std::f32::consts::SQRT_2);
                (r, r)
            } else {
                (one(rx, x, w), one(ry, y, h))
            };
            (Path::ellipse(r.x0 + cx, r.y0 + cy, rx, ry), false)
        }
        Figure::Polygon { even_odd, points } => {
            let mut path = Path::default();
            for (i, (x, y)) in points.iter().enumerate() {
                let p = (r.x0 + x.resolve(w), r.y0 + y.resolve(h));
                if i == 0 { path.move_to(p) } else { path.line_to(p) }
            }
            path.close();
            (path, *even_odd)
        }
        Figure::Path { even_odd, data } => {
            let mut path = Path::default();
            path.extend(&path_data(data), &[1.0, 0.0, 0.0, 1.0, r.x0, r.y0]);
            (path, *even_odd)
        }
        Figure::Shape { even_odd, from, steps } => {
            let mut path = Path::default();
            path.extend(&path_data(&shape_data(from, steps, (w, h))), &[1.0, 0.0, 0.0, 1.0, r.x0, r.y0]);
            (path, *even_odd)
        }
    }
}

/// Polecenia `shape()` w pudełku o rozmiarze `w` na `h` jako tekst ścieżki SVG, która umie to samo.
fn shape_data(from: &(Len, Len), steps: &[Segment], (w, h): (f32, f32)) -> String {
    let point = |p: &(Len, Len)| (p.0.resolve(w), p.1.resolve(h));
    let mut at = point(from);
    let mut start = at;
    let mut out = format!("M{} {}", at.0, at.1);
    for s in steps {
        let to = point(&s.end);
        let base = if s.by { at } else { (0.0, 0.0) };
        let end = (if s.kind == b'V' { at.0 } else { base.0 + to.0 }, if s.kind == b'H' { at.1 } else { base.1 + to.1 });
        out.push(match s.kind {
            b'H' | b'V' => 'L',
            k => k as char,
        });
        for (p, base) in &s.controls {
            let (p, base) = (point(p), match base {
                SegmentBase::Origin => (0.0, 0.0),
                SegmentBase::Start => at,
                SegmentBase::End => end,
            });
            out += &format!("{} {} ", p.0 + base.0, p.1 + base.1);
        }
        if let Some(a) = &s.arc {
            // Procent promienia liczy się od przekątnej, tak jak w kole.
            let one = |l: &Len| l.resolve(w.hypot(h) / std::f32::consts::SQRT_2);
            out += &format!("{} {} {} {} {} ", one(&a.radii.0), one(&a.radii.1), a.turn, a.large as u8, a.clockwise as u8);
        }
        if s.kind == b'Z' {
            at = start;
            continue;
        }
        out += &format!("{} {}", end.0, end.1);
        at = end;
        if s.kind == b'M' {
            start = at;
        }
    }
    out
}

/// Kontur `shape-outside` jako odcinki, liczone od lewego górnego rogu pudełka z marginesami.
/// `None` oznacza brak kształtu, a więc zwykły element pływający.
pub fn outline(s: &Style, b: &Outlined, images: Images) -> Option<Vec<[f32; 4]>> {
    let m = &b.margin;
    let border = Rect { x0: m.left, y0: m.top, x1: b.size.0 - m.right, y1: b.size.1 - m.bottom };
    let shape = |which| box_shape(s, border, &b.border, &b.padding, which);
    let (path, _) = match &**s.rare.shape_outside.as_ref()? {
        Outside::Shape(figure, which) => {
            let base = which.map_or_else(|| margin_shape(shape(BgBox::Border), m), shape);
            figure.as_ref().map_or_else(|| (base.path(), false), |f| path(f, base.rect))
        }
        Outside::Image(i) => {
            let r = shape(BgBox::Content).rect;
            let (w, h) = (r.w().round() as usize, r.h().round() as usize);
            if w == 0 || h == 0 || w * h > 1 << 26 {
                return Some(Vec::new());
            }
            let pixels = stretched(i, images, (w, h))?;
            return Some(rows(&pixels, (w, h), s.rare.shape_threshold * 255.0, r, b.vertical));
        }
    };
    let mut out = Vec::new();
    for l in path.flatten(&IDENTITY, 0.05) {
        let p: Vec<_> = l.points().collect();
        // Obszar zawsze jest zamknięty, także gdy ścieżka nie wraca do początku.
        out.extend((0..p.len()).map(|i| (p[i], p[(i + 1) % p.len()])).map(|(a, b)| [a.0, a.1, b.0, b.1]));
    }
    Some(out)
}

/// Zaokrąglenie pudełka z marginesami. Mały promień rośnie wolniej niż margines, żeby prawie ostry róg taki pozostał.
fn margin_shape(border: Shape, m: &Edges) -> Shape {
    let grow = |r: f32, m: f32| if m <= 0.0 || r >= m { (r + m).max(0.0) } else { r + m * (1.0 + (r / m - 1.0).powi(3)) };
    let sides = [(m.left, m.top), (m.right, m.top), (m.right, m.bottom), (m.left, m.bottom)];
    let radii = std::array::from_fn(|i| {
        let ((x, y), (mx, my)) = (border.radii[i], sides[i]);
        if x > 0.0 && y > 0.0 { (grow(x, mx), grow(y, my)) } else { (0.0, 0.0) }
    });
    Shape { rect: border.rect.grow([m.top, m.right, m.bottom, m.left]), radii }.normalize()
}

/// Skrajne piksele każdego wiersza obrazu, których alfa przekracza próg. Równe sąsiednie wiersze łączą się w jeden odcinek.
/// Dla wierszy pionowych tak samo traktujemy kolumny.
fn rows(pixels: &[u32], (w, h): (usize, usize), threshold: f32, r: Rect, vertical: bool) -> Vec<[f32; 4]> {
    let mut out: Vec<[f32; 4]> = Vec::new();
    let mut open: Option<(usize, usize)> = None;
    let (long, count) = if vertical { (h, w) } else { (w, h) };
    for i in 0..count {
        let solid = |k: &usize| (pixels[if vertical { k * w + i } else { i * w + k }] >> 24) as f32 > threshold;
        let ends = (0..long).find(solid).zip((0..long).rev().find(solid));
        if ends.is_some() && ends == open {
            out.iter_mut().rev().take(2).for_each(|e| e[if vertical { 2 } else { 3 }] += 1.0);
        } else if let Some((a, b)) = ends {
            let i = i as f32;
            out.extend([a, b + 1].map(|k| k as f32).map(|k| if vertical { [r.x0 + i, r.y0 + k, r.x0 + i + 1.0, r.y0 + k] } else { [r.x0 + k, r.y0 + i, r.x0 + k, r.y0 + i + 1.0] }));
        }
        open = ends;
    }
    out
}
