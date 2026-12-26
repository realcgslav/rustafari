//! Ustawienia ruchu: właściwości `transition-*` i `animation-*` oraz funkcje czasu.

use crate::{
    canon,
    computed::number,
    style::{Direction, FillMode, List, Moves, Stacking, copy_moves},
    timeline::{self, AUTO},
    values::Cur,
};
use std::{fmt::Write, rc::Rc};

/// Funkcja czasu: zamienia postęp ruchu na postęp wartości.
#[derive(Clone, PartialEq, Debug)]
pub enum Easing {
    Linear,
    Cubic([f32; 4]),
    /// Liczba stopni i to, czy skok jest na początku i na końcu.
    Steps(i32, bool, bool),
    /// Łamana z `linear()`: postęp i wartość.
    Points(Rc<[(f32, f32)]>),
}

impl Easing {
    /// Funkcja zapisana samodzielnie, np. przez skrypt.
    pub fn read(s: &str) -> Option<Easing> {
        let mut c = Cur::new(s, crate::sheet::UNITS);
        Easing::parse(&mut c).filter(|_| c.done())
    }

    pub const EASE: Easing = Easing::Cubic([0.25, 0.1, 0.25, 1.0]);
    const NAMED: [(&'static str, Easing); 7] = [
        ("linear", Easing::Linear),
        ("ease", Easing::EASE),
        ("ease-in", Easing::Cubic([0.42, 0.0, 1.0, 1.0])),
        ("ease-out", Easing::Cubic([0.0, 0.0, 0.58, 1.0])),
        ("ease-in-out", Easing::Cubic([0.42, 0.0, 0.58, 1.0])),
        ("step-start", Easing::Steps(1, true, false)),
        ("step-end", Easing::Steps(1, false, true)),
    ];

    pub fn parse(c: &mut Cur) -> Option<Easing> {
        if let Some(e) = c.one_of(&Self::NAMED) {
            return Some(e);
        }
        c.attempt(|c| {
            let (name, mut a) = c.function()?;
            let mut p = a.split_commas();
            let out = match name.to_ascii_lowercase().as_str() {
                "cubic-bezier" => {
                    let v: [f32; 4] = p.iter_mut().map(|c| c.number()).collect::<Option<Vec<_>>>()?.try_into().ok()?;
                    ((0.0..=1.0).contains(&v[0]) && (0.0..=1.0).contains(&v[2])).then_some(Easing::Cubic(v))?
                }
                "steps" => {
                    let n = p[0].integer()?;
                    let both = [("start", (true, false)), ("jump-start", (true, false)), ("end", (false, true)), ("jump-end", (false, true)), ("jump-none", (false, false)), ("jump-both", (true, true))];
                    let (start, end) = p.get_mut(1).map_or(Some((false, true)), |c| c.one_of(&both))?;
                    (p.len() <= 2 && n >= 1 + (!start && !end) as i32).then_some(Easing::Steps(n, start, end))?
                }
                "linear" => {
                    let mut points: Vec<(Option<f32>, f32)> = Vec::new();
                    for c in &mut p {
                        let mut at = c.percent();
                        let v = c.number()?;
                        at = at.or_else(|| c.percent());
                        points.push((at, v));
                        // Druga wartość procentowa daje odcinek, na którym nic się nie zmienia.
                        if let Some(end) = c.percent() {
                            points.push((Some(end), v));
                        }
                    }
                    Self::spread(points)?
                }
                _ => return None,
            };
            p.iter().all(Cur::done).then_some(out)
        })
    }

    /// Uzupełnia brakujące położenia punktów `linear()` tak jak w gradiencie.
    fn spread(mut points: Vec<(Option<f32>, f32)>) -> Option<Easing> {
        let n = points.len();
        if n == 0 {
            return None;
        }
        points[0].0.get_or_insert(0.0);
        if n > 1 {
            points[n - 1].0.get_or_insert(1.0);
        }
        let mut most = f32::MIN;
        for p in points.iter_mut().filter_map(|p| p.0.as_mut()) {
            most = most.max(*p);
            *p = most;
        }
        for i in 1..n {
            if points[i].0.is_none() {
                let end = (i..n).find(|&j| points[j].0.is_some())?;
                let (a, b) = (points[i - 1].0?, points[end].0?);
                points[i].0 = Some(a + (b - a) / (end - i + 1) as f32);
            }
        }
        Some(Easing::Points(points.into_iter().map(|p| (p.0.unwrap_or(0.0), p.1)).collect()))
    }

    /// Wartość dla postępu `t`. `before` oznacza czas przed początkiem ruchu, kiedy schodek jeszcze nie nastąpił.
    pub fn at(&self, t: f64, before: bool) -> f64 {
        match self {
            Easing::Linear => t,
            Easing::Cubic(v) => cubic(v.map(|v| v as f64), t),
            Easing::Steps(n, start, end) => {
                let steps = *n as f64;
                let mut now = (t * steps + 1e-9).floor() + *start as u8 as f64;
                if before && (t * steps).fract().abs() < 1e-9 {
                    now -= 1.0;
                }
                let jumps = steps - 1.0 + *start as u8 as f64 + *end as u8 as f64;
                if t >= 0.0 {
                    now = now.max(0.0);
                }
                if t <= 1.0 {
                    now = now.min(jumps);
                }
                now / jumps
            }
            Easing::Points(p) => {
                if p.len() == 1 {
                    return p[0].1 as f64;
                }
                let i = p.iter().rposition(|p| p.0 as f64 <= t).unwrap_or(0).min(p.len() - 2);
                let ((x0, y0), (x1, y1)) = (p[i], p[i + 1]);
                let (x0, y0, x1, y1) = (x0 as f64, y0 as f64, x1 as f64, y1 as f64);
                if x0 == x1 { if t < x0 { y0 } else { y1 } } else { y0 + (t - x0) / (x1 - x0) * (y1 - y0) }
            }
        }
    }

    pub fn css(&self) -> String {
        match self {
            Easing::Steps(n, true, false) => format!("steps({n}, start)"),
            Easing::Steps(n, false, true) => format!("steps({n})"),
            Easing::Steps(n, start, _) => format!("steps({n}, jump-{})", if *start { "both" } else { "none" }),
            Easing::Cubic(v) => match Self::NAMED.iter().find(|e| e.1 == *self) {
                Some(e) => e.0.into(),
                None => format!("cubic-bezier({})", v.map(number).join(", ")),
            },
            Easing::Linear => "linear".into(),
            Easing::Points(p) => format!("linear({})", p.iter().map(|p| format!("{} {}%", number(p.1), number(p.0 * 100.0))).collect::<Vec<_>>().join(", ")),
        }
    }

    /// Ile razy zmienia się wartość między początkiem a końcem. `None` oznacza zmianę ciągłą.
    pub(crate) fn jumps(&self) -> Option<i32> {
        if let Easing::Steps(n, ..) = self { Some(*n) } else { None }
    }
}

/// Krzywa Béziera od (0, 0) do (1, 1). Poza tym zakresem biegnie dalej po stycznej.
fn cubic([x1, y1, x2, y2]: [f64; 4], x: f64) -> f64 {
    let slope = |a: (f64, f64), b: (f64, f64)| if a.0 != 0.0 { a.1 / a.0 } else if a == (0.0, 0.0) && b.0 != 0.0 { b.1 / b.0 } else { 0.0 };
    if x <= 0.0 {
        return x * slope((x1, y1), (x2, y2));
    }
    if x >= 1.0 {
        return 1.0 + (x - 1.0) * slope((1.0 - x2, 1.0 - y2), (1.0 - x1, 1.0 - y1));
    }
    let at = |a: f64, b: f64, t: f64| ((1.0 - 3.0 * b + 3.0 * a) * t + (3.0 * b - 6.0 * a)) * t * t + 3.0 * a * t;
    // `x` rośnie razem z `t`, więc zawsze da się je znaleźć połowieniem.
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        if at(x1, x2, mid) < x { lo = mid } else { hi = mid }
    }
    at(y1, y2, (lo + hi) / 2.0)
}

/// Zegar jednego przebiegu, w milisekundach.
#[derive(Clone, PartialEq, Debug)]
pub struct Timing {
    pub delay: f64,
    pub end_delay: f64,
    pub duration: f64,
    pub iterations: f64,
    pub start: f64,
    pub direction: Direction,
    pub fill: FillMode,
    pub easing: Easing,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Phase {
    Idle,
    Before,
    Active,
    After,
}

/// Miejsce w ruchu: postęp po funkcji czasu i numer powtórzenia. Bez postępu efekt nic nie zmienia.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Moment {
    pub phase: Phase,
    pub progress: Option<f64>,
    pub iteration: f64,
}

impl Timing {
    /// Czas trwania wszystkich powtórzeń.
    pub fn active(&self) -> f64 {
        if self.duration == 0.0 || self.iterations == 0.0 { 0.0 } else { self.duration * self.iterations }
    }

    pub fn end(&self) -> f64 {
        (self.delay + self.active() + self.end_delay).max(0.0)
    }

    /// `back` oznacza ruch wstecz, który na granicach faz rozstrzyga odwrotnie.
    /// `ends` is for an animation driven by scrolling that is at the end of its timeline: that end still belongs to it.
    pub fn at(&self, time: Option<f64>, back: bool, ends: bool) -> Moment {
        let idle = Moment { phase: Phase::Idle, progress: None, iteration: 0.0 };
        let Some(time) = time else { return idle };
        let active = self.active();
        let before = self.delay.min(self.end()).max(0.0);
        let after = (self.delay + active).min(self.end()).max(0.0);
        let phase = if time < before || back && !ends && time == before {
            Phase::Before
        } else if time > after || !back && !ends && time == after {
            Phase::After
        } else {
            Phase::Active
        };
        let (from, to) = (matches!(self.fill, FillMode::Backwards | FillMode::Both), matches!(self.fill, FillMode::Forwards | FillMode::Both));
        let spent = match phase {
            Phase::Before if from => (time - self.delay).max(0.0),
            Phase::Active => time - self.delay,
            Phase::After if to => (time - self.delay).min(active).max(0.0),
            _ => return Moment { phase, ..idle },
        };
        // Parts of a percent rarely add up to exactly the whole.
        let last = phase != Phase::Before && (spent == active || (spent - active).abs() < active * 1e-9) && self.iterations != 0.0;
        let overall = if last || self.duration == 0.0 { if phase == Phase::Before { 0.0 } else { self.iterations } } else { spent / self.duration } + self.start;
        let mut simple = if overall.is_infinite() { self.start % 1.0 } else { overall % 1.0 };
        if simple == 0.0 && last && overall != 0.0 {
            simple = 1.0;
        }
        let iteration = match phase {
            Phase::After if self.iterations.is_infinite() => f64::INFINITY,
            _ if simple == 1.0 => overall.floor() - 1.0,
            _ => overall.floor(),
        };
        let odd = iteration.is_finite() && iteration % 2.0 != 0.0;
        let back = match self.direction {
            Direction::Normal => false,
            Direction::Reverse => true,
            Direction::Alternate => odd,
            Direction::AlternateReverse => !odd,
        };
        let directed = if back { 1.0 - simple } else { simple };
        let early = phase == Phase::Before && !back || phase == Phase::After && back;
        Moment { phase, progress: Some(self.easing.at(directed, early)), iteration }
    }
}

/// Element `i` listy, która powtarza się od początku. Pusta lista to wartość początkowa.
pub(crate) fn nth<T: Clone>(l: &List<T>, i: usize, or: T) -> T {
    l.as_ref().map_or(or, |l| l[i % l.len()].clone())
}

pub(crate) fn commas<T>(c: &mut Cur, f: impl Fn(&mut Cur) -> Option<T>) -> Option<List<T>> {
    Some(Some(c.split_commas().iter_mut().map(|c| f(c).filter(|_| c.done())).collect::<Option<Rc<[T]>>>()?))
}

fn duration(c: &mut Cur) -> Option<f32> {
    if c.keyword("auto") { Some(AUTO) } else { c.seconds().filter(|v| *v >= 0.0) }
}

fn iterations(c: &mut Cur) -> Option<f32> {
    if c.keyword("infinite") { Some(f32::INFINITY) } else { c.attempt(|c| c.number()).filter(|v| *v >= 0.0) }
}

const WIDE: [&str; 6] = ["default", "inherit", "initial", "unset", "revert", "revert-layer"];

/// Nazwa animacji albo `none`.
fn title(c: &mut Cur) -> Option<Option<Rc<str>>> {
    if c.keyword("none") {
        return Some(None);
    }
    let text = c.string().filter(|s| !s.is_empty()).map(|s| Rc::from(&*s));
    text.or_else(|| c.try_ident(|s| (!WIDE.iter().any(|w| w.eq_ignore_ascii_case(s))).then(|| s.into()))).map(Some)
}

/// Nazwa właściwości z `transition-property`.
fn property(c: &mut Cur) -> Option<Rc<str>> {
    c.try_ident(|s| (!WIDE.iter().any(|w| w.eq_ignore_ascii_case(s))).then(|| if s.starts_with("--") { s.into() } else { s.to_ascii_lowercase().into() }))
}

const BEHAVIOR: [(&str, bool); 2] = [("normal", false), ("allow-discrete", true)];
const RUNNING: [(&str, bool); 2] = [("running", false), ("paused", true)];

/// Whether the property is one of [`Moves`].
pub(crate) fn moves(name: &str) -> bool {
    ["transition", "animation", "scroll-timeline", "view-timeline", "timeline-scope"].iter().any(|p| name.starts_with(p))
}

/// Ustawia właściwość ruchu. `None` oznacza błąd albo nieznaną nazwę.
pub(crate) fn apply(m: &mut Moves, name: &str, c: &mut Cur) -> Option<()> {
    match name {
        "transition-property" => {
            let list = commas(c, property)?;
            // `none` stoi tylko samo, a sama nazwa `all` to wartość początkowa.
            let lone = |n: &str| list.as_deref().is_some_and(|l| l.len() == 1 && &*l[0] == n);
            if !lone("none") && list.iter().flat_map(|l| l.iter()).any(|n| &**n == "none") {
                return None;
            }
            m.transition_property = if lone("all") { None } else { list };
        }
        "transition-duration" => m.transition_duration = commas(c, |c| c.seconds().filter(|v| *v >= 0.0))?,
        "transition-delay" => m.transition_delay = commas(c, |c| c.seconds())?,
        "transition-timing-function" => m.transition_easing = commas(c, Easing::parse)?,
        "transition-behavior" => m.transition_discrete = commas(c, |c| c.one_of(&BEHAVIOR))?,
        "animation-name" => m.animation_name = commas(c, title)?,
        "animation-duration" => m.animation_duration = commas(c, duration)?,
        "animation-delay" => m.animation_delay = commas(c, |c| c.seconds())?,
        "animation-timing-function" => m.animation_easing = commas(c, Easing::parse)?,
        "animation-iteration-count" => m.animation_iterations = commas(c, iterations)?,
        "animation-direction" => m.animation_direction = commas(c, |c| c.one_of(Direction::TABLE))?,
        "animation-fill-mode" => m.animation_fill = commas(c, |c| c.one_of(FillMode::TABLE))?,
        "animation-play-state" => m.animation_paused = commas(c, |c| c.one_of(&RUNNING))?,
        "animation-composition" => m.animation_stacking = commas(c, |c| c.one_of(Stacking::TABLE))?,
        "transition" => {
            let mut out = Moves::default();
            let mut parts = c.split_commas();
            let many = parts.len() > 1;
            let mut rows = Vec::new();
            for c in &mut parts {
                let (mut name, mut times, mut easing, mut discrete) = (None, Vec::new(), None, None);
                if c.done() {
                    return None;
                }
                while !c.done() {
                    if times.len() < 2 && let Some(t) = c.seconds() {
                        times.push(t);
                    } else if easing.is_none() && let Some(e) = Easing::parse(c) {
                        easing = Some(e);
                    } else if discrete.is_none() && let Some(b) = c.one_of(&BEHAVIOR) {
                        discrete = Some(b);
                    } else if name.is_none() && let Some(n) = property(c) {
                        name = Some(n);
                    } else {
                        return None;
                    }
                }
                let time = |i: usize| times.get(i).copied().unwrap_or(0.0);
                if time(0) < 0.0 || many && name.as_deref() == Some("none") {
                    return None;
                }
                rows.push((name.unwrap_or_else(|| "all".into()), time(0), time(1), easing.unwrap_or(Easing::EASE), discrete.unwrap_or(false)));
            }
            out.transition_property = Some(rows.iter().map(|r| r.0.clone()).collect()).filter(|l: &Rc<[Rc<str>]>| l.len() > 1 || &*l[0] != "all");
            out.transition_duration = Some(rows.iter().map(|r| r.1).collect());
            out.transition_delay = Some(rows.iter().map(|r| r.2).collect());
            out.transition_easing = Some(rows.iter().map(|r| r.3.clone()).collect());
            out.transition_discrete = Some(rows.iter().map(|r| r.4).collect());
            copy_moves(m, &out, "transition-");
        }
        "animation" => {
            let mut out = Moves::default();
            let mut rows = Vec::new();
            for c in &mut c.split_commas() {
                let (mut times, mut easing, mut count, mut direction, mut fill, mut paused, mut name) = (Vec::new(), None, None, None, None, None, None);
                if c.done() {
                    return None;
                }
                while !c.done() {
                    if times.len() < 2 && let Some(t) = if times.is_empty() { duration(c).or_else(|| c.seconds()) } else { c.seconds() } {
                        times.push(t);
                    } else if easing.is_none() && let Some(e) = Easing::parse(c) {
                        easing = Some(e);
                    } else if count.is_none() && let Some(n) = iterations(c) {
                        count = Some(n);
                    } else if direction.is_none() && let Some(d) = c.one_of(Direction::TABLE) {
                        direction = Some(d);
                    } else if fill.is_none() && let Some(f) = c.one_of(FillMode::TABLE) {
                        fill = Some(f);
                    } else if paused.is_none() && let Some(p) = c.one_of(&RUNNING) {
                        paused = Some(p);
                    } else if name.is_none() && let Some(n) = title(c) {
                        name = Some(n);
                    } else {
                        return None;
                    }
                }
                let long = times.first().copied().unwrap_or(AUTO);
                if long < 0.0 && long != AUTO {
                    return None;
                }
                rows.push((long, easing.unwrap_or(Easing::EASE), times.get(1).copied().unwrap_or(0.0), count.unwrap_or(1.0), direction.unwrap_or(Direction::Normal), fill.unwrap_or(FillMode::None), paused.unwrap_or(false), name.flatten()));
            }
            out.animation_duration = Some(rows.iter().map(|r| r.0).collect());
            out.animation_easing = Some(rows.iter().map(|r| r.1.clone()).collect());
            out.animation_delay = Some(rows.iter().map(|r| r.2).collect());
            out.animation_iterations = Some(rows.iter().map(|r| r.3).collect());
            out.animation_direction = Some(rows.iter().map(|r| r.4).collect());
            out.animation_fill = Some(rows.iter().map(|r| r.5).collect());
            out.animation_paused = Some(rows.iter().map(|r| r.6).collect());
            out.animation_name = Some(rows.iter().map(|r| r.7.clone()).collect());
            copy_moves(m, &out, "animation-");
            return Some(());
        }
        _ => return timeline::apply(m, name, c),
    }
    // Listę pilnuje `commas`, a przy skrótach pętle powyżej.
    Some(())
}

impl Moves {
    /// Ustawienia przejścia `i` z listy: czas i opóźnienie w sekundach, funkcja czasu i zgoda na skoki.
    pub(crate) fn transition(&self, i: usize) -> (f32, f32, Easing, bool) {
        (nth(&self.transition_duration, i, 0.0), nth(&self.transition_delay, i, 0.0), nth(&self.transition_easing, i, Easing::EASE), nth(&self.transition_discrete, i, false))
    }

    /// Czy jakaś zmiana wartości może trwać.
    pub(crate) fn eases(&self) -> bool {
        let n = self.transition_property.as_ref().map_or(1, |l| l.len());
        (0..n).any(|i| {
            let (duration, delay, ..) = self.transition(i);
            duration.max(0.0) + delay > 0.0
        })
    }

    pub(crate) fn css(&self, name: &str) -> Option<String> {
        fn list<T>(l: &List<T>, or: &str, f: impl Fn(&T) -> String) -> String {
            l.as_ref().map_or_else(|| or.into(), |l| l.iter().map(f).collect::<Vec<_>>().join(", "))
        }
        fn word<T: PartialEq + Copy>(table: &'static [(&'static str, T)]) -> impl Fn(&T) -> String {
            move |v| table.iter().find(|t| t.1 == *v).map_or("", |t| t.0).into()
        }
        let time = |v: &f32| number(*v) + "s";
        // Older pages expect a number, so `auto` shows only where it means something else.
        let long = |v: &f32| if *v != AUTO { time(v) } else if self.animation_timeline.is_some() { "auto".into() } else { "0s".into() };
        let count = |v: &f32| if v.is_infinite() { "infinite".into() } else { number(*v) };
        let title = |n: &Option<Rc<str>>| n.as_ref().map_or("none".into(), |n| if WIDE.iter().chain(&["none"]).any(|w| w.eq_ignore_ascii_case(n)) { format!("\"{n}\"") } else { canon::ident(n) });
        Some(match name {
            "transition-property" => list(&self.transition_property, "all", |n| canon::ident(n)),
            "transition-duration" => list(&self.transition_duration, "0s", time),
            "transition-delay" => list(&self.transition_delay, "0s", time),
            "transition-timing-function" => list(&self.transition_easing, "ease", Easing::css),
            "transition-behavior" => list(&self.transition_discrete, "normal", word(&BEHAVIOR)),
            "animation-name" => list(&self.animation_name, "none", title),
            "animation-duration" => list(&self.animation_duration, &long(&AUTO), long),
            "animation-delay" => list(&self.animation_delay, "0s", time),
            "animation-timing-function" => list(&self.animation_easing, "ease", Easing::css),
            "animation-iteration-count" => list(&self.animation_iterations, "1", count),
            "animation-direction" => list(&self.animation_direction, "normal", word(Direction::TABLE)),
            "animation-fill-mode" => list(&self.animation_fill, "none", word(FillMode::TABLE)),
            "animation-play-state" => list(&self.animation_paused, "running", word(&RUNNING)),
            "animation-composition" => list(&self.animation_stacking, "replace", word(Stacking::TABLE)),
            "transition" => {
                let all: Rc<[Rc<str>]> = Rc::new(["all".into()]);
                let names = self.transition_property.as_ref().unwrap_or(&all);
                let one = |(i, n): (usize, &Rc<str>)| {
                    let (duration, delay, easing, discrete) = self.transition(i);
                    let mut out = String::new();
                    let mut put = |on: bool, s: String| if on { let _ = write!(out, "{}{s}", if out.is_empty() { "" } else { " " }); };
                    put(&**n != "all", canon::ident(n));
                    put(duration != 0.0 || delay != 0.0, time(&duration));
                    put(easing != Easing::EASE, easing.css());
                    put(delay != 0.0, time(&delay));
                    put(discrete, "allow-discrete".into());
                    if out.is_empty() { "all".into() } else { out }
                };
                names.iter().enumerate().map(one).collect::<Vec<_>>().join(", ")
            }
            // The shorthand only resets these, so it can't say what they are.
            "animation" if self.animation_timeline.is_some() || self.animation_range_start.is_some() || self.animation_range_end.is_some() => String::new(),
            "animation" => {
                let none: Rc<[Option<Rc<str>>]> = Rc::new([None]);
                let one = |(i, n): (usize, &Option<Rc<str>>)| {
                    let (duration, delay, easing) = (nth(&self.animation_duration, i, AUTO), nth(&self.animation_delay, i, 0.0), nth(&self.animation_easing, i, Easing::EASE));
                    let (n_, direction) = (nth(&self.animation_iterations, i, 1.0), nth(&self.animation_direction, i, Direction::Normal));
                    let (fill, paused) = (nth(&self.animation_fill, i, FillMode::None), nth(&self.animation_paused, i, false));
                    let mut out = String::new();
                    let mut put = |on: bool, s: String| if on { let _ = write!(out, "{}{s}", if out.is_empty() { "" } else { " " }); };
                    put(duration > 0.0 || delay != 0.0, long(&duration));
                    put(easing != Easing::EASE, easing.css());
                    put(delay != 0.0, time(&delay));
                    put(n_ != 1.0, count(&n_));
                    put(direction != Direction::Normal, word(Direction::TABLE)(&direction));
                    put(fill != FillMode::None, word(FillMode::TABLE)(&fill));
                    put(paused, "paused".into());
                    put(n.is_some(), title(n));
                    if out.is_empty() { "none".into() } else { out }
                };
                self.animation_name.as_ref().unwrap_or(&none).iter().enumerate().map(one).collect::<Vec<_>>().join(", ")
            }
            _ => return self.lines_css(name),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::values::Units;

    fn easing(s: &str) -> Option<Easing> {
        let mut c = Cur::new(s, Units::new(16.0));
        Easing::parse(&mut c).filter(|_| c.done())
    }

    #[test]
    fn funkcje_czasu() {
        for (s, points) in [
            ("ease", &[(0.0, 0.0), (0.25, 0.4085), (0.5, 0.8024), (1.0, 1.0)][..]),
            ("steps(2)", &[(0.0, 0.0), (0.49, 0.0), (0.5, 0.5), (1.0, 1.0)]),
            ("steps(2, start)", &[(0.0, 0.5), (0.5, 1.0), (1.0, 1.0)]),
            ("steps(3, jump-none)", &[(0.0, 0.0), (0.4, 0.5), (0.9, 1.0)]),
            ("linear(0, 0.5 20%, 1)", &[(0.1, 0.25), (0.6, 0.75), (1.0, 1.0)]),
            ("cubic-bezier(0, 1.5, 1, -0.5)", &[(1.5, 1.0), (-0.5, 0.0)]),
        ] {
            let e = easing(s).unwrap();
            for &(t, want) in points {
                assert!((e.at(t, false) - want).abs() < 2e-3, "{s} w {t}: {}", e.at(t, false));
            }
        }
        assert!(["steps(0)", "steps(1, jump-none)", "cubic-bezier(2, 0, 0, 0)", "linear()"].iter().all(|s| easing(s).is_none()));
    }

    #[test]
    fn fazy_i_powtorzenia() {
        let t = Timing { delay: 100.0, end_delay: 0.0, duration: 200.0, iterations: 2.5, start: 0.0, direction: Direction::Alternate, fill: FillMode::Both, easing: Easing::Linear };
        for (time, phase, progress, iteration) in [(0.0, Phase::Before, 0.0, 0.0), (150.0, Phase::Active, 0.25, 0.0), (350.0, Phase::Active, 0.75, 1.0), (900.0, Phase::After, 0.5, 2.0)] {
            let m = t.at(Some(time), false, false);
            assert_eq!((m.phase, m.iteration), (phase, iteration), "{time}");
            assert!((m.progress.unwrap() - progress).abs() < 1e-9, "{time}: {m:?}");
        }
        assert_eq!(Timing { fill: FillMode::None, ..t }.at(Some(0.0), false, false).progress, None);
    }

    #[test]
    fn skroty_wracaja_jako_tekst() {
        let show = |name: &str, v: &str| {
            let mut m = Moves::default();
            apply(&mut m, name, &mut Cur::new(v, Units::new(16.0))).and_then(|_| m.css(name))
        };
        for (name, v, want) in [
            ("transition", "1s -3s cubic-bezier(0, -2, 1, 3) top", "top 1s cubic-bezier(0, -2, 1, 3) -3s"),
            ("transition", "all 1s", "1s"),
            ("transition", "all, all", "all, all"),
            ("animation", "anim paused both reverse 4 1s -3s", "1s -3s 4 reverse both paused anim"),
            ("transition-delay", "calc(2 * 50ms + 1s)", "1.1s"),
            ("animation-name", "\"none\", both", "\"none\", both"),
        ] {
            assert_eq!(show(name, v).as_deref(), Some(want), "{name}: {v}");
        }
        for (name, v) in [("transition", "top 1s, none"), ("animation-duration", "-1s"), ("animation-duration", "0"), ("animation-name", "a b"), ("transition", "1s 2s 3s")] {
            assert_eq!(show(name, v), None, "{name}: {v}");
        }
    }
}
