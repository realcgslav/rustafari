//! `<filter>`: elementy `fe…` zamienione na kroki, które wykonuje rasteryzator.

use crate::{Builder, Cx, Mode, is, number, paint::faded, percent_base};
use rf_css::{
    Color, Style,
    color::Paint,
    style::{Blend, Tint},
};
use rf_dom::{NodeId, Ns};
use rf_render::{
    HEAVY, IDENTITY, Rect,
    graph::{Border, Compose, Curve, Graph, Input, Kernel, Kind, Lamp, Noise, Program, Source, Step},
};
use std::{collections::HashMap, rc::Rc, sync::Arc};

/// Jednostki miar filtra albo jego kroków.
struct Units {
    /// Prostokąt, którego ułamkami są miary. Bez niego są w układzie elementu.
    boxed: Option<Rect>,
    /// Podstawa procentów.
    size: (f32, f32),
}

impl Units {
    fn new(boxed: bool, area: &Rect, size: (f32, f32)) -> Units {
        if boxed { Units { boxed: Some(*area), size: (1.0, 1.0) } } else { Units { boxed: None, size } }
    }

    /// Długość wzdłuż osi.
    fn span(&self, v: f32, axis: usize) -> f32 {
        self.boxed.map_or(v, |b| v * percent_base((b.w(), b.h()), axis))
    }

    fn at(&self, v: f32, axis: usize) -> f32 {
        self.span(v, axis) + self.boxed.map_or(0.0, |b| if axis == 0 { b.x0 } else { b.y0 })
    }
}

impl<'a> Builder<'a> {
    /// Filtr dla elementu o prostokącie `area` w oknie o rozmiarze `size`. `tainted` mówi, czy obraz elementu coś zdradza.
    pub(crate) fn program_for(&mut self, url: &str, area: &Rect, size: (f32, f32), tainted: bool) -> Option<Program> {
        let f = self.target(url, "filter")?;
        // Piksele filtra kosztują więcej niż ścieżki, więc rysunek z nim warto zapamiętać.
        self.budget = self.budget.saturating_sub(HEAVY);
        self.guarded(f, |this| this.program(f, area, size, tainted))
    }

    fn number(&self, n: NodeId, name: &str) -> Option<f32> {
        number::Numbers::new(self.attr(n, name)?).next()
    }

    /// Jedna lub dwie liczby. Druga domyślnie powtarza pierwszą.
    fn twice(&self, n: NodeId, name: &str) -> Option<(f32, f32)> {
        let mut v = number::Numbers::new(self.attr(n, name)?);
        let x = v.next()?;
        Some((x, v.next().unwrap_or(x)))
    }

    /// Prostokąt z atrybutów. Brakujące miary bierze z `or`.
    fn region(&self, n: NodeId, s: &Style, u: &Units, or: &Rect) -> Rect {
        let get = |name, axis| number::length(self.attr(n, name)?, s.font_size, percent_base(u.size, axis));
        let x = get("x", 0).map_or(or.x0, |v| u.at(v, 0));
        let y = get("y", 1).map_or(or.y0, |v| u.at(v, 1));
        let side = |name, axis, or: f32| get(name, axis).filter(|v| *v >= 0.0).map_or(or, |v| u.span(v, axis));
        Rect::new(x, y, side("width", 0, or.w()), side("height", 1, or.h()))
    }

    fn program(&mut self, f: NodeId, area: &Rect, size: (f32, f32), tainted: bool) -> Program {
        let style = self.own_style(f);
        let units = Units::new(self.attr(f, "filterUnits") != Some("userSpaceOnUse"), area, size);
        let base = units.boxed.unwrap_or(Rect::new(0.0, 0.0, size.0, size.1));
        let (w, h) = (base.w() / 10.0, base.h() / 10.0);
        let region = self.region(f, &style, &units, &base.grow([h, w, h, w]));
        let units = Units::new(self.attr(f, "primitiveUnits") == Some("objectBoundingBox"), area, size);
        let mut plan = Plan { units, region, steps: vec![], names: HashMap::new(), images: vec![], source: tainted, tainted: vec![] };
        let doc = self.doc;
        for n in doc.children(f).filter(|&n| doc.ns(n) == Some(Ns::Svg)) {
            self.step(n, &mut plan);
        }
        Program { graph: Arc::new(Graph { region, steps: plan.steps }), images: plan.images.into(), tainted: plan.tainted.last().is_some_and(|t| *t) }
    }

    fn step(&mut self, n: NodeId, plan: &mut Plan<'a>) {
        let doc = self.doc;
        let tag = doc.tag(n).unwrap_or_default();
        let s = self.own_style(n);
        let u = &plan.units;
        let kids = |tag: &'static str| doc.children(n).filter(move |&c| is(doc, c, tag));
        let input = |name| plan.input(doc.attr(n, name));
        let one = |name, or: f32| self.number(n, name).unwrap_or(or);
        let pair = |name, or: f32| self.twice(n, name).map_or((u.span(or, 0), u.span(or, 1)), |(x, y)| (u.span(x, 0), u.span(y, 1)));
        let flood = || faded(s.rare.flood_color.resolve(s.color), s.rare.flood_opacity);
        // Ujemne rozmycie nic nie robi, tak jak zerowe.
        let blur = |or| Some(pair("stdDeviation", or)).filter(|v| v.0 >= 0.0 && v.1 >= 0.0).unwrap_or_default();
        let empty = || (Kind::Merge, vec![]);
        let (kind, inputs) = match tag {
            "feFlood" => (Kind::Flood(flood()), vec![]),
            "feMerge" => (Kind::Merge, kids("feMergeNode").map(|c| plan.input(doc.attr(c, "in"))).collect()),
            "feBlend" => {
                let mode = doc.attr(n, "mode").and_then(|m| Blend::TABLE.iter().find(|b| b.0 == m)).map_or(Blend::Normal, |b| b.1);
                (Kind::Blend(mode), vec![input("in"), input("in2")])
            }
            "feComposite" => {
                let k = |name| one(name, 0.0);
                let how = match doc.attr(n, "operator") {
                    Some("in") => Compose::In,
                    Some("out") => Compose::Out,
                    Some("atop") => Compose::Atop,
                    Some("xor") => Compose::Xor,
                    Some("lighter") => Compose::Lighter,
                    Some("arithmetic") => Compose::Arithmetic(k("k1"), k("k2"), k("k3"), k("k4")),
                    _ => Compose::Over,
                };
                (Kind::Composite(how), vec![input("in"), input("in2")])
            }
            "feColorMatrix" => (Kind::Matrix(color_matrix(doc.attr(n, "type"), doc.attr(n, "values"))), vec![input("in")]),
            "feComponentTransfer" => {
                let curve = |tag| kids(tag).last().map_or(Curve::Same, |c| self.curve(c));
                (Kind::Transfer([curve("feFuncR"), curve("feFuncG"), curve("feFuncB"), curve("feFuncA")]), vec![input("in")])
            }
            "feGaussianBlur" => {
                let (x, y) = blur(0.0);
                (Kind::Blur(x, y), vec![input("in")])
            }
            "feOffset" => (Kind::Offset(u.span(one("dx", 0.0), 0), u.span(one("dy", 0.0), 1)), vec![input("in")]),
            "feMorphology" => {
                let (x, y) = Some(pair("radius", 0.0)).filter(|v| v.0 >= 0.0 && v.1 >= 0.0).unwrap_or_default();
                (Kind::Morphology { x, y, dilate: doc.attr(n, "operator") == Some("dilate") }, vec![input("in")])
            }
            "feConvolveMatrix" => self.kernel(n).map_or_else(empty, |k| (Kind::Convolve(k.into()), vec![input("in")])),
            "feDisplacementMap" => {
                let channel = |name| match doc.attr(n, name) {
                    Some("R") => 0,
                    Some("G") => 1,
                    Some("B") => 2,
                    _ => 3,
                };
                (Kind::Displace { scale: u.span(one("scale", 0.0), 2), by: [channel("xChannelSelector"), channel("yChannelSelector")] }, vec![input("in"), input("in2")])
            }
            "feDiffuseLighting" | "feSpecularLighting" => {
                let shine = (tag == "feSpecularLighting").then(|| one("specularExponent", 1.0).clamp(1.0, 128.0));
                let strength = one(if shine.is_some() { "specularConstant" } else { "diffuseConstant" }, 1.0).max(0.0);
                let color = s.rare.lighting_color.resolve(s.color);
                let source = doc.children(n).find_map(|c| self.light(c, u));
                source.map_or_else(empty, |source| (Kind::Light(Lamp { color, height: one("surfaceScale", 1.0), strength, shine, source }.into()), vec![input("in")]))
            }
            "feTurbulence" => {
                let frequency = self.twice(n, "baseFrequency").filter(|f| f.0 >= 0.0 && f.1 >= 0.0).unwrap_or_default();
                // Ułamki komórki prostokąta zamieniają się na piksele, a częstotliwość to ich odwrotność.
                let frequency = plan.units.boxed.map_or(frequency, |b| (frequency.0 / b.w().max(1e-6), frequency.1 / b.h().max(1e-6)));
                let noise = Noise {
                    frequency,
                    // Dalsze oktawy są słabsze niż jeden odcień.
                    octaves: one("numOctaves", 1.0).clamp(0.0, 10.0) as u32,
                    seed: one("seed", 0.0) as i32,
                    fractal: doc.attr(n, "type") == Some("fractalNoise"),
                    stitch: doc.attr(n, "stitchTiles") == Some("stitch"),
                };
                (Kind::Noise(noise.into()), vec![])
            }
            "feTile" => (Kind::Tile, vec![input("in")]),
            "feImage" => (Kind::Image(plan.images.len()), vec![]),
            // Cień to kilka zwykłych kroków. Tylko ostatni ogranicza podany obszar.
            "feDropShadow" => {
                let (source, (x, y)) = (input("in"), blur(2.0));
                let offset = (u.span(one("dx", 2.0), 0), u.span(one("dy", 2.0), 1));
                let linear = s.rare.filter_linear;
                let color = flood();
                let at = plan.steps.len();
                let whole = Rect::ALL;
                let mut push = |kind, inputs| plan.steps.push(Step { kind, inputs, area: whole, linear });
                push(Kind::Blur(x, y), vec![source]);
                push(Kind::Offset(offset.0, offset.1), vec![Input::Step(at)]);
                push(Kind::Flood(color), vec![]);
                push(Kind::Composite(Compose::In), vec![Input::Step(at + 2), Input::Step(at + 1)]);
                (Kind::Merge, vec![Input::Step(at + 3), source])
            }
            _ => return,
        };
        // Bez podanego obszaru krok zajmuje tyle, co jego wejścia, a gdy ich nie ma, cały obszar filtra.
        let own = |i: &Input| if let Input::Step(i) = i { plan.steps[*i].area } else { plan.region };
        let apart = tag == "feTile" || tag == "feDropShadow";
        let around = inputs.iter().map(own).reduce(|a, b| a.or(&b)).filter(|_| !apart).unwrap_or(plan.region);
        let area = self.region(n, &s, &plan.units, &around);
        if tag == "feImage" {
            let nodes = self.source_image(n, &area, plan.units.size);
            plan.images.push(nodes);
        }
        // Mapa przesunięć pokazałaby stronie kolory, które mają zostać ukryte, więc wtedy obraz się nie zmienia.
        let own = match tag {
            "feFlood" | "feDropShadow" => &s.rare.flood_color,
            "feDiffuseLighting" | "feSpecularLighting" => &s.rare.lighting_color,
            _ => &Paint::Color(Color::BLACK),
        };
        let own = !matches!(own, Paint::Color(_));
        plan.tainted.resize(plan.steps.len(), own);
        let secret = |i: &Input| if let Input::Step(i) = i { plan.tainted[*i] } else { plan.source };
        let tainted = own || inputs.iter().any(secret);
        let (kind, inputs) = if matches!(kind, Kind::Displace { .. }) && secret(&inputs[1]) { (Kind::Merge, vec![inputs[0]]) } else { (kind, inputs) };
        plan.tainted.push(tainted);
        if let Some(name) = doc.attr(n, "result") {
            plan.names.insert(name.trim(), plan.steps.len());
        }
        plan.steps.push(Step { kind, inputs, area, linear: s.rare.filter_linear });
    }

    fn curve(&self, n: NodeId) -> Curve {
        let get = |name, or| self.number(n, name).unwrap_or(or);
        let table = || self.attr(n, "tableValues").map(|v| number::Numbers::new(v).collect::<Vec<_>>()).filter(|v| !v.is_empty());
        match self.attr(n, "type") {
            Some("table") => table().map_or(Curve::Same, Curve::Table),
            Some("discrete") => table().map_or(Curve::Same, Curve::Steps),
            Some("linear") => Curve::Linear(get("slope", 1.0), get("intercept", 0.0)),
            Some("gamma") => Curve::Gamma(get("amplitude", 1.0), get("exponent", 1.0), get("offset", 0.0)),
            _ => Curve::Same,
        }
    }

    /// Jądro splotu. `None`, gdy atrybuty do siebie nie pasują.
    fn kernel(&self, n: NodeId) -> Option<Kernel> {
        let (x, y) = self.twice(n, "order").unwrap_or((3.0, 3.0));
        // Większe jądro liczyłoby się zbyt długo.
        let side = |v: f32| (v.fract() == 0.0 && (1.0..=64.0).contains(&v)).then_some(v as usize);
        let size = (side(x)?, side(y)?);
        let mut values: Vec<f32> = number::Numbers::new(self.attr(n, "kernelMatrix")?).collect();
        if values.len() != size.0 * size.1 {
            return None;
        }
        let total: f32 = values.iter().sum();
        let by = self.number(n, "divisor").filter(|d| *d != 0.0).unwrap_or(if total == 0.0 { 1.0 } else { total });
        values.iter_mut().for_each(|v| *v /= by);
        let target = |name, size: usize| match self.number(n, name) {
            Some(v) => (v >= 0.0 && (v as usize) < size).then_some(v as usize),
            None => Some(size / 2),
        };
        Some(Kernel {
            size,
            values,
            target: (target("targetX", size.0)?, target("targetY", size.1)?),
            bias: self.number(n, "bias").unwrap_or(0.0),
            border: match self.attr(n, "edgeMode") {
                Some("wrap") => Border::Wrap,
                Some("none") => Border::None,
                _ => Border::Duplicate,
            },
            keep_alpha: self.attr(n, "preserveAlpha") == Some("true"),
        })
    }

    fn light(&self, n: NodeId, u: &Units) -> Option<Source> {
        let get = |name| self.number(n, name).unwrap_or(0.0);
        let point = |x, y, z| [u.at(get(x), 0), u.at(get(y), 1), u.span(get(z), 2)];
        Some(match self.doc.tag(n)? {
            "feDistantLight" => {
                let ((sin, cos), (up, along)) = (get("azimuth").to_radians().sin_cos(), get("elevation").to_radians().sin_cos());
                Source::Distant([cos * along, sin * along, up])
            }
            "fePointLight" => Source::Point(point("x", "y", "z")),
            "feSpotLight" => Source::Spot {
                at: point("x", "y", "z"),
                to: point("pointsAtX", "pointsAtY", "pointsAtZ"),
                focus: self.number(n, "specularExponent").unwrap_or(1.0).clamp(1.0, 128.0),
                cone: self.number(n, "limitingConeAngle").map_or(0.0, |a| a.abs().min(90.0).to_radians().cos()),
            },
            _ => return None,
        })
    }

    /// Obraz z pliku wpasowany w `area` albo element tego samego dokumentu w jego własnym miejscu.
    fn source_image(&mut self, n: NodeId, area: &Rect, size: (f32, f32)) -> Vec<rf_render::Node> {
        let mut out = Vec::new();
        let cx = Cx { matrix: IDENTITY, size, mode: Mode::Paint };
        if self.href(n).is_some_and(|h| h.starts_with('#')) {
            if let Some(t) = self.linked(n) {
                let parent = self.doc.parent(t).filter(|&p| p != NodeId::ROOT).map(|p| self.own_style(p)).unwrap_or_else(|| Rc::new(Style::default()));
                self.guarded(t, |this| this.reuse(t, &parent, (0.0, 0.0), (None, None), &cx, &mut out));
            }
        } else if let Some(picture) = self.href(n).and_then(self.images) {
            self.fitted(n, picture, area, &cx, &mut out);
        }
        out
    }
}

/// Filtr w trakcie składania.
struct Plan<'a> {
    units: Units,
    region: Rect,
    steps: Vec<Step>,
    /// Kroki nazwane przez `result`.
    names: HashMap<&'a str, usize>,
    images: Vec<Vec<rf_render::Node>>,
    /// Czy z obrazu elementu i z wyniku każdego kroku da się odczytać kolor `currentColor`.
    source: bool,
    tainted: Vec<bool>,
}

impl Plan<'_> {
    /// Brak nazwy i nazwa, której nie ma, oznaczają poprzedni krok.
    fn input(&self, name: Option<&str>) -> Input {
        match name.map(str::trim) {
            Some("SourceGraphic") => Input::Source,
            Some("SourceAlpha") => Input::Alpha,
            name => name.and_then(|n| self.names.get(n).copied()).or(self.steps.len().checked_sub(1)).map_or(Input::Source, Input::Step),
        }
    }
}

fn color_matrix(kind: Option<&str>, values: Option<&str>) -> [[f32; 5]; 4] {
    let v: Vec<f32> = values.map(|v| number::Numbers::new(v).collect()).unwrap_or_default();
    let first = |tint: Tint, or| tint.matrix(if let [v] = v[..] { v } else { or });
    match kind {
        Some("saturate") => first(Tint::Saturate, 1.0),
        Some("hueRotate") => first(Tint::HueRotate, 0.0),
        Some("luminanceToAlpha") => {
            let mut m = [[0.0; 5]; 4];
            m[3] = [0.2125, 0.7154, 0.0721, 0.0, 0.0];
            m
        }
        _ if v.len() == 20 => std::array::from_fn(|i| std::array::from_fn(|j| v[i * 5 + j])),
        _ => Tint::Saturate.matrix(1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macierz_z_atrybutu() {
        let same = Tint::Saturate.matrix(1.0);
        assert_eq!(color_matrix(None, Some("1 2 3")), same);
        assert_eq!(color_matrix(Some("saturate"), None), same);
        assert_eq!(color_matrix(Some("luminanceToAlpha"), None)[3][1], 0.7154);
        assert_eq!(color_matrix(Some("matrix"), Some("0 1 0 0 0  1 0 0 0 0  0 0 1 0 0  0 0 0 1 0"))[0][1], 1.0);
    }
}
