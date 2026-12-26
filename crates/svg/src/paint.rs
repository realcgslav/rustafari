//! Wypełnienia, obrysy, gradienty, wzory, przycinanie i maski.

use crate::{Builder, Cx, Mode, clip_to, fit, is, number, percent_base, view_box};
use rf_css::{
    Color, Paint, Style, style,
    style::{ClipPath, Composite, RefBox},
};
use rf_dom::NodeId;
use rf_render::{Fill, IDENTITY, Matrix, Node, Path, Picture, Ramp, RampKind, Rect, Scene, Spread, Stroke, Tiles, effects, figure_path, invert, mul, nth};
use std::{rc::Rc, sync::Arc};

/// Kształt maski: liczy się tylko jego pokrycie.
pub fn white(path: Path, matrix: Matrix, even_odd: bool) -> Node {
    Node::Path { path, matrix, even_odd, crisp: false, stroke: None, fill: Fill::Color(Color::WHITE) }
}

pub fn faded(c: Color, opacity: f32) -> Color {
    Color { a: (c.a as f32 * opacity + 0.5) as u8, ..c }
}

/// Prostokąt otaczający węzły w układzie, do którego prowadzi `back`. Obrysu nie wlicza, jak każe specyfikacja.
pub fn bounds(nodes: &[Node], back: &Matrix) -> Option<Rect> {
    let one = |n: &Node| match n {
        Node::Path { path, matrix, .. } => path.bounds(&mul(back, matrix)),
        Node::Image { size, matrix, .. } => Path::rect(0.0, 0.0, size.0, size.1, 0.0, 0.0).bounds(&mul(back, matrix)),
        Node::Group { nodes, .. } | Node::Filter { nodes, .. } => bounds(nodes, back),
    };
    nodes.iter().filter_map(one).reduce(|a, b| Rect { x0: a.x0.min(b.x0), y0: a.y0.min(b.y0), x1: a.x1.max(b.x1), y1: a.y1.max(b.y1) })
}

/// O ile obrys wychodzi poza kształt.
pub fn half_stroke(style: &Style, cx: &Cx) -> f32 {
    if style.rare.stroke == style::Fill::None { 0.0 } else { style.rare.stroke_width.resolve(percent_base(cx.size, 2)) / 2.0 }
}

/// Przejście od jednostek prostokąta (od 0 do 1) do niego samego.
fn unit(b: &Rect) -> Matrix {
    [b.w(), 0.0, 0.0, b.h(), b.x0, b.y0]
}

enum Ink {
    Fill(Fill),
    /// Wzór: scena jednego kafelka, jego położenie i przekształcenie.
    Pattern(Rc<Scene>, Rect, Matrix),
}

impl<'a> Builder<'a> {
    /// The stroke of a path, if it has one. `total` is its `pathLength`.
    pub(crate) fn pen(&self, path: &Path, style: &Style, cx: &Cx, total: Option<f32>) -> Option<Stroke> {
        let r = &style.rare;
        let base = percent_base(cx.size, 2);
        let width = r.stroke_width.resolve(base);
        (r.stroke != style::Fill::None && width > 0.0).then(|| {
            let scale = total.filter(|t| *t > 0.0).map_or(1.0, |t| path.length() / t);
            Stroke {
                width,
                cap: r.line_cap,
                join: r.line_join,
                miter: r.miter_limit,
                dashes: r.dashes.iter().flat_map(|l| l.iter()).map(|d| d.resolve(base) * scale).collect(),
                offset: r.dash_offset.resolve(base) * scale,
                dots: true,
            }
        })
    }

    /// Paints a path: its fill and its stroke in the order of `paint-order`. `total` is its `pathLength`, and `area` the box that
    /// gradients and patterns are measured in, if it isn't that of the path.
    pub(crate) fn paint(&mut self, path: Path, style: &Rc<Style>, cx: &Cx, total: Option<f32>, area: Option<Rect>, out: &mut Vec<Node>) {
        let r = &style.rare;
        if cx.mode == Mode::Outline {
            let area = path.bounds(&IDENTITY).unwrap_or_default().grow([half_stroke(style, cx); 4]);
            return out.push(white(Path::rect(area.x0, area.y0, area.w(), area.h(), 0.0, 0.0), cx.matrix, false));
        }
        if cx.mode == Mode::Measure || cx.mode == Mode::Clip && style.visible {
            return out.push(white(path, cx.matrix, r.clip_even_odd));
        }
        if !style.visible {
            return;
        }
        // The box of a path costs as much as drawing it, so only a gradient or a pattern gets one.
        let inked = [&r.fill, &r.stroke].iter().any(|f| matches!(f, style::Fill::Url(..)));
        let area = area.or_else(|| inked.then(|| path.bounds(&IDENTITY)).flatten());
        let stroke = self.pen(&path, style, cx, total);
        let mut both = [Some((None, &r.fill, r.fill_opacity)), stroke.map(|s| (Some(s), &r.stroke, r.stroke_opacity))];
        if r.stroke_first {
            both.reverse();
        }
        for (stroke, fill, opacity) in both.into_iter().flatten() {
            let Some(ink) = self.ink(fill, opacity, style, area, cx) else { continue };
            self.budget = self.budget.saturating_sub(path.len());
            let grow = stroke.as_ref().map_or(0.0, |s| s.width);
            let even_odd = stroke.is_none() && r.fill_even_odd;
            let node = |fill| Node::Path { path: path.clone(), matrix: cx.matrix, even_odd, crisp: r.crisp, stroke, fill };
            match ink {
                Ink::Fill(f) => out.push(node(f)),
                Ink::Pattern(scene, tile, m) => {
                    let nodes = self.tiles(&path, grow, scene, tile, &m, &cx.matrix);
                    if !nodes.is_empty() {
                        out.push(Node::Group { nodes, opacity, mask: Some((vec![node(Fill::Color(Color::WHITE))], false)) });
                    }
                }
            }
        }
    }

    fn ink(&mut self, fill: &style::Fill, opacity: f32, s: &Style, area: Option<Rect>, cx: &Cx) -> Option<Ink> {
        let flat = |p: Paint| Some(faded(p.resolve(s.color), opacity)).filter(|c| c.a > 0).map(|c| Ink::Fill(Fill::Color(c)));
        let (id, fallback) = match fill {
            style::Fill::None => return None,
            style::Fill::Paint(p) => return flat(*p),
            style::Fill::Url(id, fallback) => (id, *fallback),
        };
        let Some(n) = self.by_id(id) else { return fallback.and_then(flat) };
        if is(self.doc, n, "pattern") {
            return self.guarded(n, |this| this.pattern(n, s, area?, cx)).flatten();
        }
        let radial = is(self.doc, n, "radialGradient");
        if !radial && !is(self.doc, n, "linearGradient") {
            return fallback.and_then(flat);
        }
        let chain = self.inherited(n);
        let boxed = self.chained(&chain, "gradientUnits") != Some("userSpaceOnUse");
        let mut m = self.chained(&chain, "gradientTransform").map_or(IDENTITY, number::transform);
        if boxed {
            // Prostokąt bez szerokości lub wysokości nie ma jednostek, więc gradient znika.
            let b = area.filter(|b| b.w() > 0.0 && b.h() > 0.0)?;
            m = mul(&unit(&b), &m);
        }
        let ramp = match self.ramps.get(&n) {
            Some(r) => r.clone(),
            None => {
                let r = self.gradient(&chain, radial, if boxed { (1.0, 1.0) } else { cx.size }).map(Arc::new);
                self.ramps.insert(n, r.clone());
                r
            }
        };
        Some(Ink::Fill(Fill::Ramp(ramp?, opacity, m)))
    }

    /// Element i kolejne, z których bierze brakujące atrybuty przez `href`.
    fn inherited(&mut self, n: NodeId) -> Vec<NodeId> {
        let mut chain = vec![n];
        while chain.len() < 16
            && let Some(next) = self.linked(chain[chain.len() - 1]).filter(|n| !chain.contains(n))
        {
            chain.push(next);
        }
        chain
    }

    fn chained(&self, chain: &[NodeId], name: &str) -> Option<&'a str> {
        chain.iter().find_map(|&n| self.attr(n, name))
    }

    fn gradient(&mut self, chain: &[NodeId], radial: bool, size: (f32, f32)) -> Option<Ramp> {
        let doc = self.doc;
        let mut stops: Vec<(f32, Color)> = Vec::new();
        let from = chain.iter().copied().find(|&n| doc.children(n).any(|c| is(doc, c, "stop")))?;
        for c in doc.children(from).filter(|&c| is(doc, c, "stop")) {
            let s = self.own_style(c);
            let at = doc.attr(c, "offset").and_then(|v| number::length(v, 0.0, 1.0)).unwrap_or(0.0).clamp(0.0, 1.0);
            let at = stops.last().map_or(at, |l| at.max(l.0));
            stops.push((at, faded(s.rare.stop_color.resolve(s.color), s.rare.stop_opacity)));
        }
        let get = |name: &str, axis: usize| self.chained(chain, name).and_then(|v| number::length(v, 16.0, percent_base(size, axis)));
        let at = |name: &str, axis: usize, d: f32| get(name, axis).unwrap_or(d * percent_base(size, axis));
        // Gradient bez długości maluje ostatnim kolorem.
        let last = stops[stops.len() - 1].1;
        let flat = || Some(Ramp::vector(RampKind::Linear(0.0, 0.0, 0.0), Spread::Pad, &[(0.0, last)]));
        let kind = if radial {
            let (cx, cy, r) = (at("cx", 0, 0.5), at("cy", 1, 0.5), at("r", 2, 0.5));
            if r <= 0.0 {
                return flat();
            }
            let r0 = get("fr", 2).unwrap_or(0.0).clamp(0.0, r * 0.999);
            // Ognisko poza okręgiem przesuwamy na jego brzeg.
            let (dx, dy) = (get("fx", 0).unwrap_or(cx) - cx, get("fy", 1).unwrap_or(cy) - cy);
            let k = ((r - r0) * 0.999 / dx.hypot(dy).max(1e-9)).min(1.0);
            RampKind::Cone { from: (cx + dx * k, cy + dy * k), r: r0, by: (-dx * k, -dy * k), grow: r - r0 }
        } else {
            let (x, y) = (at("x1", 0, 0.0), at("y1", 1, 0.0));
            let (dx, dy) = (at("x2", 0, 1.0) - x, at("y2", 1, 0.0) - y);
            let len = dx * dx + dy * dy;
            if len <= 0.0 {
                return flat();
            }
            RampKind::Linear(dx / len, dy / len, -(x * dx + y * dy) / len)
        };
        let spread = match self.chained(chain, "spreadMethod") {
            Some("repeat") => Spread::Repeat,
            Some("reflect") => Spread::Reflect,
            _ => Spread::Pad,
        };
        Some(Ramp::vector(kind, spread, &stops))
    }

    fn pattern(&mut self, n: NodeId, s: &Style, area: Rect, cx: &Cx) -> Option<Ink> {
        let chain = self.inherited(n);
        let relative = self.chained(&chain, "patternUnits") != Some("userSpaceOnUse");
        let base = if relative { (1.0, 1.0) } else { cx.size };
        let get = |name, axis| self.chained(&chain, name).and_then(|v| number::length(v, s.font_size, percent_base(base, axis))).unwrap_or(0.0);
        let mut tile = Rect::new(get("x", 0), get("y", 1), get("width", 0), get("height", 1));
        if relative {
            let (w, h) = (area.w(), area.h());
            tile = Rect::new(area.x0 + tile.x0 * w, area.y0 + tile.y0 * h, tile.w() * w, tile.h() * h);
        }
        let from = chain.iter().copied().find(|&n| self.doc.children(n).any(|c| self.doc.tag(c).is_some()))?;
        if !(tile.w() > 0.0 && tile.h() > 0.0) {
            return None;
        }
        let view = chain.iter().find_map(|&n| view_box(self.doc, n).map(|v| (n, v)));
        let (matrix, size) = match view {
            Some((n, v)) => (fit(self.doc, n).matrix(&v, tile.w(), tile.h()), (v.w(), v.h())),
            // The contents start in the corner of the tile and not where the shape starts.
            None if self.chained(&chain, "patternContentUnits") == Some("objectBoundingBox") => ([area.w(), 0.0, 0.0, area.h(), 0.0, 0.0], (1.0, 1.0)),
            None => (IDENTITY, cx.size),
        };
        let m = self.chained(&chain, "patternTransform").map_or(IDENTITY, number::transform);
        let style = self.own_style(from);
        let mut nodes = Vec::new();
        self.children(from, &style, &Cx { matrix, size, mode: Mode::Paint }, &mut nodes);
        Some(Ink::Pattern(Rc::new(Scene { nodes, ..Scene::default() }), tile, m))
    }

    /// Kafelki wzoru, które zakrywają ścieżkę.
    fn tiles(&mut self, path: &Path, grow: f32, scene: Rc<Scene>, tile: Rect, own: &Matrix, matrix: &Matrix) -> Vec<Node> {
        let (w, h) = (tile.w(), tile.h());
        let Some(area) = invert(own).and_then(|m| path.bounds(&m)).map(|b| b.grow([grow; 4])) else { return vec![] };
        let (x0, x1) = (((area.x0 - tile.x0) / w).floor(), ((area.x1 - tile.x0) / w).ceil());
        let (y0, y1) = (((area.y0 - tile.y0) / h).floor(), ((area.y1 - tile.y0) / h).ceil());
        let count = (x1 - x0) * (y1 - y0);
        // Tak drobny wzór byłby nieczytelny, a złośliwy zająłby całą pamięć.
        if scene.nodes.is_empty() || !(count > 0.0 && count <= 20_000.0) {
            return vec![];
        }
        self.budget = self.budget.saturating_sub(count as usize * 8);
        let place = mul(matrix, own);
        let at = |i: i32, j: i32| mul(&place, &[1.0, 0.0, 0.0, 1.0, tile.x0 + i as f32 * w, tile.y0 + j as f32 * h]);
        (y0 as i32..y1 as i32)
            .flat_map(|j| (x0 as i32..x1 as i32).map(move |i| (i, j)))
            .map(|(i, j)| Node::Image { picture: Picture::Scene(scene.clone()), size: (w, h), matrix: at(i, j) })
            .collect()
    }

    /// Nakłada filtry, przycinanie, maskę i przezroczystość elementu na jego węzły. Filtry działają tylko na element `own`.
    pub(crate) fn effects(&mut self, own: Option<(NodeId, &str)>, style: &Rc<Style>, cx: &Cx, mut nodes: Vec<Node>, out: &mut Vec<Node>) {
        let r = &style.rare;
        let opacity = if cx.mode == Mode::Paint { style.opacity } else { 1.0 };
        let filtered = own.filter(|_| cx.mode == Mode::Paint && r.filter.is_some());
        if matches!(cx.mode, Mode::Measure | Mode::Outline) {
            return out.extend(nodes);
        }
        if opacity <= 0.0 || nodes.is_empty() && filtered.is_none() {
            return;
        }
        if let Some((n, tag)) = filtered {
            let area = self.measure(n, tag, style, cx, false);
            // Kształt bez rozmiaru się nie rysuje, za to pusta grupa ma filtr jak każdy inny element.
            if area.is_none() && !matches!(tag, "g" | "a" | "svg" | "switch" | "use") {
                return;
            }
            let effects = effects(&r.filter, style.color, |u, tainted| self.program_for(u, &area.unwrap_or_default(), cx.size, tainted));
            if !effects.is_empty() {
                nodes = vec![Node::Filter { nodes, effects, matrix: cx.matrix }];
            }
        }
        if let Some(shapes) = self.cut(own, style, &nodes, cx) {
            nodes = vec![Node::Group { nodes, opacity: 1.0, mask: Some((shapes, false)) }];
        }
        if cx.mode == Mode::Paint && r.mask_image.is_some() && let Some(mask) = self.masks(own, style, &nodes, cx) {
            nodes = vec![Node::Group { nodes, opacity: 1.0, mask: Some(mask) }];
        }
        if opacity < 1.0 {
            match nodes.as_mut_slice() {
                // Pojedyncza grupa może przejąć przezroczystość.
                [Node::Group { opacity: o, .. }] => *o *= opacity,
                // Jeden kolor nie nakłada się sam na siebie, więc nie potrzebuje osobnej grupy.
                [Node::Path { fill: Fill::Color(c), .. }] => *c = faded(*c, opacity),
                _ => return out.push(Node::Group { nodes, opacity, mask: None }),
            }
        }
        out.extend(nodes);
    }

    /// The shapes that `clip-path` leaves of an element, if it has any.
    pub(crate) fn cut(&mut self, own: Option<(NodeId, &str)>, style: &Rc<Style>, nodes: &[Node], cx: &Cx) -> Option<Vec<Node>> {
        match style.rare.clip_path.as_deref()? {
            // A reference to nowhere changes nothing, while an empty `<clipPath>` hides everything.
            ClipPath::Url(id) => self.target(id, "clipPath").map(|c| {
                let area = self.ref_box(RefBox::Fill, own, style, nodes, cx);
                let mut shapes = Vec::new();
                self.guarded(c, |this| this.clip_shapes(c, &area, cx, &mut shapes));
                shapes
            }),
            ClipPath::Shape(figure, which) => {
                let (path, even_odd) = figure_path(figure, self.ref_box(*which, own, style, nodes, cx).into());
                Some(vec![white(path, cx.matrix, even_odd)])
            }
        }
    }

    /// Pudełko, od którego liczą się miary przycinania i maski. Bez elementu jest nim prostokąt wokół węzłów.
    fn ref_box(&mut self, which: RefBox, own: Option<(NodeId, &str)>, style: &Rc<Style>, nodes: &[Node], cx: &Cx) -> Rect {
        let outer = match which {
            RefBox::View => return Rect::new(0.0, 0.0, cx.size.0, cx.size.1),
            RefBox::Fill | RefBox::Content | RefBox::Padding => false,
            RefBox::Stroke | RefBox::Border | RefBox::Half | RefBox::Margin => true,
        };
        match own {
            Some((n, tag)) => self.measure(n, tag, style, cx, outer),
            None => invert(&cx.matrix).and_then(|m| bounds(nodes, &m)),
        }
        .unwrap_or_default()
    }

    /// Wszystkie warstwy maski złożone w jedną i czy liczy się jej jasność. `None`, gdy żadna nie działa.
    fn masks(&mut self, own: Option<(NodeId, &str)>, style: &Rc<Style>, nodes: &[Node], cx: &Cx) -> Option<(Vec<Node>, bool)> {
        let r = &style.rare;
        let mut total: Option<(Vec<Node>, bool)> = None;
        for (i, image) in r.mask_image.iter().flat_map(|l| l.iter()).enumerate().collect::<Vec<_>>().into_iter().rev() {
            let mode = nth(&r.mask_mode, i).flatten();
            let (layer, luminance) = match image {
                style::Image::None => continue,
                style::Image::Url(u) if u.starts_with('#') => {
                    let Some(m) = self.target(u, "mask") else { continue };
                    let area = self.ref_box(RefBox::Fill, own, style, nodes, cx);
                    let mut content = Vec::new();
                    self.guarded(m, |this| this.mask_content(m, &area, cx, &mut content));
                    (content, mode.unwrap_or(!self.own_style(m).rare.mask_alpha))
                }
                // Jedyna warstwa, której obrazu nie ma, nic nie zmienia.
                style::Image::Url(u) if r.mask_image.as_ref().is_some_and(|l| l.len() == 1) && (self.images)(u).is_none() => continue,
                _ => {
                    let origin = self.ref_box(nth(&r.mask_origin, i).unwrap_or(RefBox::Border), own, style, nodes, cx);
                    let whole = self.ref_box(RefBox::Border, own, style, nodes, cx);
                    let clip = nth(&r.mask_clip, i).unwrap_or(Some(RefBox::Border)).map(|c| self.ref_box(c, own, style, nodes, cx));
                    (self.mask_tiles(style, i, image, &origin, &clip.unwrap_or(whole), clip.is_some(), cx), mode.unwrap_or(false))
                }
            };
            total = Some(match total {
                None => (layer, luminance),
                Some(below) => {
                    // Warstwy łączą się alfą, więc jasność trzeba na nią najpierw zamienić.
                    let alpha = |(nodes, luminance): (Vec<Node>, bool)| {
                        if !luminance {
                            return nodes;
                        }
                        let all = white(Path::rect(-1e5, -1e5, 2e5, 2e5, 0.0, 0.0), IDENTITY, false);
                        vec![Node::Group { nodes: vec![all], opacity: 1.0, mask: Some((nodes, true)) }]
                    };
                    let (mut below, layer) = (alpha(below), alpha((layer, luminance)));
                    if nth(&r.mask_composite, i) == Some(Composite::Intersect) {
                        (vec![Node::Group { nodes: layer, opacity: 1.0, mask: Some((below, false)) }], false)
                    } else {
                        below.extend(layer);
                        (below, false)
                    }
                }
            });
        }
        total
    }

    /// Warstwa maski z obrazu albo gradientu ułożonego w `origin`, widoczna w obszarze `area`.
    #[allow(clippy::too_many_arguments)]
    fn mask_tiles(&mut self, style: &Style, i: usize, image: &style::Image, origin: &Rect, area: &Rect, cut: bool, cx: &Cx) -> Vec<Node> {
        /// Drobniejszy wzór i tak zlewa się w jedną barwę.
        const MANY: f32 = 2000.0;
        let r = &style.rare;
        let picture = if let style::Image::Url(u) = image { (self.images)(u) } else { None };
        if picture.is_none() && matches!(image, style::Image::Url(_)) {
            return vec![];
        }
        let natural = picture.as_ref().map(Picture::natural).unwrap_or_default();
        let tiles = Tiles { position: &r.mask_position, size: &r.mask_size, repeat: &r.mask_repeat, attach: &None, near: false, zoom: r.zoomed };
        let Some((tile, tiling)) = tiles.place(i, &natural, origin) else { return vec![] };
        // Numery powtórzeń, które zachodzą na widoczny obszar.
        let span = |on: bool, start: f32, step: f32, from: f32, to: f32| if on { (((from - start) / step).floor(), ((to - start) / step).ceil()) } else { (0.0, 1.0) };
        let (step_x, step_y) = (tile.w() + tiling.gap.0, tile.h() + tiling.gap.1);
        let (xs, ys) = (span(tiling.repeat.0, tile.x0, step_x, area.x0, area.x1), span(tiling.repeat.1, tile.y0, step_y, area.y0, area.y1));
        if (xs.1 - xs.0) * (ys.1 - ys.0) > MANY {
            return vec![];
        }
        let ramp = if let style::Image::Gradient(g) = image { Some(Arc::new(Ramp::new(g, style.color, tile.w(), tile.h(), 1.0))) } else { None };
        let mut out = Vec::new();
        for y in ys.0 as i32..ys.1 as i32 {
            for x in xs.0 as i32..xs.1 as i32 {
                let matrix = mul(&cx.matrix, &[1.0, 0.0, 0.0, 1.0, tile.x0 + x as f32 * step_x, tile.y0 + y as f32 * step_y]);
                out.push(match (&picture, &ramp) {
                    (Some(p), _) => Node::Image { picture: p.clone(), size: (tile.w(), tile.h()), matrix },
                    (None, Some(ramp)) => {
                        let path = Path::rect(0.0, 0.0, tile.w(), tile.h(), 0.0, 0.0);
                        Node::Path { path, matrix, even_odd: false, crisp: false, stroke: None, fill: Fill::Ramp(ramp.clone(), 1.0, IDENTITY) }
                    }
                    _ => continue,
                });
            }
        }
        self.budget = self.budget.saturating_sub(out.len());
        let place = mul(&cx.matrix, &[1.0, 0.0, 0.0, 1.0, area.x0, area.y0]);
        let mut shown = Vec::new();
        clip_to(out, (area.w(), area.h()), place, cut, &mut shown);
        shown
    }

    pub(crate) fn clip_shapes(&mut self, c: NodeId, area: &Rect, cx: &Cx, out: &mut Vec<Node>) {
        let style = self.own_style(c);
        let relative = self.attr(c, "clipPathUnits") == Some("objectBoundingBox");
        let base = if relative { mul(&cx.matrix, &unit(area)) } else { cx.matrix };
        let matrix = self.own_transform(c, "g", &style, cx).map_or(base, |t| mul(&base, &t));
        let inner = Cx { matrix, size: if relative { (1.0, 1.0) } else { cx.size }, mode: Mode::Clip };
        let mut shapes = Vec::new();
        self.children(c, &style, &inner, &mut shapes);
        self.effects(None, &style, &inner, shapes, out);
    }

    pub(crate) fn mask_content(&mut self, m: NodeId, area: &Rect, cx: &Cx, out: &mut Vec<Node>) {
        let style = self.own_style(m);
        let relative = self.attr(m, "maskUnits") != Some("userSpaceOnUse");
        let boxed = Cx { matrix: mul(&cx.matrix, &unit(area)), size: (1.0, 1.0), mode: Mode::Paint };
        let base = if relative { &boxed } else { cx };
        let get = |name, axis, d: f32| self.length(m, name, &style, base, axis).unwrap_or(d * percent_base(base.size, axis));
        let (x, y, w, h) = (get("x", 0, -0.1), get("y", 1, -0.1), get("width", 0, 1.2), get("height", 1, 1.2));
        let inner = if self.attr(m, "maskContentUnits") == Some("objectBoundingBox") { &boxed } else { cx };
        let mut nodes = Vec::new();
        self.children(m, &style, inner, &mut nodes);
        // Maska elementu `<mask>` i jego przezroczystość też się liczą.
        let mut shown = Vec::new();
        self.effects(None, &style, inner, nodes, &mut shown);
        if w > 0.0 && h > 0.0 {
            clip_to(shown, (w, h), mul(&base.matrix, &[1.0, 0.0, 0.0, 1.0, x, y]), true, out);
        }
    }
}
