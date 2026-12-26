//! Stany pośrednie i dodawanie wartości obliczonych.

use crate::{
    color::{Color, Paint},
    counter::Numbering,
    font,
    anchor::{Order, Reach, Target, Try, Visibility, Zone},
    gaps::{Beside, Cut, Run},
    space,
    style::*,
    timing::Easing,
    values::{Calc, Len},
};
use std::rc::Rc;

/// To, od czego zależy mieszanie: kolory tekstu obu stron i nazwa właściwości.
pub(crate) struct Mixer<'a> {
    pub from: Color,
    pub to: Color,
    pub name: &'a str,
    /// `accumulate`: funkcje tego samego rodzaju sumują się, zamiast stać jedna za drugą.
    pub gather: bool,
}

impl Mixer<'_> {
    /// Krzywa czasu może wyjść poza zakres, w którym wartość ma sens.
    fn fit(&self, v: f32) -> f32 {
        match self.name {
            "opacity" | "shape-image-threshold" | "fill-opacity" | "stroke-opacity" | "stop-opacity" => v.clamp(0.0, 1.0),
            "outline-offset" | "letter-spacing" | "word-spacing" | "text-underline-offset" | "dominant-baseline" | "clip" => v,
            _ => v.max(0.0),
        }
    }

    fn fit_len(&self, l: Len) -> Len {
        let n = self.name;
        let signed = ["margin", "top", "right", "bottom", "left", "text-indent", "background-position", "mask-position", "object-position", "perspective-origin", "transform-origin", "vertical-align", "stroke-dashoffset", "clip-path", "shape-outside", "offset-", "column-rule-inset", "row-rule-inset", "text-decoration-inset"];
        match l {
            Len::Linear { px, pct: 0.0 } if px < 0.0 && !signed.iter().any(|p| n.starts_with(p)) => Len::ZERO,
            Len::Linear { px: 0.0, pct } if pct < 0.0 && !signed.iter().any(|p| n.starts_with(p)) => Len::ZERO,
            l => l,
        }
    }
}

/// Wartość, która może mieć stany pośrednie. Domyślnie da się ją tylko przełączyć.
pub(crate) trait Mix: Sized + Clone + PartialEq {
    fn mix(&self, _to: &Self, _t: f32, _k: &Mixer) -> Option<Self> {
        None
    }

    /// `self` nałożone na `under`.
    fn pile(&self, _under: &Self, _k: &Mixer) -> Option<Self> {
        None
    }

    /// Wartość tego samego rodzaju, która znaczy to samo co brak wartości, np. pusta lista cieni.
    fn neutral(&self) -> Option<Self> {
        None
    }

    /// The value with every length `k` times larger. Percentages and plain numbers stay.
    fn grown(&self, _k: f32) -> Self {
        self.clone()
    }

    /// Element, którym liczy się lista bez wartości.
    fn initial() -> Option<Self> {
        None
    }

    /// Stan pośredni list. Domyślnie muszą mieć tę samą długość.
    fn lists(a: &[Self], b: &[Self], t: f32, k: &Mixer) -> Option<Vec<Self>> {
        (a.len() == b.len()).then(|| a.iter().zip(b).map(|(a, b)| a.mix(b, t, k)).collect())?
    }

    /// Lista `top` dołożona do `under`.
    fn join(_under: &[Self], _top: &[Self], _k: &Mixer) -> Option<Vec<Self>> {
        None
    }
}

macro_rules! discrete {
    ($($t:ty)*) => { $(impl Mix for $t {})* };
}

discrete! {
    u8 Rc<str> Box<str> TextAlign TextTransform TextJustify Hyphens WhiteSpace WordBreak LineBreak OverflowWrap Cursor ListStyle WritingMode Display Position Float Clear Overflow BorderStyle LineStyle FlexDirection FlexWrap
    Align GridLine Lanes Rendering ObjectFit Content LineCap LineJoin TextAnchor Pointing WrapStyle Numbering TextOrientation Image Attach Repeat BgBox RefBox Blend Composite Break UnicodeBidi ContainerType TransformBox Contain Emphasis UnderlineAt SkipSpaces
    TextEdge TextTrim Sink Continue Target Rc<Reach> Zone Visibility Try Order Rc<Style> Cut Beside Run<BorderStyle>
    font::Alternate font::FontPalette font::Palette Direction FillMode Stacking Easing Vec<Box<str>> crate::timeline::Axis crate::timeline::Line crate::timeline::Edge
}

fn mid(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl Mix for f32 {
    fn mix(&self, to: &f32, t: f32, k: &Mixer) -> Option<f32> {
        Some(k.fit(mid(*self, *to, t)))
    }
    fn pile(&self, under: &f32, k: &Mixer) -> Option<f32> {
        Some(k.fit(self + under))
    }
}

impl Mix for Ratio {
    fn mix(&self, to: &Ratio, t: f32, _: &Mixer) -> Option<Ratio> {
        let log = |r: &Ratio| Some((r.size.0 / r.size.1).ln()).filter(|v| v.is_finite());
        (self.auto == to.auto).then_some(())?;
        Some(Ratio { size: (mid(log(self)?, log(to)?, t).exp(), 1.0), ..*self })
    }
}

impl Mix for Hint {
    fn grown(&self, k: f32) -> Hint {
        Hint { size: self.size.map(|v| v * k), ..*self }
    }
    fn mix(&self, to: &Hint, t: f32, k: &Mixer) -> Option<Hint> {
        (self.auto == to.auto).then_some(())?;
        Some(Hint { size: Some(self.size?.mix(&to.size?, t, k)?), ..*self })
    }
}

impl Mix for bool {
    fn mix(&self, to: &bool, t: f32, k: &Mixer) -> Option<bool> {
        // Element jest widoczny przez cały czas przejścia między `hidden` i `visible`.
        (k.name == "visibility").then_some(if t <= 0.0 { *self } else if t >= 1.0 { *to } else { *self || *to })
    }
}

impl Mix for u16 {
    fn mix(&self, to: &u16, t: f32, k: &Mixer) -> Option<u16> {
        (*self as i32).mix(&(*to as i32), t, k).map(|v| v.clamp(1, u16::MAX as i32) as u16)
    }
}

impl Mix for font::Adjust {
    fn mix(&self, to: &Self, t: f32, k: &Mixer) -> Option<Self> {
        (self.0 == to.0).then(|| Some(font::Adjust(self.0, Some(self.1?.mix(&to.1?, t, k)?))))?
    }
}

impl Mix for i32 {
    fn mix(&self, to: &i32, t: f32, _: &Mixer) -> Option<i32> {
        Some((mid(*self as f32, *to as f32, t) + 0.5).floor() as i32)
    }
    fn pile(&self, under: &i32, _: &Mixer) -> Option<i32> {
        Some(self.saturating_add(*under))
    }
}

impl Mix for u32 {
    fn mix(&self, to: &u32, t: f32, k: &Mixer) -> Option<u32> {
        // Zero oznacza brak ograniczenia, a nie liczbę.
        (*self > 0 && *to > 0).then(|| (*self as i32).mix(&(*to as i32), t, k).map(|v| v.max(1) as u32))?
    }
}

impl Mix for Color {
    fn mix(&self, to: &Color, t: f32, _: &Mixer) -> Option<Color> {
        // Składowe mieszają się przemnożone przez alfę, więc przejście do przezroczystości nie ciemnieje.
        let (p, q) = (self.a as f32, to.a as f32);
        let a = mid(p, q, t).clamp(0.0, 255.0);
        let f = |x: u8, y: u8| if a > 0.0 { (mid(x as f32 * p, y as f32 * q, t) / a).round().clamp(0.0, 255.0) as u8 } else { 0 };
        Some(Color { r: f(self.r, to.r), g: f(self.g, to.g), b: f(self.b, to.b), a: a.round() as u8 })
    }
    fn pile(&self, under: &Color, _: &Mixer) -> Option<Color> {
        let a = (self.a as f32 + under.a as f32).min(255.0);
        let f = |x: u8, y: u8| if a > 0.0 { ((x as f32 * self.a as f32 + y as f32 * under.a as f32) / a).round().min(255.0) as u8 } else { 0 };
        Some(Color { r: f(self.r, under.r), g: f(self.g, under.g), b: f(self.b, under.b), a: a as u8 })
    }
}

impl Mix for Paint {
    fn mix(&self, to: &Paint, t: f32, k: &Mixer) -> Option<Paint> {
        if self == to { Some(*self) } else { self.resolve(k.from).mix(&to.resolve(k.to), t, k).map(Paint::Color) }
    }
    fn pile(&self, under: &Paint, k: &Mixer) -> Option<Paint> {
        self.resolve(k.from).pile(&under.resolve(k.to), k).map(Paint::Color)
    }
}

impl Mix for Len {
    fn mix(&self, to: &Len, t: f32, k: &Mixer) -> Option<Len> {
        Some(k.fit_len(self.toward(to, t)))
    }
    fn pile(&self, under: &Len, k: &Mixer) -> Option<Len> {
        Some(k.fit_len(under.clone().add(self.clone())))
    }
    fn initial() -> Option<Len> {
        Some(Len::ZERO)
    }
    fn grown(&self, k: f32) -> Len {
        match self {
            Len::Linear { px, pct } => Len::Linear { px: px * k, pct: *pct },
            Len::Calc(c) => Len::Calc(Rc::new(match &**c {
                Calc::Min(v) => Calc::Min(v.iter().map(|l| l.grown(k)).collect()),
                Calc::Max(v) => Calc::Max(v.iter().map(|l| l.grown(k)).collect()),
                Calc::Sum(a, b) => Calc::Sum(a.grown(k), b.grown(k)),
                Calc::Mul(a, n) => Calc::Mul(a.grown(k), *n),
                c => c.clone(),
            })),
        }
    }
}

/// Wyliczenia, w których mieszają się tylko warianty z liczbą.
macro_rules! variants {
    ($($t:ident $([$g:ident])? { $($v:ident($($a:ident $b:ident),*))* })*) => { $(
        impl Mix for $t {
            fn mix(&self, to: &$t, t: f32, k: &Mixer) -> Option<$t> {
                match (self, to) {
                    $(($t::$v($($a),*), $t::$v($($b),*)) => Some($t::$v($($a.mix($b, t, k)?),*)),)*
                    (a, b) => (a == b).then(|| a.clone()),
                }
            }
            fn pile(&self, under: &$t, k: &Mixer) -> Option<$t> {
                match (self, under) {
                    $(($t::$v($($a),*), $t::$v($($b),*)) => Some($t::$v($($a.pile($b, k)?),*)),)*
                    _ => None,
                }
            }
            #[allow(unreachable_patterns)]
            fn grown(&self, k: f32) -> $t {
                match self {
                    $($t::$g(v) => $t::$g(v * k),)?
                    $($t::$v($($a),*) => $t::$v($($a.grown(k)),*),)*
                    a => a.clone(),
                }
            }
        }
    )* };
}

variants! {
    LineHeight [Px] { Number(a b) Px(a b) }
    BgSize { Size(a b, c d) }
    EdgeWidth { Times(a b) Len(a b) }
    Track { Size(a b) Fr(a b) FitContent(a b) }
    Part { Track(a b) }
    Thickness [Px] { Px(a b) }
}

impl Mix for VAlign {
    fn mix(&self, to: &VAlign, t: f32, k: &Mixer) -> Option<VAlign> {
        // Linia bazowa to przesunięcie o zero.
        let len = |v: &VAlign| match v {
            VAlign::Baseline => Some(Len::ZERO),
            VAlign::Len(l) => Some(l.clone()),
            _ => None,
        };
        if self == to { Some(self.clone()) } else { len(self)?.mix(&len(to)?, t, k).map(VAlign::Len) }
    }
    fn pile(&self, under: &VAlign, k: &Mixer) -> Option<VAlign> {
        if let (VAlign::Len(a), VAlign::Len(b)) = (self, under) { a.pile(b, k).map(VAlign::Len) } else { None }
    }
    fn grown(&self, k: f32) -> VAlign {
        if let VAlign::Len(l) = self { VAlign::Len(l.grown(k)) } else { self.clone() }
    }
}

impl Mix for Size {
    fn mix(&self, to: &Size, t: f32, k: &Mixer) -> Option<Size> {
        // Dwa razy `auto` to brak zmiany, ale między `auto` a liczbą nie ma nic pośredniego.
        match (self, to) {
            (Size::Len(a), Size::Len(b)) => a.mix(b, t, k).map(Size::Len),
            (a, b) => (a == b).then(|| a.clone()),
        }
    }
    fn pile(&self, under: &Size, k: &Mixer) -> Option<Size> {
        if let (Size::Len(a), Size::Len(b)) = (self, under) { a.pile(b, k).map(Size::Len) } else { None }
    }
    fn grown(&self, k: f32) -> Size {
        if let Size::Len(l) = self { Size::Len(l.grown(k)) } else { self.clone() }
    }
}

impl Mix for Fill {
    fn mix(&self, to: &Fill, t: f32, k: &Mixer) -> Option<Fill> {
        if let (Fill::Paint(a), Fill::Paint(b)) = (self, to) { a.mix(b, t, k).map(Fill::Paint) } else { None }
    }
}

/// Listy, które powtarzają się aż do wspólnej wielokrotności długości.
fn cycle<T: Mix>(a: &[T], b: &[T], t: f32, k: &Mixer) -> Option<Vec<T>> {
    let whole = (1..=b.len()).map(|i| i * a.len()).find(|v| v % b.len() == 0)?;
    (whole <= 256).then(|| (0..whole).map(|i| a[i % a.len()].mix(&b[i % b.len()], t, k)).collect())?
}

/// Szerokości i kolory linii w odstępach. Pusta lista to wartość początkowa.
macro_rules! runs {
    ($($t:ty = $initial:expr),*) => { $(
        impl Mix for Run<$t> {
            fn mix(&self, to: &Self, t: f32, k: &Mixer) -> Option<Self> {
                (self.times == to.times).then_some(())?;
                Some(Run { times: self.times, values: cycle(&self.values, &to.values, t, k)?.into() })
            }
            fn lists(a: &[Self], b: &[Self], t: f32, k: &Mixer) -> Option<Vec<Self>> {
                let start = [Run { times: None, values: [$initial].into() }];
                let (a, b) = (if a.is_empty() { &start } else { a }, if b.is_empty() { &start } else { b });
                if a.iter().chain(b).any(|r| r.times == Some(0)) {
                    // Przy `repeat(auto)` pozycje liczą się od obu końców, więc listy muszą mieć ten sam układ.
                    return (a.len() == b.len()).then(|| a.iter().zip(b).map(|(a, b)| a.mix(b, t, k)).collect())?;
                }
                let flat = |l: &[Self]| -> Vec<$t> { l.iter().flat_map(|r| (0..r.times.unwrap_or(1)).flat_map(|_| r.values.iter().copied())).collect() };
                Some(cycle(&flat(a), &flat(b), t, k)?.into_iter().map(|v| Run { times: None, values: [v].into() }).collect())
            }
        }
    )* };
}

runs! { f32 = 3.0, Paint = Paint::Current }

impl<A: Mix, B: Mix> Mix for (A, B) {
    fn mix(&self, to: &(A, B), t: f32, k: &Mixer) -> Option<(A, B)> {
        Some((self.0.mix(&to.0, t, k)?, self.1.mix(&to.1, t, k)?))
    }
    fn pile(&self, under: &(A, B), k: &Mixer) -> Option<(A, B)> {
        Some((self.0.pile(&under.0, k)?, self.1.pile(&under.1, k)?))
    }
    fn lists(a: &[Self], b: &[Self], t: f32, k: &Mixer) -> Option<Vec<Self>> {
        // Listy położeń powtarzają się aż do wspólnej wielokrotności długości.
        let start: Vec<Self> = if a.is_empty() || b.is_empty() { vec![Self::initial()?] } else { Vec::new() };
        cycle(if a.is_empty() { &start } else { a }, if b.is_empty() { &start } else { b }, t, k)
    }
    fn initial() -> Option<(A, B)> {
        Some((A::initial()?, B::initial()?))
    }
    fn grown(&self, k: f32) -> (A, B) {
        (self.0.grown(k), self.1.grown(k))
    }
}

impl<T: Mix, const N: usize> Mix for [T; N] {
    fn mix(&self, to: &[T; N], t: f32, k: &Mixer) -> Option<[T; N]> {
        self.iter().zip(to).map(|(a, b)| a.mix(b, t, k)).collect::<Option<Vec<T>>>()?.try_into().ok()
    }
    fn pile(&self, under: &[T; N], k: &Mixer) -> Option<[T; N]> {
        self.iter().zip(under).map(|(a, b)| a.pile(b, k)).collect::<Option<Vec<T>>>()?.try_into().ok()
    }
    fn grown(&self, k: f32) -> [T; N] {
        self.each_ref().map(|v| v.grown(k))
    }
}

impl<T: Mix> Mix for Option<T> {
    fn mix(&self, to: &Option<T>, t: f32, k: &Mixer) -> Option<Option<T>> {
        match (self, to) {
            (None, None) => Some(None),
            (Some(a), Some(b)) => a.mix(b, t, k).map(Some),
            (Some(a), None) => a.mix(&a.neutral()?, t, k).map(Some),
            (None, Some(b)) => b.neutral()?.mix(b, t, k).map(Some),
        }
    }
    fn pile(&self, under: &Option<T>, k: &Mixer) -> Option<Option<T>> {
        match (self, under) {
            (None, None) => Some(None),
            // `none` nic nie dodaje, ale `auto` i `normal` zastępują wartość.
            (None, Some(b)) => b.neutral().map(|_| under.clone()),
            (Some(a), None) if a.neutral().is_some() => Some(self.clone()),
            (a, b) => a.as_ref()?.pile(b.as_ref()?, k).map(Some),
        }
    }
    fn grown(&self, k: f32) -> Option<T> {
        self.as_ref().map(|v| v.grown(k))
    }
}

impl<T: Mix, const N: usize> Mix for Rc<[T; N]> {
    fn mix(&self, to: &Self, t: f32, k: &Mixer) -> Option<Self> {
        (**self).mix(to, t, k).map(Rc::new)
    }

    fn pile(&self, under: &Self, k: &Mixer) -> Option<Self> {
        (**self).pile(under, k).map(Rc::new)
    }

    fn grown(&self, k: f32) -> Self {
        Rc::new((**self).grown(k))
    }
}

impl<T: Mix> Mix for Rc<[T]> {
    fn mix(&self, to: &Rc<[T]>, t: f32, k: &Mixer) -> Option<Rc<[T]>> {
        T::lists(self, to, t, k).map(Into::into)
    }
    fn pile(&self, under: &Rc<[T]>, k: &Mixer) -> Option<Rc<[T]>> {
        T::join(under, self, k).map(Into::into)
    }
    fn neutral(&self) -> Option<Rc<[T]>> {
        Some(Rc::new([]))
    }
    fn grown(&self, k: f32) -> Rc<[T]> {
        self.iter().map(|v| v.grown(k)).collect()
    }
}

/// Lista `top` za listą `under`. Przy sumowaniu elementy łączą się parami, o ile każda para jest tego samego rodzaju.
fn chain<T: Mix>(under: &[T], top: &[T], k: &Mixer) -> Option<Vec<T>> {
    let pairs = || under.iter().zip(top).map(|(u, t)| t.pile(u, k)).collect::<Option<Vec<T>>>();
    let Some(mut out) = k.gather.then(pairs).flatten() else { return Some([under, top].concat()) };
    let n = out.len();
    out.extend_from_slice(&under[n..]);
    out.extend_from_slice(&top[n..]);
    Some(out)
}

impl Mix for Shadow {
    fn mix(&self, to: &Shadow, t: f32, k: &Mixer) -> Option<Shadow> {
        (self.inset == to.inset).then_some(())?;
        let blur = mid(self.blur, to.blur, t).max(0.0);
        Some(Shadow { x: mid(self.x, to.x, t), y: mid(self.y, to.y, t), blur, spread: mid(self.spread, to.spread, t), color: self.color.mix(&to.color, t, k)?, inset: self.inset })
    }
    fn lists(a: &[Shadow], b: &[Shadow], t: f32, k: &Mixer) -> Option<Vec<Shadow>> {
        let none = |inset: bool| Shadow { x: 0.0, y: 0.0, blur: 0.0, spread: 0.0, color: Paint::Color(Color::TRANSPARENT), inset };
        let at = |l: &[Shadow], o: &[Shadow], i: usize| l.get(i).cloned().unwrap_or_else(|| none(o[i].inset));
        (0..a.len().max(b.len())).map(|i| at(a, b, i).mix(&at(b, a, i), t, k)).collect()
    }
    fn pile(&self, under: &Shadow, k: &Mixer) -> Option<Shadow> {
        let sum = |a: f32, b: f32| a + b;
        (self.inset == under.inset).then_some(())?;
        Some(Shadow { x: sum(self.x, under.x), y: sum(self.y, under.y), blur: sum(self.blur, under.blur), spread: sum(self.spread, under.spread), color: self.color.pile(&under.color, k)?, inset: self.inset })
    }
    fn grown(&self, k: f32) -> Shadow {
        Shadow { x: self.x * k, y: self.y * k, blur: self.blur * k, spread: self.spread * k, ..self.clone() }
    }
    fn join(under: &[Shadow], top: &[Shadow], k: &Mixer) -> Option<Vec<Shadow>> {
        chain(under, top, k)
    }
}

impl Mix for Filter {
    fn mix(&self, to: &Filter, t: f32, k: &Mixer) -> Option<Filter> {
        Some(match (self, to) {
            (Filter::Tint(a, v), Filter::Tint(b, w)) if a == b => {
                let v = mid(*v, *w, t);
                Filter::Tint(*a, match a {
                    Tint::HueRotate => v,
                    Tint::Brightness | Tint::Contrast | Tint::Saturate => v.max(0.0),
                    _ => v.clamp(0.0, 1.0),
                })
            }
            (Filter::Blur(a), Filter::Blur(b)) => Filter::Blur(mid(*a, *b, t).max(0.0)),
            (Filter::Shadow(a), Filter::Shadow(b)) => Filter::Shadow(a.mix(b, t, k)?),
            _ => return None,
        })
    }
    fn lists(a: &[Filter], b: &[Filter], t: f32, k: &Mixer) -> Option<Vec<Filter>> {
        let url = |f: &Filter| matches!(f, Filter::Url(_));
        if a.iter().chain(b).any(url) {
            return None;
        }
        let still = |f: &Filter| match f {
            Filter::Url(_) => f.clone(),
            Filter::Tint(k, _) => Filter::Tint(*k, matches!(k, Tint::Brightness | Tint::Contrast | Tint::Saturate | Tint::Opacity) as u8 as f32),
            Filter::Blur(_) => Filter::Blur(0.0),
            Filter::Shadow(_) => Filter::Shadow(Shadow { x: 0.0, y: 0.0, blur: 0.0, spread: 0.0, color: Paint::Color(Color::TRANSPARENT), inset: false }),
        };
        let at = |l: &[Filter], o: &[Filter], i: usize| l.get(i).cloned().unwrap_or_else(|| still(&o[i]));
        (0..a.len().max(b.len())).map(|i| at(a, b, i).mix(&at(b, a, i), t, k)).collect()
    }
    fn pile(&self, under: &Filter, k: &Mixer) -> Option<Filter> {
        Some(match (self, under) {
            (Filter::Tint(a, v), Filter::Tint(b, w)) if a == b => Filter::Tint(*a, match a {
                Tint::HueRotate => v + w,
                Tint::Brightness | Tint::Contrast | Tint::Saturate => (v + w - 1.0).max(0.0),
                Tint::Opacity => (v + w - 1.0).clamp(0.0, 1.0),
                _ => (v + w).clamp(0.0, 1.0),
            }),
            (Filter::Blur(a), Filter::Blur(b)) => Filter::Blur(a + b),
            (Filter::Shadow(a), Filter::Shadow(b)) => Filter::Shadow(a.pile(b, k)?),
            _ => return None,
        })
    }
    fn grown(&self, k: f32) -> Filter {
        match self {
            Filter::Blur(r) => Filter::Blur(r * k),
            Filter::Shadow(s) => Filter::Shadow(s.grown(k)),
            f => f.clone(),
        }
    }
    fn join(under: &[Filter], top: &[Filter], k: &Mixer) -> Option<Vec<Filter>> {
        chain(under, top, k)
    }
}

impl Mix for Transform {
    fn mix(&self, to: &Transform, t: f32, _: &Mixer) -> Option<Transform> {
        self.toward(to, t)
    }
    fn neutral(&self) -> Option<Transform> {
        Some(self.still())
    }
    fn lists(a: &[Transform], b: &[Transform], t: f32, _: &Mixer) -> Option<Vec<Transform>> {
        Some(space::lists(a, b, t))
    }
    fn grown(&self, k: f32) -> Transform {
        match self {
            Transform::Translate(x, y, z) => Transform::Translate(x.grown(k), y.grown(k), z * k),
            Transform::Perspective(d) => Transform::Perspective(d.map(|d| d * k)),
            Transform::Matrix([a, b, c, d, x, y]) => Transform::Matrix([*a, *b, *c, *d, x * k, y * k]),
            t => t.clone(),
        }
    }
    fn join(under: &[Transform], top: &[Transform], k: &Mixer) -> Option<Vec<Transform>> {
        chain(under, top, k)
    }
    fn pile(&self, under: &Transform, k: &Mixer) -> Option<Transform> {
        Some(match (under, self) {
            (Transform::Translate(a, b, c), Transform::Translate(x, y, z)) => Transform::Translate(a.clone().add(x.clone()), b.clone().add(y.clone()), c + z),
            (Transform::Scale(a), Transform::Scale(b)) => Transform::Scale(std::array::from_fn(|i| if k.gather { a[i] + b[i] - 1.0 } else { a[i] * b[i] })),
            (Transform::Skew(a), Transform::Skew(b)) if k.gather => Transform::Skew(space::pairs(a, b, |a, b| a + b)?),
            (Transform::Rotate(a, p), Transform::Rotate(b, q)) if a == b => Transform::Rotate(*a, p + q),
            (Transform::Rotate(a, p), Transform::Rotate(b, q)) => space::twice((a, *p), (b, *q)),
            _ => return None,
        })
    }
}

/// Punkt odniesienia przekształcenia: `x`, `y` i `z`.
impl Mix for (Len, Len, f32) {
    fn mix(&self, to: &Self, t: f32, _: &Mixer) -> Option<Self> {
        Some((self.0.toward(&to.0, t), self.1.toward(&to.1, t), mid(self.2, to.2, t)))
    }
    fn neutral(&self) -> Option<Self> {
        Some((Len::pct(0.5), Len::pct(0.5), 0.0))
    }
    fn grown(&self, k: f32) -> Self {
        (self.0.grown(k), self.1.grown(k), self.2 * k)
    }
    fn pile(&self, under: &Self, _: &Mixer) -> Option<Self> {
        Some((under.0.clone().add(self.0.clone()), under.1.clone().add(self.1.clone()), self.2 + under.2))
    }
}

/// Two figures of the same kind joined length by length. Radii never go below zero, and keywords in their place join with nothing.
fn joined(a: &Figure, b: &Figure, f: impl Fn(&Len, &Len) -> Len) -> Option<Figure> {
    let round = |a: &Len, b: &Len| match f(a, b) {
        Len::Linear { px, pct } if px <= 0.0 && pct <= 0.0 => Len::ZERO,
        l => l,
    };
    let pair = |a: &(Len, Len), b: &(Len, Len)| (f(&a.0, &b.0), f(&a.1, &b.1));
    let radius = |a: &Radius, b: &Radius| if let (Radius::Len(a), Radius::Len(b)) = (a, b) { Some(Radius::Len(round(a, b))) } else { None };
    Some(match (a, b) {
        (Figure::Inset(a, p), Figure::Inset(b, q)) => {
            Figure::Inset(std::array::from_fn(|i| f(&a[i], &b[i])), std::array::from_fn(|i| (round(&p[i].0, &q[i].0), round(&p[i].1, &q[i].1))))
        }
        (Figure::Ellipse { circle, rx, ry, at }, Figure::Ellipse { circle: c, rx: x, ry: y, at: b }) if circle == c => {
            Figure::Ellipse { circle: *circle, rx: radius(rx, x)?, ry: radius(ry, y)?, at: pair(at, b) }
        }
        (Figure::Polygon { even_odd, points }, Figure::Polygon { even_odd: e, points: q }) if even_odd == e && points.len() == q.len() => {
            Figure::Polygon { even_odd: *even_odd, points: points.iter().zip(&**q).map(|(a, b)| pair(a, b)).collect() }
        }
        _ => return None,
    })
}

impl Mix for Figure {
    fn mix(&self, to: &Figure, t: f32, _: &Mixer) -> Option<Figure> {
        match (self, to) {
            (Figure::Path { css, even_odd, steps }, Figure::Path { css: c, even_odd: e, steps: to }) if even_odd == e && steps.len() == to.len() => {
                Some(Figure::Path { css: *css || *c, even_odd: *even_odd, steps: steps.iter().zip(&**to).map(|(a, b)| a.mix(b, t)).collect::<Option<_>>()? })
            }
            _ => joined(self, to, |a, b| a.toward(b, t)),
        }
    }
    fn pile(&self, under: &Figure, _: &Mixer) -> Option<Figure> {
        joined(under, self, |a, b| a.clone().add(b.clone()))
    }
    fn grown(&self, k: f32) -> Figure {
        if let Figure::Path { css, even_odd, steps } = self {
            return Figure::Path { css: *css, even_odd: *even_odd, steps: steps.iter().map(|s| s.grown(k)).collect() };
        }
        match self {
            Figure::Ellipse { circle, rx, ry, at } => {
                let radius = |r: &Radius| if let Radius::Len(l) = r { Radius::Len(l.grown(k)) } else { r.clone() };
                Figure::Ellipse { circle: *circle, rx: radius(rx), ry: radius(ry), at: at.grown(k) }
            }
            Figure::Inset(sides, round) => Figure::Inset(sides.grown(k), round.grown(k)),
            Figure::Polygon { even_odd, points } => Figure::Polygon { even_odd: *even_odd, points: points.grown(k) },
            f => f.clone(),
        }
    }
}

impl Mix for Rc<Outside> {
    fn mix(&self, to: &Self, t: f32, k: &Mixer) -> Option<Self> {
        match (&**self, &**to) {
            (Outside::Shape(Some(a), p), Outside::Shape(Some(b), q)) if p == q => Some(Rc::new(Outside::Shape(Some(a.mix(b, t, k)?), *p))),
            _ => None,
        }
    }
    fn pile(&self, under: &Self, k: &Mixer) -> Option<Self> {
        match (&**self, &**under) {
            (Outside::Shape(Some(a), p), Outside::Shape(Some(b), q)) if p == q => Some(Rc::new(Outside::Shape(Some(a.pile(b, k)?), *p))),
            _ => None,
        }
    }
    fn grown(&self, k: f32) -> Self {
        if let Outside::Shape(f, p) = &**self { Rc::new(Outside::Shape(f.grown(k), *p)) } else { self.clone() }
    }
}

impl Mix for Rc<ClipPath> {
    fn mix(&self, to: &Self, t: f32, k: &Mixer) -> Option<Self> {
        match (&**self, &**to) {
            (ClipPath::Shape(Some(a), p), ClipPath::Shape(Some(b), q)) if p == q => Some(Rc::new(ClipPath::Shape(Some(a.mix(b, t, k)?), *p))),
            _ => None,
        }
    }
    fn pile(&self, under: &Self, k: &Mixer) -> Option<Self> {
        match (&**self, &**under) {
            (ClipPath::Shape(Some(a), p), ClipPath::Shape(Some(b), q)) if p == q => Some(Rc::new(ClipPath::Shape(Some(a.pile(b, k)?), *p))),
            _ => None,
        }
    }
    fn grown(&self, k: f32) -> Self {
        if let ClipPath::Shape(f, p) = &**self { Rc::new(ClipPath::Shape(f.grown(k), *p)) } else { self.clone() }
    }
}

impl Mix for Rc<BorderImage> {
    fn mix(&self, to: &Self, t: f32, k: &Mixer) -> Option<Self> {
        let (a, b) = (&**self, &**to);
        let same = a.source == b.source && a.fill == b.fill && a.repeat == b.repeat;
        same.then(|| Some(Rc::new(BorderImage { slice: a.slice.mix(&b.slice, t, k)?, width: a.width.mix(&b.width, t, k)?, outset: a.outset.mix(&b.outset, t, k)?, ..a.clone() })))?
    }
    fn grown(&self, k: f32) -> Self {
        // The slices are in pixels of the picture.
        Rc::new(BorderImage { width: self.width.grown(k), outset: self.outset.grown(k), ..(**self).clone() })
    }
}

impl Mix for Rc<Tracks> {
    fn mix(&self, to: &Self, t: f32, k: &Mixer) -> Option<Self> {
        let same = self.subgrid == to.subgrid && !self.parts.is_empty();
        same.then(|| Part::lists(&self.parts, &to.parts, t, k).map(|parts| Rc::new(Tracks { parts, ..(**self).clone() })))?
    }
    fn grown(&self, k: f32) -> Self {
        if self.parts.is_empty() { self.clone() } else { Rc::new(Tracks { parts: self.parts.iter().map(|p| p.grown(k)).collect(), subgrid: self.subgrid }) }
    }
}
