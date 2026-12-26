//! Pozycjonowanie względem kotwicy: `anchor()`, `position-area` i miejsca zapasowe z `position-try-fallbacks`.
//!
//! Wartości pozostają w osiach ekranu albo w kierunkach pisma. Na piksele zamienia je dopiero układ, bo zależą od położenia kotwicy.

use crate::{
    style::{Align, Size, Style, WritingMode},
    values::{Calc, Cur, Len},
};
use std::rc::Rc;

/// Krawędź kotwicy z `anchor()`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edge {
    Top,
    Right,
    Bottom,
    Left,
    /// Ta sama krawędź, której dotyczy właściwość, albo przeciwna.
    Inside,
    Outside,
    /// Ułamek drogi od początku do końca w kierunku pisma obszaru odniesienia albo (`true`) samego elementu.
    Part(f32, bool),
}

/// Wymiar kotwicy z `anchor-size()`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Extent {
    /// Ten, którego dotyczy właściwość.
    Same,
    Width,
    Height,
    /// Wzdłuż (`true`) albo w poprzek wierszy obszaru odniesienia, a z drugim `true` samego elementu.
    Flow(bool, bool),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Want {
    Edge(Edge),
    Extent(Extent),
}

/// Odwołanie do kotwicy w wartości długości.
#[derive(Clone, PartialEq, Debug)]
pub struct Reference {
    /// `None` to kotwica z `position-anchor`.
    pub name: Option<Rc<str>>,
    pub want: Want,
    pub fallback: Option<Len>,
}

/// Wartość `position-anchor`.
#[derive(Clone, PartialEq, Debug, Default)]
pub enum Target {
    #[default]
    Normal,
    None,
    Auto,
    Name(Rc<str>),
}

/// Zasięg nazw z `anchor-scope`.
#[derive(Clone, PartialEq, Debug)]
pub enum Reach {
    All,
    Names(Vec<Rc<str>>),
}

/// Część siatki 3 na 3 wokół kotwicy w jednej osi: pierwszy i ostatni pas.
pub type Bands = (u8, u8);

/// Od czego zależy oś i kierunek słowa z `position-area`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Axis {
    X,
    Y,
    Inline,
    Block,
}

/// Jedno słowo z `position-area` rozłożone na części.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Zone {
    pub axis: Axis,
    pub bands: Bands,
    /// Czy początek wyznacza kierunek pisma, a nie krawędź ekranu.
    pub flow: bool,
    /// Czy to kierunek pisma samego elementu, a nie obszaru odniesienia.
    pub own: bool,
}

/// `position-area`: po jednym słowie na oś.
pub type Area = [Zone; 2];

/// Przekształcenie miejsca zapasowego.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tactic {
    Block,
    Inline,
    X,
    Y,
    Start,
}

/// Miejsce zapasowe z `position-try-fallbacks`.
#[derive(Clone, PartialEq, Debug)]
pub enum Try {
    Rule(Option<Rc<str>>, Vec<Tactic>),
    Area(Area),
}

/// Co sprawdza `position-visibility`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Visibility {
    pub anchor_valid: bool,
    pub anchor_visible: bool,
    pub no_overflow: bool,
}

impl Visibility {
    pub const INITIAL: Visibility = Visibility { anchor_valid: false, anchor_visible: true, no_overflow: false };
}

/// W czym szukać największego miejsca (`position-try-order`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Order {
    Normal,
    Width,
    Height,
    Inline,
    Block,
}

pub(crate) fn dashed(c: &mut Cur) -> Option<Rc<str>> {
    c.try_ident(|s| (s.starts_with("--") && s.len() > 2).then(|| s.into()))
}

/// Lista nazw albo `none`.
pub fn names(c: &mut Cur) -> Option<Option<Rc<[Rc<str>]>>> {
    if c.keyword("none") {
        return Some(None);
    }
    let list = c.split_commas().into_iter().map(|mut p| dashed(&mut p).filter(|_| p.done())).collect::<Option<Vec<_>>>()?;
    *c = Cur::new("", c.units);
    Some(Some(list.into()))
}

pub fn reach(c: &mut Cur) -> Option<Option<Rc<Reach>>> {
    if c.keyword("all") {
        return Some(Some(Rc::new(Reach::All)));
    }
    Some(names(c)?.map(|n| Rc::new(Reach::Names(n.to_vec()))))
}

pub fn target(c: &mut Cur) -> Option<Target> {
    c.one_of(&[("normal", Target::Normal), ("none", Target::None), ("auto", Target::Auto)]).or_else(|| dashed(c).map(Target::Name))
}

/// Argumenty `anchor()` i `anchor-size()`.
pub(crate) fn reference(size: bool, a: &mut Cur) -> Option<Reference> {
    let name = dashed(a);
    let want = if size {
        Some(Want::Extent(a.one_of(&[
            ("width", Extent::Width), ("height", Extent::Height), ("inline", Extent::Flow(true, false)), ("block", Extent::Flow(false, false)),
            ("self-inline", Extent::Flow(true, true)), ("self-block", Extent::Flow(false, true)),
        ]).unwrap_or(Extent::Same)))
    } else {
        const EDGES: &[(&str, Edge)] = &[
            ("top", Edge::Top), ("right", Edge::Right), ("bottom", Edge::Bottom), ("left", Edge::Left), ("inside", Edge::Inside), ("outside", Edge::Outside),
            ("start", Edge::Part(0.0, false)), ("end", Edge::Part(1.0, false)), ("center", Edge::Part(0.5, false)), ("self-start", Edge::Part(0.0, true)), ("self-end", Edge::Part(1.0, true)),
        ];
        let part = |a: &mut Cur| match a.len()? {
            Len::Linear { px: 0.0, pct } => Some(Edge::Part(pct, false)),
            _ => None,
        };
        a.one_of(EDGES).or_else(|| a.attempt(part)).map(Want::Edge)
    };
    // Nazwa może stać też po krawędzi.
    let name = name.or_else(|| dashed(a));
    let fallback = if a.comma() { Some(a.len()?) } else { None };
    a.done().then_some(())?;
    Some(Reference { name, want: want?, fallback })
}

pub fn area(c: &mut Cur) -> Option<Option<Area>> {
    if c.keyword("none") {
        return Some(None);
    }
    let first = c.try_ident(zone)?;
    let second = c.try_ident(zone);
    pair(first, second).map(Some)
}

/// Oś słowa, jeśli je wyznacza, jego pasy, kierunek pisma i czy należy do samego elementu.
type Word = (Option<Axis>, Bands, bool, bool);

fn zone(word: &str) -> Option<Word> {
    let w = word.to_ascii_lowercase();
    let (span, w) = w.strip_prefix("span-").map_or((false, &*w), |r| (true, r));
    if w == "all" && span {
        return Some((None, (0, 2), false, false));
    }
    if w == "center" && !span {
        return Some((None, (1, 1), false, false));
    }
    let bands = |end: bool| match (end, span) {
        (false, false) => (0, 0),
        (false, true) => (0, 1),
        (true, false) => (2, 2),
        (true, true) => (1, 2),
    };
    if let Some((axis, end)) = match w {
        "left" => Some((Axis::X, false)),
        "right" => Some((Axis::X, true)),
        "top" => Some((Axis::Y, false)),
        "bottom" => Some((Axis::Y, true)),
        _ => None,
    } {
        return Some((Some(axis), bands(end), false, false));
    }
    let (own, w) = w.strip_prefix("self-").map_or((false, w), |r| (true, r));
    let (axis, w) = match w.split_once('-') {
        Some(("x", r)) => (Some(Axis::X), r),
        Some(("y", r)) => (Some(Axis::Y), r),
        Some(("inline", r)) => (Some(Axis::Inline), r),
        Some(("block", r)) => (Some(Axis::Block), r),
        _ => (None, w),
    };
    // Dopuszczamy oba zapisy: `self-x-start` i `x-self-start`.
    let (own, w) = w.strip_prefix("self-").filter(|_| axis.is_some()).map_or((own, w), |r| (true, r));
    Some((axis, bands(match w {
        "start" => false,
        "end" => true,
        _ => return None,
    }), true, own))
}

fn pair(a: Word, b: Option<Word>) -> Option<Area> {
    let zone = |w: Word, axis: Axis| Zone { axis, bands: w.1, flow: w.2, own: w.3 };
    let other = |x: Axis| match x {
        Axis::X => Axis::Y,
        Axis::Y => Axis::X,
        Axis::Inline => Axis::Block,
        Axis::Block => Axis::Inline,
    };
    let all: Word = (None, (0, 2), false, false);
    let logical = |w: &Word| w.2 && w.0.is_none();
    match (a.0, b) {
        (None, None) => Some([zone(a, Axis::Block), zone(a, Axis::Inline)]),
        (Some(x), None) => Some([zone(a, x), zone(all, other(x))]),
        (None, Some(b)) if b.0.is_none() => {
            // `start` i `self-start` należą do różnych rodzin.
            (!(logical(&a) && logical(&b)) || a.3 == b.3).then(|| [zone(a, Axis::Block), zone(b, Axis::Inline)])
        }
        (x, Some(b)) => {
            let (x, y) = (x.or(b.0.map(other))?, b.0.or(x.map(other))?);
            let same = |w: &Word, o: &Word| !(w.2 && w.0.is_none()) && (w.0.is_none() || o.0.is_none() || w.3 == o.3 || !w.2 || !o.2);
            (y == other(x) && same(&a, &b) && same(&b, &a)).then(|| [zone(a, x), zone(b, y)])
        }
    }
}

pub fn fallbacks(c: &mut Cur) -> Option<Option<Rc<[Try]>>> {
    if c.keyword("none") {
        return Some(None);
    }
    let one = |mut p: Cur| {
        if let Some(a) = p.attempt(|p| area(p).flatten().filter(|_| p.done())) {
            return Some(Try::Area(a));
        }
        let (mut name, mut tactics) = (None, Vec::new());
        while !p.done() {
            let t = p.one_of(&[("flip-block", Tactic::Block), ("flip-inline", Tactic::Inline), ("flip-x", Tactic::X), ("flip-y", Tactic::Y), ("flip-start", Tactic::Start)]);
            match t {
                Some(t) if !tactics.contains(&t) => tactics.push(t),
                _ if name.is_none() => name = Some(dashed(&mut p)?),
                _ => return None,
            }
        }
        (name.is_some() || !tactics.is_empty()).then_some(Try::Rule(name, tactics))
    };
    let list = c.split_commas().into_iter().map(one).collect::<Option<Vec<_>>>()?;
    *c = Cur::new("", c.units);
    Some(Some(list.into()))
}

pub fn order(c: &mut Cur) -> Option<Order> {
    c.one_of(&[("normal", Order::Normal), ("most-width", Order::Width), ("most-height", Order::Height), ("most-inline-size", Order::Inline), ("most-block-size", Order::Block)])
}

pub fn visibility(c: &mut Cur) -> Option<Visibility> {
    let mut v = Visibility { anchor_valid: false, anchor_visible: false, no_overflow: false };
    if c.keyword("always") {
        return Some(v);
    }
    while !c.done() {
        // Specyfikacja zmieniła nazwy na liczbę mnogą, a strony używają obu.
        match c.one_of(&[("anchors-valid", 0), ("anchor-valid", 0), ("anchors-visible", 1), ("anchor-visible", 1), ("no-overflow", 2)])? {
            0 => v.anchor_valid = true,
            1 => v.anchor_visible = true,
            _ => v.no_overflow = true,
        }
    }
    (v.anchor_valid || v.anchor_visible || v.no_overflow).then_some(v)
}

impl Len {
    /// Czy wartość odwołuje się do kotwicy.
    pub fn anchored(&self) -> bool {
        self.wants(&|_| true)
    }

    /// Czy któreś z odwołań spełnia warunek.
    pub(crate) fn wants(&self, f: &dyn Fn(&Want) -> bool) -> bool {
        let Len::Calc(c) = self else { return false };
        match &**c {
            Calc::Min(v) | Calc::Max(v) => v.iter().any(|l| l.wants(f)),
            Calc::Sum(a, b) => a.wants(f) || b.wants(f),
            Calc::Mul(a, _) => a.wants(f),
            Calc::Anchor(r) => f(&r.want) || r.fallback.as_ref().is_some_and(|l| l.wants(f)),
        }
    }

    /// Wstawia zmierzone wartości w miejsce odwołań. `None`, gdy kotwicy nie ma i nie podano wartości zastępczej.
    pub fn attach(&self, find: &dyn Fn(&Reference) -> Option<f32>) -> Option<Len> {
        let Len::Calc(c) = self else { return Some(self.clone()) };
        let all = |v: &[Len]| v.iter().map(|l| l.attach(find)).collect::<Option<Vec<_>>>();
        Some(match &**c {
            Calc::Min(v) => Len::Calc(Rc::new(Calc::Min(all(v)?))),
            Calc::Max(v) => Len::Calc(Rc::new(Calc::Max(all(v)?))),
            Calc::Sum(a, b) => a.attach(find)?.add(b.attach(find)?),
            Calc::Mul(a, k) => a.attach(find)?.mul(*k),
            Calc::Anchor(r) => match find(r) {
                Some(v) => Len::px(v),
                None => r.fallback.as_ref()?.attach(find)?,
            },
        })
    }

    /// Zamienia krawędzie i wymiary w odwołaniach.
    fn rename(&self, f: &dyn Fn(Want) -> Want) -> Len {
        let Len::Calc(c) = self else { return self.clone() };
        let all = |v: &[Len]| v.iter().map(|l| l.rename(f)).collect::<Vec<_>>();
        Len::Calc(Rc::new(match &**c {
            Calc::Min(v) => Calc::Min(all(v)),
            Calc::Max(v) => Calc::Max(all(v)),
            Calc::Sum(a, b) => Calc::Sum(a.rename(f), b.rename(f)),
            Calc::Mul(a, k) => Calc::Mul(a.rename(f), *k),
            Calc::Anchor(r) => Calc::Anchor(Reference { name: r.name.clone(), want: f(r.want), fallback: r.fallback.as_ref().map(|l| l.rename(f)) }),
        }))
    }
}

impl Size {
    pub fn anchored(&self) -> bool {
        matches!(self, Size::Len(l) if l.anchored())
    }

    fn rename(&self, f: &dyn Fn(Want) -> Want) -> Size {
        if let Size::Len(l) = self { Size::Len(l.rename(f)) } else { self.clone() }
    }
}

impl Style {
    /// Czy położenie elementu wyjętego z przepływu może zależeć od kotwicy.
    pub fn attached(&self) -> bool {
        let r = &self.rare;
        let sizes = [&self.top, &self.right, &self.bottom, &self.left, &self.width, &self.height, &self.min_width, &self.min_height, &self.max_width, &self.max_height,
            &self.margin_top, &self.margin_right, &self.margin_bottom, &self.margin_left];
        r.position_area.is_some() || r.options.is_some() || self.align_self == Align::AnchorCenter || self.justify_self == Align::AnchorCenter || sizes.iter().any(|z| z.anchored())
            || r.position_visibility != Visibility::INITIAL
    }

    /// Kotwica, której element używa, gdy odwołanie nie podaje nazwy.
    pub fn target(&self) -> Target {
        match &self.rare.position_anchor {
            Target::Normal if self.rare.position_area.is_some() => Target::Auto,
            Target::Normal => Target::None,
            t => t.clone(),
        }
    }

    /// Odbija położenie elementu według `position-try-fallbacks`.
    pub(crate) fn flip(&mut self, t: Tactic) {
        let vertical = self.writing_mode.vertical();
        match t {
            Tactic::X => self.mirror(true),
            Tactic::Y => self.mirror(false),
            Tactic::Inline => self.mirror(!vertical),
            Tactic::Block => self.mirror(vertical),
            Tactic::Start => self.transpose(),
        }
    }

    fn mirror(&mut self, horizontal: bool) {
        let edge = move |w: Want| match w {
            Want::Edge(Edge::Left) if horizontal => Want::Edge(Edge::Right),
            Want::Edge(Edge::Right) if horizontal => Want::Edge(Edge::Left),
            Want::Edge(Edge::Top) if !horizontal => Want::Edge(Edge::Bottom),
            Want::Edge(Edge::Bottom) if !horizontal => Want::Edge(Edge::Top),
            Want::Edge(Edge::Part(p, own)) => Want::Edge(Edge::Part(1.0 - p, own)),
            w => w,
        };
        let (start, end) = if horizontal { (&mut self.left, &mut self.right) } else { (&mut self.top, &mut self.bottom) };
        (*start, *end) = (end.rename(&edge), start.rename(&edge));
        if horizontal { std::mem::swap(&mut self.margin_left, &mut self.margin_right) } else { std::mem::swap(&mut self.margin_top, &mut self.margin_bottom) }
        let align = if horizontal != self.writing_mode.vertical() { &mut self.justify_self } else { &mut self.align_self };
        *align = opposite(*align);
        let wm = self.writing_mode;
        self.zones(|z| if z.horizontal(wm) == horizontal { z.bands = (2 - z.bands.1, 2 - z.bands.0) });
    }

    /// Zamienia osie, tak że początek wiersza staje się początkiem bloku.
    fn transpose(&mut self) {
        let turn = |w: Want| match w {
            Want::Edge(Edge::Left) => Want::Edge(Edge::Top),
            Want::Edge(Edge::Top) => Want::Edge(Edge::Left),
            Want::Edge(Edge::Right) => Want::Edge(Edge::Bottom),
            Want::Edge(Edge::Bottom) => Want::Edge(Edge::Right),
            Want::Extent(Extent::Width) => Want::Extent(Extent::Height),
            Want::Extent(Extent::Height) => Want::Extent(Extent::Width),
            Want::Extent(Extent::Flow(along, own)) => Want::Extent(Extent::Flow(!along, own)),
            w => w,
        };
        // Gdy pismo zaczyna się od prawej albo od dołu, początki obu osi leżą przy innej przekątnej.
        let back = (self.writing_mode == WritingMode::VerticalRl || self.writing_mode == WritingMode::SidewaysRl) != self.rtl;
        let turn = |w: Want| match (turn(w), back) {
            (Want::Edge(Edge::Left), true) => Want::Edge(Edge::Right),
            (Want::Edge(Edge::Right), true) => Want::Edge(Edge::Left),
            (Want::Edge(Edge::Top), true) => Want::Edge(Edge::Bottom),
            (Want::Edge(Edge::Bottom), true) => Want::Edge(Edge::Top),
            (w, _) => w,
        };
        macro_rules! swap {
            ($($a:ident $b:ident)*) => {{ $((self.$a, self.$b) = (self.$b.rename(&turn), self.$a.rename(&turn));)* }};
        }
        if back { swap!(left bottom right top margin_left margin_bottom margin_right margin_top) } else { swap!(left top right bottom margin_left margin_top margin_right margin_bottom) }
        swap!(width height min_width min_height max_width max_height);
        std::mem::swap(&mut self.align_self, &mut self.justify_self);
        let other = |a: Axis| match a {
            Axis::X => Axis::Y,
            Axis::Y => Axis::X,
            Axis::Inline => Axis::Block,
            Axis::Block => Axis::Inline,
        };
        self.zones(|z| {
            z.axis = other(z.axis);
            if back && !z.flow && matches!(z.axis, Axis::X | Axis::Y) {
                z.bands = (2 - z.bands.1, 2 - z.bands.0);
            }
        });
    }

    fn zones(&mut self, f: impl Fn(&mut Zone)) {
        if let Some(mut a) = self.rare.position_area {
            a.iter_mut().for_each(f);
            Rc::make_mut(&mut self.rare).position_area = Some(a);
        }
    }
}

impl Zone {
    pub fn horizontal(&self, wm: WritingMode) -> bool {
        match self.axis {
            Axis::X => true,
            Axis::Y => false,
            Axis::Inline => !wm.vertical(),
            Axis::Block => wm.vertical(),
        }
    }
}

fn opposite(a: Align) -> Align {
    match a {
        Align::Start => Align::End,
        Align::End => Align::Start,
        Align::SelfStart => Align::SelfEnd,
        Align::SelfEnd => Align::SelfStart,
        Align::FlexStart => Align::FlexEnd,
        Align::FlexEnd => Align::FlexStart,
        Align::Left => Align::Right,
        Align::Right => Align::Left,
        a => a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::values::Units;

    #[test]
    fn slowa_obszaru() {
        let get = |s: &str| area(&mut Cur::new(s, Units::new(16.0))).flatten().map(|a| a.map(|z| (z.axis, z.bands)));
        assert_eq!(get("top left"), Some([(Axis::Y, (0, 0)), (Axis::X, (0, 0))]));
        assert_eq!(get("span-right"), Some([(Axis::X, (1, 2)), (Axis::Y, (0, 2))]));
        assert_eq!(get("center end"), Some([(Axis::Block, (1, 1)), (Axis::Inline, (2, 2))]));
        assert_eq!(get("center bottom"), Some([(Axis::X, (1, 1)), (Axis::Y, (2, 2))]));
        assert_eq!(get("inline-start span-block-end"), Some([(Axis::Inline, (0, 0)), (Axis::Block, (1, 2))]));
        assert_eq!((get("top bottom"), get("top start"), get("start self-end")), (None, None, None));
    }
}
