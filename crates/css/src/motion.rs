//! Ruch: przejścia, animacje z `@keyframes` i animacje ze skryptów. Kaskada daje styl bez ruchu, a ten moduł nakłada na
//! niego stan z bieżącej chwili. Między klatkami wystarczą zapamiętane style, więc reguł nie trzeba dopasowywać od nowa.

use crate::{
    lexer::{Lexer, Token},
    registered::Syntax,
    selector::Pseudo,
    sheet::{self, UNITS},
    style::{self, Direction, Display, FillMode, Stacking, Style},
    timeline::{self, AUTO, Drive, Edge, Line, Reading, Stage},
    timing::{Easing, Moment, Phase, Timing, nth},
    values::Cur,
};
use rf_dom::{Document, FastMap, NodeId};
use std::{cell::RefCell, collections::HashSet, rc::Rc};

/// Ruch strony, wspólny dla kaskady, silnika i skryptów.
pub type Handle = Rc<RefCell<Motion>>;

/// Element albo jego pseudoelement.
pub type Place = (NodeId, Option<Pseudo>);

/// Zmiana zegara, która czeka na najbliższą klatkę.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Wait {
    No,
    Play,
    Pause,
}

/// Położenie w czasie: moment startu albo czas zatrzymany. Oba w milisekundach osi czasu strony.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Clock {
    pub start: Option<f64>,
    pub hold: Option<f64>,
    pub rate: f64,
    /// Tempo, które zacznie obowiązywać razem z końcem oczekiwania.
    pub next: Option<f64>,
    pub wait: Wait,
}

impl Clock {
    fn new(paused: bool) -> Clock {
        Clock { start: None, hold: Some(0.0), rate: 1.0, next: None, wait: if paused { Wait::Pause } else { Wait::Play } }
    }

    pub fn time(&self, now: f64) -> Option<f64> {
        self.hold.or_else(|| Some((now - self.start?) * self.rate))
    }

    /// Kończy oczekiwanie na klatkę.
    fn settle(&mut self, now: f64) {
        let time = self.time(now).unwrap_or(0.0);
        let wait = std::mem::replace(&mut self.wait, Wait::No);
        if wait == Wait::No {
            return;
        }
        self.rate = self.next.take().unwrap_or(self.rate);
        (self.start, self.hold) = match wait {
            Wait::Pause => (None, Some(time)),
            _ if self.rate == 0.0 => (Some(now), Some(time)),
            _ => (Some(now - time / self.rate), None),
        };
    }

    fn runs(&self) -> bool {
        self.wait != Wait::No || self.hold.is_none() && self.start.is_some() && self.rate != 0.0
    }
}

/// Klatka kluczowa tak, jak ją zapisano.
#[derive(Clone, PartialEq, Debug)]
pub struct Key {
    /// Minus infinity when `stage` has no place on the timeline. Such a keyframe doesn't count.
    pub offset: f64,
    /// A place named by a part of a view timeline, such as `entry 25%`. The offset then follows from the layout.
    pub stage: Option<(Stage, f64)>,
    pub easing: Easing,
    pub stacking: Option<Stacking>,
    pub css: Rc<str>,
}

pub enum Kind {
    Transition {
        name: Rc<str>,
        from: Rc<Style>,
        to: Rc<Style>,
        /// Wartość, od której liczy się droga powrotna, i ułamek drogi, jaki to przejście ma do przebycia.
        origin: Rc<Style>,
        part: f64,
    },
    /// Animacja z `@keyframes`: nazwa i miejsce na liście `animation-name`.
    Css { name: Rc<str>, body: Rc<str>, at: usize },
    Script,
}

/// Klatka z wartościami obliczonymi dla elementu.
struct Frame {
    offset: f64,
    /// Which of the keyframes it comes from.
    key: usize,
    easing: Easing,
    stacking: Stacking,
    style: Style,
}

/// Klatki kluczowe elementu i właściwości, które zmieniają, z numerami klatek.
#[derive(Default)]
struct Track {
    frames: Vec<Frame>,
    names: Vec<(Rc<str>, Vec<usize>)>,
    /// What the frames without a place on the timeline would change. Only scripts can see them.
    lost: Vec<(Rc<str>, usize)>,
}

#[derive(Clone, Copy, Default)]
pub struct Taken {
    pub clock: bool,
    pub timing: bool,
    pub keys: bool,
    pub line: bool,
    pub range: bool,
}

pub struct Effect {
    pub id: u32,
    /// Przeliczenie stylów, w którym powstał.
    batch: u32,
    pub kind: Kind,
    pub clock: Clock,
    pub timing: Timing,
    pub keys: Rc<[Key]>,
    pub stacking: Stacking,
    /// Co przejął skrypt: zegar, ustawienia czasu i klatki. Właściwości `animation-*` już na to nie działają.
    pub taken: Taken,
    /// Czy skrypt trzyma obiekt tej animacji, więc trzeba mu powiedzieć, jak się skończyła.
    pub held: bool,
    /// What moves it, when it isn't time. Its clock then counts in percent of that timeline.
    pub drive: Option<Box<Drive>>,
    track: Option<Track>,
    /// Faza i powtórzenie, o których strona już wie.
    told: (Phase, f64),
    /// Postęp, który widać na ekranie.
    drawn: Option<f64>,
}

impl Effect {
    fn new(id: u32, kind: Kind, timing: Timing, keys: Rc<[Key]>, paused: bool) -> Effect {
        Effect { id, batch: 0, kind, clock: Clock::new(paused), timing, keys, stacking: Stacking::Replace, taken: Taken::default(), held: false, drive: None, track: None, told: (Phase::Idle, 0.0), drawn: None }
    }

    pub fn moment(&self, now: f64) -> Moment {
        let mut time = self.time(now);
        // Pixels turned into percent rarely meet the ends exactly.
        if self.drive.is_some() {
            let ends = [self.timing.delay, self.timing.delay + self.timing.active()];
            time = time.map(|t| ends.into_iter().find(|e| (e - t).abs() < 1e-5).unwrap_or(t));
        }
        self.timing.at(time, self.clock.rate < 0.0, self.drive.as_ref().is_some_and(|d| d.at_end()))
    }

    /// The time of the animation, by its own timeline or by `now`.
    pub fn time(&self, now: f64) -> Option<f64> {
        match &self.drive {
            Some(d) => self.clock.hold.or_else(|| self.clock.time(d.time?)),
            None => self.clock.time(now),
        }
    }

    /// Takes over what the layout says about the timeline, and tells whether that moved the animation.
    fn lead(&mut self, found: Option<(Place, Line)>, r: Option<Reading>) -> bool {
        let state = |f: &Effect| (f.clock, f.drive.as_ref().map(|d| (d.time, d.span)));
        let old = state(self);
        self.follow(found, r);
        old != state(self)
    }

    fn follow(&mut self, found: Option<(Place, Line)>, r: Option<Reading>) {
        let Some(d) = &mut self.drive else { return };
        (d.found, d.time, d.fresh) = (found, r.as_ref().and_then(Reading::time), false);
        if let Some(r) = r.as_ref().filter(|_| d.time.is_some()) {
            d.span = [r.edge(&d.range[0], false), r.edge(&d.range[1], true)];
        }
        self.timing = d.timing();
        if let Some(keys) = d.place(&self.keys, r.as_ref().filter(|_| d.time.is_some())) {
            (self.keys, self.track) = (keys, None);
        }
        let (Some(now), c) = (d.time, &mut self.clock) else { return };
        let from = d.span[(c.next.unwrap_or(c.rate) < 0.0) as usize];
        if c.wait == Wait::No {
            if d.aligned && c.start.is_some() {
                c.start = Some(from);
            }
            return;
        }
        let rate = c.next.take().unwrap_or(c.rate);
        // Until now it ran at the old rate.
        let time = c.hold.unwrap_or_else(|| c.start.map_or((now - from) * rate, |s| (now - s) * c.rate));
        (c.start, c.hold) = match std::mem::replace(&mut c.wait, Wait::No) {
            Wait::Pause => (None, Some(time)),
            _ if d.aligned => (Some(from), None),
            _ if rate == 0.0 => (Some(now), Some(time)),
            _ => (Some(now - time / rate), None),
        };
        c.rate = rate;
    }

    fn is(&self, prop: &str) -> bool {
        matches!(&self.kind, Kind::Transition { name, .. } if **name == *prop)
    }

    /// Kolejność nakładania: przejścia, potem animacje z arkusza, a na wierzchu te ze skryptów.
    pub fn rank(&self) -> (u8, u32) {
        match &self.kind {
            Kind::Transition { .. } => (0, self.id),
            Kind::Css { at, .. } => (1, *at as u32),
            Kind::Script => (2, self.id),
        }
    }

    /// Kiedy zmieni się obraz: teraz, później albo nigdy.
    fn next(&self, now: f64) -> Option<f64> {
        // Scrolling and a new layout ask for a frame by themselves.
        if let Some(d) = &self.drive {
            return (d.fresh && self.clock.wait != Wait::No).then_some(now);
        }
        if self.clock.wait != Wait::No {
            return Some(now);
        }
        let (Some(start), None) = (self.clock.start, self.clock.hold) else { return None };
        let (t, rate) = (self.clock.time(now)?, self.clock.rate);
        let at = |time: f64| start + time / rate;
        match self.moment(now).phase {
            Phase::After if rate > 0.0 && matches!(self.kind, Kind::Script) && t < self.timing.end() => Some(at(self.timing.end())),
            _ if rate <= 0.0 => (rate < 0.0 && t > 0.0).then_some(now),
            Phase::Before => Some(at(self.timing.delay)),
            Phase::Active => Some(self.step(t).map_or(now, |t| at(t).max(now))),
            _ => None,
        }
    }

    /// Kiedy skończy się ruch, którego nie widać. Skrypt może czekać na jego koniec.
    fn over(&self, now: f64) -> Option<f64> {
        let (Some(start), None, None) = (self.clock.start, self.clock.hold, &self.drive) else { return None };
        let end = if self.clock.rate > 0.0 { self.timing.end() } else { 0.0 };
        Some(start + end / self.clock.rate).filter(|t| t.is_finite() && *t > now)
    }

    /// When the page has to hear next about a motion that it doesn't show: at its start, its next repetition or its end.
    fn turn(&self, now: f64) -> Option<f64> {
        let start = self.clock.start.filter(|_| self.clock.hold.is_none() && self.drive.is_none())?;
        if self.clock.rate <= 0.0 {
            return self.next(now);
        }
        let m = self.moment(now);
        let at = match m.phase {
            Phase::Before => self.timing.delay,
            Phase::Active => self.timing.end().min(self.timing.delay + (m.iteration + 1.0 - self.timing.start) * self.timing.duration),
            _ => return None,
        };
        // As in `step`, rounding must not leave us just before that moment.
        Some((start + at / self.clock.rate).max(now) + 0.01).filter(|t| t.is_finite())
    }

    /// When the picture changes next, or `None` when it changes all the time. Between two equal keyframes nothing moves, and an
    /// easing made of steps only jumps, so a blinking caret wakes the processor a few times a second and not sixty.
    fn step(&self, t: f64) -> Option<f64> {
        let timing = &self.timing;
        // The parts of the way: where one starts, how it runs, and whether its value stays the same.
        let paths: Vec<Vec<(f64, &Easing, bool)>> = match &self.track {
            Some(t) if timing.easing == Easing::Linear => t.names.iter().map(|(name, keys)| t.parts(name, keys)).collect(),
            None if matches!(self.kind, Kind::Transition { .. }) => vec![vec![(0.0, &timing.easing, false)]],
            _ => return None,
        };
        if timing.duration <= 0.0 {
            return None;
        }
        let spent = (t - timing.delay) / timing.duration + timing.start;
        // Gdy postęp biegnie raz w jedną, raz w drugą stronę, wystarczy zatrzymać się w punktach dla obu kierunków.
        let p = spent.rem_euclid(1.0);
        let mut next = 1.0f64;
        let both = |at: f64| if timing.direction == Direction::Normal { [at; 2] } else { [at, 1.0 - at] };
        for mut marks in paths {
            if marks[0].0 > 0.0 {
                marks.insert(0, (0.0, marks[0].1, false));
            }
            for (i, &(from, easing, still)) in marks.iter().enumerate() {
                let to = marks.get(i + 1).map_or(1.0, |m| m.0);
                if to <= from {
                    continue;
                }
                let jumps = if still { Some(1) } else { easing.jumps() };
                if jumps.is_none() && both(p).into_iter().any(|p| (from..to).contains(&p)) {
                    return None;
                }
                let n = jumps.unwrap_or(1);
                for j in 0..=n {
                    let at = from + (to - from) * j as f64 / n as f64;
                    both(at).into_iter().filter(|a| *a > p + 1e-6).for_each(|a| next = next.min(a));
                }
            }
        }
        // Mały zapas, żeby zaokrąglenie nie zostawiło nas tuż przed skokiem.
        Some(t + (next - p) * timing.duration + 0.01)
    }
}

impl Track {
    /// The parts of the way of one property: where each starts, how it runs, and whether its value stays the same.
    fn parts(&self, name: &str, keys: &[usize]) -> Vec<(f64, &Easing, bool)> {
        let same = |a: &Frame, b: &Frame| {
            let value = if name.starts_with("--") { a.style.var(name) == b.style.var(name) } else { a.style.same_value(name, &b.style) };
            value && a.stacking == b.stacking
        };
        let of = |(n, &i): (usize, &usize)| (self.frames[i].offset, &self.frames[i].easing, keys.get(n + 1).is_some_and(|&j| same(&self.frames[i], &self.frames[j])));
        keys.iter().enumerate().map(of).collect()
    }
}

/// Zdarzenie dla skryptów.
#[derive(Clone, PartialEq, Debug)]
pub struct Event {
    /// Np. `animationstart`.
    pub kind: &'static str,
    pub place: Place,
    /// Nazwa animacji albo właściwości.
    pub name: Rc<str>,
    /// Czas od początku ruchu w sekundach.
    pub elapsed: f64,
    pub id: u32,
    /// Kiedy zdarzenie zaszło na osi czasu.
    at: f64,
}

#[derive(Default)]
struct Entry {
    /// Styl bez ruchu z ostatniego przeliczenia. Od niego zaczynają się przejścia.
    base: Option<Rc<Style>>,
    /// Styl sprzed bieżącego przeliczenia. Zapytania o kontenery liczą element w jednym przeliczeniu kilka razy.
    last: Option<Rc<Style>>,
    /// Numer przeliczenia, w którym element był na stronie.
    seen: u32,
    run: Option<Box<Run>>,
}

struct Run {
    /// Kolejność taka, w jakiej efekty nakładają się na siebie.
    effects: Vec<Effect>,
    parent: Rc<Style>,
    shown: Rc<Style>,
    /// Chwila, dla której policzono `shown`. Brak oznacza, że trzeba policzyć od nowa.
    at: Option<f64>,
}

/// Element, którego wygląd zmienił sam upływ czasu.
pub struct Change {
    pub place: Place,
    pub old: Rc<Style>,
    /// `None`, gdy nowy styl umie policzyć tylko kaskada.
    pub new: Option<Rc<Style>>,
}

/// To, czego ruch potrzebuje od kaskady.
pub(crate) trait Source {
    /// Styl elementu z dodatkowymi deklaracjami, które wygrywają ze wszystkim poza `!important`.
    fn with(&mut self, css: &str) -> Style;
    /// Styl z regułami `@starting-style`, gdy jakieś pasują.
    fn starting(&mut self) -> Option<Rc<Style>>;
    /// Ciało `@keyframes` o podanej nazwie.
    fn keyframes(&mut self, name: &str) -> Option<Rc<str>>;
    /// Czy właściwość ma deklarację `!important`.
    fn important(&mut self, name: &str) -> bool;
    /// What `@property` says that the variable accepts.
    fn syntax(&self, name: &str) -> Option<Rc<Syntax>>;
    fn registered(&self) -> Vec<Rc<str>>;
}

#[derive(Default)]
pub struct Motion {
    /// Czas bieżącej klatki. W trakcie jednego zadania się nie zmienia.
    pub now: f64,
    /// Czy ktoś słucha zdarzeń, czyli czy strona ma skrypty.
    pub listen: bool,
    entries: FastMap<Place, Entry>,
    /// Style z ekranu sprzed trwającego przeliczenia.
    before: FastMap<NodeId, Rc<Style>>,
    events: Vec<Event>,
    last_id: u32,
    /// Ostatni numer sprzed bieżącego przeliczenia.
    first_id: u32,
    pass: u32,
    /// Elementy, którym skrypt zmienił ruch.
    touched: Vec<NodeId>,
    /// Zegary skończonych przejść, o które skrypt może jeszcze zapytać.
    ended: Vec<(u32, Clock)>,
    /// Rośnie po każdej zmianie ze skryptu.
    pub version: u64,
    /// Elements that name timelines for others, with their styles and the last recalculation that saw them.
    lines: FastMap<Place, (Rc<Style>, u32)>,
    /// Whether anything runs with scrolling.
    led: bool,
    /// Whether scrolling or a new layout has moved such an animation since the last question.
    stirred: bool,
    /// What runs where nobody can see it. It stands still until its next event, a question of a script, or until it comes into view.
    pub away: HashSet<Place>,
}

/// Sekundy ze stylu w milisekundach, bez szumu z zaokrągleń `f32`.
fn ms(seconds: f32) -> f64 {
    (seconds as f64 * 1e6).round() / 1e3
}

fn same(name: &str, a: &Style, b: &Style) -> bool {
    if name.starts_with("--") { a.var(name) == b.var(name) } else { a.same_value(name, b) }
}

/// Properties that change only what is painted, in the place where it was.
const INK: [&str; 16] = [
    "opacity", "color", "background-color", "background-position", "background-position-x", "background-position-y", "background-size", "border-top-color", "border-right-color",
    "border-bottom-color", "border-left-color", "outline-color", "text-decoration-color", "backdrop-filter", "clip-path", "visibility",
];
/// And those with which it gets elsewhere.
const SHIFTS: [&str; 8] = ["transform", "translate", "rotate", "scale", "offset-distance", "filter", "box-shadow", "text-shadow"];

/// Properties whose state in between has to go through the cascade, because other values of the element depend on them.
fn textual(name: &str) -> bool {
    name.starts_with("--") || name == "font-size"
}

impl Motion {
    pub fn fresh_id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    pub(crate) fn knows(&self, place: &Place) -> bool {
        !self.entries.is_empty() && self.entries.contains_key(place) || !self.lines.is_empty() && self.lines.contains_key(place)
    }

    /// Element z niezmienionym stylem, na którym nic nie trwa: wystarczy odnotować, że nadal jest na stronie.
    pub(crate) fn rests(&mut self, place: &Place, style: &Rc<Style>) -> bool {
        let line = self.lines.get_mut(place).map(|l| {
            l.1 = self.pass;
            &l.0
        });
        let Some(e) = self.entries.get_mut(place) else {
            return match line {
                Some(old) => Rc::ptr_eq(old, style) && !style.rare.moves.as_ref().is_some_and(|m| m.eases() || m.animation_name.is_some()),
                None => style.rare.moves.is_none(),
            };
        };
        let same = e.run.is_none() && e.base.as_ref().is_some_and(|b| Rc::ptr_eq(b, style));
        if same {
            (e.seen, e.last) = (self.pass, e.base.clone());
        }
        same
    }

    /// Zapamiętuje styl, który element ma teraz na ekranie. `newer` zastępuje zapamiętany wcześniej.
    pub fn remember(&mut self, n: NodeId, style: &Rc<Style>, newer: bool) {
        if newer {
            self.before.insert(n, style.clone());
        } else {
            self.before.entry(n).or_insert_with(|| style.clone());
        }
    }

    /// Między klatkami czas strony stoi, ale gdy nic się nie rusza, klatek nie ma i zadanie musi zastać czas bieżący.
    /// Whether it has to be worked out what the motion that stands still looks like by now.
    pub fn catch_up(&mut self, clock: f64) -> bool {
        const FRAME: f64 = 1000.0 / 60.0;
        let frames = ((clock - self.now) / FRAME).floor();
        if frames >= 1.0 && self.next().is_none_or(|t| t > clock) {
            self.now += frames * FRAME;
            return !self.away.is_empty();
        }
        false
    }

    /// Changes with every new style and every change made by a script.
    pub fn era(&self) -> (u64, u32) {
        (self.version, self.pass)
    }

    pub fn running(&self) -> impl Iterator<Item = &Place> {
        self.entries.iter().filter(|e| e.1.run.is_some() && e.1.base.is_some()).map(|e| e.0)
    }

    /// The looks that an element goes through while it moves, dense enough to tell where it gets to. `None`, when more than its
    /// paint moves, or when too much moves at once.
    pub fn looks(&mut self, place: &Place) -> Option<Vec<Rc<Style>>> {
        let now = self.now;
        let e = self.entries.get_mut(place)?;
        let (base, run) = (e.base.clone()?, e.run.as_mut()?);
        let mut movers = Vec::new();
        for (i, f) in run.effects.iter().enumerate() {
            let t = f.track.as_ref().filter(|_| !matches!(f.kind, Kind::Transition { .. }))?;
            let has = |l: &[&str]| t.names.iter().filter(|n| l.contains(&&*n.0)).count();
            if has(&INK) + has(&SHIFTS) < t.names.len() {
                return None;
            }
            if has(&SHIFTS) > 0 {
                movers.push(i);
            }
        }
        // Each of two motions can be anywhere while the other one is at any point.
        let steps = [0, 20, 10].get(movers.len()).copied()?;
        let points = |f: &Effect| -> Vec<f64> {
            let keys = f.track.iter().flat_map(|t| t.frames.iter().map(|f| f.offset));
            // The very end of a repetition already belongs to the next one.
            (0..=steps).map(|i| i as f64 / steps as f64).chain(keys).map(|p| f.timing.delay + f.timing.duration * p.min(1.0 - 1e-6)).collect()
        };
        let times: Vec<Vec<f64>> = movers.iter().map(|&i| points(&run.effects[i])).collect();
        let kept: Vec<_> = run.effects.iter().map(|f| (f.clock, f.drawn)).collect();
        let mut out = Vec::new();
        for n in 0..times.iter().map(Vec::len).product() {
            let mut n = n;
            for (&i, t) in movers.iter().zip(&times) {
                run.effects[i].clock = Clock { start: None, hold: Some(t[n % t.len()]), rate: 1.0, next: None, wait: Wait::No };
                n /= t.len();
            }
            out.push(sample(&mut run.effects, &base, now));
        }
        run.effects.iter_mut().zip(kept).for_each(|(f, k)| (f.clock, f.drawn) = k);
        Some(out)
    }

    /// Zaczyna przeliczanie stylów. Przy całej stronie mogły się zmienić także jednostki i arkusze, od których zależą klatki.
    pub fn begin(&mut self, whole: bool) {
        self.pass += 1;
        self.first_id = self.last_id;
        if whole {
            self.entries.values_mut().filter_map(|e| e.run.as_mut()).flat_map(|r| &mut r.effects).for_each(|f| f.track = None);
        }
    }

    /// Kończy przeliczanie: ruch elementów, które zniknęły ze strony, ustaje. `gone` sprawdza te, których styl nie był potrzebny.
    pub fn finish(&mut self, gone: impl Fn(NodeId) -> bool) {
        self.before = FastMap::default();
        self.entries.values_mut().for_each(|e| e.last = None);
        let pass = self.pass;
        let lost: Vec<Place> = self.entries.iter().filter(|(p, e)| e.seen != pass && gone(p.0)).map(|(p, _)| *p).collect();
        lost.into_iter().for_each(|p| self.end(p));
        self.lines.retain(|p, l| l.1 == pass || !gone(p.0));
    }

    /// Whether the motion of any of these elements depends on when their styles are computed: something moves there or may start to.
    pub fn watches(&self, any: impl Fn(NodeId) -> bool) -> bool {
        self.entries.keys().map(|p| p.0).chain(self.before.keys().copied()).any(any)
    }

    /// Zapomina elementy, których już nie ma.
    pub fn retain(&mut self, alive: impl Fn(&NodeId) -> bool) {
        self.entries.retain(|p, _| alive(&p.0));
        self.lines.retain(|p, _| alive(&p.0));
        self.events.retain(|e| alive(&e.place.0));
    }

    /// Element wypadł ze strony. Jego ruch ustaje, nawet jeśli zaraz wróci w inne miejsce.
    pub fn leave(&mut self, n: NodeId) {
        self.before.remove(&n);
        self.lines.retain(|p, _| p.0 != n);
        let places: Vec<Place> = self.entries.keys().filter(|p| p.0 == n).copied().collect();
        for place in places {
            self.end(place);
        }
    }

    /// Kończy ruch elementu, którego nie widać. Animacja ze skryptu trwa dalej.
    fn end(&mut self, place: Place) {
        let Some(mut run) = self.entries.remove(&place).and_then(|e| e.run) else { return };
        run.effects.retain(|f| {
            self.cancel(place, f, self.now);
            matches!(f.kind, Kind::Script)
        });
        if !run.effects.is_empty() {
            run.at = None;
            self.entries.insert(place, Entry { seen: self.pass, run: Some(run), ..Entry::default() });
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn tell(&mut self, kind: &'static str, place: Place, f: &Effect, elapsed: f64, at: f64) {
        let name = match &f.kind {
            Kind::Transition { name, .. } | Kind::Css { name, .. } => name.clone(),
            Kind::Script => return,
        };
        if self.listen {
            // Scrolling has no seconds.
            let elapsed = if f.drive.is_some() { 0.0 } else { elapsed / 1000.0 };
            self.events.push(Event { kind, place, name, elapsed, id: f.id, at });
        }
    }

    /// Zgłasza przerwanie, jeśli ruch trwał.
    fn cancel(&mut self, place: Place, f: &Effect, now: f64) {
        if matches!(f.told.0, Phase::Idle | Phase::After) {
            return;
        }
        let spent = (f.time(now).unwrap_or(0.0) - f.timing.delay).clamp(0.0, f.timing.active());
        self.tell(if matches!(f.kind, Kind::Css { .. }) { "animationcancel" } else { "transitioncancel" }, place, f, spent, now);
    }

    /// Zgłasza zmianę fazy i powtórzenia.
    fn notice(&mut self, place: Place, f: &mut Effect, now: f64) {
        if matches!(f.kind, Kind::Script) || f.clock.wait != Wait::No && matches!(f.told.0, Phase::Idle | Phase::Before) {
            return;
        }
        let m = f.moment(now);
        // Numer powtórzenia bez wypełnienia jest nieznany, ale poza fazą aktywną nie ma znaczenia.
        let (was, new) = (f.told, (m.phase, if m.phase == Phase::Active { m.iteration } else { f.told.1 }));
        if was == new {
            return;
        }
        f.told = new;
        let (active, delay) = (f.timing.active(), f.timing.delay);
        let begin = (0.0 - delay).clamp(0.0, active);
        let start = f.clock.start.unwrap_or(now);
        let at = |t: f64| if f.clock.rate == 0.0 || f.drive.is_some() { now } else { start + t / f.clock.rate };
        let [first, last] = if matches!(f.kind, Kind::Css { .. }) { ["animationstart", "animationend"] } else { ["transitionstart", "transitionend"] };
        let (from, to) = ((begin, at(delay)), (active, at(delay + active)));
        let list: &[(&'static str, (f64, f64))] = match (was.0, new.0) {
            (Phase::Idle | Phase::Before, Phase::Active) => &[(first, from)],
            (Phase::Idle | Phase::Before, Phase::After) => &[(first, from), (last, to)],
            (Phase::Active, Phase::After) => &[(last, to)],
            (Phase::Active, Phase::Before) => &[(last, (0.0, at(delay)))],
            (Phase::After, Phase::Active) => &[(first, to)],
            (Phase::After, Phase::Before) => &[(first, to), (last, (0.0, at(delay)))],
            (Phase::Active, Phase::Active) if matches!(f.kind, Kind::Css { .. }) => {
                let spent = (new.1 - f.timing.start).max(0.0) * f.timing.duration;
                &[("animationiteration", (spent, at(delay + spent)))]
            }
            _ => &[],
        };
        for &(kind, (elapsed, at)) in list {
            self.tell(kind, place, f, elapsed, at);
        }
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        let mut out = std::mem::take(&mut self.events);
        out.sort_by(|a, b| a.at.total_cmp(&b.at).then(a.id.cmp(&b.id)));
        out
    }

    pub fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    /// Czy któryś z przodków właśnie zmienia tę właściwość. Dziecko dostaje ją wtedy przez dziedziczenie i nie zaczyna własnego przejścia.
    fn above(&self, doc: &Document, place: Place, name: &str) -> bool {
        let own = place.1.map(|_| place.0);
        own.into_iter().chain(doc.flat_ancestors(place.0)).any(|n| {
            let run = self.entries.get(&(n, None)).and_then(|e| e.run.as_ref());
            run.is_some_and(|r| r.effects.iter().any(|f| f.is(name) || f.track.as_ref().is_some_and(|t| t.names.iter().any(|t| *t.0 == *name))))
        })
    }

    /// Nakłada ruch na styl `base`, a zmiany w stylu zamienia na nowe przejścia i animacje.
    pub(crate) fn flow(&mut self, doc: &Document, place: Place, base: Rc<Style>, parent: &Rc<Style>, src: &mut dyn Source) -> Rc<Style> {
        let now = self.now;
        if base.display != Display::None && base.rare.moves.as_ref().is_some_and(|m| m.names_lines()) {
            self.lines.insert(place, (base.clone(), self.pass));
        } else if !self.lines.is_empty() {
            self.lines.remove(&place);
        }
        let mut e = self.entries.remove(&place).unwrap_or_default();
        let again = std::mem::replace(&mut e.seen, self.pass) == self.pass;
        let shown = |s: &Rc<Style>| s.display != Display::None;
        let last = e.base.take();
        let mut prev = last.clone();
        if again && last.as_ref().is_some_and(|l| *l != base) {
            // Poprzedni obrót liczył styl dla nieaktualnego rozmiaru kontenera, więc to, co zaczął, nie zaszło.
            prev = e.last.take();
            let first = self.first_id;
            e.run.iter_mut().for_each(|r| r.effects.retain(|f| f.id <= first || !matches!(f.kind, Kind::Transition { .. })));
            self.events.retain(|v| v.id <= first || v.kind != "transitionrun");
        } else if !again {
            e.last = last.clone();
        }
        let mut prev = prev.or_else(|| self.before.get(&place.0).filter(|_| place.1.is_none()).cloned()).filter(shown);
        let mut run = e.run.take().unwrap_or_else(|| Box::new(Run { effects: Vec::new(), parent: parent.clone(), shown: base.clone(), at: None }));
        let moves = base.rare.moves.clone();
        let eases = moves.as_ref().is_some_and(|m| m.eases());
        if eases && prev.is_none() && shown(&base) {
            prev = src.starting().filter(shown);
        }
        let mut fresh = !Rc::ptr_eq(&run.parent, parent) && run.parent != *parent || last.is_none_or(|b| !Rc::ptr_eq(&b, &base) && b != base);
        self.animations(place, &base, &mut run, src, &mut fresh);
        for f in run.effects.iter_mut().filter(|f| fresh || f.track.is_none()) {
            f.track = (!matches!(f.kind, Kind::Transition { .. })).then(|| track(f, &base, src));
        }
        // Bez ustawień przejść nowe nie ruszą, ale trwające biegną dalej, dopóki nie zmieni się ich cel.
        let runs = run.effects.iter().any(|f| matches!(f.kind, Kind::Transition { .. }));
        if let Some(prev) = prev.filter(|p| (eases || runs) && !Rc::ptr_eq(p, &base)) {
            self.transitions(doc, place, &prev, &base, parent, &mut run, src);
        }
        run.parent = parent.clone();
        e.base = Some(base.clone());
        let mut out = base.clone();
        if !run.effects.is_empty() {
            let extra = texts(&run.effects, &base, now, src);
            let under = if extra.is_empty() { base.clone() } else { Rc::new(src.with(&extra)) };
            out = sample(&mut run.effects, &under, now);
            // Element ukryty przez sam ruch, np. animacją `display`, dalej się rusza.
            if !shown(&out) && !run.effects.iter().any(|f| (f.is("display") || f.drawn_over("display", now)) && !matches!(f.kind, Kind::Script)) {
                // Ruch elementu, którego nie widać, ustaje, a ten, który miał się teraz zacząć, nie zaszedł wcale.
                let first = self.first_id;
                self.events.retain(|v| v.id <= first || v.kind != "transitionrun");
                let gone: Vec<Effect> = run.effects.extract_if(.., |f| !matches!(f.kind, Kind::Script)).collect();
                gone.iter().filter(|f| f.id <= first).for_each(|f| self.cancel(place, f, now));
                out = sample(&mut run.effects, &under, now);
            }
        }
        // Skończony albo wstrzymany ruch daje w kółko to samo. Nowy adres kazałby liczyć od nowa style wszystkich potomków.
        if !Rc::ptr_eq(&out, &run.shown) && out == run.shown {
            out = run.shown.clone();
        }
        (run.shown, run.at) = (out.clone(), Some(now));
        e.run = Some(run).filter(|r| !r.effects.is_empty());
        // Element bez ruchu pamiętamy tylko wtedy, gdy następna zmiana może zacząć przejście.
        if e.run.is_some() || eases {
            self.entries.insert(place, e);
        }
        out
    }

    fn drop_transitions(&mut self, place: Place, run: &mut Run, keep: impl Fn(&str) -> bool) {
        let gone: Vec<Effect> = run.effects.extract_if(.., |f| matches!(&f.kind, Kind::Transition { name, .. } if !keep(name))).collect();
        gone.iter().for_each(|f| self.cancel(place, f, self.now));
    }

    #[allow(clippy::too_many_arguments)]
    fn transitions(&mut self, doc: &Document, place: Place, prev: &Rc<Style>, base: &Rc<Style>, parent: &Rc<Style>, run: &mut Run, src: &mut dyn Source) {
        let now = self.now;
        // Właściwości z ustawieniami ostatniego pasującego wpisu na liście.
        let mut wanted: Vec<(Rc<str>, usize)> = Vec::new();
        {
            let all: Rc<str> = "all".into();
            let list = base.rare.moves.as_ref().and_then(|m| m.transition_property.as_deref()).unwrap_or(std::slice::from_ref(&all));
            for (i, name) in list.iter().enumerate().filter(|(_, n)| &***n != "none") {
                let mut put = |n: Rc<str>| {
                    wanted.retain(|w| w.0 != n);
                    wanted.push((n, i));
                };
                if &**name == "all" {
                    prev.differ(base).for_each(|n| put(n.into()));
                    src.registered().into_iter().filter(|n| !same(n, prev, base)).for_each(&mut put);
                    run.effects.iter().filter_map(|f| if let Kind::Transition { name, .. } = &f.kind { Some(name.clone()) } else { None }).for_each(put);
                } else if name.starts_with("--") {
                    put(name.clone());
                } else {
                    style::targets(name, base).into_iter().for_each(|n| put(n.into()));
                }
            }
        }
        self.drop_transitions(place, run, |n| wanted.iter().any(|w| *w.0 == *n));
        // Stan z ekranu, od którego zaczynają się przerwane przejścia.
        let mut current: Option<Rc<Style>> = None;
        for (name, i) in wanted {
            let old = run.effects.iter().position(|f| f.is(&name));
            let kept = match old {
                Some(o) => matches!(&run.effects[o].kind, Kind::Transition { to, .. } if same(&name, to, base)),
                None => same(&name, prev, base),
            };
            // Właściwość, którą rusza animacja, zmienia się pod nią bez przejścia.
            let covered = || old.is_none() && run.effects.iter().any(|f| f.drawn_over(&name, now));
            if kept || covered() {
                continue;
            }
            let from = if old.is_some() {
                current.get_or_insert_with(|| {
                    let extra = texts(&run.effects, prev, now, src);
                    let under = if extra.is_empty() { prev.clone() } else { Rc::new(src.with(&extra)) };
                    sample(&mut run.effects, &under, now)
                }).clone()
            } else {
                prev.clone()
            };
            let (duration, delay, easing, discrete) = base.rare.moves.as_ref().map_or((0.0, 0.0, Easing::EASE, false), |m| m.transition(i));
            let (mut duration, mut delay) = (ms(duration), ms(delay));
            let (mut origin, mut part) = (from.clone(), 1.0);
            if let Some(o) = old {
                let f = run.effects.remove(o);
                self.cancel(place, &f, now);
                // Powrót w połowie drogi trwa tyle, ile trwała droga do tego miejsca.
                if let Kind::Transition { origin: back, part: done, to, .. } = &f.kind
                    && same(&name, back, base)
                {
                    let p = f.moment(now).progress.unwrap_or(0.0);
                    part = (p * done + 1.0 - done).abs().clamp(0.0, 1.0);
                    origin = to.clone();
                    duration *= part;
                    delay *= if delay < 0.0 { part } else { 1.0 };
                }
            }
            if duration.max(0.0) + delay <= 0.0 || same(&name, &from, base) || !discrete && !blends(&name, &from, base, src) {
                continue;
            }
            if style::inherits(&name) && base.same_value(&name, parent) && self.above(doc, place, &name) {
                continue;
            }
            let timing = Timing { delay, end_delay: 0.0, duration, iterations: 1.0, start: 0.0, direction: Direction::Normal, fill: FillMode::Backwards, easing };
            let kind = Kind::Transition { name, from, to: base.clone(), origin, part };
            let mut f = Effect::new(self.fresh_id(), kind, timing, Rc::new([]), false);
            f.told.0 = Phase::Before;
            f.batch = self.pass;
            self.tell("transitionrun", place, &f, (0.0 - delay).clamp(0.0, duration), now);
            let at = run.effects.partition_point(|f| matches!(f.kind, Kind::Transition { .. }));
            run.effects.insert(at, f);
        }
    }

    /// Uzgadnia animacje z listą `animation-name`.
    fn animations(&mut self, place: Place, base: &Style, run: &mut Run, src: &mut dyn Source, fresh: &mut bool) {
        let now = self.now;
        let has = |f: &Effect| matches!(f.kind, Kind::Css { .. });
        let mut old: Vec<Effect> = run.effects.extract_if(.., |f| has(f)).collect();
        let mut new: Vec<Effect> = Vec::new();
        // Na ukrytym elemencie animacja nie ruszy, ale ta, która sama go pokazuje, biegnie do końca.
        let hidden = base.display == Display::None;
        let moves = base.rare.moves.as_deref().filter(|m| m.animation_name.is_some() && (!hidden || old.iter().any(|f| f.drawn_over("display", now))));
        for (m, names) in moves.iter().filter_map(|m| Some((m, m.animation_name.as_ref()?))) {
            // Przy powtórzonej nazwie zostaje przy swoim ta animacja, która jest dalej na liście.
            for (at, name) in names.iter().enumerate().rev().filter_map(|(i, n)| Some((i, n.clone()?))) {
                let Some(body) = src.keyframes(&name) else { continue };
                let line = nth(&m.animation_timeline, at, Line::Auto);
                let duration = nth(&m.animation_duration, at, AUTO);
                let mut timing = Timing {
                    delay: ms(nth(&m.animation_delay, at, 0.0)),
                    end_delay: 0.0,
                    duration: if duration == AUTO && line == Line::Auto { 0.0 } else { ms(duration) },
                    iterations: nth(&m.animation_iterations, at, 1.0) as f64,
                    start: 0.0,
                    direction: nth(&m.animation_direction, at, Direction::Normal),
                    fill: nth(&m.animation_fill, at, FillMode::None),
                    easing: Easing::Linear,
                };
                let paused = nth(&m.animation_paused, at, false);
                let easing = nth(&m.animation_easing, at, Easing::EASE);
                let found = old.iter().rposition(|f| matches!(&f.kind, Kind::Css { name: n, .. } if *n == name));
                if hidden && found.is_none() {
                    continue;
                }
                let mut f = match found {
                    Some(i) => old.remove(i),
                    None => Effect::new(self.fresh_id(), Kind::Css { name: name.clone(), body: "".into(), at }, timing.clone(), Rc::new([]), paused),
                };
                let stopped = f.clock.hold.is_some() && f.clock.start.is_none() && f.clock.wait == Wait::No || f.clock.wait == Wait::Pause;
                if !f.taken.line && line != f.drive.as_ref().map_or(Line::Auto, |d| d.line.clone()) {
                    f.clock = Clock::new(paused);
                    let none = found.is_none() && line == Line::None;
                    f.drive = (line != Line::Auto).then(|| Box::new(Drive::new(line, Default::default(), timing.clone())));
                    if f.drive.is_some() {
                        // Without a timeline it stands at its beginning.
                        f.clock.hold = none.then_some(0.0);
                    }
                } else if !f.taken.clock && found.is_some() && paused != stopped {
                    f.clock.hold = f.time(now);
                    f.clock.wait = if paused { Wait::Pause } else { Wait::Play };
                    f.drive.iter_mut().filter(|_| !paused).for_each(|_| f.clock.hold = None);
                }
                if let Some(d) = &mut f.drive {
                    self.led = true;
                    if !f.taken.range {
                        d.range = [nth(&m.animation_range_start, at, Edge::default()), nth(&m.animation_range_end, at, Edge::default())];
                    }
                    if !f.taken.timing {
                        d.given = timing;
                    }
                    timing = d.timing();
                }
                let stacking = nth(&m.animation_stacking, at, Stacking::Replace);
                let known = matches!(&f.kind, Kind::Css { body: b, .. } if *b == body);
                if !f.taken.keys && (!known || f.stacking != stacking || nth_easing(&f) != Some(&easing)) {
                    (f.keys, f.track) = (keys(&body, &easing), None);
                    *fresh |= found.is_some();
                }
                if !f.taken.keys {
                    f.stacking = stacking;
                }
                f.kind = Kind::Css { name, body, at };
                if !f.taken.timing {
                    f.timing = timing;
                }
                new.push(f);
            }
        }
        old.iter().for_each(|f| self.cancel(place, f, now));
        new.reverse();
        let at = run.effects.partition_point(|f| matches!(f.kind, Kind::Transition { .. }));
        run.effects.splice(at..at, new);
    }

    /// Przesuwa ruch do chwili `now` i podaje elementy, które wyglądają teraz inaczej.
    pub fn tick(&mut self, now: f64) -> Vec<Change> {
        self.now = now;
        let active = self.entries.iter().filter(|e| e.1.run.is_some()).map(|e| *e.0).collect();
        self.step(active)
    }

    /// Brings the elements at `active` to the present moment.
    fn step(&mut self, active: Vec<Place>) -> Vec<Change> {
        let now = self.now;
        let mut out = Vec::new();
        for place in active {
            let Some(mut e) = self.entries.remove(&place) else { continue };
            let mut run = e.run.take().unwrap();
            let mut moved = run.at.is_none();
            for f in &mut run.effects {
                if f.drive.is_none() {
                    f.clock.settle(now);
                }
                self.notice(place, f, now);
                let m = f.moment(now);
                moved |= f.drawn != m.progress;
                moved |= matches!(f.kind, Kind::Transition { .. }) && m.phase == Phase::After;
            }
            for f in run.effects.extract_if(.., |f| matches!(f.kind, Kind::Transition { .. }) && f.moment(now).phase == Phase::After) {
                if f.held {
                    self.ended.push((f.id, f.clock));
                }
            }
            if moved && let Some(base) = &e.base {
                let cascade = run.effects.iter().any(|f| f.texts());
                let old = run.shown.clone();
                if cascade {
                    run.at = None;
                    out.push(Change { place, old, new: None });
                } else {
                    run.shown = sample(&mut run.effects, base, now);
                    let first = run.at.replace(now).is_none();
                    // Time passes also in an animation that changes nothing here, and that is no reason to draw anything.
                    // The last frame of a transition of a variable has to go through the cascade too: `base` is the final state by now.
                    if first || run.shown != old {
                        out.push(Change { place, old, new: Some(run.shown.clone()) });
                    }
                }
            }
            e.run = Some(run).filter(|r| !r.effects.is_empty());
            self.entries.insert(place, e);
        }
        out
    }

    /// Whether any animation runs with scrolling.
    pub fn led(&self) -> bool {
        self.led
    }

    pub fn stirred(&mut self) -> bool {
        std::mem::take(&mut self.stirred)
    }

    /// Asks the layout where the timelines are and brings along the animations on them. `read` gets the element that makes
    /// the timeline, with its style.
    pub fn follow(&mut self, doc: &Document, read: impl Fn(Place, Option<&Rc<Style>>, &Line) -> Option<Reading>) -> Vec<Change> {
        if !self.led {
            return Vec::new();
        }
        let mut led: Vec<Place> = Vec::new();
        let mut news = Vec::new();
        for (p, f) in self.effects() {
            let Some(d) = &f.drive else { continue };
            let found = self.find_line(doc, *p, &d.line);
            let r = found.as_ref().and_then(|(at, line)| read(*at, self.style_of(at), line));
            news.push((*p, f.id, found, r));
        }
        for (p, id, found, r) in news {
            let run = self.entries.get_mut(&p).and_then(|e| e.run.as_mut());
            run.into_iter().flat_map(|r| &mut r.effects).filter(|f| f.id == id).for_each(|f| self.stirred |= f.lead(found.clone(), r.clone()));
            if led.last() != Some(&p) {
                led.push(p);
            }
        }
        self.led = !led.is_empty();
        self.step(led)
    }

    /// The element that makes a timeline, and the timeline without its name.
    pub fn find_line(&self, doc: &Document, place: Place, line: &Line) -> Option<(Place, Line)> {
        match line {
            Line::Auto | Line::None => None,
            Line::Named(n) => timeline::search(doc, place, n, self.lines.keys().copied(), |p| self.lines.get(p).and_then(|s| s.0.rare.moves.as_deref())),
            Line::Made(at, l) => Some(((*at)?, (**l).clone())),
            l => Some((place, l.clone())),
        }
    }

    /// The style the element has on the screen, as far as anybody here knows.
    pub fn style_of(&self, p: &Place) -> Option<&Rc<Style>> {
        self.entries.get(p).and_then(|e| e.run.as_ref()).map(|r| &r.shown).or_else(|| self.lines.get(p).map(|l| &l.0))
    }

    fn effects(&self) -> impl Iterator<Item = (&Place, &Effect)> {
        self.entries.iter().flat_map(|(p, e)| e.run.iter().flat_map(move |r| r.effects.iter().map(move |f| (p, f))))
    }

    /// Kiedy obraz strony najwcześniej zmieni się od samego upływu czasu.
    pub fn next(&self) -> Option<f64> {
        let all = self.entries.iter().filter_map(|(p, e)| Some(((e.base.is_some(), self.away.contains(p)), e.run.as_ref()?)));
        let one = |((shown, away), f): ((bool, bool), &Effect)| match f.clock.wait {
            Wait::No if away && self.listen => f.turn(self.now),
            Wait::No if away || !shown => f.over(self.now),
            _ => f.next(self.now),
        };
        all.flat_map(|(seen, r)| r.effects.iter().map(move |f| (seen, f))).filter_map(one).min_by(f64::total_cmp)
    }

    /// Kiedy skończy się ostatni ruch, który ma koniec i potrwa najwyżej `within` milisekund.
    pub fn rest(&self, within: f64) -> Option<f64> {
        let end = |f: &Effect| {
            (f.clock.runs() && f.drive.is_none()).then(|| f.timing.end() - f.clock.time(self.now).unwrap_or(0.0)).filter(|left| f.clock.rate == 1.0 && *left > 0.0 && *left <= within)
        };
        self.effects().filter_map(|(_, f)| end(f)).max_by(f64::total_cmp)
    }

    // --- Dla skryptów ---

    pub fn effect(&self, id: u32) -> Option<(Place, &Effect)> {
        self.effects().find(|e| e.1.id == id).map(|(p, f)| (*p, f))
    }

    /// Zmienia efekt. Element trzeba przeliczyć tylko wtedy, gdy zmieniło się to, co widać.
    pub fn change(&mut self, id: u32, keys: bool, f: impl FnOnce(&mut Effect)) {
        let now = self.now;
        for (p, e) in &mut self.entries {
            let Some(run) = &mut e.run else { continue };
            let Some(found) = run.effects.iter_mut().find(|f| f.id == id) else { continue };
            f(found);
            if keys {
                found.track = None;
            }
            self.version += 1;
            if keys || found.moment(now).progress != found.drawn {
                run.at = None;
                self.touched.push(p.0);
            }
            return;
        }
    }

    /// Dodaje animację ze skryptu.
    pub fn put(&mut self, id: u32, place: Place, clock: Clock, timing: Timing, keys: Rc<[Key]>, stacking: Stacking) {
        self.drop_effect(id);
        self.version += 1;
        let effect = Effect { clock, stacking, held: true, ..Effect::new(id, Kind::Script, timing, keys, false) };
        let pass = self.pass;
        let e = self.entries.entry(place).or_insert_with(|| Entry { seen: pass, ..Entry::default() });
        let run = e.run.get_or_insert_with(|| {
            let none = e.base.clone().unwrap_or_default();
            Box::new(Run { effects: Vec::new(), parent: none.clone(), shown: none, at: None })
        });
        run.effects.push(effect);
        run.effects.sort_by_key(Effect::rank);
        run.at = None;
        self.touched.push(place.0);
    }

    /// Ties a script's animation to scrolling. `make` gets the timing it has had.
    pub fn drive(&mut self, id: u32, make: impl FnOnce(Timing) -> Drive) {
        self.led = true;
        self.change(id, false, |f| {
            let d = make(f.timing.clone());
            f.timing = d.timing();
            f.drive = Some(Box::new(d));
        });
    }

    /// Usuwa efekt bez zdarzenia. Przejście albo animacja z arkusza zgłasza przerwanie.
    pub fn drop_effect(&mut self, id: u32) {
        let Some((place, _)) = self.effect(id) else { return };
        let Some(run) = self.entries.get_mut(&place).and_then(|e| e.run.as_mut()) else { return };
        let i = run.effects.iter().position(|f| f.id == id).unwrap();
        let f = run.effects.remove(i);
        run.at = None;
        self.version += 1;
        let now = self.now;
        self.cancel(place, &f, now);
        // Nazwa zostaje w stylu, więc bez śladu po tej animacji ruszyłaby ona od nowa.
        if matches!(f.kind, Kind::Css { .. }) {
            let clock = Clock { start: None, hold: None, rate: f.clock.rate, next: None, wait: Wait::No };
            let still = Effect { clock, told: (Phase::Idle, 0.0), taken: Taken { clock: true, ..f.taken }, ..f };
            self.entries.get_mut(&place).unwrap().run.as_mut().unwrap().effects.insert(i, still);
        }
        self.touched.push(place.0);
    }

    /// Zegar przejścia, które się skończyło. Podaje go tylko raz.
    pub fn ended(&mut self, id: u32) -> Option<Clock> {
        let i = self.ended.iter().position(|e| e.0 == id)?;
        Some(self.ended.swap_remove(i).1)
    }

    /// Czy na stronie nie ma żadnego ruchu.
    pub fn is_still(&self) -> bool {
        self.entries.values().all(|e| e.run.is_none())
    }

    pub fn is_touched(&self) -> bool {
        !self.touched.is_empty()
    }

    /// Czy efekt wpływa teraz na element albo dopiero będzie.
    fn relevant(&self, f: &Effect) -> bool {
        let m = f.moment(self.now);
        let ahead = if f.clock.rate < 0.0 { m.phase == Phase::After } else { m.phase == Phase::Before };
        m.progress.is_some() || ahead && f.clock.rate != 0.0 || m.phase == Phase::Active || f.clock.wait != Wait::No
    }

    pub fn take_touched(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.touched)
    }

    /// Trwające i oczekujące efekty elementów, na które zgodzi się `pick`, od spodniego do wierzchniego.
    /// `order` podaje kolejność elementów na stronie.
    pub fn list(&self, pick: impl Fn(&Place) -> bool, order: impl Fn(NodeId) -> usize) -> Vec<(Place, u32)> {
        let mut out: Vec<_> = self.effects().filter(|(p, f)| pick(p) && self.relevant(f)).collect();
        out.sort_by_cached_key(|(p, f)| {
            let (rank, at) = f.rank();
            let (started, name): (u32, &str) = if let Kind::Transition { name, .. } = &f.kind { (f.batch, name) } else { (0, "") };
            // Animacje ze skryptów układa tylko kolejność utworzenia.
            let place = if rank == 2 { (0, 0) } else { (order(p.0), p.1.map_or(0, |p| 1 + (p != Pseudo::Marker) as usize + (p == Pseudo::After) as usize)) };
            (rank, started, place, name.to_owned(), at)
        });
        out.into_iter().map(|(p, f)| (*p, f.id)).collect()
    }

    /// Zdejmuje efekty, które leżą na efekcie `id`. Oddaje je [`Motion::lower`].
    pub fn lift(&mut self, id: u32) -> Option<(Place, Vec<Effect>)> {
        let place = self.effect(id)?.0;
        let run = self.entries.get_mut(&place)?.run.as_mut()?;
        let at = run.effects.iter().position(|f| f.id == id)?;
        let over = run.effects.split_off(at + 1);
        self.touch(place);
        Some((place, over))
    }

    pub fn lower(&mut self, place: Place, over: Vec<Effect>) {
        if let Some(run) = self.entries.get_mut(&place).and_then(|e| e.run.as_mut()) {
            run.effects.extend(over);
        }
        self.touch(place);
    }

    fn touch(&mut self, place: Place) {
        self.version += 1;
        self.touched.push(place.0);
    }

    /// Nazwy właściwości, które zmienia efekt, bez skrótów.
    pub fn names(&self, id: u32) -> Vec<Rc<str>> {
        self.effect(id).map_or(Vec::new(), |(_, f)| f.names())
    }

    /// Bieżące wartości właściwości, które zmienia efekt.
    pub fn values(&self, id: u32) -> Vec<(Rc<str>, String)> {
        let Some((place, f)) = self.effect(id) else { return Vec::new() };
        let Some(s) = self.entries.get(&place).and_then(|e| e.run.as_ref()).map(|r| r.shown.clone()) else { return Vec::new() };
        f.names().into_iter().map(|n| (n.clone(), text(&s, &n))).collect()
    }

    /// Klatki kluczowe z wartościami obliczonymi.
    pub fn frames(&self, id: u32) -> Vec<Shown> {
        let Some((place, f)) = self.effect(id) else { return Vec::new() };
        let get = |s: &Style, n: &Rc<str>| text(s, n);
        let base = self.entries.get(&place).and_then(|e| e.base.clone()).unwrap_or_default();
        let Some(t) = &f.track else {
            let Kind::Transition { name, from, to, .. } = &f.kind else { return Vec::new() };
            let one = |offset: f64, s: &Style| Shown { offset, stage: None, easing: "linear".into(), stacking: None, values: vec![(name.clone(), get(s, name))] };
            return vec![one(0.0, from), one(1.0, to)];
        };
        let easing = nth_easing(f).map(Easing::css).unwrap_or_default();
        let mut out: Vec<Shown> = Vec::new();
        for (i, k) in t.frames.iter().enumerate() {
            let own = (k.easing.css(), f.keys[k.key].stacking);
            let stage = f.keys[k.key].stage;
            let lost = t.lost.iter().filter(|n| n.1 == i).map(|n| &n.0);
            let values = t.names.iter().filter(|n| n.1.contains(&i)).map(|n| &n.0).chain(lost).map(|n| (n.clone(), get(&k.style, n)));
            match out.iter().position(|o| o.offset == k.offset && o.stage == stage && (&o.easing, o.stacking) == (&own.0, own.1)) {
                Some(at) => {
                    let o = &mut out[at];
                    for (n, v) in values {
                        o.values.retain(|o| o.0 != n);
                        o.values.push((n, v));
                    }
                    // Frames in one place stand in the order of the last ones.
                    if stage.is_some() {
                        out[at..].rotate_left(1);
                    }
                }
                None => out.push(Shown { offset: k.offset, stage, easing: own.0, stacking: own.1, values: values.collect() }),
            }
        }
        // Those that name a part of the timeline come after the others.
        let named: Vec<Shown> = out.extract_if(.., |o| o.stage.is_some()).collect();
        // Właściwość bez klatki na początku albo na końcu przechodzi od wartości elementu.
        for offset in [0.0, 1.0] {
            let bare: Vec<_> = t.names.iter().filter(|n| !n.1.iter().any(|&i| t.frames[i].offset == offset)).map(|n| (n.0.clone(), get(&base, &n.0))).collect();
            if bare.is_empty() {
                continue;
            }
            match out.iter_mut().find(|o| o.offset == offset && o.easing == easing && o.stacking.is_none()) {
                Some(o) => o.values.extend(bare),
                None => {
                    let at = if offset == 0.0 { 0 } else { out.len() };
                    out.insert(at, Shown { offset, stage: None, easing: easing.clone(), stacking: Some(Stacking::Replace), values: bare });
                }
            }
        }
        out.extend(named);
        out
    }
}

fn text(s: &Style, name: &str) -> String {
    if name.starts_with("--") { s.var(name).map(|v| v.to_string()) } else { s.css(name) }.unwrap_or_default()
}

/// Klatka kluczowa dla skryptów.
pub struct Shown {
    pub offset: f64,
    pub stage: Option<(timeline::Stage, f64)>,
    pub easing: String,
    pub stacking: Option<Stacking>,
    pub values: Vec<(Rc<str>, String)>,
}

impl Effect {
    /// Czy efekt zmienia właściwość, której stan musi przejść przez kaskadę.
    fn texts(&self) -> bool {
        match &self.kind {
            Kind::Transition { name, .. } => textual(name),
            _ => self.track.as_ref().is_none_or(|t| t.names.iter().any(|n| textual(&n.0))),
        }
    }

    /// Czy animacja zasłania teraz wartość tej właściwości.
    fn drawn_over(&self, name: &str, now: f64) -> bool {
        self.track.as_ref().is_some_and(|t| t.names.iter().any(|n| *n.0 == *name)) && self.moment(now).progress.is_some()
    }

    /// Nazwy właściwości, które efekt zmienia.
    pub fn names(&self) -> Vec<Rc<str>> {
        match &self.kind {
            Kind::Transition { name, .. } => vec![name.clone()],
            _ => self.track.iter().flat_map(|t| t.names.iter().map(|n| n.0.clone())).collect(),
        }
    }
}

/// Funkcja czasu, z którą powstały klatki kluczowe animacji.
fn nth_easing(f: &Effect) -> Option<&Easing> {
    f.keys.last().map(|k| &k.easing)
}

/// Klatki z ciała `@keyframes`. Ostatnia, sztuczna, pamięta domyślną funkcję czasu.
fn keys(body: &str, easing: &Easing) -> Rc<[Key]> {
    let mut out: Vec<Key> = Vec::new();
    let mut l = Lexer::new(body);
    let mut head = 0;
    while let Some(t) = l.next() {
        if t != Token::Open(b'{') {
            continue;
        }
        let (names, start) = (&body[head..l.pos - 1], l.pos);
        l.skip_block();
        let end = if body[..l.pos].ends_with('}') { l.pos - 1 } else { l.pos };
        head = l.pos;
        let at = |n: &str| match n.trim() {
            n if n.eq_ignore_ascii_case("from") => Some(0.0),
            n if n.eq_ignore_ascii_case("to") => Some(1.0),
            n => n.strip_suffix('%').and_then(|v| v.parse::<f64>().ok()).map(|v| v / 100.0).filter(|v| (0.0..=1.0).contains(v)),
        };
        let at = |n: &str| at(n).map(|v| (v, None)).or_else(|| timeline::key(n.trim()).map(|k| (f64::NEG_INFINITY, Some(k))));
        // Jeden zły selektor unieważnia całą klatkę.
        let Some(offsets) = names.split(',').map(at).collect::<Option<Vec<_>>>() else { continue };
        let css: Rc<str> = body[start..end].into();
        let (mut own, mut stacking) = (easing.clone(), None);
        for d in sheet::declarations(&css, 0).iter().filter(|d| !d.important) {
            let mut c = Cur::new(d.value.of(&css), UNITS);
            match d.name.of(&css).to_ascii_lowercase().as_str() {
                "animation-timing-function" | "-webkit-animation-timing-function" => own = Easing::parse(&mut c).unwrap_or(own),
                "animation-composition" => stacking = c.one_of(Stacking::TABLE).or(stacking),
                _ => {}
            }
        }
        out.extend(offsets.into_iter().map(|(offset, stage)| Key { offset, stage, easing: own.clone(), stacking, css: css.clone() }));
    }
    out.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    out.push(Key { offset: f64::INFINITY, stage: None, easing: easing.clone(), stacking: None, css: "".into() });
    out.into()
}

/// Liczy klatki kluczowe dla stylu elementu.
fn track(f: &Effect, base: &Rc<Style>, src: &mut dyn Source) -> Track {
    let script = matches!(f.kind, Kind::Script);
    let mut t = Track::default();
    for (key, k) in f.keys.iter().enumerate().filter(|(_, k)| k.offset < f64::INFINITY) {
        let mut plain = String::new();
        let mut names: Vec<Rc<str>> = Vec::new();
        for d in sheet::declarations(&k.css, 0).iter().filter(|d| script || !d.important) {
            let (name, value) = (d.name.of(&k.css), d.value.of(&k.css));
            let lower = if name.starts_with("--") { name.to_owned() } else { name.to_ascii_lowercase() };
            let bare = lower.strip_prefix("-webkit-").unwrap_or(&lower);
            if bare.starts_with("animation") || bare.starts_with("transition") {
                continue;
            }
            plain += &format!("{lower}:{value};");
            if lower.starts_with("--") {
                names.push(lower.into());
            } else {
                names.extend(style::targets(&lower, base).into_iter().map(Rc::from));
            }
        }
        let i = t.frames.len();
        for n in names.into_iter().filter(|n| !src.important(n)) {
            if k.offset == f64::NEG_INFINITY {
                t.lost.push((n, i));
                continue;
            }
            match t.names.iter_mut().find(|t| t.0 == n) {
                Some(old) if old.1.last() == Some(&i) => {}
                Some(old) => old.1.push(i),
                None => t.names.push((n, vec![i])),
            }
        }
        let style = if plain.is_empty() { (**base).clone() } else { src.with(&plain) };
        t.frames.push(Frame { offset: k.offset, key, easing: k.easing.clone(), stacking: k.stacking.unwrap_or(f.stacking), style });
    }
    t
}

/// Odcinek między klatkami, na którym leży postęp `p`: numery klatek i postęp na odcinku.
/// Brak klatki oznacza wartość spod animacji.
fn span(t: &Track, keys: &[usize], p: f64) -> (Option<usize>, Option<usize>, f64) {
    let at = |i: Option<usize>, or: f64| i.map_or(or, |i| t.frames[i].offset);
    let first = keys.first().copied().filter(|&i| t.frames[i].offset <= 0.0);
    let last = keys.last().copied().filter(|&i| t.frames[i].offset >= 1.0);
    let mut from = (first, 0);
    for (n, &i) in keys.iter().enumerate() {
        if t.frames[i].offset <= p {
            from = (Some(i), n + 1);
        }
    }
    let mut to = keys[from.1.min(keys.len())..].iter().copied().find(|&i| t.frames[i].offset > at(from.0, 0.0));
    if from.0.is_none() || from.0 == first && p < 0.0 {
        // Przed początkiem odcinek ciągnie się od pierwszej klatki.
        to = keys.iter().copied().find(|&i| t.frames[i].offset > 0.0);
    }
    if to.is_none() && from.0 == last && last.is_some() {
        // Za końcem liczy się przedłużenie ostatniego odcinka.
        if p <= 1.0 {
            return (last, last, 0.0);
        }
        from.0 = keys.iter().rev().copied().find(|&i| t.frames[i].offset < 1.0);
        to = last;
    }
    let (a, b) = (at(from.0, 0.0), at(to, 1.0));
    let local = if b > a { (p - a) / (b - a) } else { 1.0 };
    let easing = from.0.map(|i| &t.frames[i].easing).or_else(|| keys.first().map(|&i| &t.frames[i].easing));
    (from.0, to, easing.map_or(local, |e| e.at(local, false)))
}

/// Styl z nałożonym ruchem. Pomija właściwości, które idą przez kaskadę.
fn sample(effects: &mut [Effect], base: &Rc<Style>, now: f64) -> Rc<Style> {
    let mut out: Option<Style> = None;
    for f in effects {
        let m = f.moment(now);
        f.drawn = m.progress;
        let Some(p) = m.progress else {
            // An animation that waits for its start already makes the element a group.
            let waits = f.track.as_ref().filter(|_| m.phase == Phase::Before);
            for new in waits.iter().flat_map(|t| &t.names).map(|n| style::promise(&n.0)).filter(|n| n.0 || n.1) {
                let old = &mut Rc::make_mut(&mut out.get_or_insert_with(|| (**base).clone()).rare).lifted;
                *old = (new.0 || old.0, new.1 || old.1);
            }
            continue;
        };
        let out = out.get_or_insert_with(|| (**base).clone());
        // Przez całą animację element jest osobną grupą, także gdy akurat ma wartość początkową.
        let promises = |out: &mut Style, name: &str| {
            let (new, old) = (style::promise(name), out.rare.lifted);
            if (new.0 && !old.0) || (new.1 && !old.1) {
                Rc::make_mut(&mut out.rare).lifted = (new.0 || old.0, new.1 || old.1);
            }
        };
        if let Kind::Transition { name, from, to, .. } = &f.kind {
            promises(out, name);
            if !textual(name) {
                blend(out, name, from, to, p);
            }
            continue;
        }
        let Some(t) = &f.track else { continue };
        for (name, keys) in t.names.iter().filter(|n| !textual(&n.0)) {
            promises(out, name);
            let (a, b, p) = span(t, keys, p);
            let plain = |i: Option<usize>| i.is_some_and(|i| t.frames[i].stacking == Stacking::Replace);
            if plain(a) && plain(b) {
                blend(out, name, &t.frames[a.unwrap()].style, &t.frames[b.unwrap()].style, p);
                continue;
            }
            let under = out.clone();
            let side = |i: Option<usize>| {
                let mut s = under.clone();
                if let Some(f) = i.map(|i| &t.frames[i])
                    && (f.stacking == Stacking::Replace || s.add(name, &f.style, f.stacking == Stacking::Accumulate).is_none())
                {
                    s.take(name, &f.style);
                    s.color = f.style.color;
                }
                s
            };
            blend(out, name, &side(a), &side(b), p);
        }
    }
    out.map_or_else(|| base.clone(), Rc::new)
}

fn blend(out: &mut Style, name: &str, a: &Style, b: &Style, p: f64) {
    if p == 0.0 || p == 1.0 {
        return out.take(name, if p == 0.0 { a } else { b });
    }
    if out.between(name, a, b, p as f32).is_none() {
        // Element widać przez całe przejście z `display: none` albo do niego.
        let hidden = |s: &Style| s.display == Display::None;
        let late = match (name == "display", hidden(a), hidden(b)) {
            (true, true, false) => p > 0.0,
            (true, false, true) => p >= 1.0,
            _ => p >= 0.5,
        };
        out.take(name, if late { b } else { a });
    }
}

/// Czy między wartościami są stany pośrednie.
fn blends(name: &str, a: &Style, b: &Style, src: &dyn Source) -> bool {
    if !name.starts_with("--") {
        return Style::default().between(name, a, b, 0.5).is_some();
    }
    let (Some(s), Some(a), Some(b)) = (src.syntax(name), a.var(name), b.var(name)) else { return false };
    s.mix(a, b, 0.5).is_some()
}

/// Deklaracje właściwości, które idą przez kaskadę: zmiennych i rozmiaru pisma.
fn texts(effects: &[Effect], base: &Style, now: f64, src: &dyn Source) -> String {
    let mut out: Vec<(Rc<str>, String)> = Vec::new();
    let mut put = |name: &Rc<str>, a: &Style, b: &Style, p: f64| {
        let late = if p >= 0.5 { b } else { a };
        let value = if name.starts_with("--") {
            let mixed = src.syntax(name).and_then(|s| s.mix(a.var(name)?, b.var(name)?, p as f32));
            mixed.or_else(|| late.var(name).map(|v| v.to_string())).unwrap_or_else(|| "initial".into())
        } else {
            format!("{}px", (a.font_size as f64 + (b.font_size as f64 - a.font_size as f64) * p).max(0.0))
        };
        out.retain(|o| o.0 != *name);
        out.push((name.clone(), value));
    };
    for f in effects.iter().filter(|f| f.texts()) {
        let Some(p) = f.moment(now).progress else { continue };
        match (&f.kind, &f.track) {
            (Kind::Transition { name, from, to, .. }, _) => put(name, from, to, p),
            (_, Some(t)) => {
                for (name, keys) in t.names.iter().filter(|n| textual(&n.0)) {
                    let (a, b, p) = span(t, keys, p);
                    let side = |i: Option<usize>| i.map_or(base, |i| &t.frames[i].style);
                    put(name, side(a), side(b), p);
                }
            }
            _ => {}
        }
    }
    out.iter().map(|(n, v)| format!("{n}:{v};")).collect()
}
