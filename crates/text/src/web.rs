//! Fonty jednej strony (`@font-face`): dobór kroju i to, co trzeba pobrać.
//!
//! O potrzebie pobrania decyduje sam shaping: font zamawia pierwszy znak, który miałby nim być napisany.
//! Dzięki temu osobne przeszukiwanie stylów i tekstu jest zbędne.

use crate::{Data, Face, Look, Palette, Range, Run, Spec, System};
use swash::Tag;
use std::{
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// Reguła `@font-face`.
#[derive(Clone, PartialEq, Debug)]
pub struct WebFace {
    pub family: Box<str>,
    pub sources: Vec<Source>,
    /// Zakres grubości. Jedna wartość to zakres o równych końcach, a `None` to `auto`, czyli zakres osi fontu.
    pub weight: Option<(u16, u16)>,
    /// Czy krój nadaje się na pismo proste i czy na pochyłe.
    pub upright: bool,
    pub italic: bool,
    /// Zakres szerokości w procentach.
    pub stretch: Option<(f32, f32)>,
    /// Znaki z `unicode-range`. Pusta lista oznacza wszystkie.
    pub ranges: Vec<(u32, u32)>,
    /// `font-feature-settings` i `font-variation-settings` z reguły. Element może je zmienić.
    pub features: Vec<(Tag, u16)>,
    pub variations: Vec<(Tag, f32)>,
    pub display: Display,
    pub tune: Tune,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Source {
    Local(Box<str>),
    Url(Rc<str>),
}

/// Poprawki wymiarów. Strony dopasowują nimi krój zapasowy do docelowego.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tune {
    /// `size-adjust` jako mnożnik.
    pub size: f32,
    pub ascent: Option<f32>,
    pub descent: Option<f32>,
    pub line_gap: Option<f32>,
}

impl Default for Tune {
    fn default() -> Self {
        Tune { size: 1.0, ascent: None, descent: None, line_gap: None }
    }
}

/// `font-display`. Tekst zawsze widać od razu, poza `block`, którego używają fonty z ikonami:
/// zapasowy krój pokazałby zamiast ikon puste ramki albo słowa typu „arrow_back”.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Display {
    Block,
    Swap,
    Fallback,
    Optional,
}

impl Display {
    /// Jak długo tekst może czekać niewidoczny.
    pub const HIDDEN: Duration = Duration::from_secs(3);

    /// Po jakim czasie font jest spóźniony i już nie podmieni tekstu.
    fn deadline(self) -> Duration {
        match self {
            Display::Block | Display::Swap => Duration::MAX,
            Display::Fallback => Duration::from_millis(3100),
            Display::Optional => Duration::from_millis(100),
        }
    }
}

enum Load {
    Waiting(Instant),
    Ready(Data, Duration),
    Failed,
}

/// Krój z listy `font-family`, do której należy znak.
pub(crate) struct Candidate {
    /// Brak oznacza font, którego jeszcze nie ma.
    pub face: Option<Rc<Face>>,
    /// Indeks reguły `@font-face`.
    pub rule: Option<usize>,
}

/// Kroje dobrane do opisu z CSS. Układ pyta o nie setki tysięcy razy, więc wynik jest zapamiętany.
struct Match {
    families: Box<[Box<str>]>,
    features: Box<[(Tag, u16)]>,
    caps: Box<[(Tag, u16)]>,
    variations: Box<[(Tag, f32)]>,
    palettes: Box<[Palette]>,
    /// Pozostałe pola opisu, bez list, rozmiaru i języka.
    rest: Spec<'static>,
    faces: Rc<[Candidate]>,
    /// `font-size-adjust` with the size already known.
    adjust: Option<(u8, f32)>,
}

impl Match {
    fn rest(spec: &Spec) -> Spec<'static> {
        let Spec { weight, italic, stretch, optical, adjust, synthesis, stance, .. } = *spec;
        Spec { weight, italic, stretch, optical, adjust, synthesis, stance, ..Spec::default() }
    }

    fn fits(&self, spec: &Spec) -> bool {
        self.rest == Match::rest(spec) && *self.features == *spec.features && *self.caps == *spec.caps && *self.variations == *spec.variations && *self.palettes == *spec.palettes && *self.families == *spec.families
    }
}

/// Wynik przejrzenia `src`.
enum Found<'a> {
    Local(fontdb::ID),
    Ready(&'a Data),
    /// Trzeba pobrać albo już się pobiera, od podanej chwili.
    Remote(&'a Rc<str>, Option<Instant>),
    Nothing,
}

#[derive(Default)]
pub(crate) struct Web {
    pub faces: Vec<WebFace>,
    data: HashMap<Rc<str>, Load>,
    wanted: Vec<Rc<str>>,
    /// Rośnie przy każdej zmianie, po której ten sam opis może dać inny krój.
    pub version: u32,
    built: HashMap<(usize, Look), Rc<Face>>,
    /// Odmiany krojów: niewidoczne, złożone z pomniejszonych wersalików i stojące w kolumnie.
    hidden: HashMap<u32, Rc<Face>>,
    small: HashMap<u32, Rc<Face>>,
    sized: HashMap<(u32, u8, u32), Rc<Face>>,
    painted: Vec<(u32, Rc<Face>)>,
    upright: HashMap<(u32, u32), Rc<Face>>,
    matches: Vec<Match>,
    /// Ostatnio użyty wpis z `matches`. Kolejne pytania zwykle dotyczą tego samego.
    recent: usize,
    /// Złożone już słowa według wpisu z `matches` i rozmiaru. Strona w trakcie ładowania układa się wiele razy.
    words: HashMap<(usize, u32), HashMap<Box<str>, Word>>,
}

struct Word {
    runs: Vec<Run>,
    /// Język, jeśli zależał od niego wybór kroju zapasowego.
    lang: Option<Box<str>>,
}

impl Web {
    pub fn set_faces(&mut self, faces: Vec<WebFace>) {
        if faces != self.faces {
            self.faces = faces;
            self.forget();
            self.built.clear();
        }
    }

    fn forget(&mut self) {
        self.version += 1;
        self.matches.clear();
        self.words.clear();
    }

    pub fn forget_words(&mut self) {
        self.words = HashMap::new();
    }

    pub fn word(&mut self, text: &str, spec: &Spec, sys: &mut System) -> Option<Vec<Run>> {
        self.matched(spec, sys);
        let w = self.words.get(&(self.recent, word_size(spec)))?.get(text)?;
        (w.lang.as_deref().is_none_or(|l| l == spec.lang) && !w.runs.iter().any(|r| r.face.broken.get())).then(|| w.runs.clone())
    }

    /// Zapamiętuje słowo ułożone przed chwilą dla tego samego opisu. `fallback` mówi, czy szukało kroju w systemie.
    pub fn remember(&mut self, text: &str, spec: &Spec, runs: &[Run], fallback: bool) {
        // Tekst czekający na font zmieni się, gdy minie czas.
        if !runs.iter().any(|r| r.face.hidden) {
            let word = Word { runs: runs.to_vec(), lang: fallback.then(|| spec.lang.into()) };
            self.words.entry((self.recent, word_size(spec))).or_default().insert(text.into(), word);
        }
    }

    pub fn take_wanted(&mut self) -> Vec<Rc<str>> {
        std::mem::take(&mut self.wanted)
    }

    pub fn loaded(&mut self, url: &str, data: Option<Vec<u8>>) {
        if let Some(l) = self.data.get_mut(url) {
            let took = if let Load::Waiting(since) = l { since.elapsed() } else { Duration::ZERO };
            *l = data.map_or(Load::Failed, |d| Load::Ready(Arc::new(d), took));
            self.forget();
        }
    }

    pub fn waiting(&self) -> bool {
        self.data.values().any(|l| matches!(l, Load::Waiting(_)))
    }

    fn find(&self, rule: usize, sys: &mut System) -> Found<'_> {
        let w = &self.faces[rule];
        let only_local = w.sources.iter().all(|s| matches!(s, Source::Local(_)));
        for s in &w.sources {
            match s {
                Source::Local(name) => {
                    if let Some(id) = sys.local(name, only_local) {
                        return Found::Local(id);
                    }
                }
                Source::Url(url) => match self.data.get(url) {
                    None => return Found::Remote(url, None),
                    Some(Load::Waiting(since)) => return Found::Remote(url, Some(*since)),
                    Some(Load::Ready(_, took)) if *took > w.display.deadline() => return Found::Nothing,
                    Some(Load::Ready(d, _)) => return Found::Ready(d),
                    Some(Load::Failed) => {}
                },
            }
        }
        Found::Nothing
    }

    /// Zamawia font, jeśli jeszcze go nie zamówiono. Zwraca, czy tekst ma na razie pozostać niewidoczny.
    pub fn request(&mut self, rule: usize, sys: &mut System) -> bool {
        let (url, since) = match self.find(rule, sys) {
            Found::Remote(url, since) => (url.clone(), since),
            _ => return false,
        };
        if since.is_none() {
            self.wanted.push(url.clone());
            self.data.insert(url, Load::Waiting(Instant::now()));
        }
        self.faces[rule].display == Display::Block && since.is_none_or(|s| s.elapsed() < Display::HIDDEN)
    }

    /// Ten sam krój, ale bez rysowania. Zajmuje miejsce tekstu, który czeka na font.
    pub fn hide(&mut self, face: &Rc<Face>, sys: &mut System) -> Rc<Face> {
        self.hidden.entry(face.id).or_insert_with(|| Rc::new(Face { hidden: true, id: sys.next_id(), ..(**face).clone() })).clone()
    }

    /// Ten sam krój ze znakami, które stoją prosto w kolumnie, zwężonymi do części szerokości `narrow`.
    pub fn upright(&mut self, face: &Rc<Face>, narrow: f32, sys: &mut System) -> Rc<Face> {
        self.upright.entry((face.id, narrow.to_bits())).or_insert_with(|| Rc::new(Face { upright: true, narrow, id: sys.next_id(), ..(**face).clone() })).clone()
    }

    /// Krój, który małe litery rysuje jako pomniejszone wielkie, gdy font nie ma kapitalików.
    pub fn small(&mut self, face: &Rc<Face>, sys: &mut System) -> Rc<Face> {
        /// O tyle samo zmniejsza je Chromium.
        const SCALE: f32 = 0.7;
        self.small
            .entry(face.id)
            .or_insert_with(|| {
                let tune = Tune { size: face.tune.size * SCALE, ..face.tune };
                Rc::new(Face { capitals: true, tune, id: sys.next_id(), ..(**face).clone() })
            })
            .clone()
    }

    /// The face scaled the way `font-size-adjust` of the current description asks.
    pub fn adjusted(&mut self, face: Rc<Face>, sys: &mut System) -> Rc<Face> {
        let Some(adjust) = self.matches.get(self.recent).and_then(|m| m.adjust) else { return face };
        self.resized(face, adjust, sys)
    }

    fn painted(&mut self, face: Rc<Face>, palette: &Palette, sys: &mut System) -> Rc<Face> {
        if !face.colored {
            return face;
        }
        if let Some(f) = self.painted.iter().find(|p| p.0 == face.id && p.1.palette.as_ref() == Some(palette)) {
            return f.1.clone();
        }
        let new = Rc::new(Face { palette: Some(palette.clone()), id: sys.next_id(), ..(*face).clone() });
        self.painted.push((face.id, new.clone()));
        new
    }

    fn resized(&mut self, face: Rc<Face>, (dimension, size): (u8, f32), sys: &mut System) -> Rc<Face> {
        let make = || {
            let tune = Tune { size: size / face.proportion(dimension), ..face.tune };
            Rc::new(Face { tune, id: sys.next_id(), ..(*face).clone() })
        };
        self.sized.entry((face.id, dimension, size.to_bits())).or_insert_with(make).clone()
    }

    fn build(&mut self, rule: usize, spec: &Spec, sys: &mut System) -> Option<Rc<Face>> {
        let w = &self.faces[rule];
        let mut face = match self.find(rule, sys) {
            Found::Local(id) => {
                let f = sys.load(id, spec)?;
                if w.tune == Tune::default() && w.features.is_empty() {
                    return Some(f);
                }
                (*f).clone()
            }
            Found::Ready(d) => {
                // Ustawienia elementu są po ustawieniach reguły, więc wygrywają.
                let variations: Vec<_> = w.variations.iter().chain(spec.variations).copied().collect();
                let spec = Spec { variations: &variations, ..*spec };
                Face::open(d.clone(), 0, &spec, Range { weight: w.weight, stretch: w.stretch, italic: w.italic }, true)?
            }
            _ => return None,
        };
        let key = (rule, face.look());
        if let Some(f) = self.built.get(&key) {
            return Some(f.clone());
        }
        (face.tune, face.features, face.id) = (w.tune, w.features.clone(), sys.next_id());
        let face = Rc::new(face);
        self.built.insert(key, face.clone());
        Some(face)
    }

    /// Kroje dla kolejnych rodzin z CSS. Lista nigdy nie jest pusta, jeśli system ma jakikolwiek font.
    pub fn matching(&mut self, spec: &Spec, sys: &mut System) -> Rc<[Candidate]> {
        self.matched(spec, sys).faces.clone()
    }

    /// Podstawowy krój, czyli pierwszy, który obsługuje spację. Zamawia te przed nim, których jeszcze brakuje.
    pub fn primary(&mut self, spec: &Spec, sys: &mut System) -> Option<Rc<Face>> {
        let faces = self.matching(spec, sys);
        self.first(&faces, sys)
    }

    fn first(&mut self, faces: &[Candidate], sys: &mut System) -> Option<Rc<Face>> {
        for f in faces {
            match (&f.face, f.rule) {
                _ if !self.covers(f, ' ') => {}
                (Some(face), _) => return Some(face.clone()),
                (None, Some(rule)) => _ = self.request(rule, sys),
                (None, None) => {}
            }
        }
        faces.iter().find_map(|f| f.face.clone())
    }

    fn matched(&mut self, spec: &Spec, sys: &mut System) -> &Match {
        let same = |m: &Match| m.fits(spec);
        if !self.matches.get(self.recent).is_some_and(same) {
            self.recent = self.matches.iter().position(same).unwrap_or_else(|| {
                let m = self.select(spec, sys);
                self.matches.push(m);
                self.matches.len() - 1
            });
        }
        &self.matches[self.recent]
    }

    fn select(&mut self, spec: &Spec, sys: &mut System) -> Match {
        let mut out = Vec::new();
        for family in spec.families.iter().map(|f| &**f).chain(["serif"]) {
            let start = out.len();
            let rules = choose(&self.faces, family, spec);
            // Rodzina ze strony całkowicie zasłania systemową o tej samej nazwie.
            if rules.is_empty() {
                out.extend(sys.family(family, spec).map(|f| Candidate { face: Some(f), rule: None }));
            }
            for rule in rules {
                out.push(Candidate { face: self.build(rule, spec, sys), rule: Some(rule) });
            }
            if let Some(p) = spec.palettes.iter().find(|p| p.0.as_ref().is_none_or(|f| f.eq_ignore_ascii_case(family))) {
                out[start..].iter_mut().for_each(|c| c.face = c.face.take().map(|f| self.painted(f, p, sys)));
            }
        }
        if out.iter().all(|c| c.face.is_none()) {
            out.extend(sys.any(spec).map(|f| Candidate { face: Some(f), rule: None }));
        }
        let adjust = spec.adjust.and_then(|(dimension, size)| Some((dimension, size.or_else(|| Some(self.first(&out, sys)?.proportion(dimension)))?)));
        if let Some(adjust) = adjust {
            out.iter_mut().for_each(|c| c.face = c.face.take().map(|f| self.resized(f, adjust, sys)));
        }
        Match { adjust, families: spec.families.into(), features: spec.features.into(), caps: spec.caps.into(), variations: spec.variations.into(), palettes: spec.palettes.into(), rest: Match::rest(spec), faces: out.into() }
    }

    pub fn covers(&self, c: &Candidate, ch: char) -> bool {
        let ch = ch as u32;
        c.rule.is_none_or(|r| {
            let ranges = &self.faces[r].ranges;
            ranges.is_empty() || ranges.iter().any(|&(a, b)| (a..=b).contains(&ch))
        })
    }
}

/// Reguły najlepiej pasujące do opisu, od ostatniej, bo ona wygrywa. Kilka naraz to zwykle
/// jeden krój pocięty na zakresy znaków.
fn choose(faces: &[WebFace], family: &str, spec: &Spec) -> Vec<usize> {
    let w = spec.weight;
    let rank = |f: &WebFace| {
        let (lo, hi) = f.stretch.unwrap_or((100.0, 100.0));
        // Węższy opis szuka najpierw wśród węższych krojów, a szerszy wśród szerszych.
        let want = spec.stretch;
        let away = |v: f32| (v * 100.0) as u32;
        let stretch = match () {
            _ if lo > want => (1 + (want <= 100.0) as u32, away(lo - want)),
            _ if hi < want => (1 + (want > 100.0) as u32, away(want - hi)),
            _ => (0, 0),
        };
        let style = if spec.italic { !f.italic } else { !f.upright };
        let (lo, hi) = f.weight.unwrap_or((400, 400));
        // Kolejność przeszukiwania grubości podaje CSS Fonts 4, rozdział 5.2.
        let weight = match w {
            _ if (lo..=hi).contains(&w) => (0, 0),
            400..=500 if lo > w && lo <= 500 => (1, lo - w),
            400..=500 if hi < w => (2, w - hi),
            400..=500 => (3, lo - w),
            ..400 if hi < w => (1, w - hi),
            501.. if lo > w => (1, lo - w),
            _ => (2, w.abs_diff(if lo > w { lo } else { hi })),
        };
        (stretch, style, weight)
    };
    let own = || faces.iter().enumerate().filter(|f| f.1.family.eq_ignore_ascii_case(family));
    let Some(best) = own().map(|f| rank(f.1)).min() else { return vec![] };
    own().rev().filter(|f| rank(f.1) == best).map(|f| f.0).collect()
}

/// Rozmiar pisma i jego kierunek jako część klucza słowa. Rozmiar jest dodatni, więc bit znaku jest wolny.
fn word_size(spec: &Spec) -> u32 {
    if spec.rtl { (-spec.size).to_bits() } else { spec.size.to_bits() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dobor_grubosci_i_stylu() {
        let face = |weight, italic: bool| WebFace {
            family: "A".into(),
            sources: vec![],
            weight: Some(weight),
            upright: !italic,
            italic,
            stretch: None,
            ranges: vec![],
            features: vec![],
            variations: vec![],
            display: Display::Swap,
            tune: Tune::default(),
        };
        let faces = [face((300, 300), false), face((400, 400), false), face((700, 700), false), face((400, 400), true), face((400, 400), false)];
        let pick = |weight, italic| choose(&faces, "a", &Spec { families: &[], size: 16.0, weight, italic, ..Spec::default() });
        assert_eq!(pick(400, false), [4, 1], "ostatnia reguła ma pierwszeństwo");
        assert_eq!(pick(500, false), [4, 1]);
        assert_eq!(pick(600, false), [2]);
        assert_eq!(pick(900, false), [2]);
        assert_eq!(pick(200, false), [0]);
        assert_eq!(pick(350, false), [0]);
        assert_eq!(pick(700, true), [3], "styl jest ważniejszy od grubości");
        let ranged = [face((100, 450), false), face((500, 900), false)];
        assert_eq!(choose(&ranged, "A", &Spec { families: &[], size: 16.0, weight: 460, italic: false, ..Spec::default() }), [1]);
        assert!(choose(&faces, "B", &Spec { families: &[], size: 16.0, weight: 400, italic: false, ..Spec::default() }).is_empty());
    }
}
