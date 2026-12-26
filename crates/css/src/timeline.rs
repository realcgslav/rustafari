//! Timelines that run with scrolling instead of time: `scroll()`, `view()`, their named forms and `animation-range`.
//! The layout says where things are, and everything here counts in percent of the timeline.

use crate::{
    anchor::dashed,
    computed::{len, number},
    motion::{Key, Place},
    style::{List, Moves},
    timing::{Timing, commas, nth},
    values::{Cur, Len},
};
use rf_dom::{Document, NodeId};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Axis {
    #[default]
    Block,
    Inline,
    X,
    Y,
}

impl Axis {
    pub const TABLE: &'static [(&'static str, Axis)] = &[("block", Axis::Block), ("inline", Axis::Inline), ("x", Axis::X), ("y", Axis::Y)];

    pub fn css(self) -> &'static str {
        Self::TABLE[self as usize].0
    }

    /// Whether it runs across the page in a scroller with this direction of writing.
    pub fn across(self, vertical: bool) -> bool {
        match self {
            Axis::X => true,
            Axis::Y => false,
            Axis::Block => vertical,
            Axis::Inline => !vertical,
        }
    }
}

/// Whose scrolling `scroll()` follows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Of {
    Nearest,
    Root,
    Me,
}

const OF: &[(&str, Of)] = &[("nearest", Of::Nearest), ("root", Of::Root), ("self", Of::Me)];

/// How far the edges of the scroller move in for `view()`. `None` is `auto`, which takes `scroll-padding`.
pub type Insets = [Option<Len>; 2];

const NO_INSETS: Insets = [None, None];

/// What moves an animation in place of time.
#[derive(Clone, PartialEq, Debug)]
pub enum Line {
    Auto,
    None,
    Named(Rc<str>),
    Scroll(Of, Axis),
    View(Axis, Insets),
    /// A timeline made by a script, with its element. Without one it never runs.
    Made(Option<Place>, Rc<Line>),
}

/// A named part of a view timeline.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stage {
    Cover,
    Contain,
    Entry,
    Exit,
    EntryCrossing,
    ExitCrossing,
    Scroll,
}

impl Stage {
    pub const TABLE: &'static [(&'static str, Stage)] = &[
        ("cover", Stage::Cover),
        ("contain", Stage::Contain),
        ("entry", Stage::Entry),
        ("exit", Stage::Exit),
        ("entry-crossing", Stage::EntryCrossing),
        ("exit-crossing", Stage::ExitCrossing),
        ("scroll", Stage::Scroll),
    ];

    pub fn css(self) -> &'static str {
        Self::TABLE[self as usize].0
    }
}

/// One end of `animation-range`. Without both parts it is `normal`.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Edge {
    pub stage: Option<Stage>,
    pub at: Option<Len>,
}

impl Edge {
    pub fn parse(c: &mut Cur) -> Option<Edge> {
        if c.keyword("normal") {
            return Some(Edge::default());
        }
        let stage = c.one_of(Stage::TABLE);
        let at = c.len();
        (stage.is_some() || at.is_some()).then_some(Edge { stage, at })
    }

    /// The name, the number and its unit for a script. Anything but plain pixels counts as percent.
    pub fn words(&self, end: bool) -> (&'static str, f32, &'static str) {
        let (at, name) = (self.at.clone().unwrap_or(Len::pct(end as u8 as f32)), self.stage.map_or("", Stage::css));
        if at.has_percent() { (name, at.resolve(1.0) * 100.0, "percent") } else { (name, at.resolve(0.0), "px") }
    }

    /// `end` tells which end it is: a stage alone means its start or its end.
    pub fn css(&self, end: bool) -> String {
        let usual = Len::pct(end as u8 as f32);
        match (&self.stage, &self.at) {
            (None, None) => "normal".into(),
            (None, Some(at)) => len(at),
            (Some(s), Some(at)) if *at != usual => format!("{} {}", s.css(), len(at)),
            (Some(s), _) => s.css().into(),
        }
    }
}

/// What the layout says about a timeline, in pixels along its axis and counted from where scrolling begins.
#[derive(Clone, PartialEq, Debug)]
pub struct Reading {
    pub at: f32,
    /// How far one can scroll.
    pub room: f32,
    /// For a view timeline.
    pub view: Option<View>,
}

/// An element seen through a scroller.
#[derive(Clone, PartialEq, Debug)]
pub struct View {
    pub start: f32,
    pub size: f32,
    pub port: f32,
    pub insets: [f32; 2],
    /// The sticky boxes that carry the element: the scrolling where one starts or stops, and how far it goes. A positive way is
    /// behind the element from that place on, a negative one until that place.
    pub stuck: Vec<(f32, f32)>,
}

impl View {
    /// The scrolling at which something that would be met at `at` is really met: the first and the last moment.
    fn meet(&self, at: f64) -> (f64, f64) {
        const NEAR: f64 = 0.01;
        self.stuck.iter().fold((at, at), |(first, last), &(from, by)| {
            let (past, by) = (at - from as f64, by as f64);
            let (a, b) = if by > 0.0 { (past > NEAR, past >= -NEAR) } else { (past <= NEAR, past < -NEAR) };
            (first + if a { by } else { 0.0 }, last + if b { by } else { 0.0 })
        })
    }
}

impl Reading {
    /// The offsets between which a stage lasts.
    fn stage(&self, s: Stage) -> (f64, f64) {
        let scroll = (0.0, self.room as f64);
        let Some(v) = &self.view else { return scroll };
        let (start, end) = (v.start as f64, v.start as f64 + v.size as f64);
        let (near, far) = (v.insets[0] as f64, v.port as f64 - v.insets[1] as f64);
        // Where the edges of the element meet the edges of the scroller.
        let (enters, inside, leaves, gone) = (v.meet(start - far).0, v.meet(end - far), v.meet(start - near), v.meet(end - near).1);
        let whole = (inside.0.min(leaves.0), inside.1.max(leaves.1));
        match s {
            Stage::Cover => (enters, gone),
            Stage::Contain => whole,
            Stage::Entry => (enters, whole.0),
            Stage::Exit => (whole.1, gone),
            Stage::EntryCrossing => (enters, inside.0),
            Stage::ExitCrossing => (leaves.1, gone),
            Stage::Scroll => scroll,
        }
    }

    /// The scrolling at both ends of the timeline, in pixels.
    pub fn ends(&self) -> (f64, f64) {
        self.stage(Stage::Cover)
    }

    fn percent(&self, at: f64) -> f64 {
        let (a, b) = self.stage(Stage::Cover);
        (at - a) / (b - a) * 100.0
    }

    /// The time of the timeline, unless there is nothing to scroll.
    pub fn time(&self) -> Option<f64> {
        let (a, b) = self.stage(Stage::Cover);
        (b > a).then(|| self.percent(self.at as f64))
    }

    /// The place of an end of `animation-range` on the timeline.
    pub fn edge(&self, e: &Edge, end: bool) -> f64 {
        let (a, b) = self.stage(e.stage.unwrap_or(Stage::Cover));
        let at = e.at.as_ref().map_or(if end { b } else { a }, |l| a + l.resolve((b - a) as f32) as f64);
        self.percent(at)
    }
}

/// An animation on such a timeline.
#[derive(Clone, PartialEq, Debug)]
pub struct Drive {
    pub line: Line,
    pub range: [Edge; 2],
    /// The timing as it was written. A negative duration is `auto`.
    pub given: Timing,
    /// What the line has turned out to be: a name leads to an element.
    pub found: Option<(Place, Line)>,
    /// Where the timeline is now, unless it doesn't run.
    pub time: Option<f64>,
    /// The part of the timeline the animation takes.
    pub span: [f64; 2],
    /// The start follows the range, because no script has chosen another one.
    pub aligned: bool,
    /// Something changed since the timeline was last asked, so a waiting animation needs one frame. An idle timeline needs no more.
    pub fresh: bool,
}

/// `animation-duration: auto`.
pub const AUTO: f32 = -1.0;

impl Drive {
    pub fn new(line: Line, range: [Edge; 2], given: Timing) -> Drive {
        Drive { line, range, given, found: None, time: None, span: [0.0, 100.0], aligned: true, fresh: true }
    }

    /// The timing in percent: what was given in seconds keeps only its proportions.
    pub fn timing(&self) -> Timing {
        let (t, long) = (&self.given, (self.span[1] - self.span[0]).max(0.0));
        if t.duration < 0.0 {
            let duration = if t.iterations > 0.0 { long / t.iterations } else { 0.0 };
            return Timing { delay: 0.0, end_delay: 0.0, duration, ..t.clone() };
        }
        let all = t.delay + t.active() + t.end_delay;
        let k = if all > 0.0 && all.is_finite() { long / all } else { 0.0 };
        Timing { delay: t.delay * k, end_delay: t.end_delay * k, duration: t.duration * k, ..t.clone() }
    }

    /// Whether the timeline is at one of its own ends, where an animation that reaches it still counts.
    pub fn at_end(&self) -> bool {
        self.time.is_some_and(|t| t.abs() < 1e-6 || (t - 100.0).abs() < 1e-6)
    }

    /// Keyframes with the places of those that name a stage, or `None` when nothing changes.
    pub fn place(&self, keys: &[Key], r: Option<&Reading>) -> Option<Rc<[Key]>> {
        let at = |k: &Key| {
            let Some((stage, at)) = k.stage else { return k.offset };
            let Some(r) = r.filter(|_| self.span[0] < self.span[1]) else { return f64::NEG_INFINITY };
            let (a, b) = r.stage(stage);
            (r.percent(a + (b - a) * at) - self.span[0]) / (self.span[1] - self.span[0])
        };
        if keys.iter().all(|k| at(k) == k.offset) {
            return None;
        }
        let mut out: Vec<Key> = keys.iter().map(|k| Key { offset: at(k), ..k.clone() }).collect();
        out.sort_by(|a, b| a.offset.total_cmp(&b.offset));
        Some(out.into())
    }
}

/// Finds the timeline called `name` for an element. The nearest ancestor that has it wins, then the last one on the page.
/// `timeline-scope` keeps names inside. `get` gives the settings of the elements in `all`.
pub(crate) fn search<'a>(doc: &Document, place: Place, name: &str, all: impl Iterator<Item = Place> + Clone, get: impl Fn(&Place) -> Option<&'a Moves>) -> Option<(Place, Line)> {
    let scopes = |p: &Place| get(p).is_some_and(|m| m.timeline_scope.as_ref().is_some_and(|l| l.iter().any(|n| **n == *name || **n == *"all")));
    let own = |p: &Place| get(p).and_then(|m| m.line(name)).map(|l| (*p, l));
    let up = |p: Place| p.1.map(|_| p.0).into_iter().chain(doc.flat_ancestors(p.0)).map(|n| (n, None));
    let mut scope = None;
    for p in std::iter::once(place).chain(up(place)) {
        if let Some(found) = own(&p) {
            return Some(found);
        }
        if scopes(&p) {
            scope = Some(p);
            break;
        }
    }
    // A scope between hides the name, also one on the element itself.
    let seen = |p: &Place| {
        let first = std::iter::once(*p).chain(up(*p)).find(|q| Some(*q) == scope || scopes(q));
        first == scope
    };
    let found: Vec<Place> = all.filter(|p| get(p).is_some_and(|m| m.line(name).is_some()) && seen(p)).collect();
    let last = match &found[..] {
        [one] => *one,
        // Rare, so the order of the page is worked out only here.
        many => doc.all_descendants(NodeId::ROOT).filter_map(|n| many.iter().rev().find(|p| p.0 == n)).last().copied()?,
    };
    own(&last)
}

impl Moves {
    /// The timeline with this name that the element makes. Scrolling comes before being seen, and the last on a list wins.
    fn line(&self, name: &str) -> Option<Line> {
        let at = |l: &List<Option<Rc<str>>>| l.as_ref()?.iter().rposition(|n| n.as_deref() == Some(name));
        if let Some(i) = at(&self.scroll_line_name) {
            return Some(Line::Scroll(Of::Me, nth(&self.scroll_line_axis, i, Axis::Block)));
        }
        let i = at(&self.view_line_name)?;
        Some(Line::View(nth(&self.view_line_axis, i, Axis::Block), nth(&self.view_line_inset, i, NO_INSETS)))
    }

    /// Whether others may look for a timeline here.
    pub(crate) fn names_lines(&self) -> bool {
        self.scroll_line_name.is_some() || self.view_line_name.is_some() || self.timeline_scope.is_some()
    }
}

fn name(c: &mut Cur) -> Option<Option<Rc<str>>> {
    if c.keyword("none") { Some(None) } else { dashed(c).map(Some) }
}

fn insets(c: &mut Cur) -> Option<Insets> {
    let one = |c: &mut Cur| if c.keyword("auto") { Some(None) } else { c.len().map(Some) };
    let a = one(c)?;
    let b = one(c).unwrap_or(a.clone());
    Some([a, b])
}

pub(crate) fn line(c: &mut Cur) -> Option<Line> {
    if let Some(l) = c.one_of(&[("auto", Line::Auto), ("none", Line::None)]) {
        return Some(l);
    }
    if let Some(n) = dashed(c) {
        return Some(Line::Named(n));
    }
    let (f, mut a) = c.function()?;
    let (mut of, mut axis, mut inset) = (None, None, None);
    let view = f.eq_ignore_ascii_case("view");
    if !view && !f.eq_ignore_ascii_case("scroll") {
        return None;
    }
    while !a.done() {
        if axis.is_none() && let Some(v) = a.one_of(Axis::TABLE) {
            axis = Some(v);
        } else if !view && of.is_none() && let Some(v) = a.one_of(OF) {
            of = Some(v);
        } else if view && inset.is_none() {
            inset = Some(insets(&mut a)?);
        } else {
            return None;
        }
    }
    let axis = axis.unwrap_or_default();
    Some(if view { Line::View(axis, inset.unwrap_or(NO_INSETS)) } else { Line::Scroll(of.unwrap_or(Of::Nearest), axis) })
}

/// What a script says about a timeline, in the words of [`Line::words`].
pub fn made(kind: &str, at: Option<Place>, axis: &str, inset: &str) -> Line {
    let axis = Axis::TABLE.iter().find(|a| a.0 == axis).map_or(Axis::Block, |a| a.1);
    let line = match kind {
        "root" => Line::Scroll(Of::Root, axis),
        "self" => Line::Scroll(Of::Me, axis),
        "nearest" => Line::Scroll(Of::Nearest, axis),
        _ => Line::View(axis, read_insets(inset).unwrap_or(NO_INSETS)),
    };
    let anywhere = (kind == "root").then_some((NodeId::ROOT, None));
    Line::Made(at.or(anywhere), Rc::new(line))
}

/// A script gives insets as text.
pub fn read_insets(s: &str) -> Option<Insets> {
    let mut c = Cur::new(s, crate::sheet::UNITS);
    insets(&mut c).filter(|_| c.done())
}

pub fn read_edge(s: &str) -> Option<Edge> {
    let mut c = Cur::new(s, crate::sheet::UNITS);
    Edge::parse(&mut c).filter(|_| c.done())
}

pub fn insets_css([a, b]: &Insets) -> String {
    let one = |l: &Option<Len>| l.as_ref().map_or("auto".into(), len);
    if a == b { one(a) } else { format!("{} {}", one(a), one(b)) }
}

impl Line {
    /// The kind, the axis and the insets for a script.
    pub fn words(&self) -> [String; 3] {
        let inset = |i: &Insets| insets_css(i);
        match self {
            Line::View(axis, i) => ["view".into(), axis.css().into(), inset(i)],
            Line::Scroll(of, axis) => [OF[*of as usize].0.into(), axis.css().into(), inset(&NO_INSETS)],
            _ => Default::default(),
        }
    }

    pub(crate) fn css(&self) -> String {
        let join = |f: &str, parts: Vec<String>| format!("{f}({})", parts.join(" "));
        match self {
            Line::Auto => "auto".into(),
            Line::None | Line::Made(..) => "none".into(),
            Line::Named(n) => n.to_string(),
            Line::Scroll(of, axis) => {
                let of = (*of != Of::Nearest).then(|| OF[*of as usize].0.to_owned());
                join("scroll", of.into_iter().chain((*axis != Axis::Block).then(|| axis.css().into())).collect())
            }
            Line::View(axis, inset) => join("view", (*axis != Axis::Block).then(|| axis.css().into()).into_iter().chain((*inset != NO_INSETS).then(|| insets_css(inset))).collect()),
        }
    }
}

/// Sets a property of timelines. `None` for a mistake or a name from elsewhere.
pub(crate) fn apply(m: &mut Moves, prop: &str, c: &mut Cur) -> Option<()> {
    /// `none` alone is the initial value.
    fn named<T>(l: List<Option<T>>) -> List<Option<T>> {
        l.filter(|l| l.len() > 1 || l[0].is_some())
    }
    match prop {
        "animation-timeline" => m.animation_timeline = commas(c, line)?.filter(|l| l.len() > 1 || l[0] != Line::Auto),
        "animation-range-start" => m.animation_range_start = commas(c, Edge::parse)?,
        "animation-range-end" => m.animation_range_end = commas(c, Edge::parse)?,
        "animation-range" => {
            let rows = commas(c, |c| {
                let start = Edge::parse(c)?;
                // A stage given once is that whole stage. A length alone leaves the other end as it was.
                let end = if c.done() { Edge { stage: start.stage, at: None } } else { Edge::parse(c)? };
                Some((start, end))
            })??;
            m.animation_range_start = Some(rows.iter().map(|r| r.0.clone()).collect());
            m.animation_range_end = Some(rows.iter().map(|r| r.1.clone()).collect());
        }
        "scroll-timeline-name" => m.scroll_line_name = named(commas(c, name)?),
        "scroll-timeline-axis" => m.scroll_line_axis = commas(c, |c| c.one_of(Axis::TABLE))?,
        "view-timeline-name" => m.view_line_name = named(commas(c, name)?),
        "view-timeline-axis" => m.view_line_axis = commas(c, |c| c.one_of(Axis::TABLE))?,
        "view-timeline-inset" => m.view_line_inset = commas(c, insets)?,
        "scroll-timeline" | "view-timeline" => {
            let view = prop == "view-timeline";
            let rows = commas(c, |c| {
                let (n, mut axis, mut inset) = (name(c)?, None, None);
                while !c.done() {
                    if axis.is_none() && let Some(a) = c.one_of(Axis::TABLE) {
                        axis = Some(a);
                    } else if view && inset.is_none() {
                        inset = Some(insets(c)?);
                    } else {
                        return None;
                    }
                }
                Some((n, axis.unwrap_or_default(), inset.unwrap_or(NO_INSETS)))
            })??;
            let names = named(Some(rows.iter().map(|r| r.0.clone()).collect()));
            let axes = Some(rows.iter().map(|r| r.1).collect::<Rc<[_]>>()).filter(|l| l.len() > 1 || l[0] != Axis::Block);
            if view {
                m.view_line_inset = Some(rows.iter().map(|r| r.2.clone()).collect::<Rc<[_]>>()).filter(|l| l.len() > 1 || l[0] != NO_INSETS);
                (m.view_line_name, m.view_line_axis) = (names, axes);
            } else {
                (m.scroll_line_name, m.scroll_line_axis) = (names, axes);
            }
        }
        "timeline-scope" => {
            m.timeline_scope = if c.keyword("none") {
                None
            } else if c.keyword("all") {
                Some(Rc::new(["all".into()]))
            } else {
                commas(c, dashed)?
            };
        }
        _ => return None,
    }
    Some(())
}

impl Moves {
    pub(crate) fn lines_css(&self, prop: &str) -> Option<String> {
        fn list<T>(l: &List<T>, or: &str, f: impl Fn(&T) -> String) -> String {
            l.as_ref().map_or_else(|| or.into(), |l| l.iter().map(f).collect::<Vec<_>>().join(", "))
        }
        let name = |n: &Option<Rc<str>>| n.as_deref().unwrap_or("none").to_owned();
        let axis = |a: &Axis| a.css().to_owned();
        // A shorthand has one row for every name.
        let rows = |names: &List<Option<Rc<str>>>, axes: &List<Axis>, inset: Option<&List<Insets>>| {
            fn long<T>(l: &List<T>) -> usize {
                l.as_ref().map_or(1, |l| l.len())
            }
            let nameless = Some(Rc::new([None]) as Rc<[_]>);
            let names = if names.is_some() { names } else { &nameless };
            if long(axes) != long(names) || inset.is_some_and(|i| long(i) != long(names)) {
                return String::new();
            }
            let inset = inset.unwrap_or(&None);
            let one = |(i, n): (usize, &Option<Rc<str>>)| {
                let (a, s) = (nth(axes, i, Axis::Block), nth(inset, i, NO_INSETS));
                let axis = (a != Axis::Block).then(|| format!(" {}", a.css())).unwrap_or_default();
                format!("{}{axis}{}", name(n), if s == NO_INSETS { String::new() } else { format!(" {}", insets_css(&s)) })
            };
            names.iter().flat_map(|l| l.iter()).enumerate().map(one).collect::<Vec<_>>().join(", ")
        };
        Some(match prop {
            "animation-timeline" => list(&self.animation_timeline, "auto", Line::css),
            "animation-range-start" => list(&self.animation_range_start, "normal", |e| e.css(false)),
            "animation-range-end" => list(&self.animation_range_end, "normal", |e| e.css(true)),
            "animation-range" => {
                let n = self.animation_range_start.as_ref().map_or(1, |l| l.len()).max(self.animation_range_end.as_ref().map_or(1, |l| l.len()));
                let one = |i: usize| {
                    let (a, b) = (nth(&self.animation_range_start, i, Edge::default()), nth(&self.animation_range_end, i, Edge::default()));
                    let whole = b.at.as_ref().is_none_or(|l| *l == Len::pct(1.0));
                    if whole && a.stage == b.stage { a.css(false) } else { format!("{} {}", a.css(false), b.css(true)) }
                };
                (0..n).map(one).collect::<Vec<_>>().join(", ")
            }
            "scroll-timeline-name" => list(&self.scroll_line_name, "none", name),
            "scroll-timeline-axis" => list(&self.scroll_line_axis, "block", axis),
            "view-timeline-name" => list(&self.view_line_name, "none", name),
            "view-timeline-axis" => list(&self.view_line_axis, "block", axis),
            "view-timeline-inset" => list(&self.view_line_inset, "auto", insets_css),
            "scroll-timeline" => rows(&self.scroll_line_name, &self.scroll_line_axis, None),
            "view-timeline" => rows(&self.view_line_name, &self.view_line_axis, Some(&self.view_line_inset)),
            "timeline-scope" => list(&self.timeline_scope, "none", |n| n.to_string()),
            _ => return None,
        })
    }
}

/// `entry 25%` as a selector of a keyframe.
pub(crate) fn key(s: &str) -> Option<(Stage, f64)> {
    let mut c = Cur::new(s, crate::sheet::UNITS);
    let stage = c.one_of(Stage::TABLE)?;
    let at = c.percent()? as f64;
    c.done().then_some((stage, (at * 1e6).round() / 1e6))
}

/// The place of a keyframe given by a script.
pub fn read_key(s: &str) -> Option<(Stage, f64)> {
    key(s.trim())
}

/// A value of these properties as browsers write it back: without what goes without saying and in a fixed order.
/// `None` for other properties and for values that the element has to resolve first.
pub fn canonical(prop: &str, value: &str) -> Option<String> {
    let ours = prop.contains("timeline") || prop.starts_with("animation-range");
    let relative = value.contains(['(', '"']) && !value.contains("view(") && !value.contains("scroll(") || value.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-')).any(|w| {
        w.trim_start_matches(['-', '.']).starts_with(|c: char| c.is_ascii_digit()) && !w.ends_with("px") && w.ends_with(|c: char| c.is_ascii_alphabetic())
    });
    if !ours || relative || value.contains("calc(") || value.contains("var(") {
        return None;
    }
    let (mut m, mut c) = (Moves::default(), Cur::new(value, crate::sheet::UNITS));
    apply(&mut m, prop, &mut c)?;
    c.done().then(|| m.lines_css(prop)).flatten().filter(|s| !s.is_empty())
}

/// The same for a script.
pub fn key_css((stage, at): (Stage, f64)) -> String {
    format!("{} {}%", stage.css(), number(at as f32 * 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{Direction, FillMode};

    fn view(start: f32, size: f32, stuck: Vec<(f32, f32)>) -> Reading {
        Reading { at: 0.0, room: 2000.0, view: Some(View { start, size, port: 500.0, insets: [0.0; 2], stuck }) }
    }

    #[test]
    fn stages_of_a_view_timeline() {
        let small = view(700.0, 100.0, vec![]);
        for (s, want) in [
            (Stage::Cover, (200.0, 800.0)),
            (Stage::Contain, (300.0, 700.0)),
            (Stage::Entry, (200.0, 300.0)),
            (Stage::Exit, (700.0, 800.0)),
            (Stage::EntryCrossing, (200.0, 300.0)),
            (Stage::ExitCrossing, (700.0, 800.0)),
            (Stage::Scroll, (0.0, 2000.0)),
        ] {
            assert_eq!(small.stage(s), want, "{}", s.css());
        }
        // Taller than the scroller: it is contained while it covers the scroller.
        let tall = view(700.0, 600.0, vec![]);
        assert_eq!((tall.stage(Stage::Contain), tall.stage(Stage::Entry), tall.stage(Stage::EntryCrossing)), ((700.0, 800.0), (200.0, 700.0), (200.0, 800.0)));
    }

    /// A sticky box moves only those stages that come after it got stuck or before it came loose.
    #[test]
    fn stages_of_a_sticky_element() {
        let top = view(750.0, 100.0, vec![(300.0, 200.0)]);
        assert_eq!((top.stage(Stage::Cover), top.stage(Stage::Entry)), ((250.0, 1050.0), (250.0, 550.0)));
        let both = view(750.0, 600.0, vec![(750.0, -150.0), (850.0, 200.0)]);
        assert_eq!((both.stage(Stage::Contain), both.stage(Stage::EntryCrossing), both.stage(Stage::ExitCrossing)), ((600.0, 1050.0), (100.0, 850.0), (750.0, 1550.0)));
    }

    #[test]
    fn values_as_browsers_write_them() {
        for (prop, value, want) in [
            ("animation-timeline", "scroll(nearest block)", Some("scroll()")),
            ("animation-timeline", "scroll(x root)", Some("scroll(root x)")),
            ("animation-timeline", "view(auto auto)", Some("view()")),
            ("animation-range", "entry 0% entry 100%", Some("entry")),
            ("animation-range-start", "cover 20px", Some("cover 20px")),
            ("scroll-timeline", "--a block", Some("--a")),
            ("animation-range-start", "wrong 10%", None),
            ("width", "10px", None),
        ] {
            assert_eq!(canonical(prop, value).as_deref(), want, "{prop}: {value}");
        }
    }

    #[test]
    fn seconds_keep_their_proportions() {
        let given = |duration: f64| Timing { delay: 1000.0, end_delay: 0.0, duration, iterations: 1.0, start: 0.0, direction: Direction::Normal, fill: FillMode::None, easing: crate::timing::Easing::Linear };
        let mut d = Drive::new(Line::Scroll(Of::Root, Axis::Block), Default::default(), given(3000.0));
        d.span = [20.0, 60.0];
        assert_eq!((d.timing().delay, d.timing().duration), (10.0, 30.0));
        d.given = given(AUTO as f64);
        assert_eq!((d.timing().delay, d.timing().duration), (0.0, 40.0));
    }
}
