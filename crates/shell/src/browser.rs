//! Przeglądarka bez okna: karty, nawigacja, wejście i obraz. Okno i sterowanie z testów używają jej tak samo.

use crate::{
    system,
    touchpad::Touchpad,
    ui::{self, Look},
};
use rf_engine::{Act, Cursor, Frame, Glyphs, Key, Loader, Mods, NodeId, Page, Patch, Rect, Request};
use rf_net::Url;
use rf_text::{Fonts, Spec};
use std::time::{Duration, Instant};

/// Po takim czasie karta w tle oddaje układ i obrazy.
const SLEEP: Duration = Duration::from_secs(30);
/// Karta w tle uruchamia zegary skryptów najwyżej tak często, a uśpiona wcale.
const REST: Duration = Duration::from_secs(1);
const BLINK: Duration = Duration::from_millis(530);
const ZOOMS: [f32; 15] = [0.3, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0];

struct Entry {
    request: Request,
    scroll: f32,
    /// Numer nawigacji, która wczytała dokument. Wpisy różniące się fragmentem mają wspólny.
    doc: u64,
}

pub struct Tab {
    id: u64,
    pub page: Option<Page>,
    /// Numer nawigacji i adres, na który czekamy.
    turn: u64,
    pending: Option<Url>,
    /// Czy przejście zaczęła strona, a nie użytkownik.
    by_page: bool,
    /// Zaplanowane przejście z `<meta http-equiv="refresh">`.
    refresh: Option<(Instant, Url)>,
    history: Vec<Entry>,
    at: usize,
    zoom: f32,
    /// Strona dopiero się wczytuje i zostawia po sobie dużo wolnej pamięci.
    fresh: bool,
    /// Od kiedy karta jest w tle. Uśpiona nie ma tu wartości.
    hidden: Option<Instant>,
    /// Kiedy skrypty strony chcą znów dostać czas.
    due: Option<Instant>,
    /// Koniec ostatniego przeliczenia obrazu i to, ile trwało.
    drawn: (Instant, Duration),
    /// Od kiedy strona jest wczytana.
    loaded: Option<Instant>,
}

impl Tab {
    fn url(&self) -> String {
        match (&self.pending, &self.page) {
            // Dopóki widać starą stronę, nie może ona podpisać się adresem, do którego sama odsyła.
            (Some(_), Some(p)) if self.by_page => p.url.to_string(),
            (Some(u), _) => u.to_string(),
            (None, Some(p)) => p.url.to_string(),
            _ => String::new(),
        }
    }

    pub fn title(&self) -> String {
        match (&self.page, &self.pending) {
            (Some(p), _) if !p.title.is_empty() => p.title.clone(),
            (None, None) => "Nowa karta".into(),
            _ => self.url(),
        }
    }

    fn loading(&self) -> bool {
        self.pending.is_some() || self.page.as_ref().is_some_and(Page::loading)
    }
}

/// Co dostaje klawiaturę.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Focus {
    Page,
    Field,
    Find,
}

/// Mała strona interfejsu narysowana nad stroną z sieci.
struct Overlay {
    html: String,
    page: Page,
    rect: Rect,
}

impl Overlay {
    /// Podmienia treść i zostawia pisanie oraz mysz, o ile coś się zmieniło.
    fn show(slot: &mut Option<Overlay>, html: String, rect: Rect) {
        match slot {
            Some(o) if o.html == html => o.rect = rect,
            _ => {
                let mut page = ui::page(&html);
                if let Some(o) = slot {
                    page.adopt(&mut o.page);
                }
                *slot = Some(Overlay { html, page, rect });
            }
        }
    }
}

struct Popup {
    select: NodeId,
    options: Vec<rf_engine::Item>,
    /// Pozycja wskazana klawiaturą.
    at: usize,
}

/// A request to whoever holds the window and the clipboard.
#[derive(PartialEq, Debug)]
pub enum Want {
    Copy(String),
    Paste,
    /// Let the mouse carry the window.
    MoveWindow,
    /// Fill the screen, or go back to the previous size.
    Maximize,
    /// Show the system's window menu.
    WindowMenu,
}

pub struct Browser {
    pub loader: Loader,
    fonts: Fonts,
    glyphs: Glyphs,
    pub tabs: Vec<Tab>,
    pub at: usize,
    turn: u64,
    closed: Vec<Url>,
    pub focus: Focus,
    /// Rozmiar okna w pikselach CSS i liczba pikseli ekranu na jeden z nich.
    size: (f32, f32),
    scale: f32,
    bar: Option<Overlay>,
    find: Option<Overlay>,
    found: (usize, usize),
    query: String,
    status: Option<Overlay>,
    list: Option<Overlay>,
    popup: Option<Popup>,
    note: Option<&'static str>,
    /// Czy nowa karta z odnośnika ma zostać w tle.
    aside: bool,
    frames: [Frame; 2],
    /// Co zmieniła poprzednia klatka. `None` oznacza cały obraz.
    before: Option<Vec<Patch>>,
    /// Czy na poprzedniej klatce leżały okienka, np. wyszukiwarka.
    above: bool,
    /// Czy obraz strony i paska jest nieaktualny.
    stale: [bool; 2],
    pub mouse: (f32, f32),
    pub mods: Mods,
    /// Ostatnie wciśnięcie: kiedy, gdzie i które z kolei.
    pub last: Option<(Instant, (f32, f32), u8)>,
    /// Kto dostał wciśnięcie przycisku myszy, ten dostanie też puszczenie.
    grabbed: Option<Layer>,
    /// Where the bar was pressed. Moving from there carries the whole window.
    carried: Option<(f32, f32)>,
    touchpad: Touchpad,
    /// Whether the last touchpad movement moved the page, so that it may roll on.
    slid: bool,
    typed: Instant,
    frame: Instant,
    pub wants: Vec<Want>,
    pub quit: bool,
    /// Okna nie widać, bo jest zminimalizowane albo w całości zasłonięte.
    pub covered: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Layer {
    Bar,
    Find,
    List,
    Page,
}

/// Whether nothing on the bar claims the point, so it belongs to the window.
fn empty(id: Option<&str>) -> bool {
    matches!(id, None | Some("tabs" | "bar"))
}

impl Browser {
    pub fn new(loader: Loader) -> Browser {
        let mut b = Browser {
            loader,
            fonts: Fonts::system(),
            glyphs: Glyphs::default(),
            tabs: vec![],
            at: 0,
            turn: 0,
            closed: vec![],
            focus: Focus::Page,
            size: (1280.0, 800.0),
            scale: 1.0,
            bar: None,
            find: None,
            found: (0, 0),
            query: String::new(),
            status: None,
            list: None,
            popup: None,
            note: None,
            aside: false,
            frames: Default::default(),
            before: None,
            above: false,
            stale: [true; 2],
            mouse: (-1.0, -1.0),
            mods: Mods::default(),
            last: None,
            grabbed: None,
            carried: None,
            touchpad: Touchpad::default(),
            slid: false,
            typed: Instant::now(),
            frame: Instant::now(),
            wants: vec![],
            quit: false,
            covered: false,
        };
        b.new_tab(None, true);
        b
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.at]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.at]
    }

    pub fn page(&self) -> Option<&Page> {
        self.tab().page.as_ref()
    }

    pub fn page_mut(&mut self) -> Option<&mut Page> {
        self.stale[0] = true;
        let at = self.at;
        self.tabs[at].page.as_mut()
    }

    /// Wysokość interfejsu nad stroną.
    pub fn top(&self) -> f32 {
        ui::BAR + if self.tabs.len() > 1 { ui::TABS } else { 0.0 }
    }

    pub fn resize(&mut self, size: (f32, f32), scale: f32) {
        (self.size, self.scale) = (size, scale);
        self.stale = [true; 2];
        self.close_list();
    }

    // --- Karty ---

    fn new_tab(&mut self, request: Option<Request>, show: bool) {
        self.turn += 1;
        let tab = Tab { id: self.turn, page: None, turn: self.turn, pending: None, by_page: false, refresh: None, history: vec![], at: 0, zoom: 1.0, fresh: false, hidden: Some(Instant::now()), due: None, drawn: (Instant::now(), Duration::ZERO), loaded: None };
        // Karta z odnośnika staje zaraz za tą, z której powstała.
        let at = if request.is_some() && !self.tabs.is_empty() { self.at + 1 } else { self.tabs.len() };
        self.tabs.insert(at, tab);
        if let Some(r) = request {
            self.open_in(at, r, true);
        }
        if show || self.tabs.len() == 1 {
            self.switch(at);
        }
        self.stale = [true; 2];
    }

    pub fn switch(&mut self, to: usize) {
        self.leave();
        if let Some(t) = self.tabs.get_mut(self.at).filter(|_| self.at != to) {
            t.hidden = Some(Instant::now());
        }
        self.at = to;
        let tab = &mut self.tabs[to];
        (tab.hidden, tab.due) = (None, None);
        self.set_focus(if self.tab().page.is_none() && self.tab().pending.is_none() { Focus::Field } else { Focus::Page });
    }

    /// Zamyka wszystko, co należało do widoku opuszczanej strony.
    fn leave(&mut self) {
        self.close_list();
        self.close_find();
        self.note = None;
        self.stale = [true; 2];
    }

    fn close(&mut self, i: usize) {
        let tab = self.tabs.remove(i);
        self.loader.cancel(tab.turn);
        tab.page.iter().for_each(|p| self.loader.cancel(p.id()));
        rf_engine::forget_tab(tab.id);
        self.closed.extend(tab.page.map(|p| p.url));
        if self.tabs.is_empty() {
            self.quit = true;
            return self.new_tab(None, true);
        }
        let to = if i < self.at || self.at == self.tabs.len() { self.at - 1 } else { self.at };
        let same = i != self.at;
        self.at = to;
        if same { self.stale = [true; 2] } else { self.switch(to) }
        system::trim_memory();
    }

    /// Usypia karty, które długo są w tle.
    fn sleep(&mut self, now: Instant) {
        let mut freed = false;
        for t in &mut self.tabs {
            if t.hidden.is_some_and(|h| now >= h + SLEEP) && !t.loading() {
                (t.hidden, freed) = (None, true);
                t.page.iter_mut().for_each(Page::sleep);
            }
        }
        if freed {
            system::trim_memory();
        }
    }

    // --- Nawigacja ---

    pub fn open(&mut self, request: Request) {
        self.open_in(self.at, request, false);
        self.set_focus(Focus::Page);
    }

    fn open_in(&mut self, i: usize, request: Request, by_page: bool) {
        self.record(i, Entry { request, scroll: 0.0, doc: 0 });
        self.load(i);
        self.tabs[i].by_page = by_page;
    }

    /// Dopisuje wpis historii za bieżącym. Dalsze przepadają.
    fn record(&mut self, i: usize, e: Entry) {
        self.remember(i);
        let t = &mut self.tabs[i];
        t.history.truncate(t.at + 1);
        t.history.push(e);
        t.at = t.history.len() - 1;
    }

    fn remember(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        // Zanim nowa strona się pojawi, na ekranie jest jeszcze poprzednia i to nie jej miejsce zapamiętujemy.
        if let (Some(e), Some(p), None) = (t.history.get_mut(t.at), &t.page, &t.pending) {
            e.scroll = p.scroll_y();
        }
    }

    fn load(&mut self, i: usize) {
        self.turn += 1;
        let t = &mut self.tabs[i];
        self.loader.cancel(t.turn);
        // Dotychczasowa strona jest widoczna aż do nadejścia nowej.
        t.page.iter_mut().for_each(Page::detach);
        (t.turn, t.refresh, t.by_page, t.fresh) = (self.turn, None, false, true);
        let e = &mut t.history[t.at];
        e.doc = self.turn;
        t.pending = Some(e.request.url.clone());
        self.loader.open(self.turn, e.request.clone());
        // Danych formularza nie wysyłamy drugi raz przy odświeżeniu ani powrocie.
        if e.request.method != "GET" {
            e.request = e.request.url.clone().into();
        }
        e.request.reload = false;
        if i == self.at {
            self.leave();
        }
        self.stale[1] = true;
    }

    pub fn go(&mut self, step: isize) {
        self.go_in(self.at, step);
        self.set_focus(Focus::Page);
    }

    fn go_in(&mut self, i: usize, step: isize) {
        let Some(to) = self.tabs[i].at.checked_add_signed(step).filter(|&t| t < self.tabs[i].history.len()) else { return };
        self.remember(i);
        let t = &mut self.tabs[i];
        t.at = to;
        let e = &t.history[to];
        if let Some(p) = t.page.as_mut().filter(|_| e.doc == t.turn && t.pending.is_none()) {
            // Ten sam dokument, inny fragment albo wpis dodany przez skrypt.
            if !p.step(step as i32) {
                p.url = e.request.url.clone();
            }
            p.scroll_to((0.0, e.scroll));
            self.stale = [true; 2];
        } else {
            self.load(i);
        }
    }

    pub fn reload(&mut self) {
        self.reload_in(self.at);
    }

    fn reload_in(&mut self, i: usize) {
        if !self.tabs[i].history.is_empty() {
            self.remember(i);
            let t = &mut self.tabs[i];
            t.history[t.at].request.reload = true;
            self.load(i);
        }
    }

    fn stop(&mut self) {
        let t = &mut self.tabs[self.at];
        self.loader.cancel(t.turn);
        if t.pending.take().is_some() {
            // Karta wraca do strony, którą widać, więc odpowiedź na porzuconą nawigację ma już nieaktualny numer.
            self.turn += 1;
            t.turn = t.page.as_ref().map_or(self.turn, Page::id);
        }
        if let Some(p) = &mut t.page {
            p.stop();
        }
        self.stale[1] = true;
    }

    /// Przyjmuje wyniki pracy w tle.
    pub fn receive(&mut self) {
        while let Ok(e) = self.loader.events.try_recv() {
            // Strona dostaje też wyniki dla swoich ramek.
            let Some(i) = self.tabs.iter().position(|t| t.turn == e.page || t.pending.is_none() && t.page.as_ref().is_some_and(|p| p.holds(e.page))) else { continue };
            let t = &mut self.tabs[i];
            if let Some(url) = t.pending.take() {
                let mut page = Page::from_event(e, &url, &self.loader);
                match page.as_mut().and_then(|p| p.refresh.take()) {
                    // Strona pośrednia nie pojawia się na ekranie ani w historii.
                    Some((0.0, to)) => {
                        t.history[t.at] = Entry { request: Request { from: page.map(|p| p.url), ..to.into() }, scroll: 0.0, doc: 0 };
                        let by_page = t.by_page;
                        self.load(i);
                        self.tabs[i].by_page = by_page;
                        continue;
                    }
                    later => t.refresh = later.map(|(s, to)| (Instant::now() + Duration::from_secs_f32(s.min(86400.0)), to)),
                }
                if let Some(p) = &mut page {
                    let past = t.history.len();
                    let e = &mut t.history[t.at];
                    e.request.url = p.url.clone();
                    p.join_tab(t.id, past, e.request.from.as_ref());
                    p.scroll_to((0.0, e.scroll));
                }
                (t.due, t.loaded) = (None, None);
                if let Some(old) = std::mem::replace(&mut t.page, page) {
                    self.loader.cancel(old.id());
                    system::trim_memory();
                }
            } else if let Some(p) = &mut t.page {
                // Obraz rozkodowany na zapas nie wymaga nowej klatki.
                let changed = p.accept(e, &self.loader);
                (self.stale[0], self.stale[1]) = (self.stale[0] || changed && i == self.at, true);
                t.due = Some(Instant::now());
                continue;
            }
            self.stale[1] = true;
            self.stale[0] |= i == self.at;
        }
    }

    /// Rozmiar okna strony w jej pikselach.
    fn view(&self, i: usize) -> (f32, f32) {
        let zoom = self.tabs[i].zoom;
        (self.size.0 / zoom, ((self.size.1 - self.top()) / zoom).max(1.0))
    }

    /// Daje czas skryptom kart i wykonuje to, o co poprosiły.
    fn run_scripts(&mut self, now: Instant) {
        for i in 0..self.tabs.len() {
            let view = self.view(i);
            let Some(t) = self.tabs.get_mut(i) else { return };
            let front = i == self.at;
            if !front && (t.hidden.is_none() || !t.loading() && t.due.is_none_or(|d| d > now)) {
                continue;
            }
            let Some(p) = &mut t.page else { continue };
            let title = p.title.clone();
            let loading = p.loading();
            let wait = p.work(view, &self.fonts);
            let wait = wait.map(|w| if front || p.scripts_loading() { w } else { w.max(REST) });
            t.due = wait.map(|w| now + w);
            if p.loading() {
                t.loaded = None;
            } else {
                t.loaded.get_or_insert(now);
            }
            if front && p.outdated() {
                // Strona w trakcie wczytywania zmienia się bez przerwy. Rysowanie nie może zabrać czasu skryptom.
                let next = t.drawn.0 + t.drawn.1 * 4;
                if !p.scripts_loading() || now >= next {
                    self.stale[0] = true;
                } else {
                    t.due = Some(t.due.map_or(next, |d| d.min(next)));
                }
            }
            self.stale[1] |= p.title != title || p.loading() != loading;
            if let Some((s, to)) = p.refresh.take() {
                t.refresh = Some((now + Duration::from_secs_f32(s.min(86400.0)), to));
            }
            let quiet = self.aside;
            for act in p.acts() {
                self.act(i, Some(act), quiet);
            }
        }
        self.aside = false;
    }

    /// Wykonuje to, o co poprosiła strona w karcie `i`.
    fn act(&mut self, i: usize, act: Option<Act>, background: bool) {
        if i == self.at {
            self.note = None;
        }
        match act {
            Some(Act::Go { mut request, tab, replace }) => {
                let Some(page) = self.tabs.get(i).and_then(|t| t.page.as_ref()) else { return };
                // Przejście mogła zacząć ramka, a wtedy liczy się jej adres.
                let from = request.from.get_or_insert_with(|| page.url.clone()).clone();
                let to = &request.url;
                // Strona z sieci nie może otwierać plików z dysku ani adresów, które udają inne strony.
                if !(to.is_http() || to.scheme == "file" && from.scheme == "file") {
                    return;
                }
                let from = &page.url;
                let bare = |u: &Url| Url { fragment: None, ..u.clone() };
                if tab {
                    self.new_tab(Some(request), !background);
                } else if request.method == "GET" && to.fragment.is_some() && bare(from) == bare(to) {
                    self.jump(i, request);
                } else {
                    if replace {
                        let t = &mut self.tabs[i];
                        t.history[t.at] = Entry { request, scroll: 0.0, doc: 0 };
                        self.load(i);
                        self.tabs[i].by_page = true;
                    } else {
                        self.open_in(i, request, true);
                    }
                    if i == self.at {
                        self.set_focus(Focus::Page);
                    }
                }
            }
            Some(Act::Reload) => {
                self.reload_in(i);
                self.tabs[i].by_page = true;
            }
            Some(Act::Step(n)) => self.go_in(i, n as isize),
            Some(Act::State { url, replace }) => {
                let t = &mut self.tabs[i];
                // Stara strona nie zmienia już historii, gdy czekamy na następną.
                if t.pending.is_none() {
                    if replace {
                        t.history[t.at].request = url.into();
                    } else {
                        let e = Entry { request: url.into(), scroll: 0.0, doc: t.turn };
                        self.record(i, e);
                    }
                    self.stale[1] = true;
                }
            }
            Some(Act::List(n)) => self.open_list(n),
            Some(Act::Note(s)) => self.note = Some(s),
            Some(Act::Done) | None => {}
        }
    }

    /// Przejście do fragmentu tej samej strony.
    fn jump(&mut self, i: usize, request: Request) {
        self.remember(i);
        let t = &mut self.tabs[i];
        let Some(p) = &mut t.page else { return };
        if let Some(y) = request.url.fragment.as_deref().and_then(|f| p.anchor(f)) {
            p.scroll_to((0.0, y));
        }
        p.url = request.url.clone();
        p.jumped();
        let e = Entry { request, scroll: p.scroll_y(), doc: t.turn };
        t.history.truncate(t.at + 1);
        t.history.push(e);
        t.at += 1;
        self.stale = [true; 2];
    }

    // --- Fokus i pasek ---

    fn set_focus(&mut self, f: Focus) {
        self.focus = f;
        self.stale = [true; 2];
        self.typed = Instant::now();
        if f != Focus::Field
            && let Some(b) = &mut self.bar
        {
            // Zapomniany tekst nie może wrócić przy następnym wejściu do paska.
            b.page.blur();
        }
    }

    fn enter_field(&mut self) {
        self.close_list();
        self.set_focus(Focus::Field);
        self.refresh_bar();
        if let Some(b) = &mut self.bar {
            b.page.focus_on("field");
        }
    }

    fn refresh_bar(&mut self) {
        let t = self.tab();
        let titles: Vec<(u64, String)> = self.tabs.iter().map(|t| (t.id, t.title())).collect();
        let url = t.url();
        let look = Look {
            url: &url,
            typing: self.focus == Focus::Field,
            back: t.at > 0,
            forward: t.at + 1 < t.history.len(),
            loading: t.loading(),
            zoom: t.zoom,
            tabs: titles.iter().map(|(id, s)| (*id, s.as_str())).collect(),
            at: self.at,
        };
        let html = ui::bar(&look);
        let rect = Rect::new(0.0, 0.0, self.size.0, self.top());
        Overlay::show(&mut self.bar, html, rect);
        let typing = self.focus == Focus::Field;
        if let Some(b) = self.bar.as_mut().filter(|b| typing && b.page.focus().is_none()) {
            b.page.focus_on("field");
        }
    }

    fn command(&mut self, id: &str, middle: bool) {
        let tab = |s: &str, b: &Browser| s.parse::<u64>().ok().and_then(|id| b.tabs.iter().position(|t| t.id == id));
        match id {
            "back" => self.go(-1),
            "forward" => self.go(1),
            "reload" if self.tab().loading() => self.stop(),
            "reload" => self.reload(),
            "new" => self.new_tab(None, true),
            "zoom" => self.zoom(0),
            "quit" => self.quit = true,
            "field" if self.focus != Focus::Field => {
                // The first click selects the whole address, the next one places the caret.
                self.last = None;
                self.enter_field();
            }
            "prev" => self.find_step(-1),
            "next" => self.find_step(1),
            "close" => self.close_find(),
            _ => {
                if let Some(i) = id.strip_prefix('x').and_then(|s| tab(s, self)) {
                    self.close(i);
                } else if let Some(i) = id.strip_prefix('t').and_then(|s| tab(s, self)) {
                    if middle { self.close(i) } else if i != self.at { self.switch(i) }
                }
            }
        }
    }

    // --- Powiększenie i szukanie ---

    fn zoom(&mut self, step: i32) {
        self.close_list();
        let z = self.tab().zoom;
        let to = match step {
            0 => Some(1.0),
            1 => ZOOMS.into_iter().find(|&v| v > z + 0.001),
            _ => ZOOMS.into_iter().rev().find(|&v| v < z - 0.001),
        };
        if let Some(to) = to {
            let t = self.tab_mut();
            t.zoom = to;
            self.stale = [true; 2];
        }
    }

    fn open_find(&mut self) {
        if self.page().is_none() {
            return;
        }
        self.close_list();
        self.set_focus(Focus::Find);
        self.search();
        if let Some(f) = &mut self.find {
            f.page.focus_on("query");
        }
    }

    fn search(&mut self) {
        let query = self.query.clone();
        self.found = self.page_mut().map_or((0, 0), |p| p.find(&query));
        self.refresh_find();
    }

    fn find_step(&mut self, step: isize) {
        self.found = self.page_mut().map_or((0, 0), |p| p.find_step(step));
        self.refresh_find();
    }

    fn refresh_find(&mut self) {
        let w = 380.0_f32.min(self.size.0);
        let rect = Rect::new((self.size.0 - w - 24.0).max(0.0), self.top(), w, 46.0);
        Overlay::show(&mut self.find, ui::find(&self.query, self.found), rect);
        self.stale[0] = true;
    }

    fn close_find(&mut self) {
        if self.find.take().is_some() {
            self.page_mut().map(|p| p.find(""));
            if self.focus == Focus::Find {
                self.set_focus(Focus::Page);
            }
        }
    }

    // --- Lista rozwijana ---

    fn open_list(&mut self, select: NodeId) {
        let (top, zoom, size) = (self.top(), self.tab().zoom, self.size);
        let Some(p) = self.page() else { return };
        let (options, Some(r)) = p.popup(select) else { return };
        if options.is_empty() {
            return;
        }
        let r = Rect { x0: r.x0 * zoom, x1: r.x1 * zoom, y0: r.y0 * zoom + top, y1: r.y1 * zoom + top };
        let spec = Spec { families: &["system-ui".into()], size: 14.0, weight: 600, italic: false, ..Spec::default() };
        let wide = options.iter().map(|o| self.fonts.width(&o.label, &spec)).fold(0.0, f32::max) + 34.0;
        let w = wide.max(r.w()).min(size.0);
        let full = options.len() as f32 * ui::ROW + 2.0;
        let (below, above) = (size.1 - r.y1 - 4.0, r.y0 - top - 4.0);
        // Lista zostaje nad stroną: nie zasłania paska przeglądarki.
        let up = below < full && above > below;
        let h = full.min(if up { above } else { below }).min(420.0).max(ui::ROW + 2.0);
        let y = if up { r.y0 - h } else { r.y1.min(size.1 - h) }.max(top);
        let at = options.iter().position(|o| o.chosen).unwrap_or(0);
        Overlay::show(&mut self.list, ui::list(&options), Rect::new(r.x0.clamp(0.0, size.0 - w), y, w, h));
        self.popup = Some(Popup { select, options, at });
        self.point_at(at);
    }

    fn close_list(&mut self) {
        if self.popup.take().is_some() {
            self.list = None;
            self.stale[0] = true;
        }
    }

    fn point_at(&mut self, to: usize) {
        let (Some(p), Some(o)) = (&mut self.popup, &mut self.list) else { return };
        o.page.set_class(&format!("o{}", p.at), "o", false);
        o.page.set_class(&format!("o{to}"), "o on", true);
        p.at = to;
        self.stale[0] = true;
    }

    fn pick(&mut self, i: usize) {
        let Some(p) = self.popup.as_ref().filter(|p| p.options.get(i).is_some_and(|o| !o.disabled)) else { return };
        let (select, option) = (p.select, p.options[i].node);
        self.close_list();
        if let Some(page) = self.page_mut() {
            page.pick(select, option);
        }
    }

    fn list_key(&mut self, key: &Key) {
        let Some(p) = &self.popup else { return };
        let free = |i: &usize| !p.options[*i].disabled;
        let (at, n) = (p.at, p.options.len());
        let to = match key {
            Key::Escape => return self.close_list(),
            Key::Enter | Key::Tab => return self.pick(at),
            Key::Text(t) if t == " " => return self.pick(at),
            Key::Down => (at + 1..n).find(free),
            Key::Up => (0..at).rev().find(free),
            Key::Home => (0..n).find(free),
            Key::End => (0..n).rev().find(free),
            Key::PageDown => (at + 1..n).filter(free).take(10).last(),
            Key::PageUp => (0..at).rev().filter(free).take(10).last(),
            Key::Text(t) => {
                let t = t.to_lowercase();
                (at + 1..n).chain(0..at).filter(free).find(|&i| p.options[i].label.to_lowercase().starts_with(&t))
            }
            _ => None,
        };
        if let Some(to) = to {
            self.point_at(to);
        }
    }

    // --- Mysz ---

    fn layer(&self) -> Layer {
        let over = |o: &Option<Overlay>| o.as_ref().is_some_and(|o| o.rect.holds(self.mouse));
        if over(&self.list) {
            Layer::List
        } else if self.mouse.1 < self.top() {
            Layer::Bar
        } else if over(&self.find) {
            Layer::Find
        } else {
            Layer::Page
        }
    }

    /// Strona warstwy i położenie myszy w jej współrzędnych.
    fn target(&mut self, l: Layer) -> Option<(&mut Page, (f32, f32))> {
        let (x, y) = self.mouse;
        let (top, zoom) = (self.top(), self.tab().zoom);
        let o = match l {
            Layer::Page => return self.tabs[self.at].page.as_mut().map(|p| (p, (x / zoom, (y - top) / zoom))),
            Layer::Bar => &mut self.bar,
            Layer::Find => &mut self.find,
            Layer::List => &mut self.list,
        };
        o.as_mut().map(|o| (&mut o.page, (x - o.rect.x0, y - o.rect.y0)))
    }

    fn mark(&mut self, l: Layer) {
        self.stale[usize::from(l == Layer::Bar)] = true;
    }

    pub fn moved(&mut self, to: (f32, f32)) {
        if self.carried.is_some_and(|(x, y)| (x - to.0).hypot(y - to.1) > 5.0) {
            self.carried = None;
            // From now on the system has the mouse, so this press must not end as a click.
            self.mouse = (-1.0, -1.0);
            self.release(false);
            self.last = None;
            self.wants.push(Want::MoveWindow);
            return self.moved((-1.0, -1.0));
        }
        self.mouse = to;
        let now = self.grabbed.unwrap_or_else(|| self.layer());
        for l in [Layer::Bar, Layer::Find, Layer::List, Layer::Page] {
            if let Some((p, at)) = self.target(l)
                && p.moved((l == now).then_some(at))
            {
                self.mark(l);
            }
        }
        self.refresh_status();
    }

    /// Adres odnośnika pod myszą albo komunikat przy polu.
    fn refresh_status(&mut self) {
        let (size, top, zoom) = (self.size, self.top(), self.tab().zoom);
        let page = self.tabs[self.at].page.as_ref();
        let link = || page.and_then(Page::hovered_link).map(|u| u.to_string());
        let old = self.status.as_ref().map(|o| (o.html.clone(), o.rect));
        let text = self.note.map(str::to_owned).or_else(link);
        if let Some(text) = text {
            let spec = Spec { families: &["system-ui".into()], size: 12.0, weight: 400, italic: false, ..Spec::default() };
            let w = (self.fonts.width(&text, &spec) + 22.0).min(size.0 * 0.6).ceil();
            let field = page.filter(|_| self.note.is_some()).and_then(Page::focus_rect);
            let (x, y) = match field {
                Some(r) => ((r.x0 * zoom).min(size.0 - w).max(0.0), (r.y1 * zoom + top + 4.0).clamp(top, size.1 - 26.0)),
                // Napis ustępuje myszy na drugą stronę okna.
                None => (if self.mouse.0 < w + 20.0 && self.mouse.1 > size.1 - 50.0 { size.0 - w } else { 0.0 }, size.1 - 26.0),
            };
            Overlay::show(&mut self.status, ui::bubble(&text), Rect::new(x, y, w, 26.0));
        } else {
            self.status = None;
        }
        if self.status.as_ref().map(|o| (&o.html, o.rect)) != old.as_ref().map(|o| (&o.0, o.1)) {
            self.stale[0] = true;
        }
    }

    /// Wciśnięcie lewego lub środkowego przycisku.
    pub fn press(&mut self, middle: bool) {
        let now = Instant::now();
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 5.0 && (a.1 - b.1).abs() < 5.0;
        let clicks = match self.last {
            Some((t, at, n)) if !middle && now - t < Duration::from_millis(400) && near(at, self.mouse) => n % 3 + 1,
            _ => 1,
        };
        self.last = Some((now, self.mouse, clicks));
        let l = self.layer();
        if l != Layer::List && self.popup.is_some() {
            // Kliknięcie obok listy tylko ją zamyka.
            return self.close_list();
        }
        self.grabbed = Some(l);
        let was_typing = self.focus == Focus::Field;
        match l {
            Layer::Page => self.set_focus(Focus::Page),
            Layer::Find => self.set_focus(Focus::Find),
            _ => {}
        }
        let mods = self.mods;
        let Some((p, at)) = self.target(l) else { return };
        if middle {
            p.press_middle(at);
            return self.mark(l);
        }
        if l == Layer::Bar {
            let id = p.node_at(at).and_then(|n| p.id_of(n));
            let (on_field, empty) = (id == Some("field"), empty(id));
            // While an address is being typed, dragging over it selects text.
            self.carried = (!(on_field && was_typing)).then_some(self.mouse);
            if empty && clicks == 2 {
                self.wants.push(Want::Maximize);
            }
            if was_typing && !on_field {
                self.set_focus(Focus::Page);
                self.refresh_bar();
            }
        }
        let Some((p, at)) = self.target(l) else { return };
        let act = p.press(at, clicks, mods);
        self.touchpad.stop();
        self.mark(l);
        if l == Layer::Page {
            self.act(self.at, act, false);
        }
        self.typed = now;
    }

    /// The right button opens the window menu on an empty part of the bar.
    pub fn press_right(&mut self) {
        if self.layer() == Layer::Bar
            && let Some((p, at)) = self.target(Layer::Bar)
            && empty(p.node_at(at).and_then(|n| p.id_of(n)))
        {
            self.wants.push(Want::WindowMenu);
        }
    }

    pub fn release(&mut self, middle: bool) {
        self.carried = None;
        let Some(l) = self.grabbed.take() else { return };
        let mods = self.mods;
        let Some((p, at)) = self.target(l) else { return };
        let (node, act) = p.release(at, mods, middle);
        let id = node.and_then(|n| p.id_of(n)).map(str::to_owned);
        self.mark(l);
        match (l, id) {
            (Layer::Page, _) => {
                self.aside = middle || mods.ctrl;
                self.act(self.at, act, middle || mods.ctrl);
            }
            (Layer::List, Some(id)) => {
                if let Some(i) = id.strip_prefix('o').and_then(|i| i.parse().ok()) {
                    self.pick(i);
                }
            }
            (Layer::Bar | Layer::Find, Some(id)) => self.command(&id, middle),
            _ => {}
        }
        self.refresh_status();
    }

    /// Kółko albo gładzik. `smooth` oznacza ruch, który sam jest już płynny.
    pub fn wheel(&mut self, dx: f32, dy: f32, smooth: bool) {
        if self.mods.ctrl {
            return if dy != 0.0 { self.zoom(if dy < 0.0 { 1 } else { -1 }) };
        }
        let l = self.layer();
        if l == Layer::Page {
            self.close_list();
        }
        let (dx, dy) = if self.mods.shift && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
        let idle = !self.gliding();
        let Some((p, at)) = self.target(l) else { return };
        if smooth {
            self.slid = p.scroll_now(at, dx, dy);
        } else {
            p.wheel(at, dx, dy);
        }
        if idle {
            self.frame = Instant::now();
        }
        self.mark(l);
        self.refresh_status();
    }

    /// Fingers moved on the touchpad.
    pub fn slide(&mut self, d: (f32, f32), now: Instant) {
        let d = if self.mods.ctrl { d } else { self.touchpad.slide(d, now) };
        self.wheel(d.0, d.1, true);
    }

    /// Fingers left the touchpad: the page rolls on if they were moving.
    pub fn lift(&mut self, now: Instant) {
        let roll = self.touchpad.lift(now);
        let (l, shift) = (self.layer(), self.mods.shift);
        if let Some(v) = roll.filter(|_| std::mem::take(&mut self.slid) && !self.mods.ctrl)
            && let Some((p, at)) = self.target(l)
            && p.fling(at, if v.0 == 0.0 && shift { (v.1, 0.0) } else { v })
        {
            self.frame = now;
        }
    }

    pub fn cursor(&mut self) -> Cursor {
        let l = self.grabbed.unwrap_or_else(|| self.layer());
        self.target(l).map_or(Cursor::Default, |(p, _)| p.cursor())
    }

    pub fn left_window(&mut self) {
        if self.grabbed.is_none() {
            self.moved((-1.0, -1.0));
        }
    }

    // --- Klawiatura ---

    pub fn key(&mut self, key: Key) {
        self.typed = Instant::now();
        self.note = None;
        if self.popup.is_some() {
            return self.list_key(&key);
        }
        if !self.shortcut(&key) {
            match self.focus {
                Focus::Field => self.field_key(&key),
                Focus::Find => self.find_key(&key),
                Focus::Page => self.page_key(&key),
            }
        }
        self.refresh_status();
    }

    /// Puszczenie klawisza. Interesuje tylko skrypty strony.
    pub fn key_up(&mut self, key: &Key) {
        let mods = self.mods;
        if self.focus == Focus::Page
            && let Some(p) = &mut self.tabs[self.at].page
        {
            p.key_up(key, mods);
        }
    }

    /// Skróty przeglądarki. Mają pierwszeństwo, więc strona nie może ich przejąć.
    fn shortcut(&mut self, key: &Key) -> bool {
        let Mods { ctrl, shift, alt } = self.mods;
        let n = self.tabs.len();
        match key {
            Key::Text(t) if ctrl && !alt => match (t.as_str(), shift) {
                ("t", false) => self.new_tab(None, true),
                ("t", true) => {
                    if let Some(u) = self.closed.pop() {
                        self.new_tab(Some(u.into()), true);
                    }
                }
                ("w", _) => self.close(self.at),
                ("l", _) => self.enter_field(),
                ("r", _) => self.reload(),
                ("f", _) => self.open_find(),
                ("g", _) if self.find.is_some() => self.find_step(if shift { -1 } else { 1 }),
                ("+" | "=", _) => self.zoom(1),
                ("-", _) => self.zoom(-1),
                ("0", _) => self.zoom(0),
                ("c" | "x", _) => {
                    let Some(p) = self.focused_page() else { return true };
                    let text = p.selected_text();
                    if !text.is_empty() {
                        if t == "x" {
                            p.cut();
                        }
                        self.wants.push(Want::Copy(text));
                        self.typed_in();
                    }
                }
                ("v", _) => self.wants.push(Want::Paste),
                (d, _) if d.len() == 1 && matches!(d.as_bytes()[0], b'1'..=b'9') => {
                    let i = usize::from(d.as_bytes()[0] - b'1');
                    let to = if i == 8 { n - 1 } else { i };
                    if to < n && to != self.at {
                        self.switch(to);
                    }
                }
                _ => return false,
            },
            Key::Text(t) if alt && t == "d" => self.enter_field(),
            Key::Tab if ctrl && n > 1 => self.switch((self.at + if shift { n - 1 } else { 1 }) % n),
            Key::PageDown if ctrl && n > 1 => self.switch((self.at + 1) % n),
            Key::PageUp if ctrl && n > 1 => self.switch((self.at + n - 1) % n),
            Key::Left if alt => self.go(-1),
            Key::Right if alt => self.go(1),
            _ => return false,
        }
        true
    }

    /// Strona, w której się pisze: pasek, szukanie albo strona z sieci.
    fn focused_page(&mut self) -> Option<&mut Page> {
        match self.focus {
            Focus::Field => self.bar.as_mut().map(|o| &mut o.page),
            Focus::Find => self.find.as_mut().map(|o| &mut o.page),
            Focus::Page => self.page_mut(),
        }
    }

    /// Po każdej zmianie tekstu w polu z fokusem.
    fn typed_in(&mut self) {
        self.stale[usize::from(self.focus == Focus::Field)] = true;
        if self.focus == Focus::Find
            && let Some(f) = &self.find
        {
            let query = f.page.text_in("query");
            if query != self.query {
                self.query = query;
                self.search();
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        self.typed = Instant::now();
        if let Some(p) = self.focused_page() {
            p.paste(text);
        }
        self.typed_in();
    }

    fn field_key(&mut self, key: &Key) {
        let mods = self.mods;
        match key {
            Key::Enter => {
                let text = self.bar.as_ref().map(|b| b.page.text_in("field")).unwrap_or_default();
                if let Some(u) = ui::address(&text) {
                    if mods.alt { self.new_tab(Some(u.into()), true) } else { self.open(u.into()) }
                }
            }
            Key::Escape => self.set_focus(Focus::Page),
            Key::Tab => {
                self.set_focus(Focus::Page);
                self.page_key(key);
            }
            _ => {
                if let Some(b) = &mut self.bar {
                    b.page.key(key, mods);
                }
                self.typed_in();
            }
        }
    }

    fn find_key(&mut self, key: &Key) {
        let mods = self.mods;
        match key {
            Key::Escape => self.close_find(),
            Key::Enter => self.find_step(if mods.shift { -1 } else { 1 }),
            Key::Tab => {}
            _ => {
                if let Some(f) = &mut self.find {
                    f.page.key(key, mods);
                }
                self.typed_in();
            }
        }
    }

    fn page_key(&mut self, key: &Key) {
        let mods = self.mods;
        let idle = !self.gliding();
        let act = self.page_mut().and_then(|p| p.key(key, mods));
        if idle {
            self.frame = Instant::now();
        }
        match (&act, key) {
            (None, Key::Tab) if !mods.ctrl => self.enter_field(),
            (None, Key::Escape) if self.find.is_some() => self.close_find(),
            (None, Key::Escape) if self.tab().loading() => self.stop(),
            _ => {
                self.aside = mods.ctrl;
                self.act(self.at, act, mods.ctrl);
            }
        }
    }

    // --- Czas ---

    fn gliding(&self) -> bool {
        self.page().is_some_and(Page::gliding) || self.list.as_ref().is_some_and(|l| l.page.gliding())
    }

    /// Jak daleko poza krawędź strony wyszła mysz, która zaznacza tekst. Strona przewija się wtedy w jej stronę.
    fn pull(&self) -> f32 {
        if !self.page().is_some_and(Page::selecting) {
            return 0.0;
        }
        (self.mouse.1 - self.size.1 + 8.0).max(0.0) + (self.mouse.1 - self.top()).min(0.0)
    }

    /// Czy trzeba pokazać nową klatkę.
    pub fn needs_draw(&self) -> bool {
        self.stale != [false; 2] || self.gliding() || self.pull() != 0.0 || !self.covered && self.page().is_some_and(|p| p.wants_frame() && p.ready())
    }

    /// Kiedy obudzić przeglądarkę, jeśli nic innego się nie wydarzy.
    pub fn wake_at(&self) -> Option<Instant> {
        let sleep = self.tabs.iter().filter(|t| !t.loading()).filter_map(|t| t.hidden).min().map(|h| h + SLEEP);
        let refresh = self.tabs.iter().filter_map(|t| t.refresh.as_ref()).map(|r| r.0).min();
        let scripts = self.tabs.iter().enumerate().filter(|(i, t)| *i == self.at || t.hidden.is_some()).filter_map(|(_, t)| t.due).min();
        let now = Instant::now();
        // Karta w tle nie rusza obrazem, więc budzi nas tylko ta, którą widać.
        let moves = self.page().filter(|p| p.ready() && !self.covered).and_then(Page::moves_in).map(|d| now + d);
        [sleep, refresh, scripts, moves, self.next_blink(now)].into_iter().flatten().min()
    }

    fn next_blink(&self, now: Instant) -> Option<Instant> {
        let page = match self.focus {
            Focus::Field => self.bar.as_ref().map(|o| &o.page),
            Focus::Find => self.find.as_ref().map(|o| &o.page),
            Focus::Page => self.page(),
        };
        let typing = page.is_some_and(Page::typing);
        let n = (now - self.typed).as_millis() / BLINK.as_millis() + 1;
        // Po dziesięciu sekundach kursor świeci stale, żeby bezczynne okno nie budziło procesora.
        (typing && n <= 20).then(|| self.typed + BLINK * n as u32)
    }

    /// Prace zależne od zegara.
    pub fn tick(&mut self, now: Instant) {
        self.sleep(now);
        // Gotowa strona jest już na ekranie, więc oddajemy to, co zajmowało samo wczytywanie.
        let t = &mut self.tabs[self.at];
        let ready = t.fresh && !t.loading() && !self.stale[0];
        if ready {
            t.fresh = false;
            t.page.iter().for_each(Page::lighten);
        }
        if ready || t.page.as_ref().is_some_and(Page::rested) {
            system::trim_memory();
        }
        self.run_scripts(now);
        if let Some(i) = self.tabs.iter().position(|t| t.refresh.as_ref().is_some_and(|r| r.0 <= now)) {
            let (_, url) = self.tabs[i].refresh.take().unwrap();
            // Odświeżenie tej samej strony zachowuje miejsce, w którym czytamy.
            let t = &self.tabs[i];
            if t.history[t.at].request.url == url {
                self.remember(i);
                self.load(i);
            } else {
                let from = t.page.as_ref().map(|p| p.url.clone());
                self.open_in(i, Request { from, ..url.into() }, true);
            }
        }
        let n = (now - self.typed).as_millis() / BLINK.as_millis();
        let on = n >= 20 || n % 2 == 0;
        let bar = self.focus == Focus::Field;
        if let Some(p) = match self.focus {
            Focus::Field => self.bar.as_mut().map(|o| &mut o.page),
            Focus::Find => self.find.as_mut().map(|o| &mut o.page),
            Focus::Page => self.tabs[self.at].page.as_mut(),
        } && p.blink != on
        {
            p.blink = on;
            self.stale[usize::from(bar)] |= p.typing();
        }
    }

    /// Posuwa płynne przewijanie o `dt` sekund.
    fn advance(&mut self, dt: f32) {
        if let Some(l) = self.list.as_mut().filter(|l| l.page.gliding()) {
            l.page.tick(dt);
            self.stale[0] = true;
        }
        let t = &mut self.tabs[self.at];
        if let Some(p) = t.page.as_mut().filter(|p| p.gliding()) {
            p.tick(dt);
            self.stale[0] = true;
        }
        let pull = self.pull();
        if pull != 0.0 {
            let mouse = self.mouse;
            if let Some((p, at)) = self.target(Layer::Page) {
                p.scroll_now(at, 0.0, pull * 12.0 * dt);
            }
            self.moved(mouse);
            self.stale[0] = true;
        }
    }

    /// Kończy płynne ruchy od razu, dla powtarzalnych zrzutów.
    pub fn settle(&mut self) {
        while self.gliding() {
            self.advance(1.0 / 60.0);
        }
    }

    // --- Obraz ---

    pub fn pixels(&self) -> (usize, usize) {
        ((self.size.0 * self.scale).round() as usize, (self.size.1 * self.scale).round() as usize)
    }

    /// Rysuje okno do bufora o rozmiarze `pixels()`. Przelicza tylko to, co się zmieniło.
    pub fn draw(&mut self, out: &mut [u32], age: u8) -> Option<Vec<Patch>> {
        let now = Instant::now();
        let dt = (now - self.frame).as_secs_f32().clamp(0.001, 0.05);
        self.frame = now;
        self.advance(dt);
        let (w, h) = self.pixels();
        let k = self.scale;
        let top = ((self.top() * k).round() as usize).min(h);
        self.run_scripts(now);
        if let Some(p) = self.tabs[self.at].page.as_mut().filter(|p| p.wants_frame() && p.ready()) {
            self.stale[0] |= p.frame();
        }
        if self.stale[1] {
            self.refresh_bar();
        }
        let zoom = self.tab().zoom;
        let view = self.view(self.at);
        let [body, bar] = &mut self.frames;
        if (body.w, body.h) != (w, h - top) {
            self.stale[0] = true;
        }
        let mut fresh = Some(Vec::new());
        if std::mem::take(&mut self.stale[0]) {
            (body.w, body.h) = (w, h - top);
            let t = &mut self.tabs[self.at];
            // Dopóki nowa strona nie ma stylów, zostaje poprzedni obraz.
            if let Some(p) = t.page.as_mut().filter(|p| p.ready()) {
                let start = Instant::now();
                (p.focused, p.ratio) = (self.focus == Focus::Page, k * zoom);
                let first = p.height() == 0.0;
                let moved = p.outdated();
                p.update(view, &self.fonts, Some(&self.loader));
                if first && let Some(y) = p.url.fragment.as_deref().and_then(|f| p.anchor(f)) && t.history[t.at].scroll == 0.0 {
                    p.scroll_to((0.0, y));
                }
                // Po zmianie układu pod nieruchomą myszą może leżeć inny element.
                if moved && p.moved_again() {
                    p.update(view, &self.fonts, Some(&self.loader));
                }
                p.paint(k * zoom, &self.fonts, &mut self.glyphs, body, Some(&self.loader));
                t.drawn = (Instant::now(), start.elapsed());
            } else if body.px.len() != body.w * body.h || t.page.is_none() && t.pending.is_none() {
                body.blank();
            }
            let below = |list: &Vec<Patch>| list.iter().map(|&[x, y, w, h]| [x, y + top, w, h]).collect();
            fresh = body.fresh.as_ref().map(below);
            if t.page.as_ref().is_some_and(Page::loading) != t.pending.is_some() {
                self.stale[1] = true;
            }
        }
        if std::mem::take(&mut self.stale[1])
            && let Some(o) = &mut self.bar
        {
            (bar.w, bar.h) = (w, top);
            o.page.focused = self.focus == Focus::Field;
            o.page.update((self.size.0, o.rect.h()), &self.fonts, None);
            if o.page.moved_again() {
                o.page.update((self.size.0, o.rect.h()), &self.fonts, None);
            }
            o.page.paint(k, &self.fonts, &mut self.glyphs, bar, None);
            fresh.iter_mut().for_each(|f| f.push([0, 0, w, top]));
        }
        let above = [&self.status, &self.find, &self.list].iter().any(|o| o.is_some());
        // Bufor okna pamięta starszą klatkę, więc trzeba w nim nadrobić także poprzednie zmiany.
        let fresh = fresh.filter(|_| !(above | std::mem::replace(&mut self.above, above)));
        let before = std::mem::replace(&mut self.before, fresh.clone());
        let lost = match (age, &fresh, before) {
            (1, Some(f), _) => Some(f.clone()),
            (2, Some(f), Some(b)) => Some([&f[..], &b].concat()),
            _ => None,
        };
        for [x, y, pw, ph] in lost.unwrap_or_else(|| vec![[0, 0, w, h]]) {
            for y in y..y + ph {
                let (frame, own) = if y < top { (&self.frames[1], y) } else { (&self.frames[0], y - top) };
                out[y * w + x..][..pw].copy_from_slice(&frame.px[own * w + x..][..pw]);
            }
        }
        for (o, active) in [(&mut self.status, false), (&mut self.find, self.focus == Focus::Find), (&mut self.list, false)] {
            let Some(o) = o else { continue };
            o.page.focused = active;
            o.page.update((o.rect.w(), o.rect.h()), &self.fonts, None);
            let px = |v: f32, max: usize| ((v * k).round().max(0.0) as usize).min(max);
            let (x0, x1, y0, y1) = (px(o.rect.x0, w), px(o.rect.x1, w), px(o.rect.y0, h), px(o.rect.y1, h));
            let mut f = Frame::new(x1 - x0, y1 - y0);
            if f.w == 0 || f.h == 0 {
                continue;
            }
            o.page.paint(k, &self.fonts, &mut self.glyphs, &mut f, None);
            for (y, row) in (y0..y1).zip(f.px.chunks_exact(f.w)) {
                out[y * w + x0..y * w + x1].copy_from_slice(row);
            }
        }
        fresh
    }

    // --- Dla testów i pomiarów ---

    /// Czy bieżąca karta skończyła wczytywanie.
    pub fn idle(&self) -> bool {
        let t = self.tab();
        let busy = t.page.as_ref().is_some_and(Page::fetching) || t.due.is_some_and(|d| d < Instant::now() + BLINK / 4);
        // Zegary i zapytania strony mogą nie mieć końca, więc czekamy na nie tylko chwilę.
        !t.loading() && t.pending.is_none() && (!busy || t.loaded.is_some_and(|l| l.elapsed() > 2 * REST))
    }

    /// Uruchamia kod na bieżącej stronie.
    pub fn eval(&mut self, code: &str) -> Result<String, String> {
        self.page_mut().ok_or("nie ma strony")?.eval(code)
    }

    /// Usypia wszystkie karty w tle od razu.
    pub fn sleep_now(&mut self) {
        self.sleep(Instant::now() + SLEEP);
    }

    /// Środek elementu strony albo interfejsu w oknie.
    pub fn locate(&self, id: &str) -> Option<(f32, f32)> {
        let zoom = self.tab().zoom;
        let mid = |r: Rect| ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
        for o in [&self.list, &self.find, &self.bar].into_iter().flatten() {
            if let Some(r) = o.page.by_id(id).and_then(|n| o.page.window_rect(n)) {
                let (x, y) = mid(r);
                return Some((x + o.rect.x0, y + o.rect.y0));
            }
        }
        let p = self.page()?;
        let (x, y) = mid(p.window_rect(p.by_id(id)?)?);
        let at = (x * zoom, y * zoom + self.top());
        Rect::new(0.0, self.top(), self.size.0, self.size.1 - self.top()).holds(at).then_some(at)
    }

    pub fn state(&self) -> String {
        let t = self.tab();
        let p = self.page();
        let focus = p.and_then(|p| p.focus().map(|(n, text)| format!("{}{}", p.id_of(n).unwrap_or("?"), text.map(|t| format!("={t:?}")).unwrap_or_default())));
        format!(
            "karta {}/{} | {} | {:?} | fokus {:?} {} | przewinięcie {:.0} | powiększenie {} | znalezione {:?} | zaznaczone {:?}",
            self.at + 1,
            self.tabs.len(),
            t.url(),
            t.title(),
            self.focus,
            focus.unwrap_or_default(),
            p.map_or(0.0, Page::scroll_y),
            t.zoom,
            self.found,
            p.map(Page::selected_text).unwrap_or_default(),
        )
    }
}
