//! Strona ze skryptami: pośredniczy między [`Runtime`] a dokumentem, układem i siecią.
//!
//! Na czas zadania skryptu cała strona leży w swojej komórce ([`Stage`]), więc skrypt widzi ją taką, jaka jest, a układ
//! liczy się dopiero wtedy, gdy ktoś o niego zapyta po zmianie.

use super::Page;
use crate::{
    form,
    input::Act,
    loader::{Job, Loader},
    lookahead::{self, Ahead},
};
use rf_css::{Len, Pseudo, State, Style, cascade::{Known, blockify}, selector::{Reach, stir}, style::{Display, Float, Overflow, Position, Size}};
use rf_dom::{Control, Document, FastMap, NodeId, Ns};
use rf_html::HIDDEN;
use rf_layout::{Frag, Id, Kind, Tree};
use rf_net::{Credentials, Refer, Request, Url};
use rf_render::{List, Matrix, Picture, Surface, css_transform};
use rf_script::{Change, Fetch, Fit, Frame, Host, Metrics, Net, Note, Order, Reply, Runtime, Socket, Travel, enter_window, forget_tab, window_moved, window_name};
use rf_text::Fonts;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// Tyle czasu na raz dostają skrypty, zanim okno znów obsłuży wejście i obraz.
pub(super) const SLICE: Duration = Duration::from_millis(12);
/// Tak długo po kliknięciu strona może otworzyć nową kartę.
const GESTURE: Duration = Duration::from_secs(5);

/// Stan, którego strona bez skryptów nie potrzebuje.
pub(super) struct Live {
    run: Option<Runtime>,
    loader: Loader,
    /// Rozmiar okna, o którym skrypty już wiedzą.
    size: (f32, f32),
    pub(super) notes: Vec<Note>,
    pub(super) acts: Vec<Act>,
    /// Czy trzeba na nowo zebrać arkusze, tytuł i adres bazowy.
    pub sheets: bool,
    /// Treść arkuszy zmieniona przez CSSOM.
    pub texts: HashMap<NodeId, String>,
    /// Arkusze z `adoptedStyleSheets` dokumentu i cieni.
    pub adopted: Vec<(NodeId, String)>,
    /// Powierzchnie elementów `<canvas>` i to, czy zmieniły się od ostatniej klatki.
    canvases: HashMap<NodeId, Rc<Surface>>,
    painted: Cell<bool>,
    /// Rozmiary obrazów, które przyszły. Zero oznacza nieudane.
    pictures: HashMap<String, (f32, f32)>,
    /// Elementy `<img>` ustawione przez skrypt, które czekają na obraz.
    wanted: HashMap<String, Vec<NodeId>>,
    /// Odnośniki `rel=preload`, którym już zgłosiliśmy `load`.
    preloaded: HashSet<NodeId>,
    /// Whether the parser had finished when we last looked at the links.
    parsed: bool,
    fetches: HashSet<u64>,
    refused: Vec<u64>,
    /// Pudełko każdego elementu. Powstaje przy pierwszym pytaniu po zmianie układu.
    boxes: Option<FastMap<NodeId, Id>>,
    /// Rodzice zmienionych węzłów, których zmianę może widzieć `:has()`, i przodkowie tych rodziców z chwili zmiany.
    near: HashSet<NodeId>,
    /// Style policzone bez układu oraz wersje drzewa i ruchu, dla których są ważne.
    asked: ((u64, u64), HashMap<NodeId, Rc<Style>>),
    /// Ostatnie działanie użytkownika i to, czy odnośnik otworzyć w nowej karcie.
    gesture: Option<Instant>,
    /// Whether there has been one at any time.
    pub(super) acted: bool,
    pub(super) apart: bool,
    /// Pole z fokusem i jego wartość z chwili, gdy fokus dostało.
    before: Option<(NodeId, String)>,
    referrer: String,
    modified: Option<String>,
    /// Whether the page has been drawn at least once.
    drawn: bool,
    /// Orders of what is behind `blob:` addresses, until the script says.
    pub(super) blobs: Vec<Job>,
}

/// Właściwości, dla których `getComputedStyle` podaje wynik układu.
const USED: &[&str] = &[
    "width", "inline-size", "height", "block-size", "margin-top", "margin-right", "margin-bottom", "margin-left", "margin", "padding-top", "padding-right", "padding-bottom", "padding-left", "padding",
    "grid-template-columns", "grid-template-rows", "transform-origin", "perspective-origin",
];

/// Of these the computed value is enough, unless the box is positioned and the value isn't a plain length.
const INSETS: &[&str] = &["top", "right", "bottom", "left"];

/// Whether `getComputedStyle` has to look at the layout for this property of an element with this style.
fn needs_layout(name: &str, s: &Style) -> bool {
    USED.contains(&name) || s.position != Position::Static && {
        let i = INSETS.iter().position(|x| *x == name);
        i.is_some_and(|i| !matches!([&s.top, &s.right, &s.bottom, &s.left][i], Size::Len(l) if !l.has_percent()))
    }
}

impl Live {
    /// Czas strony w milisekundach według skryptów.
    pub fn clock(&self) -> Option<f64> {
        self.run.as_ref().map(Runtime::clock)
    }
}

/// Miejsce, w którym strona leży w trakcie zadania. Poza nim trzyma pustą atrapę.
pub(super) struct Stage(pub Page);

impl Default for Stage {
    fn default() -> Stage {
        Stage(Page::empty())
    }
}

pub(super) fn console() -> bool {
    std::env::var_os("RUSTAFARI_KONSOLA").is_some()
}

impl Live {
    pub fn new(loader: &Loader, referrer: String, modified: Option<String>) -> Live {
        Live {
            run: None,
            loader: loader.clone(),
            size: (0.0, 0.0),
            notes: vec![],
            acts: vec![],
            canvases: HashMap::new(),
            painted: Cell::new(false),
            sheets: false,
            texts: HashMap::new(),
            adopted: vec![],
            pictures: HashMap::new(),
            wanted: HashMap::new(),
            preloaded: HashSet::new(),
            parsed: false,
            fetches: HashSet::new(),
            refused: vec![],
            boxes: None,
            near: HashSet::new(),
            asked: Default::default(),
            gesture: None,
            acted: false,
            apart: false,
            before: None,
            referrer,
            modified,
            drawn: false,
            blobs: vec![],
        }
    }
}

impl Page {
    /// Zaczyna wczytywać stronę ze skryptami. Dokument powstaje kawałkami w [`Page::work`].
    pub(super) fn start(&mut self, html: &str, xml: bool, live: Live) {
        self.live = Some(Box::new(live));
        self.motion.borrow_mut().listen = true;
        if let (Some(nest), Some(nook), Some(cell)) = (self.nest(), self.nook(), self.cell()) {
            let agent = nest.agent().clone();
            self.lend(|| {
                agent.attach(cell);
                agent.switched(&(nook as Rc<dyn Frame>));
            });
            self.script(|r| r.open(html, xml));
        }
    }

    /// Miejsce strony w przeglądarce: numer karty, długość historii i adres, z którego tu przyszliśmy.
    pub fn join_tab(&mut self, tab: u64, past: usize, from: Option<&Url>, refer: Refer) {
        if let Some(n) = self.nest() {
            n.tab.set((tab, past as u32));
        }
        if let Some(n) = self.nook() {
            n.rename(&window_name(tab));
        }
        enter_window(tab, &self.url, &self.origin(), self.alone, self.runtime().as_ref());
        if let (Some(l), Some(f)) = (&mut self.live, from) {
            l.referrer = refer.text(f, &self.url).unwrap_or_default();
        }
    }

    /// Other windows of the same origin may read where this one is.
    pub(super) fn tell_address(&self) {
        if let (Some(n), Some(k)) = (self.nest(), self.nook()) {
            window_moved(n.tab.get().0, self.nested().then(|| k.id()), &self.url);
        }
    }

    /// Wykonuje `f` na środowisku skryptów. `None`, gdy strona go nie ma, wyłączyła je albo właśnie trwa zadanie.
    pub(crate) fn script<T>(&mut self, f: impl FnOnce(&Runtime) -> T) -> Option<T> {
        let run = self.runtime().filter(|r| !r.is_dead() && !r.is_busy())?;
        let late = self.motion.borrow_mut().catch_up(run.clock());
        if late {
            self.advance();
        }
        Some(self.lend(|| f(&run)))
    }

    pub(crate) fn runtime(&self) -> Option<Runtime> {
        self.live.as_ref()?.run.clone()
    }

    /// Czy zdarzenia trafiają najpierw do skryptów.
    pub(crate) fn scripted(&self) -> bool {
        self.live.as_ref().and_then(|l| l.run.as_ref()).is_some_and(|r| !r.is_dead())
    }

    /// Czy skrypty nie zgłosiły jeszcze `load`.
    pub fn scripts_loading(&self) -> bool {
        self.live.as_ref().and_then(|l| l.run.as_ref()).is_some_and(|r| !r.is_loaded())
    }

    /// Czy strona czeka jeszcze na odpowiedzi, o które prosiły skrypty.
    pub fn fetching(&self) -> bool {
        let own = |p: &Page| p.live.as_ref().is_some_and(|l| !l.fetches.is_empty() || l.loader.talks(p.id));
        own(self) || self.any_nook(own)
    }

    /// Whether the page has an open connection to talk over, in itself or in a frame.
    pub fn talks(&self) -> bool {
        let own = |p: &Page| p.live.as_ref().is_some_and(|l| l.loader.talks(p.id));
        own(self) || self.any_nook(own)
    }

    /// Whether a synchronous request got no answer only because nobody looked at the page.
    pub fn starved(&self) -> bool {
        self.nest().is_some_and(|n| n.agent.get().is_some_and(|a| a.starved()))
    }

    /// Tells the scripts whether the reader can see the page. The timers of a hidden one rest, unless it plays a sound.
    pub fn noticed(&self, visible: bool) {
        if let Some(a) = self.nest().and_then(|n| n.agent.get().cloned()) {
            a.show(visible, !visible && self.sounds());
        }
    }

    /// Czy jest co pokazać: są style, a strona wczytywana kawałkami ma już treść.
    pub fn ready(&self) -> bool {
        let content = || {
            let body = self.doc.descendants(NodeId::ROOT).find(|&n| self.doc.is_html(n, "body"));
            body.is_some_and(|b| self.doc.first_child(b).is_some()) || !self.scripts_loading()
        };
        // A script may ask about the layout before the sheets come, but that is nothing to look at.
        self.shown && self.live.is_some() || self.styled() && (self.live.is_none() || content())
    }

    /// Posuwa skrypty naprzód najwyżej o jeden kawałek czasu. Zwraca, za ile trzeba tu wrócić.
    pub fn work(&mut self, viewport: (f32, f32), fonts: &Fonts) -> Option<Duration> {
        self.resize(viewport);
        let own = self.work_here(fonts, Instant::now() + SLICE);
        own.into_iter().chain(self.work_kids(fonts)).min()
    }

    /// Za ile strona będzie miała coś do zrobienia.
    pub(super) fn due(&self) -> Option<Duration> {
        let scripts = || {
            let l = self.live.as_ref()?;
            if l.notes.is_empty() && l.refused.is_empty() { l.run.as_ref()?.wait() } else { Some(Duration::ZERO) }
        };
        scripts().into_iter().chain(self.films_due()).min()
    }

    /// Posuwa naprzód skrypty tej strony, bez jej ramek, najwyżej do chwili `end`.
    pub(super) fn work_here(&mut self, fonts: &Fonts, end: Instant) -> Option<Duration> {
        self.films_work();
        let scripts = self.work_scripts(fonts, end);
        scripts.into_iter().chain(self.films_due()).min()
    }

    fn work_scripts(&mut self, fonts: &Fonts, end: Instant) -> Option<Duration> {
        let viewport = self.port();
        let l = self.live.as_mut()?;
        let loader = l.loader.clone();
        let resized = std::mem::replace(&mut l.size, viewport);
        self.own(fonts);
        if resized != viewport && resized != (0.0, 0.0) {
            self.script(|r| r.resized());
        }
        loop {
            for id in std::mem::take(&mut self.live.as_mut()?.refused) {
                self.deliver(id, Err("Failed to fetch".into()));
            }
            let quiet = self.live.as_ref()?.notes.is_empty();
            let wait = self.script(|r| {
                if !quiet {
                    r.flush();
                }
                let wait = r.work(end.saturating_duration_since(Instant::now()), || loader.events.oldest());
                // Obrazy poznajemy dopiero z układu, a `load` ma na nie poczekać.
                (wait, !r.is_loaded() && !r.is_parsing() && !r.is_dead())
            });
            // Whether the first picture has to wait for a sheet is known only once the new ones are listed.
            // That may settle the page, and `load` waits for it, so scripts get another turn.
            if !self.shown && self.live.as_ref()?.sheets {
                self.prepare();
                if Instant::now() < end {
                    continue;
                }
                return Some(Duration::ZERO);
            }
            let Some((wait, unfinished)) = wait else {
                self.live.as_mut()?.notes.clear();
                return None;
            };
            if wait == Some(Duration::ZERO) || !(unfinished && self.styled() && self.behind()) {
                return if self.live.as_ref()?.refused.is_empty() { wait } else { Some(Duration::ZERO) };
            }
            self.relayout(viewport, fonts, Some(&loader));
            if Instant::now() >= end {
                return Some(Duration::ZERO);
            }
        }
    }

    /// Czy przed malowaniem trzeba zawołać [`Page::frame`].
    pub fn wants_frame(&self) -> bool {
        self.asks_frame() || self.moves_in() == Some(Duration::ZERO)
    }

    /// Whether workers of the page or of its frames can still send something.
    pub(super) fn has_workers(&self) -> bool {
        let own = |p: &Page| p.live.as_ref().and_then(|l| l.run.as_ref()).is_some_and(Runtime::has_workers);
        own(self) || self.any_kid(own)
    }

    /// Czy na klatkę czekają skrypty.
    pub(super) fn asks_frame(&self) -> bool {
        let own = |p: &Page| p.live.as_ref().and_then(|l| l.run.as_ref()).is_some_and(Runtime::wants_frame);
        own(self) || self.any_kid(own)
    }

    /// Klatka animacji: ruch strony i jego zdarzenia, `requestAnimationFrame` i obserwatory. Zwraca, czy trzeba ją namalować.
    pub fn frame(&mut self) -> bool {
        let own = |p: &mut Page| {
            p.animate();
            p.films_turn();
            let told = p.live.as_ref().is_some_and(|l| !l.notes.is_empty());
            let now = p.motion.borrow().now;
            p.script(|r| {
                if told || r.wants_frame() || r.follows() {
                    r.frame(now);
                }
            });
            std::mem::take(&mut p.touched)
        };
        let mut drawn = own(self);
        self.each_kid(|p| drawn |= own(p));
        drawn || self.outdated()
    }

    /// Przejścia i inne prośby skryptów do przeglądarki.
    pub fn acts(&mut self) -> Vec<Act> {
        let mut out = self.live.as_mut().map(|l| std::mem::take(&mut l.acts)).unwrap_or_default();
        out.extend(self.nest_acts(&out));
        out
    }

    /// Przejście w historii między wpisami, które zrobiła sama strona.
    pub fn step(&mut self, by: i32) -> bool {
        self.retrace(by).unwrap_or_else(|| self.script(|r| r.step(by)).unwrap_or(false))
    }

    /// Uruchamia kod na stronie. Dla testów i narzędzi.
    pub fn eval(&mut self, code: &str) -> Result<String, String> {
        self.script(|r| r.eval(code)).unwrap_or(Err("the page has no scripts".into()))
    }

    /// Komunikaty konsoli od ostatniego pytania.
    pub fn console(&mut self) -> Vec<String> {
        self.script(|r| r.take_log()).unwrap_or_default()
    }

    /// Bajty zajęte przez stertę skryptów.
    pub fn heap(&self) -> usize {
        self.nest().map_or(0, |n| n.heap())
    }

    pub(super) fn deliver(&mut self, id: u64, reply: Reply) {
        if let Some(l) = &mut self.live {
            l.fetches.remove(&id);
        }
        self.script(|r| r.deliver(id, reply));
    }

    pub(super) fn note_drawn(&mut self) {
        if let Some(l) = &mut self.live
            && !std::mem::replace(&mut l.drawn, true)
        {
            l.notes.push(Note::Painted);
        }
    }

    pub(crate) fn note(&mut self, n: Note) {
        if let Some(l) = &mut self.live
            && l.notes.last() != Some(&n)
        {
            l.notes.push(n);
        }
    }

    /// Skrypty mają się dowiedzieć o przewinięciu, a obserwatory sprawdzić, co widać.
    pub(crate) fn scrolled(&mut self, n: Option<NodeId>) {
        self.clock.adrift |= self.motion.borrow().led();
        // They learn about the window itself when the running one ends.
        if self.told.is_some() && n.is_none() {
            return;
        }
        self.look();
        self.note(Note::Scroll(n));
    }

    /// Whether the page may want to keep the reader who leaves it. Only one where the reader has done something is asked at all.
    pub fn may_object(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.acted && l.run.as_ref().is_some_and(|r| r.wants("beforeunload"))) || self.any_kid(Page::may_object)
    }

    /// Tells the page and its frames that the reader wants to leave. Returns whether one of them has something unsaved.
    pub fn objects(&mut self) -> bool {
        let mut any = self.may_object() && self.script(|r| !r.may_leave()) == Some(true) && self.live.as_ref().is_some_and(|l| l.acted);
        self.each_kid(|p| any |= p.objects());
        any
    }

    /// Obserwatory mają sprawdzić, co się przesunęło.
    fn look(&mut self) {
        if let Some(r) = self.live.as_ref().and_then(|l| l.run.as_ref()) {
            r.moved();
        }
    }

    /// Zapamiętuje działanie użytkownika, po którym strona może otworzyć kartę.
    pub(crate) fn gesture(&mut self, apart: bool) {
        self.free_sound();
        if let Some(l) = &mut self.live {
            (l.gesture, l.apart, l.acted) = (Some(Instant::now()), apart, true);
        }
    }

    /// Gives the focus to the first element with `autofocus` that can take it, unless something has it already.
    pub(crate) fn autofocus(&mut self) {
        if self.settled_focus || self.nested() || self.doc.names.get("autofocus").is_none() {
            return;
        }
        if self.state.focus.is_some() || self.url.fragment.is_some() {
            self.settled_focus = true;
            return;
        }
        let all: Vec<NodeId> = self.doc.descendants(NodeId::ROOT).filter(|&n| self.doc.attr(n, "autofocus").is_some() && self.focusable(n)).collect();
        if let Some(n) = all.into_iter().find(|&n| self.box_id(n).is_some()) {
            self.settled_focus = true;
            self.set_focus(Some(n), true);
            self.reveal = Some(n);
        }
    }

    /// Pole traci fokus: jeśli użytkownik je zmienił, strona dostaje `change`.
    pub(crate) fn focus_moved(&mut self, from: Option<NodeId>, to: Option<NodeId>) {
        let Some(l) = &mut self.live else { return };
        if let Some((n, old)) = l.before.take()
            && self.doc.is_connected(n)
            && *self.doc.value(n) != *old
        {
            l.notes.push(Note::Changed(n));
        }
        l.before = to.filter(|&n| self.doc.is_editable(n)).map(|n| (n, self.doc.value(n).into_owned()));
        l.notes.push(Note::Focus { from, to });
    }

    /// Zmiana pola jest już zgłoszona, więc utrata fokusu jej nie powtórzy.
    pub(crate) fn settle_field(&mut self, n: NodeId) {
        let value = self.doc.value(n).into_owned();
        if let Some(l) = &mut self.live
            && l.before.as_ref().is_some_and(|b| b.0 == n && b.1 != value)
        {
            l.before = Some((n, value));
            l.notes.push(Note::Changed(n));
        }
    }

    // --- Zasoby ---

    pub(super) fn sheet_arrived(&mut self, slot: u32, ok: bool) {
        // Arkusze z `@import` mają tego samego właściciela, ale `load` należy się tylko głównemu, ostatniemu.
        if self.live.is_none() {
            return;
        }
        let Some(s) = self.slots.iter().find(|s| s.id == slot) else { return };
        let owner = s.owner;
        if self.slots.iter().rfind(|s| s.owner == owner).is_some_and(|s| s.id == slot) {
            self.note(Note::Resource { node: owner.0, ok });
        }
    }

    pub(super) fn image_arrived(&mut self, url: &str, picture: Option<&Picture>) {
        if picture.is_none() && self.frames.is_some() {
            // `<object>` i `<embed>` bez typu mogą zawierać stronę zamiast obrazu.
            let hosts: Vec<NodeId> = self.assumed.get(url).into_iter().flat_map(|a| a.keys()).copied().filter(|&n| self.doc.is_html(n, "object") || self.doc.is_html(n, "embed")).collect();
            hosts.into_iter().for_each(|n| self.try_page(n));
        }
        let Some(l) = &mut self.live else { return };
        let size = picture.map(|p| p.natural()).map(|n| (n.w.unwrap_or(300.0), n.h.unwrap_or(150.0)));
        l.pictures.insert(url.to_owned(), size.unwrap_or_default());
        let mut nodes = l.wanted.remove(url).unwrap_or_default();
        nodes.extend(self.assumed.get(url).into_iter().flat_map(|a| a.keys()).filter(|&&n| self.doc.is_html(n, "img")));
        nodes.sort_by_key(|n| n.index());
        nodes.dedup();
        for node in nodes {
            self.note(Note::Resource { node, ok: size.is_some() });
        }
    }

    // --- Płótna ---

    pub(super) fn canvas(&self, n: NodeId) -> Option<Picture> {
        Some(Picture::Canvas(self.live.as_ref()?.canvases.get(&n)?.clone()))
    }

    /// Czy jakieś płótno wygląda inaczej niż w ostatniej klatce.
    pub(super) fn painted(&self) -> bool {
        self.films_fresh() || self.live.as_ref().is_some_and(|l| l.painted.get())
    }

    pub(super) fn painted_now(&self) {
        self.films_shown();
        if let Some(l) = &self.live {
            l.painted.set(false);
        }
    }

    // --- Układ ---

    /// Doprowadza układ do stanu dokumentu. Bez zmian nie robi nic.
    pub(super) fn fresh(&mut self) {
        // Rozmiar ramki zależy od strony, w której leży.
        if let Some(up) = self.nook().and_then(|n| n.outside())
            && let Ok(mut up) = up.try_borrow_mut()
        {
            up.0.fresh();
        }
        let Some(loader) = self.nest().map(|n| n.loader.clone()) else { return };
        let size = self.port();
        if (self.behind() || size != self.size || self.reveal.is_some())
            && let Some(fonts) = self.fonts.clone()
        {
            self.asking = true;
            self.relayout(size, &fonts, Some(&loader));
            self.asking = false;
        }
    }

    /// Whether the text is white space that disappears at the end of a block.
    fn trails(&mut self, parent: NodeId, text: NodeId) -> bool {
        let blank = |d: &Document, n: NodeId| d.is_comment(n) || d.text(n).map_or_else(|| HIDDEN.iter().any(|t| d.is_html(n, t)), |t| t.trim_ascii().is_empty());
        if self.doc.text(text).is_none() || !std::iter::successors(Some(text), |&n| self.doc.next(n)).all(|n| blank(&self.doc, n)) {
            return false;
        }
        let Some(id) = self.box_id(parent) else { return false };
        let s = &self.view.as_ref().unwrap().0.boxes[id].style;
        matches!(s.display, Display::Block | Display::Flex | Display::Grid) && rf_layout::collapses(s.white_space)
    }

    /// The content of `n` changed, though not the styles inside it.
    pub(super) fn refill(&mut self, n: NodeId) {
        let n = self.doc.host(n).unwrap_or(n);
        self.expire(n);
        self.soft.1.push(n);
    }

    /// Forgets the styles that could be different after what scripts changed so far.
    pub(super) fn forget_changed(&mut self) {
        if let Some(c) = &mut self.cascade {
            c.settle(&self.doc).into_iter().for_each(|n| self.redo(n));
        }
    }

    /// Puts all the elements to compute again together, once it is clear which of them have to be forgotten with their insides.
    fn gather(&mut self) {
        self.forget.extend(self.restyle.iter().chain(&self.stale));
        self.restyle.append(&mut self.soft.0);
        self.stale.append(&mut self.soft.1);
    }

    /// Porządkuje zmiany ze skryptów, zanim ruszy układ.
    pub(super) fn prepare(&mut self) {
        if self.live.is_none() {
            self.restyle();
            return self.gather();
        }
        let l = self.live.as_mut().unwrap();
        let near = std::mem::take(&mut l.near);
        if std::mem::take(&mut l.sheets) {
            let loader = l.loader.clone();
            self.read_head();
            self.collect(Some(&loader));
            self.preloads();
        }
        if let Some(c) = &mut self.cascade {
            // Także przed pełnym układem, żeby zapamiętane wyniki zgadzały się ze stylami, które zaraz powstaną.
            let turned = if near.is_empty() { vec![] } else { c.anchors(&self.doc, &self.state, &near) };
            for (n, reach) in turned {
                if matches!(reach, Reach::Document | Reach::Anchor) { self.dirty = true } else { self.redo(n) }
            }
        }
        self.forget_changed();
        self.restyle();
        self.gather();
        let ready = !self.dirty && self.view.is_some();
        let (restyle, stale) = (std::mem::take(&mut self.restyle), std::mem::take(&mut self.stale));
        if !ready {
            // Cała strona i tak układa się od nowa.
            self.dirty |= !restyle.is_empty() || !stale.is_empty();
            return;
        }
        if restyle.is_empty() && stale.is_empty() {
            return;
        }
        let mut restyle: HashSet<NodeId> = restyle.into_iter().filter(|&n| self.doc.is_connected(n)).collect();
        let stale: HashSet<NodeId> = stale.into_iter().filter(|&n| self.doc.is_connected(n)).collect();
        let boxes = self.boxes();
        // Element bez pudełka jest ukryty albo `display: contents`. Rozstrzygną to jego style.
        let (stale, hidden): (HashSet<NodeId>, HashSet<NodeId>) = stale.into_iter().partition(|n| boxes.contains_key(n));
        restyle.extend(hidden);
        restyle.retain(|n| !stale.contains(n));
        (self.stale, self.restyle) = (stale.into_iter().collect(), restyle.into_iter().collect());
    }

    /// Pages load sheets through `rel=preload` with an `onload` that turns it into a sheet, so we report them at once.
    /// Files from links in the HTML are already on their way. Those that a script added start here.
    fn preloads(&mut self) {
        let (doc, base, sender, within, refer) = (&self.doc, self.base().clone(), self.sender(), self.within(), self.refer);
        let mut wanted = Vec::new();
        let Some(l) = self.live.as_mut() else { return };
        let parsed = l.run.as_ref().is_some_and(|r| !r.is_parsing());
        let scripted = std::mem::replace(&mut l.parsed, parsed);
        for n in doc.descendants(NodeId::ROOT).filter(|&n| doc.is_html(n, "link")) {
            let rel = doc.attr(n, "rel").unwrap_or_default();
            if ["preload", "modulepreload"].iter().any(|r| rel.eq_ignore_ascii_case(r)) && l.preloaded.insert(n) {
                l.notes.push(Note::Resource { node: n, ok: true });
                if scripted
                    && let Some((_, Some((href, (cors, credentials), rank, dest)))) = lookahead::link(|a| doc.attr(n, a))
                    && let Some(url) = base.join(href.trim()).filter(Url::is_http)
                {
                    wanted.push(Request { cors, credentials, rank, dest, awaited: rank == rf_net::Rank::Now, within: within.clone(), refer, ..Request::part(url, &sender) });
                }
            }
        }
        let loader = l.loader.clone();
        wanted.into_iter().for_each(|r| self.push(&loader, Job::Ahead(Ahead::Fetch(r))));
    }

    /// Zapamiętuje style z ekranu, zanim zniknie układ. Skrypt mógł dopisać przejście razem ze zmianą wartości.
    pub(super) fn note_styles(&mut self) {
        let Some(l) = &mut self.live else { return };
        // The table of boxes goes with the layout too: focus is brought into view right after the new one is made.
        l.boxes = None;
        let mut m = self.motion.borrow_mut();
        l.asked.1.drain().for_each(|(n, s)| m.remember(n, &s, true));
        for b in self.view.iter().filter(|_| self.dirty || self.reflow).flat_map(|v| &v.0.boxes).filter(|b| !matches!(b.kind, Kind::Text(_))) {
            b.node.into_iter().for_each(|n| m.remember(n, &b.style, false));
        }
    }

    /// Układ jest świeży: obserwatory mają co sprawdzić, a usunięte węzły można zwolnić.
    pub(super) fn updated(&mut self) {
        self.restyled();
    }

    /// Styles changed inside the layout, whose boxes stay where they were.
    pub(super) fn restyled(&mut self) {
        let Some(l) = &mut self.live else { return };
        l.asked.1.clear();
        self.look();
        if self.script(|r| r.tidy()) == Some(true) {
            self.forget_nodes();
        }
    }

    /// Zapomina o węzłach, których już nie ma, bo ich numery dostaną następne.
    fn forget_nodes(&mut self) {
        let alive = &self.doc.alive();
        self.motion.borrow_mut().retain(alive);
        let keep = |n: Option<NodeId>| n.filter(alive);
        self.offsets.retain(|n, _| alive(n));
        self.drawings.retain(|n, _| alive(n));
        self.undrawn.retain(alive);
        self.known.retain(|n, _| alive(n));
        self.places.retain(|n, _| alive(n));
        self.assumed.values_mut().for_each(|a| a.retain(|n, _| alive(n)));
        (self.state.hover, self.state.active, self.state.focus) = (keep(self.state.hover), keep(self.state.active), keep(self.state.focus));
        self.state.target = keep(self.state.target);
        self.reveal = keep(self.reveal);
        self.top = self.top.take().filter(|t| alive(&t.node) && t.text.is_none_or(|p| alive(&p.node)));
        self.selection = self.selection.filter(|(a, b)| alive(&a.node) && alive(&b.node));
        self.marked.keep(alive);
        self.glide = self.glide.filter(|g| g.target.as_ref().is_none_or(alive));
        if self.state.focus.is_none() {
            self.edit = None;
        }
        self.drag = self.drag.filter(|d| d.node().as_ref().is_none_or(alive));
        self.films_retain(alive);
        self.state.full = keep(self.state.full);
        let Some(l) = &mut self.live else { return };
        l.texts.retain(|n, _| alive(n));
        l.near.retain(alive);
        // Zdarzenia usuniętego węzła nikt już nie usłyszy: gdyby skrypt go trzymał, węzeł by żył.
        l.notes.retain(|n| match n {
            Note::Focus { .. } | Note::Scroll(None) | Note::Fonts | Note::Painted | Note::Blob(_) => true,
            Note::Scroll(Some(n)) | Note::Changed(n) | Note::Resource { node: n, .. } | Note::Media { node: n, .. } => alive(n),
            Note::Motion(e) => alive(&e.place.0),
        });
        for n in &mut l.notes {
            if let Note::Focus { from, to } = n {
                (*from, *to) = (from.filter(alive), to.filter(alive));
            }
        }
        if let Some(c) = &mut self.cascade {
            c.retain(alive);
        }
        l.adopted.retain(|a| alive(&a.0));
        l.wanted.values_mut().for_each(|v| v.retain(alive));
        l.preloaded.retain(alive);
        l.before = l.before.take().filter(|b| alive(&b.0));
        l.boxes = None;
    }

    /// Takes the layout away together with what is known by its numbers of boxes. The rest that holds such numbers is made
    /// anew after every layout (`marks`, `find`), belongs to the list of commands (clips) or goes when the list does (`lazy`).
    pub(super) fn take_view(&mut self) -> Option<(Tree, List)> {
        if let Some(l) = &mut self.live {
            l.boxes = None;
        }
        self.view.take()
    }

    fn boxes(&mut self) -> &FastMap<NodeId, Id> {
        let found = self.live.as_mut().and_then(|l| l.boxes.take());
        let boxes = found.unwrap_or_else(|| {
            // The same choice as in `Tree::box_of`.
            let all = |opened: bool| self.view.iter().flat_map(|v| v.0.boxes.iter().enumerate()).filter(move |(_, b)| b.opened == opened && !matches!(b.kind, Kind::Text(_)));
            all(false).chain(all(true)).filter_map(|(i, b)| Some((b.node?, i))).collect()
        });
        self.live.as_mut().expect("tylko strona ze skryptami").boxes.insert(boxes)
    }

    pub(super) fn box_id(&mut self, n: NodeId) -> Option<Id> {
        // A page without scripts asks only for the style of selected text, so it keeps no table.
        if self.live.is_none() {
            return self.view.as_ref()?.0.box_of(n);
        }
        self.boxes().get(&n).copied()
    }

    /// The box of a node, from the table if there is one now.
    pub(crate) fn known_box(&self, n: NodeId) -> Option<Id> {
        match self.live.as_ref().and_then(|l| l.boxes.as_ref()) {
            Some(b) => b.get(&n).copied(),
            None => self.view.as_ref()?.0.box_of(n),
        }
    }

    /// The computed style for a question about the property `name`, and whether it was worked out without a layout.
    pub(crate) fn style_for(&mut self, n: NodeId, name: &str) -> Option<(Rc<Style>, bool)> {
        let early = if self.behind() && !USED.contains(&name) { self.style_now(n).filter(|s| !needs_layout(name, s)) } else { None };
        if let Some(s) = early {
            return Some((s, true));
        }
        self.fresh();
        Some((self.style_of(n)?, false))
    }

    /// Styl obliczony, także elementu ukrytego.
    pub(crate) fn style_of(&mut self, n: NodeId) -> Option<Rc<Style>> {
        let own = |p: &mut Self, n: NodeId| p.box_id(n).map(|id| &p.view.as_ref().unwrap().0.boxes[id]).filter(|b| !b.opened).map(|b| b.style.clone());
        if let Some(s) = own(self, n) {
            return Some(s);
        }
        self.doc.element_name(n)?;
        // Od najbliższego przodka z pudełkiem w dół.
        let mut path = vec![n];
        let mut top = None;
        while let Some(p) = self.doc.flat_parent(*path.last()?).filter(|&p| self.doc.element_name(p).is_some()) {
            top = own(self, p);
            if top.is_some() {
                break;
            }
            path.push(p);
        }
        let cascade = self.cascade.as_mut()?;
        let motion = cascade.motion.clone();
        for n in path.into_iter().rev() {
            // Nothing moves in a hidden part, and an animation started by a mere question would draw frames for ever.
            if top.as_ref().is_some_and(|s| s.display == rf_css::style::Display::None) || self.doc.is_folded(n) {
                cascade.motion = None;
            }
            top = Some(cascade.style(&self.doc, n, top.as_ref(), &self.state));
        }
        cascade.motion = motion;
        top
    }

    /// Style elementu przed przeliczeniem układu: wystarczy kaskada od korzenia w dół. Strony na przemian piszą style
    /// i czytają `getComputedStyle`, a pełny układ przy każdym odczycie kosztowałby setki razy więcej.
    fn style_now(&mut self, n: NodeId) -> Option<Rc<Style>> {
        self.boxes();
        let l = self.live.as_mut()?;
        let cascade = self.cascade.as_mut().filter(|_| !l.sheets && !self.resheet)?;
        let version = (self.doc.version, self.motion.borrow().version);
        if l.asked.0 != version {
            // Style z poprzedniego pytania są tymi, od których zaczną się przejścia.
            let old = std::mem::replace(&mut l.asked, (version, HashMap::new()));
            let mut m = self.motion.borrow_mut();
            old.1.iter().for_each(|(n, s)| m.remember(*n, s, true));
        }
        let path: Vec<NodeId> = [n].into_iter().chain(self.doc.flat_ancestors(n)).filter(|&n| self.doc.element_name(n).is_some()).collect();
        // Bez układu strony element nie był jeszcze na ekranie.
        for &n in &path {
            if !l.asked.1.contains_key(&n)
                && let (Some(b), Some((tree, _))) = (l.boxes.as_ref().and_then(|b| b.get(&n)), &self.view)
            {
                self.motion.borrow_mut().remember(n, &tree.boxes[*b].style, false);
            }
        }
        let mut style: Option<Rc<Style>> = None;
        // W ukrytej części strony nic się nie rusza.
        let motion = cascade.motion.clone();
        for n in path.into_iter().rev() {
            if style.as_ref().is_some_and(|s| s.display == rf_css::style::Display::None) || self.doc.is_folded(n) {
                cascade.motion = None;
            }
            let known = l.asked.1.get(&n).cloned();
            let s = known.unwrap_or_else(|| cascade.style(&self.doc, n, style.as_ref(), &self.state));
            l.asked.1.insert(n, s.clone());
            style = Some(s);
        }
        cascade.motion = motion;
        style
    }

    /// Wartość użyta zamiast obliczonej tam, gdzie każe tak CSSOM: rozmiary, marginesy i położenie w pikselach.
    fn used(&mut self, n: NodeId, name: &str, style: &Style) -> Option<f32> {
        let id = self.box_id(n)?;
        let b = &self.view.as_ref()?.0.boxes[id];
        if b.opened || matches!(b.kind, Kind::Inline | Kind::Break) {
            return None;
        }
        // A block's automatic margins are what is left of the block around it.
        let auto = match name {
            "margin-left" => style.margin_left == Size::Auto,
            "margin-right" => style.margin_right == Size::Auto,
            _ => false,
        };
        if auto && style.float == Float::None && !matches!(style.position, Position::Absolute | Position::Fixed) {
            let around = self.doc.flat_parent(n).and_then(|p| self.box_id(p));
            let tree = &self.view.as_ref()?.0;
            if let Some(o) = around.map(|o| &tree.boxes[o]).filter(|o| o.kind == Kind::Block) {
                let b = &tree.boxes[id];
                let free = if name == "margin-left" { b.x - o.x - o.border.left - o.padding.left } else { o.x + o.w - o.border.right - o.padding.right - b.x - b.w };
                return Some(free.max(0.0));
            }
        }
        let b = &self.view.as_ref()?.0.boxes[id];
        let inner = |v: f32, around: f32| if style.border_box { v } else { (v - around).max(0.0) };
        Some(match name {
            "width" | "inline-size" => inner(b.w, b.border.h() + b.padding.h()),
            "height" | "block-size" => inner(b.h, b.border.v() + b.padding.v()),
            "margin-top" => b.margin.top,
            "margin-right" => b.margin.right,
            "margin-bottom" => b.margin.bottom,
            "margin-left" => b.margin.left,
            // The inner margins of a native list are no padding.
            _ if b.widget == rf_layout::Widget::Select => return None,
            "padding-top" => b.padding.top,
            "padding-right" => b.padding.right,
            "padding-bottom" => b.padding.bottom,
            "padding-left" => b.padding.left,
            _ => return None,
        })
    }

    /// The distance of a positioned box from the box that contains it, where its style names no length.
    fn inset(&mut self, n: NodeId, name: &str, style: &Style) -> Option<f32> {
        let i = INSETS.iter().position(|x| *x == name)?;
        let all = [&style.top, &style.right, &style.bottom, &style.left];
        let id = self.box_id(n)?;
        let absolute = matches!(style.position, Position::Absolute | Position::Fixed);
        let up: Vec<NodeId> = self.doc.flat_ancestors(n).collect();
        let up: Vec<Id> = up.into_iter().filter_map(|a| self.box_id(a)).collect();
        let boxes = &self.view.as_ref()?.0.boxes;
        let (b, inline) = (&boxes[id], |b: &rf_layout::Box| b.opened || matches!(b.kind, Kind::Inline | Kind::Break));
        let around = match style.position {
            Position::Fixed => up.iter().find(|&&a| boxes[a].style.anchors_fixed()),
            Position::Absolute => up.iter().find(|&&a| boxes[a].style.position != Position::Static || boxes[a].style.anchors_fixed()),
            // A sticky box counts from the area it scrolls in. What `<body>` scrolls is the window.
            Position::Sticky => up.iter().find(|&&a| boxes[a].style.scrolls() && !boxes[a].node.is_some_and(|n| self.doc.is_html(n, "body") || self.doc.is_html(n, "html"))),
            _ => up.iter().find(|&&a| !inline(&boxes[a])),
        };
        let around = around.map(|&a| &boxes[a]);
        if absolute {
            // Without layout boxes of their own, inline elements would need the geometry of their lines.
            if inline(b) || around.is_some_and(inline) {
                return None;
            }
            // `(start, size)` of the padding box, or of the window.
            let ((x, w), (y, h)) = match around {
                Some(o) => ((o.x + o.border.left, o.w - o.border.h()), (o.y + o.border.top, o.h - o.border.v())),
                None => ((0.0, self.size.0), (0.0, self.size.1)),
            };
            return match all[i] {
                Size::Len(l) => Some(l.resolve(if i % 2 == 0 { h } else { w })),
                Size::Auto => Some(match i {
                    0 => b.y - b.margin.top - y,
                    1 => x + w - (b.x + b.w + b.margin.right),
                    2 => y + h - (b.y + b.h + b.margin.bottom),
                    _ => b.x - b.margin.left - x,
                }),
                _ => None,
            };
        }
        let side = [self.size.1, self.size.0][i % 2];
        let base = match around {
            Some(o) if i % 2 == 1 => Some(o.w - o.border.h() - o.padding.h()),
            Some(o) => Some(o.h - o.border.v() - o.padding.v()).filter(|_| o.style.height != Size::Auto || style.position == Position::Sticky),
            None => Some(side),
        };
        let get = |i: usize| if let Size::Len(l) = all[i] { l.resolve_opt(base) } else { None };
        match style.position {
            Position::Relative => Some(get(i).or_else(|| get((i + 2) % 4).map(|v| -v)).unwrap_or(0.0)),
            _ => get(i),
        }
    }

    /// Ścieżki siatki po ułożeniu.
    fn grid_tracks(&mut self, n: NodeId, axis: usize) -> Option<String> {
        let id = self.box_id(n)?;
        let tree = &self.view.as_ref()?.0;
        let inner = if let Kind::Turn(_) = tree.boxes[id].kind { tree.boxes[id].children[0] } else { id };
        Some(tree.grids.get(&inner)?.axes[axis].css())
    }

    /// Prostokąty elementu w oknie, po przekształceniach i przewinięciach.
    fn parts(&mut self, n: NodeId) -> Vec<[f32; 4]> {
        if self.drawing_of(n).is_some() {
            return self.place_in_drawing(n).filter(|p| p.0.shown).map(|(p, m)| Page::turned(&p.area, &m)).into_iter().collect();
        }
        let Some(id) = self.box_id(n) else { return vec![] };
        let Some((tree, list)) = &self.view else { return vec![] };
        let b = &tree.boxes[id];
        let mut holder = id;
        let (rects, clip) = if matches!(b.kind, Kind::Inline | Kind::Break) {
            let mut clip = None;
            let mut out = Vec::new();
            for i in self.homes(tree, id, &[]) {
                for f in tree.boxes[i].lines.iter().flat_map(|l| &l.frags) {
                    if let Frag::Box { owner, x, y, w, h, .. } = f
                        && *owner == id
                    {
                        let (x, y, w, h) = tree.turn(i).rect((*x, *y, *w, *h));
                        out.push([x, y, w, h]);
                        clip = Some(list.stuck.get(&id).copied().unwrap_or_else(|| list.clip_of(tree, i)));
                        holder = i;
                    }
                }
            }
            // Pusty element śródliniowy nie ma kawałka: bierzemy obrys tego, co w nim leży.
            if out.is_empty()
                && let Some((r, c)) = self.rect(n)
            {
                out.push([r.x0, r.y0, r.w(), r.h()]);
                clip = Some(c);
            }
            (out, clip.unwrap_or(0))
        } else {
            // Pudełko przecięte między kolumny ma osobny prostokąt w każdej.
            let whole = || vec![[b.x, b.y, b.w, b.h]];
            (tree.pieces.get(&id).map_or_else(whole, |p| p.iter().map(|p| [b.x + p.x, b.y + p.y, p.w, p.h]).collect()), list.clip_of(tree, id))
        };
        let Some(m) = self.outward(n, holder, Some(clip)) else { return vec![] };
        // Without a transform the size stays exactly what the layout says.
        let moved = |[x, y, w, h]: [f32; 4]| if m[..4] == [1.0, 0.0, 0.0, 1.0] { [x + m[4], y + m[5], w, h] } else { Page::turned(&rf_render::Rect::new(x, y, w, h), &m) };
        rects.into_iter().map(moved).collect()
    }

    /// The way from the layout to the window for an element whose content is held by the box `holder`: transforms of everything
    /// around it, then scrolling.
    pub(super) fn outward(&self, n: NodeId, holder: Id, clip: Option<u32>) -> Option<Matrix> {
        let (tree, list) = self.view.as_ref()?;
        let around = [n].into_iter().chain(self.doc.flat_ancestors(n)).filter_map(|n| self.known_box(n));
        let moves = around.filter_map(|i| {
            let b = &tree.boxes[i];
            css_transform(tree, i, &rf_render::Rect::new(b.x, b.y, b.w, b.h)).filter(|_| b.kind != Kind::Inline)
        });
        let m = moves.fold(rf_render::IDENTITY, |m, t| rf_render::mul(&t, &m));
        let t = list.clips[clip.unwrap_or_else(|| list.clip_of(tree, holder)) as usize].total;
        let (by, still) = list.carried(tree, holder);
        let page = if still { (0.0, 0.0) } else { self.scroll };
        Some(rf_render::mul(&[1.0, 0.0, 0.0, 1.0, t.0 + by.0 - page.0, t.1 + by.1 - page.1], &m))
    }

    /// Dolny prawy róg treści pudełka, które się nie przewija, względem wnętrza obramowania.
    fn inside(&self, id: Id) -> (f32, f32) {
        let Some((tree, _)) = &self.view else { return (0.0, 0.0) };
        let b = &tree.boxes[id];
        let (x, y) = (b.x + b.border.left, b.y + b.border.top);
        let mut out = (b.w - b.border.h(), b.h - b.border.v());
        let mut todo: Vec<Id> = b.children.clone();
        for l in &b.lines {
            out.1 = out.1.max(l.y + l.h - y);
        }
        while let Some(i) = todo.pop() {
            let c = &tree.boxes[i];
            if !matches!(c.kind, Kind::Text(_) | Kind::Inline | Kind::Break) {
                out = (out.0.max(c.x + c.w - x), out.1.max(c.y + c.h - y));
            }
            for l in &c.lines {
                out.1 = out.1.max(l.y + l.h - y);
            }
            if !c.style.overflow_hidden() {
                todo.extend(&c.children);
            }
        }
        out
    }

    pub(crate) fn image_key(&self, n: NodeId) -> Option<Url> {
        self.resolve(self.choice(n)?.url)
    }

    /// Zmiana atrybutu: przelicza tylko to, co może od niego zależeć.
    /// With `dir=auto` on `n` or above it, the text inside decides about the direction.
    fn lean(&mut self, n: NodeId) {
        let auto = std::iter::once(n).chain(self.doc.ancestors(n)).find(|&m| self.doc.is_html(m, "bdi") || self.doc.attr(m, "dir").is_some_and(|d| d.eq_ignore_ascii_case("auto")));
        if let Some(m) = auto
            && self.known.get(&m).is_none_or(|k| k.turned(&self.doc, m))
        {
            self.attr_changed(m, "dir", None);
        }
    }

    fn attr_changed(&mut self, n: NodeId, name: &str, old: Option<&str>) {
        // Przed pełnym układem ważne jest już tylko to, czego wynik zapamiętało `:has()`.
        if self.dirty && !self.cascade.as_ref().is_some_and(|c| c.watching()) {
            return;
        }
        let Some(cascade) = &mut self.cascade else {
            self.dirty = true;
            return;
        };
        let doc = &self.doc;
        let (reach, has) = cascade.attr_reach(doc, n, name, old);
        if let Some(l) = self.live.as_mut().filter(|_| has) {
            l.near.extend(doc.ancestors(n));
        }
        match reach {
            None => {}
            Some(Reach::Document) => self.dirty = true,
            // `forget_changed` finds the others.
            Some(_) => {
                self.known.get_mut(&n).into_iter().for_each(Known::expire);
                self.soft.0.push(n);
            }
        }
        match name {
            _ if doc.ns(n) != Some(Ns::Html) => self.restyle.push(n),
            "width" | "height" if doc.is_html(n, "canvas") => self.stale.push(n),
            "size" if doc.control(n).is_some() => self.stale.push(n),
            "style" | "hidden" => {
                self.known.get_mut(&n).into_iter().for_each(Known::expire);
                self.soft.0.push(n);
            }
            "dir" | "lang" | "xml:lang" | "width" | "height" | "bgcolor" | "color" | "face" | "size" | "align" | "valign" | "border" | "nowrap" | "background" | "text" | "href" | "open"
            | "cellpadding" | "cellspacing" | "frameborder" | "leftmargin" | "marginwidth" | "topmargin" | "marginheight" => self.restyle.push(n),
            "src" | "srcset" | "alt" | "value" | "placeholder" | "type" | "rows" | "cols" | "colspan" | "rowspan" | "span" | "start" | "reversed" | "label" | "checked" | "selected" | "multiple" | "disabled" => {
                self.stale.push(n);
            }
            "loading" | "sizes" if doc.is_html(n, "img") => self.stale.push(n),
            "slot" => self.stale.extend(doc.parent(n)),
            "name" if doc.is_html(n, "slot") => self.stale.extend(doc.host(doc.scope(n))),
            _ => {}
        }
    }

    fn set_field(&mut self, n: NodeId, f: impl FnOnce(&mut Document)) {
        self.change(stir::VALUE, &[n], |p| f(&mut p.doc));
        if self.doc.is_connected(n) {
            self.stale.push(self.doc.ancestors(n).find(|&p| self.doc.is_html(p, "select")).unwrap_or(n));
        }
    }
}

impl Host for Stage {
    fn frame(&self) -> Option<Rc<dyn Frame>> {
        Some(self.0.nook()?)
    }
    fn origin(&self) -> Rc<str> {
        self.0.origin()
    }
    fn site(&self) -> Url {
        self.0.site()
    }
    fn secure(&self) -> bool {
        self.0.secure()
    }
    fn may_copy(&self) -> bool {
        self.0.may_copy()
    }
    fn place(&self) -> Option<String> {
        self.0.storage()
    }
    fn net(&self, worker: &Url) -> Option<Arc<dyn Net>> {
        let p = &self.0;
        Some(p.live.as_ref()?.loader.net(&p.sender(), &p.within(), p.refer, worker))
    }
    fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        self.0.live.as_ref().map_or_else(|| Arc::new(|| {}) as _, |l| l.loader.waker(self.0.id))
    }
    fn runtime(&self) -> Option<Runtime> {
        self.0.runtime()
    }
    fn set_runtime(&mut self, r: Runtime) {
        if self.0.live.is_none() && let Some(nest) = self.0.nest() {
            self.0.live = Some(Box::new(Live::new(&nest.loader, String::new(), None)));
        }
        if let Some(l) = &mut self.0.live {
            l.run = Some(r);
        }
    }
    fn scripting(&self) -> bool {
        self.0.rules().scripts
    }
    fn child(&self, n: NodeId) -> Option<Rc<dyn Frame>> {
        Some(self.0.kid(n)?)
    }
    fn embed(&mut self, n: NodeId, attr: Option<&str>) -> bool {
        self.0.embed(n, attr)
    }
    fn unembed(&mut self, n: NodeId) {
        self.0.unembed(n);
    }
    fn doc(&self) -> &Document {
        &self.0.doc
    }
    fn doc_mut(&mut self) -> &mut Document {
        &mut self.0.doc
    }

    fn changed(&mut self, change: Change) {
        let p = &mut self.0;
        if let Change::Child { node, .. } = change
            && !p.motion.borrow().is_empty()
            && !p.doc.is_connected(node)
        {
            let mut m = p.motion.borrow_mut();
            for n in std::iter::once(node).chain(p.doc.all_descendants(node)) {
                m.leave(n);
                p.live.iter_mut().for_each(|l| drop(l.asked.1.remove(&n)));
            }
        }
        // Nowa treść w dokumencie unieważnia reguły dopisane wcześniej do arkusza przez skrypt.
        if let Some(l) = p.live.as_mut().filter(|l| !l.texts.is_empty()) {
            let owner = match &change {
                Change::Child { parent, .. } => Some(*parent),
                Change::Text(n) => p.doc.parent(*n),
                Change::Attr { node, name: "href", .. } => Some(*node),
                _ => None,
            };
            owner.and_then(|n| l.texts.remove(&n));
        }
        // Sam element i jego wnętrze układają się od nowa i bez tego.
        let filled = match change {
            Change::Child { parent, .. } => vec![parent],
            Change::Text(n) => p.doc.parent(n).into_iter().collect(),
            Change::Grown(places) => places.to_vec(),
            _ => vec![],
        };
        for n in filled {
            if p.dirty || n == NodeId::ROOT {
                break;
            }
            p.lean(n);
            match p.cascade.as_mut().and_then(|c| c.empty_reach()) {
                Some(Reach::Siblings) => p.restyle.push(p.doc.parent(n).filter(|&q| q != NodeId::ROOT).unwrap_or(n)),
                Some(Reach::Document) => p.dirty = true,
                _ => {}
            }
        }
        match change {
            Change::Attr { node, name, old } => {
                p.attr_changed(node, name, old);
                if name == "dir" && !p.dirty {
                    p.doc.parent(node).into_iter().for_each(|n| p.lean(n));
                }
            }
            Change::Child { parent, .. } if parent == NodeId::ROOT => p.dirty = true,
            Change::Child { node, .. } if p.doc.is_comment(node) => {}
            Change::Grown(places) => {
                p.dirty |= places.contains(&NodeId::ROOT);
                if let Some(c) = &mut p.cascade {
                    places.iter().for_each(|&n| c.moved(n));
                    if c.has_anchors()
                        && let Some(l) = &mut p.live
                    {
                        l.near.extend(places.iter().flat_map(|&n| std::iter::once(n).chain(p.doc.ancestors(n))));
                    }
                }
                places.iter().filter(|&&n| n != NodeId::ROOT).for_each(|&n| p.refill(n));
            }
            Change::Child { parent, node } if !p.dirty || p.cascade.as_ref().is_some_and(|c| c.watching()) => {
                let (far, has) = p.cascade.as_mut().map_or((true, false), |c| c.tree_reach(&p.doc, node));
                if let Some(l) = p.live.as_mut().filter(|_| has) {
                    l.near.extend(std::iter::once(parent).chain(p.doc.ancestors(parent)));
                }
                p.dirty |= far;
                // A moved element had other rules and ancestors in its old place.
                p.forget.push(node);
                if !p.dirty {
                    if p.doc.element_name(node).is_some() {
                        p.cascade.iter_mut().for_each(|c| c.moved(parent));
                    }
                    let connected = p.doc.is_connected(node);
                    let hidden = connected && HIDDEN.iter().any(|t| p.doc.is_html(node, t));
                    if hidden {
                        p.soft.0.push(node);
                    }
                    if !hidden && (!connected || !p.trails(parent, node)) {
                        p.refill(parent);
                    } else if p.cascade.as_mut().is_some_and(|c| c.empty_reach().is_some()) {
                        // Nothing to lay out, but the parent is no longer `:empty`.
                        p.redo(parent);
                    }
                }
            }
            Change::Text(n) => p.doc.parent(n).into_iter().for_each(|n| p.refill(n)),
            Change::Field(n) => p.stale.push(n),
            Change::Child { .. } => {}
            Change::Sheets => {
                p.read_base();
                if let Some(l) = &mut p.live {
                    l.sheets = true;
                }
            }
        }
    }

    fn url(&self) -> &Url {
        &self.0.url
    }
    fn base(&self) -> &Url {
        self.0.base()
    }
    fn refer(&self) -> Refer {
        self.0.refer
    }
    fn referrer(&self) -> String {
        self.live().referrer.clone()
    }

    fn viewport(&self) -> (f32, f32) {
        self.0.port()
    }
    fn ratio(&self) -> f32 {
        self.0.ratio
    }
    fn media(&self, query: &str) -> bool {
        rf_css::sheet::media(query, self.0.port())
    }
    fn scroll(&self) -> (f32, f32) {
        self.0.scroll
    }
    fn scroll_to(&mut self, target: Option<NodeId>, to: (f32, f32)) {
        self.0.fresh();
        self.0.glide = None;
        let p = &mut self.0;
        if p.scroll_target(target, to)
            && let (Some(n), Some((tree, _))) = (target, &p.view)
        {
            // An anchored element follows the scrolling by itself, but the range of scrolling and references to other anchors
            // count from its new place.
            let inside = |id: &Id| tree.boxes[*id].node.is_some_and(|m| p.doc.flat_ancestors(m).any(|a| a == n));
            if tree.followers.iter().any(|(id, f)| inside(id) || inside(&f.anchor)) {
                p.reflow = true;
            }
        }
    }
    fn reveal(&mut self, n: NodeId, fit: [Fit; 2]) {
        self.0.fresh();
        self.0.glide = None;
        self.0.bring_node(n, fit);
        self.0.settle();
    }
    fn extent(&mut self) -> (f32, f32) {
        self.0.fresh();
        let ([x, y], size) = (self.0.window_room(), self.0.size);
        (size.0 + x.1 - x.0, size.1 + y.1 - y.0)
    }

    fn metrics(&mut self, n: NodeId) -> Option<Metrics> {
        self.0.fresh();
        let id = self.0.box_id(n)?;
        let p = &self.0;
        let (tree, list) = p.view.as_ref()?;
        let b = &tree.boxes[id];
        let sides = |e: &rf_layout::Edges| [e.top, e.right, e.bottom, e.left];
        let inline = matches!(b.kind, Kind::Inline | Kind::Break);
        let rect = if inline { p.rect(n).map_or([0.0; 4], |(r, _)| [r.x0, r.y0, r.w(), r.h()]) } else { [b.x, b.y, b.w, b.h] };
        let content = match p.scroller_of(n) {
            Some(_) => {
                let [x, y] = p.room(Some(n));
                (rect[2] - b.border.h() + x.1 - x.0, rect[3] - b.border.v() + y.1 - y.0)
            }
            None if inline => (0.0, 0.0),
            None => p.inside(id),
        };
        let stuck = if b.style.position == rf_css::style::Position::Sticky { list.glue(list.stuck.get(&id).copied().unwrap_or_else(|| list.clip_of(tree, id))) } else { (0.0, 0.0) };
        Some(Metrics { rect, stuck, border: sides(&b.border), padding: sides(&b.padding), scroll: p.offset(Some(n)), content, inline, zoom: b.style.rare.zoomed })
    }

    fn rects(&mut self, n: NodeId) -> Vec<[f32; 4]> {
        self.0.fresh();
        self.0.parts(n)
    }
    fn cuts(&mut self, n: NodeId) -> bool {
        self.0.fresh();
        let Some(id) = self.0.box_id(n) else { return false };
        let s = &self.0.view.as_ref().unwrap().0.boxes[id].style;
        (s.overflow_x, s.overflow_y) != (Overflow::Visible, Overflow::Visible)
    }
    fn node_at(&mut self, at: (f32, f32)) -> Option<NodeId> {
        self.0.fresh();
        self.0.node_at(at)
    }
    fn nodes_at(&mut self, at: (f32, f32)) -> Vec<NodeId> {
        self.0.fresh();
        self.0.nodes_at(at, false)
    }
    fn place_in_drawing(&mut self, n: NodeId) -> Option<([f32; 4], [Matrix; 2])> {
        self.0.fresh();
        self.0.place_in_drawing(n).map(|(p, m)| ([p.area.x0, p.area.y0, p.area.w(), p.area.h()], [p.near, m]))
    }
    fn letters(&mut self, n: NodeId) -> Vec<[f32; 6]> {
        self.0.fresh();
        self.0.letters(n).iter().map(|l| [l.x, l.y, l.width, l.top, l.height, l.half as u8 as f32]).collect()
    }
    fn touches(&mut self, n: NodeId, at: (f32, f32), stroke: bool) -> bool {
        self.0.fresh();
        self.0.touches(n, at, stroke)
    }
    fn caret_box(&mut self, place: (NodeId, usize)) -> Option<[f32; 3]> {
        self.0.fresh();
        self.0.caret_box(place)
    }
    fn place_at(&mut self, at: (f32, f32), inside: Option<NodeId>) -> Option<(NodeId, usize)> {
        self.0.fresh();
        self.0.place_near(at, inside)
    }
    fn range_boxes(&mut self, ends: [(NodeId, usize); 2]) -> Vec<[f32; 4]> {
        self.0.fresh();
        self.0.range_boxes(ends)
    }

    fn css(&mut self, n: NodeId, pseudo: &str, name: &str) -> Option<String> {
        if matches!(name, "margin" | "padding") {
            let sides = ["top", "right", "bottom", "left"].map(|side| self.css(n, pseudo, &format!("{name}-{side}")));
            return Some(rf_css::four(sides.map(Option::unwrap_or_default))).filter(|v| !v.trim().is_empty());
        }
        let p = &mut self.0;
        let (mut style, now) = p.style_for(n, name)?;
        let which = match pseudo.trim_start_matches(':') {
            "" => None,
            "before" => Some(Pseudo::Before),
            "after" => Some(Pseudo::After),
            "marker" => Some(Pseudo::Marker),
            "placeholder" => Some(Pseudo::Placeholder),
            "backdrop" => Some(Pseudo::Backdrop),
            "details-content" => Some(Pseudo::DetailsContent),
            "first-letter" => Some(Pseudo::FirstLetter),
            "first-line" => Some(Pseudo::FirstLine),
            "selection" => Some(Pseudo::Selection),
            _ => Some(Pseudo::Other),
        };
        if let Some(which) = which {
            let c = p.cascade.as_mut()?;
            let motion = c.motion.clone();
            c.motion = motion.clone().filter(|_| style.display != Display::None);
            let own = c.pseudo(&p.doc, n, which, &style, &p.state);
            c.motion = motion;
            style = own.unwrap_or_else(|| Rc::new(Style::anonymous(&style, Display::Inline)));
        } else if let Some(v) = ["grid-template-columns", "grid-template-rows"].iter().position(|g| *g == name).filter(|_| !now).and_then(|axis| p.grid_tracks(n, axis)) {
            return Some(v);
        } else if !now && let Some(v) = if INSETS.contains(&name) { Some(()).filter(|_| needs_layout(name, &style)).and_then(|_| p.inset(n, name, &style)) } else { p.used(n, name, &style) } {
            return Some(rf_css::px(v / style.rare.zoomed));
        } else if name == "display" && (now || p.box_id(n).is_none()) && style.display != Display::None {
            // Ukryty przodek nie zmienia `display` elementu poza dziećmi elastycznych pudełek.
            let parent = p.doc.flat_parent(n).filter(|&q| p.doc.element_name(q).is_some()).and_then(|q| if now { p.style_now(q) } else { p.style_of(q) });
            if parent.is_some_and(|s| matches!(s.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid)) {
                style = Rc::new(Style { display: blockify(style.display), ..(*style).clone() });
            }
        }
        if which.is_none() && style.native && (name.starts_with("border") || name.starts_with("background")) {
            let parent = p.doc.flat_parent(n).filter(|&q| p.doc.element_name(q).is_some()).and_then(|q| if now { p.style_now(q) } else { p.style_of(q) });
            let cascade = p.cascade.as_mut()?;
            cascade.plain = true;
            style = cascade.style(&p.doc, n, parent.as_ref(), &p.state);
            cascade.plain = false;
        }
        if which.is_none() {
            // Scripts read these with `parseFloat` and expect lengths.
            let size = p.box_id(n).and_then(|id| Some(&p.view.as_ref()?.0.boxes[id])).map(|b| if matches!(b.kind, Kind::Inline | Kind::Break) { (0.0, 0.0) } else { (b.w, b.h) });
            let origin = match name {
                "transform-origin" => Some(style.transform_origin.clone().unwrap_or((Len::pct(0.5), Len::pct(0.5), 0.0))),
                "perspective-origin" => Some((style.rare.perspective_origin.0.clone(), style.rare.perspective_origin.1.clone(), 0.0)),
                _ => None,
            };
            if let (Some((x, y, z)), Some((w, h))) = (origin, size) {
                let all = [x.resolve(w), y.resolve(h), z].map(|v| rf_css::px(v / style.rare.zoomed));
                return Some(all[..if z == 0.0 { 2 } else { 3 }].join(" "));
            }
            // `auto` has a meaning only for the items of flex and grid containers.
            if matches!(name, "min-width" | "min-height" | "min-inline-size" | "min-block-size") && style.css(name).is_some_and(|v| v == "auto") {
                let up = p.doc.flat_parent(n).filter(|&q| p.doc.element_name(q).is_some()).and_then(|q| if now { p.style_now(q) } else { p.style_of(q) });
                if !up.is_some_and(|s| matches!(s.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid)) {
                    return Some("0px".into());
                }
            }
        }
        style.css(name)
    }

    fn motion(&self) -> rf_css::motion::Handle {
        self.0.motion.clone()
    }
    fn timeline(&mut self, at: rf_css::motion::Place, line: &rf_css::timeline::Line) -> Option<(rf_css::timeline::Reading, NodeId)> {
        self.0.fresh();
        let motion = self.0.motion.clone();
        let style = motion.borrow().style_of(&at).cloned();
        self.0.timeline_at(at, style.as_ref(), line)
    }
    fn flush(&mut self) {
        self.0.fresh();
        // Parts of a drawing have no motion before their styles are computed, and a new drawing may have been put off.
        if let (Some(fonts), Some(loader)) = (self.0.fonts.clone(), self.0.nest().map(|n| n.loader.clone())) {
            self.0.draw_late(&fonts, Some(&loader));
        }
    }

    fn position(&mut self, n: NodeId) -> Option<(Position, bool)> {
        self.0.style_for(n, "position").map(|(s, _)| (s.position, s.anchors()))
    }
    fn has_box(&mut self, n: NodeId) -> bool {
        // Element widoczny przy ostatnim układzie zwykle nadal jest widoczny. Pełny układ przy każdym `focus()`
        // zajmował połowę czasu strony, która po każdym klawiszu wraca do pola.
        self.0.box_id(n).is_some() || {
            self.0.fresh();
            self.0.box_id(n).is_some()
        }
    }
    fn image(&self, n: NodeId) -> Option<(f32, f32)> {
        let (w, h) = *self.live().pictures.get(&self.0.image_key(n)?.to_string())?;
        let k = self.0.choice(n)?.density;
        Some((w / k, h / k))
    }
    fn image_url(&self, n: NodeId) -> Option<String> {
        let url = self.0.choice(n)?.url;
        Some(self.0.resolve(url).map_or_else(|| url.to_owned(), |u| u.to_string()))
    }

    fn film(&self, n: NodeId) -> rf_script::Film {
        self.0.film_state(n)
    }
    fn film_ask(&mut self, n: NodeId, ask: rf_script::Play) {
        self.0.film_ask(n, ask);
    }
    fn film_picture(&mut self, n: NodeId, on: Option<(f32, f32)>) -> Option<(Arc<rf_render::Pixels>, (f32, f32), bool)> {
        self.0.film_picture(n, on)
    }
    fn film_source(&self, n: NodeId) -> Option<Arc<rf_media::mse::Feed>> {
        self.0.film_source(n)
    }
    fn film_awaits(&self, url: &str) -> bool {
        self.0.film_awaits(url)
    }
    fn can_play(&self, kind: &str) -> &'static str {
        super::media::can_play(kind)
    }
    fn may_fill(&self) -> bool {
        self.0.may_fill()
    }
    fn fill(&mut self, n: Option<NodeId>) -> bool {
        // Only somebody who has just clicked or pressed a key may be shown a page without the browser around it.
        if n.is_some() && (!self.0.may_fill() || self.live().gesture.is_none_or(|t| t.elapsed() > GESTURE)) {
            return false;
        }
        if n.is_some() {
            self.0.set_full(n);
        }
        self.push(Act::Full(n.is_some()));
        true
    }
    fn set_surface(&mut self, n: NodeId, s: Rc<Surface>) {
        let connected = self.0.doc.is_connected(n);
        let l = self.live_mut();
        // Powierzchnia, której nie trzyma już żaden kontekst, należała do usuniętego elementu.
        l.canvases.retain(|_, s| Rc::strong_count(s) > 1);
        l.canvases.insert(n, s);
        self.0.repaint |= connected;
    }
    fn surface_drawn(&mut self, n: NodeId) {
        if self.live().painted.get() || !self.0.doc.is_connected(n) {
            return;
        }
        self.live().painted.set(true);
    }
    fn picture(&mut self, n: NodeId) -> Option<(Picture, bool)> {
        let p = &self.0;
        let url = if p.doc.ns(n) == Some(Ns::Svg) { p.resolve(p.doc.attr(n, "href").or_else(|| p.doc.attr(n, "xlink:href"))?)? } else { p.image_key(n)? }.to_string();
        Some((p.images.get(&url)?.clone()?, !p.foreign.contains(&url)))
    }
    fn open(&self, file: Vec<u8>) -> Option<Picture> {
        crate::loader::photo(file.into()).map(Picture::Photo)
    }
    fn encode(&self, kind: &str, quality: Option<f32>, size: (u32, u32), rgba: Vec<u8>) -> Option<(&'static str, Vec<u8>)> {
        crate::loader::encode(kind, quality, size, rgba)
    }
    fn fonts(&mut self) -> Option<Rc<Fonts>> {
        // Zmienione reguły mogą zawierać nowe fonty.
        if self.0.dirty || self.0.resheet || self.0.new_faces || self.live().sheets {
            self.0.fresh();
        }
        self.0.fonts.clone()
    }
    fn want_fonts(&mut self) {
        if let Some(f) = self.0.fonts.clone() {
            let loader = self.live().loader.clone();
            self.0.request_fonts(&f, &loader);
        }
    }
    fn style(&mut self, n: NodeId) -> Option<Rc<Style>> {
        let p = &mut self.0;
        p.style_now(n).or_else(|| {
            p.fresh();
            p.style_of(n)
        })
    }

    fn set_sheet(&mut self, owner: NodeId, css: Option<String>) {
        let l = self.live_mut();
        match css {
            Some(css) => _ = l.texts.insert(owner, css),
            None => _ = l.texts.remove(&owner),
        }
        l.sheets = true;
    }
    fn sheet(&self, owner: NodeId) -> Option<Option<String>> {
        let p = &self.0;
        if let Some(t) = self.live().texts.get(&owner) {
            return Some(Some(t.clone()));
        }
        if p.doc.is_html(owner, "style") {
            return Some(Some(p.doc.text_content(owner)));
        }
        let slot = p.slots.iter().rfind(|s| s.owner.0 == owner)?;
        slot.text().map(|t| (!slot.foreign).then(|| t.to_owned()))
    }
    fn adopt(&mut self, scope: NodeId, css: String) {
        let l = self.live_mut();
        match l.adopted.iter_mut().find(|a| a.0 == scope) {
            Some(a) => a.1 = css,
            None => l.adopted.push((scope, css)),
        }
        l.sheets = true;
    }

    fn state(&self) -> State {
        self.0.state
    }
    fn focus(&self) -> Option<NodeId> {
        self.0.state.focus
    }
    fn set_focus(&mut self, n: Option<NodeId>) {
        let visible = n.is_some_and(|n| self.0.doc.is_editable(n)) || self.0.state.focus_visible;
        self.0.set_focus(n, visible);
        // Fokus w ramce tej samej witryny zabiera go stronie nad nią.
        if let Some(up) = self.0.nook().filter(|_| n.is_some()).and_then(|n| n.outside().map(|up| (up, n)))
            && up.0.try_borrow().is_ok_and(|p| p.0.origin() == self.0.origin())
        {
            up.1.focus();
        }
    }
    fn set_value(&mut self, n: NodeId, v: &str) {
        let p = &mut self.0;
        if p.doc.control(n) == Some(Control::File) {
            // Skrypt może wybór tylko cofnąć.
            return p.set_field(n, |d| d.set_files(n, vec![]));
        }
        if *p.doc.value(n) == *v {
            return;
        }
        p.set_field(n, |d| d.set_value(n, v.to_owned()));
        p.doc.choose(n, v.len(), v.len());
        if p.state.focus == Some(n) {
            p.reset_edit();
        }
        // Wartość wpisana przez skrypt nie jest zmianą użytkownika.
        if let Some(l) = p.live.as_mut().filter(|l| l.before.as_ref().is_some_and(|b| b.0 == n)) {
            l.before = Some((n, v.to_owned()));
        }
    }
    fn set_checked(&mut self, n: NodeId, on: bool) {
        if self.0.doc.is_checked(n) != on {
            self.0.set_field(n, |d| d.set_checked(n, on));
        }
    }
    fn selection(&self, n: NodeId) -> (usize, usize) {
        let e = self.0.edit.as_ref().filter(|_| self.0.state.focus == Some(n));
        e.map_or_else(|| {
            let (from, to) = self.0.doc.chosen(n);
            (from.min(to), from.max(to))
        }, |e| (e.range().start, e.range().end))
    }
    fn set_selection(&mut self, n: NodeId, from: usize, to: usize) {
        let p = &mut self.0;
        if p.state.focus == Some(n)
            && let Some(e) = &mut p.edit
        {
            e.go(from, false);
            e.go(to, true);
            p.repaint = true;
        } else {
            p.doc.choose(n, from, to);
        }
    }
    fn selected(&mut self) -> Option<Option<[(NodeId, usize); 2]>> {
        self.0.unshared()
    }
    fn blob(&mut self, url: &str, content: Option<rf_net::Response>) {
        let p = &mut self.0;
        let Some(l) = &mut p.live else { return };
        let loader = l.loader.clone();
        let of = |j: &mut Job| matches!(j, Job::Sheet { url: u, .. } | Job::Image(u, _) | Job::Font(u, _) if u.to_string() == url);
        let jobs: Vec<Job> = l.blobs.extract_if(.., of).collect();
        for j in jobs {
            loader.push(p.id, &p.sender(), &p.within(), p.refer, Job::Given(Box::new(j), content.clone()));
        }
    }
    fn selected_text(&mut self) -> Option<String> {
        let p = &mut self.0;
        p.fresh();
        if p.marked.chosen.is_some() {
            p.remark();
        }
        p.view.is_some().then(|| p.marked_text())
    }
    fn select(&mut self, range: Option<([(NodeId, usize); 2], bool)>) {
        let p = &mut self.0;
        p.marked.caret = range.filter(|r| r.0[0] == r.0[1]).map(|r| r.0[0]);
        match range {
            Some(_) => p.marked.chosen = range,
            None => {
                (p.selection, p.marked.chosen, p.marked.shared, p.marked.heard) = Default::default();
                p.remark();
            }
        }
        p.repaint = true;
    }
    fn highlight(&mut self, ranges: Vec<(u64, [(NodeId, usize); 2])>) {
        self.0.marked.named = ranges;
        // The ranges find their text after the next layout, or right away when nothing else has changed.
        self.0.marked.fresh = true;
        self.0.repaint = true;
    }
    fn notes(&mut self) -> Vec<Note> {
        std::mem::take(&mut self.live_mut().notes)
    }

    fn want_image(&mut self, n: NodeId) {
        let p = &mut self.0;
        let url = p.image_key(n);
        let empty = p.doc.attr(n, "src").is_none();
        let Some(l) = &mut p.live else { return };
        let Some(url) = url else {
            if !empty {
                l.notes.push(Note::Resource { node: n, ok: false });
            }
            return;
        };
        let key = url.to_string();
        let consent = Credentials::of(p.doc.attr(n, "crossorigin"));
        // The layout orders it when the window gets close.
        let lazy = p.lazy(n, "img") && !p.images.contains_key(&key);
        let Some(l) = &mut p.live else { return };
        // Obraz pobrany bez zgody serwera na czytanie trzeba poprosić o nią jeszcze raz.
        let again = consent.0 && p.foreign.contains(&key);
        if let Some(size) = l.pictures.get(&key).filter(|_| !again) {
            l.notes.push(Note::Resource { node: n, ok: *size != (0.0, 0.0) });
            return;
        }
        l.wanted.entry(key.clone()).or_default().push(n);
        if lazy {
            return;
        }
        if again || !p.images.contains_key(&key) {
            p.images.entry(key).or_default();
            p.waiting += 1;
            let loader = l.loader.clone();
            p.push(&loader, Job::Image(url, consent));
        }
    }
    fn on_label(&self, n: NodeId) -> bool {
        self.0.on_label(n)
    }

    fn follow(&mut self, link: NodeId) -> Option<Url> {
        let url = self.0.link(link)?;
        if let Some(act) = self.0.save(link, &url, None) {
            self.push(act);
            return None;
        }
        let target = self.0.doc.attr(link, "target").map(str::to_owned);
        let apart = self.live().apart;
        let bare = |u: &Url| Url { fragment: None, ..u.clone() };
        let here = !apart && target.as_deref().is_none_or(|t| t.is_empty() || t.eq_ignore_ascii_case("_self"));
        if here && url.fragment.is_some() && bare(&url) == bare(&self.0.url) {
            return Some(url);
        }
        self.leave(self.0.follows(link, url), target.as_deref(), apart, false);
        None
    }
    fn save(&mut self, link: NodeId, kind: String, data: Vec<u8>) {
        if let Some(act) = self.0.link(link).and_then(|u| self.0.save(link, &u, Some((kind, data)))) {
            self.push(act);
        }
    }
    fn reset(&mut self, form: NodeId) {
        self.0.reset(form);
    }

    fn fetch(&mut self, f: Fetch) {
        let p = &mut self.0;
        let allowed = p.allowed(&f.url);
        let Some(l) = &mut p.live else { return };
        l.fetches.insert(f.id);
        if !allowed {
            return l.refused.push(f.id);
        }
        let loader = l.loader.clone();
        let (id, urgent, flow) = (f.id, f.urgent, f.flow.clone());
        p.push(&loader, Job::Fetch { id, request: f.request(&p.sender(), p.within(), p.refer), urgent, flow });
    }
    fn abort(&mut self, id: u64) {
        let page = self.0.id;
        let l = self.live_mut();
        l.fetches.remove(&id);
        l.loader.abort(page, id);
    }
    fn socket(&mut self, s: Socket) {
        let p = &mut self.0;
        let Some(l) = &p.live else { return };
        l.loader.converse(p.id, Request { within: p.within(), ..Request::part(s.url.clone(), &p.sender()) }, s);
    }

    fn active(&self, ever: bool) -> bool {
        let l = self.live();
        if ever { l.acted } else { l.gesture.is_some_and(|t| t.elapsed() <= GESTURE) }
    }

    fn travel(&mut self, t: Travel) {
        let act = match t {
            Travel::Go { url, replace } => return self.leave(url.into(), Some("_self"), false, replace),
            Travel::Reload => Act::Reload(self.active(false)),
            Travel::Step(n) => Act::Step(n),
            Travel::State { url, replace, scroll } => {
                self.0.url = url.clone();
                self.0.tell_address();
                if scroll {
                    self.0.fresh();
                    match self.0.url.fragment {
                        Some(_) => self.0.to_fragment(),
                        None => _ = self.0.scroll_to((self.0.scroll.0, 0.0)),
                    }
                }
                Act::State { url, replace }
            }
            Travel::Submit { form, button } => {
                let p = &self.0;
                let Some(request) = form::request(&p.doc, form, button, (0.0, 0.0), &p.url, p.base()) else { return };
                let target = button.and_then(|b| p.doc.attr(b, "formtarget")).or_else(|| p.doc.attr(form, "target"));
                if !p.rules().forms {
                    return;
                }
                let (target, apart) = (target.map(str::to_owned), self.live().apart);
                let refer = p.follows(form, request.url.clone()).refer;
                return self.leave(Request { refer, ..request }, target.as_deref(), apart, false);
            }
            Travel::Pick(n) => {
                // Okienko też wymaga działania użytkownika, żeby strona nie wyskakiwała z nim sama.
                if self.live().gesture.is_none_or(|t| t.elapsed() > GESTURE) || !self.0.doc.has_picker(n) && self.0.doc.control(n) != Some(Control::Select) {
                    return;
                }
                Act::Pick(n)
            }
            Travel::Copy(text) => Act::Copy(text),
            Travel::Window(id, order) => {
                let to = |p: &Page, url: Url| Request { from: Some(p.sender()), refer: p.refer, ..url.into() };
                let order = match order {
                    // Like any tab, it takes an action of the user.
                    Order::Open(url) if self.0.may_open() && self.live_mut().gesture.take().is_some_and(|t| t.elapsed() <= GESTURE) => Order::Open(Request { activated: true, ..to(&self.0, url) }),
                    Order::Open(_) => return forget_tab(id),
                    Order::Go(url) => Order::Go(Request { activated: self.active(false), ..to(&self.0, url) }),
                    Order::Reload => Order::Reload,
                    Order::Focus => Order::Focus,
                    Order::Close => Order::Close,
                };
                Act::Window(id, order)
            }
            Travel::Open(url, silent) => {
                // Kartę otwiera tylko niedawne działanie użytkownika, a każde najwyżej jedną.
                if self.live_mut().gesture.take().is_none_or(|t| t.elapsed() > GESTURE) {
                    return;
                }
                let refer = if silent { Refer::Nothing } else { Refer::default() };
                return self.leave(Request { activated: true, refer, ..url.into() }, None, true, false);
            }
        };
        self.live_mut().acts.push(act);
    }

    fn cookies(&self) -> String {
        if self.0.foreign() { String::new() } else { self.live().loader.client().cookies(&self.0.sender()) }
    }
    fn set_cookie(&mut self, s: &str) {
        if !self.0.foreign() {
            self.live().loader.client().set_cookie(&self.0.sender(), s);
        }
    }
    fn tab(&self) -> u64 {
        self.0.nest().map_or(0, |n| n.tab.get().0)
    }
    fn modified(&self) -> Option<String> {
        self.live().modified.clone()
    }
    fn history_len(&self) -> u32 {
        self.0.nest().map_or(1, |n| n.tab.get().1)
    }

    fn styled(&mut self) -> bool {
        if self.live().sheets {
            self.0.prepare();
        }
        self.0.styled()
    }
    fn settled(&mut self) -> bool {
        if self.0.loaded() {
            return true;
        }
        let ready = |p: &Page| !p.awaits() && !p.behind() && p.kids_done() && !p.films_awaited();
        // Backgrounds are ordered together with the paint commands, and `load` waits for them too.
        ready(&self.0) && {
            self.0.completed();
            ready(&self.0)
        }
    }
}

impl Stage {
    /// Przejście, o które poprosił skrypt.
    fn leave(&mut self, request: Request, target: Option<&str>, tab: bool, replace: bool) {
        let request = Request { activated: request.activated || self.active(false), ..request };
        let act = self.0.leave_for(request, target, tab, replace);
        self.push(act);
    }
    fn push(&mut self, act: Act) {
        if act != Act::Done {
            self.live_mut().acts.push(act);
        }
    }
    fn live(&self) -> &Live {
        self.0.live.as_ref().expect("zadanie działa tylko na stronie ze skryptami")
    }
    fn live_mut(&mut self) -> &mut Live {
        self.0.live.as_mut().expect("zadanie działa tylko na stronie ze skryptami")
    }
}
