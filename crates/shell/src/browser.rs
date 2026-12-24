//! Przeglądarka bez okna: karty, nawigacja, wejście i obraz. Okno i sterowanie z testów używają jej tak samo.

use crate::{
    popup::{Popup, Section},
    settings::Settings,
    store::{Open, Store},
    system::{self, Dirs},
    touchpad::Touchpad,
    ui::{self, Look},
};
use rf_engine::{Act, Cursor, Done, Download, Event, Frame, Glyphs, Key, Loader, Mods, Page, Patch, Rect, Request, State};
use rf_net::{Response, Url};
use rf_text::{Fonts, Spec};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

/// Po takim czasie karta w tle oddaje układ i obrazy.
const SLEEP: Duration = Duration::from_secs(30);
/// Karta w tle uruchamia zegary skryptów najwyżej tak często, a uśpiona wcale.
const REST: Duration = Duration::from_secs(1);
/// How long results from the network may be handled before the window gets its turn.
const SLICE: Duration = Duration::from_millis(12);
/// How long after the last movement of the page the mouse counts as resting on it.
const STILL: Duration = Duration::from_millis(80);
/// How long the fingers may rest before a zoomed page is laid out.
const PAUSE: Duration = Duration::from_millis(250);
const BLINK: Duration = Duration::from_millis(530);
/// Tak często odświeża się postęp pobierania.
const STEP: Duration = Duration::from_millis(250);
/// Tyle plików strona może pobrać, zanim użytkownik znów czegoś dotknie.
const FILES: u32 = 10;

struct Entry {
    request: Request,
    scroll: f32,
    /// Numer nawigacji, która wczytała dokument. Wpisy różniące się fragmentem mają wspólny.
    doc: u64,
}

pub struct Tab {
    pub id: u64,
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
    pub zoom: f32,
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
    /// Ile plików pobrała strona od ostatniego działania użytkownika.
    files: u32,
    /// Address of the page's icon and the icon itself, once it is here.
    icon: Option<(String, Option<String>)>,
    /// Title of a tab from the last time that nobody has looked at yet. Its page is fetched when it is shown.
    later: Option<String>,
}

impl Tab {
    fn url(&self) -> String {
        match (&self.pending, &self.page) {
            // Dopóki widać starą stronę, nie może ona podpisać się adresem, do którego sama odsyła.
            (Some(_), Some(p)) if self.by_page => p.url.to_string(),
            (Some(u), _) => u.to_string(),
            (None, Some(p)) => p.url.to_string(),
            _ if self.later.is_some() => self.history[self.at].request.url.to_string(),
            _ => String::new(),
        }
    }

    pub fn title(&self) -> String {
        match (&self.page, &self.pending) {
            (Some(p), _) if !p.title.is_empty() => p.title.clone(),
            (None, None) if self.later.as_ref().is_some_and(|t| !t.is_empty()) => self.later.clone().unwrap_or_default(),
            (None, None) if self.later.is_none() => "New tab".into(),
            _ => self.url(),
        }
    }

    /// Nothing is open here and nothing is on its way.
    fn blank(&self) -> bool {
        self.page.is_none() && self.pending.is_none() && self.later.is_none()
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
pub struct Overlay {
    html: String,
    pub page: Page,
    pub rect: Rect,
}

impl Overlay {
    /// Podmienia treść i zostawia pisanie oraz mysz, o ile coś się zmieniło.
    pub fn show(slot: &mut Option<Overlay>, html: String, rect: Rect) {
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
    Fullscreen,
    NewWindow,
}

pub struct Browser {
    pub loader: Loader,
    pub settings: Settings,
    pub store: Store,
    pub fonts: Fonts,
    glyphs: Glyphs,
    pub tabs: Vec<Tab>,
    pub at: usize,
    turn: u64,
    closed: Vec<Url>,
    pub focus: Focus,
    /// Rozmiar okna w pikselach CSS i liczba pikseli ekranu na jeden z nich.
    pub size: (f32, f32),
    scale: f32,
    pub bar: Option<Overlay>,
    /// Width that tabs keep after one is closed with the mouse, so that the next cross comes under the pointer.
    held: Option<f32>,
    /// The tab being dragged to another place.
    dragged: Option<u64>,
    /// What an empty tab shows: the logo and the address field, which moves here from the bar.
    start: Option<Overlay>,
    find: Option<Overlay>,
    found: (usize, usize),
    query: String,
    status: Option<Overlay>,
    /// Otwarte okienko i jego strona.
    pub list: Option<Overlay>,
    pub popup: Option<Popup>,
    note: Option<Note>,
    /// Pliki pobrane od startu programu, od najnowszego.
    pub files: Vec<Arc<Download>>,
    /// Kiedy odświeżyć postęp i ile pobrań wtedy trwało.
    saving: Option<(Instant, usize)>,
    pub dirs: Dirs,
    /// Katalog, od którego zaczyna się wybór plików.
    pub files_from: PathBuf,
    /// Użytkownik już raz chciał zamknąć program w trakcie pobierania.
    warned: bool,
    /// Czy nowa karta z odnośnika ma zostać w tle.
    aside: bool,
    frames: [Frame; 2],
    /// Co zmieniła poprzednia klatka. `None` oznacza cały obraz.
    before: Option<Vec<Patch>>,
    /// Where popups lay in the previous frame, with their shadows.
    above: Vec<Patch>,
    /// Czy obraz strony i paska jest nieaktualny.
    pub stale: [bool; 2],
    pub mouse: (f32, f32),
    /// Whether the window fills the screen, and whether the mouse has called the bar.
    full: bool,
    peek: bool,
    pub mods: Mods,
    /// Ostatnie wciśnięcie: kiedy, gdzie i które z kolei.
    pub last: Option<(Instant, (f32, f32), u8)>,
    /// Kto dostał wciśnięcie przycisku myszy, ten dostanie też puszczenie.
    grabbed: Option<Layer>,
    /// The tab whose page is running now, if it may be another one than the visible one.
    working: Option<usize>,
    /// Recent crashes, so that a fault outside the page doesn't repeat forever.
    crashes: Vec<Instant>,
    /// Where the bar was pressed. Moving from there carries the whole window.
    carried: Option<(f32, f32)>,
    touchpad: Touchpad,
    /// Whether the last touchpad movement moved the page, so that it may roll on.
    slid: bool,
    /// When what lies under the still mouse is looked up again. While the page moves under it, nothing lights up.
    rest: Option<Instant>,
    /// When a page zoomed with the touchpad gets its new layout, if the fingers don't move before.
    pinched: Option<Instant>,
    swipe: Swipe,
    /// The arrow shown during a swipe.
    arrow: Option<Overlay>,
    typed: Instant,
    frame: Instant,
    pub wants: Vec<Want>,
    pub quit: bool,
    /// More results from the network are waiting.
    flooded: bool,
    /// Okna nie widać, bo jest zminimalizowane albo w całości zasłonięte.
    pub covered: bool,
}

/// Komunikat na dole okna albo przy polu strony, którego dotyczy.
struct Note {
    text: String,
    field: bool,
}

/// What a movement of two fingers turned out to be.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Swipe {
    /// Too short to tell. How far it went.
    Unknown(f32, f32),
    Scroll,
    /// Going back or forward: how far the fingers went. To the left it is negative.
    Go(f32),
}

/// How far the fingers have to go before a swipe counts, and when its arrow appears.
const SWIPE: f32 = 110.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Layer {
    Bar,
    Find,
    List,
    Page,
}

/// How far the shadow of a popup reaches.
const SHADOW: f32 = 20.0;

/// Lays a finished popup over the window with round corners and a soft shadow.
fn float(out: &mut [u32], w: usize, f: &Frame, (x0, y0): (usize, usize), k: f32, round: f32) {
    let (reach, r) = ((SHADOW * k) as i32, (round * k).min(f.h as f32 / 2.0));
    let (half, middle) = ((f.w as f32 / 2.0, f.h as f32 / 2.0), (x0 as f32 + f.w as f32 / 2.0, y0 as f32 + f.h as f32 / 2.0));
    // Distance from the outline of the popup, or of its shadow moved down by `drop`. It is negative inside.
    let far = |x: i32, y: i32, drop: f32| {
        let (dx, dy) = ((x as f32 + 0.5 - middle.0).abs() - half.0 + r, (y as f32 + 0.5 - middle.1 - drop).abs() - half.1 + r);
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
    };
    let mix = |a: u32, b: u32, t: f32| {
        let t = (t * 256.0) as u32;
        let part = |s: u32| ((a >> s & 255) * (256 - t) + (b >> s & 255) * t) >> 8 << s;
        0xFF00_0000 | part(16) | part(8) | part(0)
    };
    let (dark, corner) = (if rf_css::sheet::dark() { 0.5 } else { 0.2 }, r.ceil() as i32);
    let (left, top, right, bottom) = (x0 as i32, y0 as i32, (x0 + f.w) as i32, (y0 + f.h) as i32);
    for y in (top - reach).max(0)..(bottom + reach).min((out.len() / w) as i32) {
        let row = &mut out[y as usize * w..][..w];
        let own = (top..bottom).contains(&y).then(|| &f.px[(y - top) as usize * f.w..][..f.w]);
        // The part of the row without corners is copied whole.
        let inset = if (top + corner..bottom - corner).contains(&y) { 0 } else { corner };
        let solid = if own.is_some() && left + inset < right - inset { left + inset..right - inset } else { right + reach..right + reach };
        if let Some(own) = own.filter(|_| solid.start < right) {
            row[solid.start as usize..solid.end as usize].copy_from_slice(&own[inset as usize..f.w - inset as usize]);
        }
        for x in ((left - reach).max(0)..solid.start).chain(solid.end..right + reach).take_while(|&x| x < w as i32) {
            let px = &mut row[x as usize];
            let shade = (1.0 - far(x, y, 4.0 * k).max(0.0) / reach as f32).max(0.0);
            *px = mix(*px, 0, dark * shade * shade);
            let cover = (0.5 - far(x, y, 0.0)).clamp(0.0, 1.0);
            if let Some(own) = own.filter(|_| cover > 0.0) {
                *px = mix(*px, own[(x - left).clamp(0, f.w as i32 - 1) as usize], cover);
            }
        }
    }
}

/// Whether nothing on the bar claims the point, so it belongs to the window.
fn empty(id: Option<&str>) -> bool {
    matches!(id, None | Some("tabs" | "bar" | "address"))
}

impl Browser {
    pub fn new(loader: Loader, dirs: Dirs) -> Browser {
        let mut store = Store::new(dirs.data.clone(), loader.client());
        let mut b = Browser {
            settings: store.settings(),
            store,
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
            held: None,
            dragged: None,
            start: None,
            find: None,
            found: (0, 0),
            query: String::new(),
            status: None,
            list: None,
            popup: None,
            note: None,
            files: vec![],
            saving: None,
            warned: false,
            files_from: dirs.home.clone(),
            dirs,
            aside: false,
            frames: Default::default(),
            before: None,
            above: vec![],
            stale: [true; 2],
            mouse: (-1.0, -1.0),
            full: false,
            peek: false,
            mods: Mods::default(),
            last: None,
            grabbed: None,
            working: None,
            crashes: vec![],
            carried: None,
            touchpad: Touchpad::default(),
            slid: false,
            rest: None,
            pinched: None,
            swipe: Swipe::Unknown(0.0, 0.0),
            arrow: None,
            typed: Instant::now(),
            frame: Instant::now(),
            wants: vec![],
            quit: false,
            flooded: false,
            covered: false,
        };
        if let Some(d) = &b.settings.downloads {
            b.dirs.downloads = Some(d.clone());
        }
        if let Some(d) = &b.dirs.downloads {
            b.loader.save_in(d.clone());
        }
        b.new_tab(None, true);
        b
    }

    /// Address of the chosen search engine, up to the query.
    pub fn engine(&self) -> &'static str {
        ui::ENGINES[self.settings.engine].1
    }

    /// Puts the changed settings to work without a restart.
    pub fn apply(&mut self, old: &Settings) {
        let new = self.settings.clone();
        if new.dark != old.dark {
            self.recolor(system::dark());
        }
        if new.downloads != old.downloads
            && let Some(d) = new.downloads
        {
            self.loader.save_in(d.clone());
            self.dirs.downloads = Some(d);
        }
        // Pages that someone zoomed on their own stay as they are.
        self.tabs.iter_mut().filter(|t| t.zoom == old.zoom).for_each(|t| t.zoom = new.zoom);
        if old.restore && !new.restore {
            self.store.keep_tabs(&[]);
        }
        self.keep_tabs();
        self.stale = [true; 2];
    }

    /// Brings back the tabs from the last time, if the user wants them. Only the one in front is fetched.
    pub fn restore(&mut self) {
        // A second window starts empty, otherwise every tab would be open twice.
        if !self.settings.restore || !self.store.claim_tabs() {
            return;
        }
        let tabs: Vec<(Open, Url)> = self.store.tabs().into_iter().filter_map(|o| Some((Url::parse(&o.url)?, o))).map(|(u, o)| (o, u)).collect();
        if tabs.is_empty() {
            return;
        }
        let front = tabs.iter().position(|t| t.0.front).unwrap_or(0);
        for (open, url) in tabs {
            self.new_tab(None, false);
            if let Some(t) = self.tabs.last_mut() {
                (t.history, t.later) = (vec![Entry { request: url.into(), scroll: open.scroll, doc: 0 }], Some(open.title));
            }
        }
        // The empty tab every window begins with.
        self.tabs.remove(0);
        self.at = front;
        self.switch(front);
    }

    /// Notes down the open tabs, so that they are not lost even if the computer loses power.
    fn keep_tabs(&mut self) {
        if !self.settings.restore || !self.store.claim_tabs() {
            return;
        }
        let open = |(i, t): (usize, &Tab)| {
            let e = t.history.get(t.at).filter(|_| !t.blank())?;
            let scroll = t.page.as_ref().filter(|_| t.pending.is_none()).map_or(e.scroll, Page::scroll_y);
            Some(Open { url: t.url(), title: t.title(), scroll, front: i == self.at })
        };
        let tabs: Vec<Open> = self.tabs.iter().enumerate().filter_map(open).collect();
        self.store.keep_tabs(&tabs);
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.at]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.at]
    }

    /// The interface page that holds the address field.
    pub fn field(&self) -> Option<&Overlay> {
        if self.tab().blank() { self.start.as_ref() } else { self.bar.as_ref() }
    }

    fn field_mut(&mut self) -> Option<&mut Overlay> {
        if self.tab().blank() { self.start.as_mut() } else { self.bar.as_mut() }
    }

    fn mark_field(&mut self) {
        let bar = !self.tab().blank();
        self.stale[usize::from(bar)] = true;
    }

    pub fn page(&self) -> Option<&Page> {
        self.tab().page.as_ref()
    }

    pub fn page_mut(&mut self) -> Option<&mut Page> {
        self.stale[0] = true;
        let at = self.at;
        self.tabs[at].page.as_mut()
    }

    /// Height of the interface above the page.
    pub fn top(&self) -> f32 {
        if self.full && !self.peek && self.focus != Focus::Field {
            return 0.0;
        }
        ui::BAR + if self.tabs.len() > 1 { ui::TABS } else { 0.0 }
    }

    pub fn resize(&mut self, size: (f32, f32), scale: f32) {
        (self.size, self.scale) = (size, scale);
        self.stale = [true; 2];
        self.close_list();
    }

    /// Follows the system's light or dark colours, here and on every page, unless the user has chosen others.
    pub fn recolor(&mut self, system: bool) {
        let dark = self.settings.dark.unwrap_or(system);
        if rf_css::sheet::DARK.swap(dark, std::sync::atomic::Ordering::Relaxed) == dark {
            return;
        }
        let own = [&mut self.bar, &mut self.start, &mut self.find, &mut self.status, &mut self.list, &mut self.arrow];
        own.into_iter().flatten().map(|o| &mut o.page).chain(self.tabs.iter_mut().filter_map(|t| t.page.as_mut())).for_each(Page::recolor);
        self.stale = [true; 2];
    }

    /// On a full screen the page gets everything, and the bar comes when the mouse touches the top or an address is typed.
    pub fn fill(&mut self, full: bool) {
        if self.full != full {
            (self.full, self.peek) = (full, false);
            self.stale = [true; 2];
        }
    }

    // --- Tabs ---

    pub fn new_tab(&mut self, request: Option<Request>, show: bool) {
        (self.turn, self.held) = (self.turn + 1, None);
        let tab = Tab { id: self.turn, page: None, turn: self.turn, pending: None, by_page: false, refresh: None, history: vec![], at: 0, zoom: self.settings.zoom, fresh: false, hidden: Some(Instant::now()), due: None, drawn: (Instant::now(), Duration::ZERO), loaded: None, files: 0, icon: None, later: None };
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
        if self.tab().later.is_some() {
            self.load(to);
        }
        self.set_focus(if self.tab().blank() { Focus::Field } else { Focus::Page });
    }

    /// Zamyka wszystko, co należało do widoku opuszczanej strony.
    fn leave(&mut self) {
        self.unpinch();
        self.close_list();
        self.close_find();
        self.note = None;
        self.start = None;
        self.stale = [true; 2];
    }

    fn close(&mut self, i: usize) {
        if self.tabs.len() == 1 && !self.may_quit() {
            return;
        }
        let tab = self.tabs.remove(i);
        self.loader.cancel(tab.turn);
        tab.page.iter().for_each(|p| self.loader.cancel(p.id()));
        rf_engine::forget_tab(tab.id);
        let kept = tab.later.as_ref().and_then(|_| tab.history.first()).map(|e| e.request.url.clone());
        self.closed.extend(tab.page.map(|p| p.url).or(kept));
        if self.tabs.is_empty() {
            self.quit = true;
            return self.new_tab(None, true);
        }
        let to = if i < self.at || self.at == self.tabs.len() { self.at - 1 } else { self.at };
        let same = i != self.at;
        self.at = to;
        if same { self.stale = [true; 2] } else { self.switch(to) }
        self.keep_tabs();
        system::trim_memory();
    }

    pub fn close_others(&mut self, id: u64) {
        let others: Vec<u64> = self.tabs.iter().map(|t| t.id).filter(|&t| t != id).collect();
        for other in others {
            if let Some(i) = self.tabs.iter().position(|t| t.id == other) {
                self.close(i);
            }
        }
    }

    pub fn can_reopen(&self) -> bool {
        !self.closed.is_empty()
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
        t.later = None;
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

    pub fn can_go(&self, step: isize) -> bool {
        let t = self.tab();
        t.at.checked_add_signed(step).is_some_and(|to| to < t.history.len())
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

    pub fn reload_in(&mut self, i: usize) {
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

    // --- Pobieranie plików ---

    /// Strona w karcie `i` zaczęła pobierać plik.
    fn saved(&mut self, i: Option<usize>, d: Arc<Download>) {
        if let Some(t) = i.map(|i| &mut self.tabs[i]) {
            t.files += 1;
            if t.files > FILES {
                d.cancel();
                return self.say("This page is trying to download too many files".into());
            }
        }
        self.say(format!("Downloading {}", d.name()));
        self.files.insert(0, d);
        self.saving = Some((Instant::now(), self.running() + 1));
        self.refresh_panel();
        self.stale[1] = true;
    }

    fn running(&self) -> usize {
        self.files.iter().filter(|d| d.is_running()).count()
    }

    /// Pokazuje postęp i koniec pobierania.
    fn follow_files(&mut self, now: Instant) {
        let Some((due, before)) = self.saving else { return };
        let running = self.running();
        if now < due && running == before {
            return;
        }
        if running < before {
            // Najświeższy z tych, które się skończyły, bo o nim użytkownik jeszcze nie wie.
            let text = self.files.iter().find_map(|d| match d.state() {
                State::Done => Some(format!("Downloaded {}", d.name())),
                State::Failed(e) => Some(format!("Couldn't download {}: {e}", d.name())),
                _ => None,
            });
            text.into_iter().for_each(|t| self.say(t));
        }
        self.saving = (running > 0).then_some((now + STEP, running));
        self.refresh_panel();
        self.stale[1] = true;
    }

    /// Odpowiedź okazała się plikiem, więc karta zostaje przy tym, co pokazywała.
    fn go_nowhere(&mut self, i: usize) {
        self.turn += 1;
        let (turn, alone) = (self.turn, self.tabs.len() == 1);
        let t = &mut self.tabs[i];
        t.pending = None;
        match &mut t.page {
            Some(p) => {
                // Zaczęte przejście przerwało wczytywanie reszty strony.
                p.stop();
                t.turn = p.id();
                if t.at > 0 && t.history[t.at - 1].doc == t.turn {
                    t.history.remove(t.at);
                    t.at -= 1;
                } else {
                    t.history[t.at] = Entry { request: p.url.clone().into(), scroll: p.scroll_y(), doc: t.turn };
                }
            }
            None if !alone => {
                // Karta otwarta tylko dla pliku znika, a wraca ta, z której powstała.
                if i == self.at && i > 0 {
                    self.switch(i - 1);
                }
                self.close(i);
            }
            None => {
                t.history.clear();
                (t.turn, t.at) = (turn, 0);
            }
        }
        self.stale = [true; 2];
    }

    /// Czy można zamknąć program. Za pierwszym razem ostrzega, że przerwie to pobieranie.
    pub fn may_quit(&mut self) -> bool {
        if self.running() == 0 || std::mem::replace(&mut self.warned, true) {
            return true;
        }
        self.say("A download is running. Close again to cancel it.".into());
        false
    }

    /// The engine hit a bug and stopped halfway. Only the page that caused it is lost: it may be in any state, so it goes away whole.
    /// Returns false when the fault keeps coming back and carrying on makes no sense.
    pub fn crashed(&mut self) -> bool {
        let now = Instant::now();
        self.crashes.retain(|c| now - *c < Duration::from_secs(5));
        self.crashes.push(now);
        let i = self.working.take().filter(|&i| i < self.tabs.len()).unwrap_or(self.at);
        self.turn += 1;
        let t = &mut self.tabs[i];
        self.loader.cancel(t.turn);
        (t.turn, t.pending, t.refresh, t.due) = (self.turn, None, None, None);
        if let Some(url) = t.history.get(t.at).map(|e| e.request.url.clone()) {
            let page = Page::from_html(url.clone(), &ui::crashed(&url));
            let old = t.page.replace(page);
            // Cleaning up a broken page may fail too.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(old)));
        }
        (self.popup, self.list, self.find, self.bar, self.start, self.status) = (None, None, None, None, None, None);
        (self.grabbed, self.carried, self.focus) = (None, None, Focus::Page);
        self.stale = [true; 2];
        self.crashes.len() < 4
    }

    /// Przyjmuje wyniki pracy w tle.
    fn receive(&mut self) {
        let start = Instant::now();
        loop {
            // Scripts that have just arrived compile here, so a flood of them must not hold up the picture.
            self.flooded = start.elapsed() >= SLICE;
            if self.flooded {
                break;
            }
            let Ok(e) = self.loader.events.try_recv() else { break };
            if let Done::Download(d) = e.done {
                let i = self.tabs.iter().position(|t| t.turn == e.page || t.page.as_ref().is_some_and(|p| p.holds(e.page)));
                self.saved(i, d);
                if let Some(i) = i.filter(|&i| self.tabs[i].turn == e.page && self.tabs[i].pending.is_some()) {
                    self.go_nowhere(i);
                }
                continue;
            }
            if let Done::Icon(data) = e.done {
                if let Some((_, icon)) = self.tabs.iter_mut().find(|t| t.page.as_ref().is_some_and(|p| p.id() == e.page)).and_then(|t| t.icon.as_mut()) {
                    (*icon, self.stale[1]) = (data, true);
                }
                continue;
            }
            // Strona dostaje też wyniki dla swoich ramek.
            let Some(i) = self.tabs.iter().position(|t| t.turn == e.page || t.pending.is_none() && t.page.as_ref().is_some_and(|p| p.holds(e.page))) else { continue };
            self.working = Some(i);
            let t = &mut self.tabs[i];
            if let Some(url) = t.pending.take() {
                // A page that couldn't be opened is replaced by an explanation with a way out.
                let e = match e {
                    Event { page, done: Done::Document(Err(why)) } => {
                        let body = ui::failed(&url, &why, ui::ENGINES[self.settings.engine].1).into_bytes().into();
                        let headers = vec![("content-type".into(), "text/html; charset=utf-8".into())];
                        Event { page, done: Done::Document(Ok(Response { url: url.clone(), status: 599, headers, body })) }
                    }
                    e => e,
                };
                let good = matches!(&e.done, Done::Document(Ok(r)) if r.status < 400);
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
                    // Odświeżona strona to nie nowe odwiedziny.
                    let new = t.page.as_ref().is_none_or(|old| old.url != p.url);
                    if good && new {
                        self.store.visit(&p.url, &p.title);
                    }
                }
                (t.due, t.loaded) = (None, None);
                if let Some(old) = std::mem::replace(&mut t.page, page) {
                    self.loader.cancel(old.id());
                    system::trim_memory();
                }
                self.keep_tabs();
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
        self.working = None;
        self.drop_orphan();
    }

    /// Rozmiar okna strony w jej pikselach.
    fn view(&self, i: usize) -> (f32, f32) {
        let zoom = self.tabs[i].zoom;
        (self.size.0 / zoom, ((self.size.1 - self.top()) / zoom).max(1.0))
    }

    /// Daje czas skryptom kart i wykonuje to, o co poprosiły.
    fn run_scripts(&mut self, now: Instant) {
        self.run_all(now);
        self.working = None;
    }

    fn run_all(&mut self, now: Instant) {
        for i in 0..self.tabs.len() {
            self.working = Some(i);
            let view = self.view(i);
            let Some(t) = self.tabs.get_mut(i) else { return };
            let front = i == self.at;
            if !front && (t.hidden.is_none() || !t.loading() && t.due.is_none_or(|d| d > now)) {
                continue;
            }
            let Some(p) = &mut t.page else { continue };
            let title = p.title.clone();
            // The first picture comes before further scripts, which may take long.
            if front && !p.shown && p.ready() && !self.covered {
                self.stale[0] = true;
                t.due = None;
                continue;
            }
            let loading = p.loading();
            let wait = p.work(view, &self.fonts);
            let wait = wait.map(|w| if front || p.scripts_loading() { w } else { w.max(REST) });
            t.due = wait.map(|w| now + w);
            if p.loading() {
                t.loaded = None;
            } else {
                t.loaded.get_or_insert(now);
            }
            // Before the sheets come there is nothing to draw, however often we ask.
            if front && p.ready() && p.outdated() {
                // A page that is loading changes all the time. Drawing must not take the time of its scripts.
                let next = t.drawn.0 + t.drawn.1 * 4;
                if !p.scripts_loading() || now >= next {
                    self.stale[0] = true;
                } else {
                    t.due = Some(t.due.map_or(next, |d| d.min(next)));
                }
            }
            if p.title != title && !p.title.is_empty() {
                self.store.titled(&p.url, &p.title);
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
            Some(Act::Save { request, name, data }) => {
                let from = self.tabs.get(i).and_then(|t| t.page.as_ref()).map(|p| p.url.scheme.clone());
                if (data.is_some() || request.url.is_http() || request.url.scheme == "data" || Some(&request.url.scheme) == from.as_ref())
                    && let Some(d) = self.loader.save(request, &name, data)
                {
                    self.saved(Some(i), d);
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
                        // Dalszy ciąg tej samej strony, np. następny film. Zmiana samego fragmentu to jeszcze nie to.
                        let title = t.page.as_ref().map(|p| p.title.clone()).unwrap_or_default();
                        let bare = |u: &Url| Url { fragment: None, ..u.clone() };
                        if bare(&url) != bare(&t.history[t.at].request.url) {
                            self.store.visit(&url, &title);
                        }
                        let e = Entry { request: url.into(), scroll: 0.0, doc: t.turn };
                        self.record(i, e);
                    }
                    self.stale[1] = true;
                }
            }
            Some(Act::Pick(n)) if i == self.at => self.open_field(n),
            Some(Act::Note(s)) => self.note = Some(Note { text: s.to_owned(), field: true }),
            Some(Act::Done | Act::Pick(_)) | None => {}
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

    pub fn set_focus(&mut self, f: Focus) {
        // An empty tab has nothing else to type in.
        let f = if f == Focus::Page && self.tab().blank() { Focus::Field } else { f };
        self.focus = f;
        if f != Focus::Field && self.popup.as_ref().is_some_and(Popup::is_hints) {
            self.close_list();
        }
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
        if let Some(b) = self.field_mut() {
            b.page.focus_on("field");
        }
    }

    fn refresh_bar(&mut self) {
        let t = self.tab();
        let titles: Vec<String> = self.tabs.iter().map(Tab::title).collect();
        let url = t.url();
        let own = t.page.is_some() && Url::parse(&url).is_some_and(|u| u.is_http() || u.scheme == "file");
        let marked = own.then(|| self.store.marked(&url));
        let t = self.tab();
        let blank = t.blank();
        let look = Look {
            blank,
            url: &url,
            typing: self.focus == Focus::Field,
            back: t.at > 0,
            forward: t.at + 1 < t.history.len(),
            // Steps rather than a moving bar: an idle wait must not cost a frame.
            loading: t.loading().then(|| if t.pending.is_some() { 0.15 } else if t.page.as_ref().is_some_and(Page::ready) { 0.7 } else { 0.4 }),
            zoom: Some(self.zoomed()).filter(|z| *z != self.settings.zoom),
            marked,
            files: (!self.files.is_empty()).then(|| self.portion()),
            tabs: self.tabs.iter().zip(&titles).map(|(t, title)| ui::Tab {
                id: t.id,
                title,
                icon: t.icon.as_ref().and_then(|i| i.1.as_deref()),
                host: t.page.as_ref().map(|p| &p.url).or_else(|| Some(&t.history.first().filter(|_| t.later.is_some())?.request.url)).map(|u| u.host.trim_start_matches("www.").to_owned()).unwrap_or_default(),
                loading: t.loading(),
                blank: t.blank(),
            }).collect(),
            at: self.at,
            width: self.tab_width(),
        };
        let html = ui::bar(&look);
        let rect = Rect::new(0.0, 0.0, self.size.0, self.top());
        Overlay::show(&mut self.bar, html, rect);
        let typing = self.focus == Focus::Field;
        if blank {
            self.stale[0] |= self.start.is_none();
            let rect = Rect::new(0.0, self.top(), self.size.0, self.size.1 - self.top());
            Overlay::show(&mut self.start, ui::start(), rect);
        } else {
            self.start = None;
        }
        if let Some(b) = self.field_mut().filter(|b| typing && b.page.focus().is_none()) {
            b.page.focus_on("field");
        }
    }

    fn tab_width(&self) -> f32 {
        self.held.unwrap_or_else(|| ui::tab_width(self.tabs.len(), self.size.0))
    }

    /// Orders the icons of loaded pages. A single tab doesn't show its icon, so it doesn't pay for it.
    fn order_icons(&mut self) {
        if self.tabs.len() < 2 {
            return;
        }
        for t in self.tabs.iter_mut().filter(|t| !t.loading()) {
            let Some(p) = &t.page else { continue };
            let Some(url) = p.icon() else {
                t.icon = None;
                continue;
            };
            let name = url.to_string();
            if t.icon.as_ref().is_none_or(|i| i.0 != name) {
                self.loader.icon(p.id(), &p.url, url);
                // The old icon stays until the new one comes.
                t.icon = Some((name, t.icon.take().and_then(|i| i.1)));
            }
        }
    }

    /// Closes a tab with the mouse.
    fn close_here(&mut self, i: usize) {
        let width = self.tab_width();
        self.close(i);
        self.held = Some(width);
    }

    /// Moves the dragged tab to the place under the mouse.
    fn drag_tab(&mut self) {
        let Some(from) = self.dragged.and_then(|id| self.tabs.iter().position(|t| t.id == id)) else { return };
        let to = ((self.mouse.0 - 8.0) / (self.tab_width() + 4.0)).max(0.0) as usize;
        let to = to.min(self.tabs.len() - 1);
        if to != from {
            let tab = self.tabs.remove(from);
            self.tabs.insert(to, tab);
            (self.at, self.stale[1]) = (to, true);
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
            "quit" => self.quit = self.may_quit(),
            "field" if self.focus != Focus::Field => {
                // The first click selects the whole address, the next one places the caret.
                self.last = None;
                self.enter_field();
            }
            "prev" => self.find_step(-1),
            "next" => self.find_step(1),
            "close" => self.close_find(),
            "star" => self.star(),
            "files" => self.toggle_panel(Section::Files),
            // The press has already closed an open menu, so the button toggles it.
            "books" => self.main_menu(),
            _ => {
                if let Some(i) = id.strip_prefix('x').and_then(|s| tab(s, self)) {
                    self.close_here(i);
                } else if let Some(i) = id.strip_prefix('t').and_then(|s| tab(s, self)) {
                    if middle { self.close_here(i) } else if i != self.at { self.switch(i) }
                }
            }
        }
    }

    /// Jaka część trwających pobrań już jest. `None`, gdy nic nie trwa.
    fn portion(&self) -> Option<f32> {
        let all: Vec<_> = self.files.iter().filter(|d| d.is_running()).map(|d| d.progress()).collect();
        let (got, total) = all.iter().fold((0, 0), |a, p| (a.0 + p.0, a.1 + p.1.unwrap_or(0)));
        // Bez zapowiedzianej długości pasek stoi w miejscu, ale widać, że coś trwa.
        let known = all.iter().all(|p| p.1.is_some()) && total > 0;
        (!all.is_empty()).then(|| if known { (got as f32 / total as f32).min(1.0) } else { 0.35 })
    }

    /// Komunikat na dole okna.
    pub fn say(&mut self, text: String) {
        self.note = Some(Note { text, field: false });
        self.refresh_status();
    }

    /// Dodaje bieżącą stronę do zakładek albo ją z nich usuwa.
    fn star(&mut self) {
        let Some(p) = self.page().filter(|p| p.url.is_http() || p.url.scheme == "file") else { return };
        let (url, title) = (p.url.to_string(), p.title.clone());
        let on = !self.store.marked(&url);
        self.store.mark(&url, on.then_some(&title));
        self.refresh_panel();
        self.stale[1] = true;
        self.say(if on { "Bookmark added" } else { "Bookmark removed" }.into());
    }

    // --- Powiększenie i szukanie ---

    fn zoom(&mut self, step: i32) {
        if self.tab().blank() {
            return;
        }
        self.close_list();
        let z = self.tab().zoom;
        let to = match step {
            0 => Some(self.settings.zoom),
            1 => ui::ZOOMS.into_iter().find(|&v| v > z + 0.001),
            _ => ui::ZOOMS.into_iter().rev().find(|&v| v < z - 0.001),
        };
        if let Some(to) = to {
            let t = self.tab_mut();
            t.zoom = to;
            self.stale = [true; 2];
        }
    }

    /// A step of the zoom that leaves what is under the mouse where it was.
    fn zoom_at_mouse(&mut self, step: i32) {
        let (from, y) = (self.tab().zoom, self.mouse.1 - self.top());
        let x = self.mouse.0;
        self.zoom(step);
        let to = self.tab().zoom;
        if from != to && let Some(p) = self.page_mut() {
            p.hold((x / from, y / from), y / to);
        }
    }

    /// Follows fingers that zoom the page. Until they pause, the finished layout is painted bigger or smaller, always from
    /// the letters themselves, so it stays sharp. Laying a long page out again for every step would take half a second each.
    fn stretch(&mut self, dy: f32) {
        if self.tab().blank() || self.layer() != Layer::Page || !self.page().is_some_and(Page::ready) {
            return;
        }
        self.close_list();
        let (zoom, at) = (self.tab().zoom, (self.mouse.0, self.mouse.1 - self.top()));
        let Some(p) = self.page_mut() else { return };
        let (k, at) = p.loupe.unwrap_or((1.0, (at.0 / zoom, at.1 / zoom)));
        p.loupe = Some(((k * (-dy / 250.0).exp()).clamp(ui::ZOOMS[0] / zoom, ui::ZOOMS[ui::ZOOMS.len() - 1] / zoom), at));
        self.pinched = Some(Instant::now() + PAUSE);
        self.stale = [true; 2];
    }

    /// The zoom to show: also in the middle of a gesture.
    fn zoomed(&self) -> f32 {
        let k = self.page().and_then(|p| p.loupe).map_or(1.0, |l| l.0);
        let exact = self.tab().zoom * k;
        // The natural size is easy to come back to.
        if (exact - 1.0).abs() < 0.03 { 1.0 } else { (exact * 100.0).round() / 100.0 }
    }

    /// The fingers have stopped zooming: the page is laid out for its new size.
    fn unpinch(&mut self) {
        if self.pinched.take().is_none() {
            return;
        }
        let to = self.zoomed();
        let from = self.tab().zoom;
        let Some(p) = self.page_mut() else { return };
        let Some((_, over)) = p.magnified() else { return };
        if let Some((_, at)) = p.loupe.take()
            && to != from
        {
            p.hold(over, at.1 * from / to);
        }
        self.tab_mut().zoom = to;
        // Letters of all the sizes on the way.
        self.glyphs = Glyphs::default();
        self.stale = [true; 2];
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
        let w = 400.0_f32.min(self.size.0);
        let rect = Rect::new((self.size.0 - w - 16.0).max(0.0), self.top() + 8.0, w, 46.0);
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

    // --- Mouse ---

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
            Layer::Page if self.tab().blank() => return self.start.as_mut().map(|o| (&mut o.page, (x, y - top))),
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
        self.drag_tab();
        if self.full && self.popup.is_none() {
            let near = (0.0..if self.peek { self.top() + 8.0 } else { 3.0 }).contains(&to.1);
            if std::mem::replace(&mut self.peek, near) != near {
                self.stale = [true; 2];
            }
        }
        if self.held.is_some() && !(0.0..ui::TABS).contains(&to.1) {
            (self.held, self.stale[1]) = (None, true);
        }
        let now = self.grabbed.unwrap_or_else(|| self.layer());
        for l in [Layer::Bar, Layer::Find, Layer::List, Layer::Page] {
            if let Some((p, at)) = self.target(l)
                && p.moved((l == now).then_some(at))
            {
                self.mark(l);
            }
        }
        if now == Layer::List && self.grabbed.is_some() && self.popup.as_ref().is_some_and(Popup::is_colors) {
            self.colors_changed();
        }
        self.refresh_status();
    }

    /// Adres odnośnika pod myszą albo komunikat przy polu.
    fn refresh_status(&mut self) {
        let (size, top, zoom) = (self.size, self.top(), self.tab().zoom);
        let page = self.tabs[self.at].page.as_ref();
        let link = || page.and_then(Page::hovered_link).map(|u| u.to_string());
        let old = self.status.as_ref().map(|o| (o.html.clone(), o.rect));
        let text = self.note.as_ref().map(|n| n.text.clone()).or_else(link);
        if let Some(text) = text {
            let spec = Spec { families: &["system-ui".into()], size: 12.0, weight: 400, italic: false, ..Spec::default() };
            let w = (self.fonts.width(&text, &spec) + 25.0).min(size.0 * 0.6).ceil();
            let field = page.filter(|_| self.note.as_ref().is_some_and(|n| n.field)).and_then(Page::focus_rect);
            let (x, y) = match field {
                Some(r) => ((r.x0 * zoom).min(size.0 - w).max(0.0), (r.y1 * zoom + top + 4.0).clamp(top, size.1 - 28.0)),
                // Napis ustępuje myszy na drugą stronę okna.
                None => (if self.mouse.0 < w + 30.0 && self.mouse.1 > size.1 - 60.0 { size.0 - w - 8.0 } else { 8.0 }, size.1 - 36.0),
            };
            Overlay::show(&mut self.status, ui::bubble(&text), Rect::new(x, y, w, 28.0));
        } else {
            self.status = None;
        }
        if self.status.as_ref().map(|o| (&o.html, o.rect)) != old.as_ref().map(|o| (&o.0, o.1)) {
            self.stale[0] = true;
        }
    }

    /// Wciśnięcie lewego lub środkowego przycisku.
    pub fn press(&mut self, middle: bool) {
        self.unpinch();
        self.rested();
        let now = Instant::now();
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 5.0 && (a.1 - b.1).abs() < 5.0;
        let clicks = match self.last {
            Some((t, at, n)) if !middle && now - t < Duration::from_millis(400) && near(at, self.mouse) => n % 3 + 1,
            _ => 1,
        };
        self.last = Some((now, self.mouse, clicks));
        self.note = None;
        let l = self.layer();
        if l != Layer::List && let Some(p) = &self.popup {
            // Kliknięcie obok okienka tylko je zamyka. Podpowiedzi nie mogą go zabrać, bo same otwierają się przy pisaniu.
            let own = p.is_hints();
            self.close_list();
            if !own {
                return;
            }
        }
        self.grabbed = Some(l);
        self.touch();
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
            let tab = id.and_then(|id| id.strip_prefix('t')).and_then(|id| id.parse::<u64>().ok());
            // While an address is being typed, dragging over it selects text.
            self.carried = (!(on_field && was_typing)).then_some(self.mouse);
            if let Some(i) = self.tabs.iter().position(|t| Some(t.id) == tab) {
                (self.dragged, self.carried) = (tab, None);
                if i != self.at {
                    self.switch(i);
                }
            }
            if empty && clicks == 2 {
                self.wants.push(Want::Maximize);
            }
            if was_typing && !on_field {
                self.set_focus(Focus::Page);
                self.refresh_bar();
            }
        }
        let start = l == Layer::Page && self.tab().blank();
        let Some((p, at)) = self.target(l) else { return };
        // Around the field of an empty tab there is nothing to press, so typing goes on.
        let around = start && p.node_at(at).and_then(|n| p.id_of(n)) != Some("field");
        let act = if around { None } else { p.press(at, clicks, mods) };
        self.touchpad.stop();
        self.mark(l);
        if l == Layer::Page {
            self.act(self.at, act, false);
        } else if l == Layer::List && self.popup.as_ref().is_some_and(Popup::is_colors) {
            self.colors_changed();
        }
        self.typed = now;
    }

    /// The right button opens a menu for what is under it. An empty part of the bar has the window's own menu.
    pub fn press_right(&mut self) {
        self.close_list();
        self.note = None;
        let (l, typing) = (self.layer(), self.focus == Focus::Field);
        let Some((p, at)) = self.target(l) else { return };
        let node = p.node_at(at);
        let id = node.and_then(|n| p.id_of(n)).unwrap_or_default().to_owned();
        let editable = node.is_some_and(|n| p.document().is_editable(n));
        if editable {
            // A click puts the caret there, but keeps the text that is already selected.
            if !p.has_selection() {
                self.press(false);
                self.release(false);
                self.last = None;
            }
            return self.field_menu();
        }
        match l {
            Layer::Bar if empty(Some(&*id).filter(|s| !s.is_empty())) => self.wants.push(Want::WindowMenu),
            Layer::Bar if id == "field" && !typing => {
                self.enter_field();
                self.field_menu();
            }
            Layer::Bar => {
                if let Some(tab) = id.strip_prefix(['t', 'x']).and_then(|s| s.parse().ok()) {
                    self.tab_menu(tab);
                }
            }
            Layer::Page if !self.tab().blank() => {
                self.set_focus(Focus::Page);
                self.page_menu();
            }
            _ => {}
        }
    }

    pub fn release(&mut self, middle: bool) {
        (self.carried, self.dragged) = (None, None);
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
            (Layer::List, id) => {
                if let Some(id) = id {
                    self.popup_click(&id, middle);
                }
                // Kliknięcie obok pól okienka nie odbiera im klawiatury.
                if let (Some(l), true) = (&mut self.list, self.popup.as_ref().is_some_and(Popup::types))
                    && l.page.focus().is_none()
                {
                    l.page.focus_on(if self.popup.as_ref().is_some_and(Popup::is_colors) { "h" } else { "query" });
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
            return if smooth { self.stretch(dy) } else if dy != 0.0 { self.zoom_at_mouse(if dy < 0.0 { 1 } else { -1 }) };
        }
        self.unpinch();
        let l = self.layer();
        if l == Layer::Page {
            self.close_list();
        }
        let (dx, dy) = if self.mods.shift && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
        let idle = !self.gliding();
        let Some((p, at)) = self.target(l) else { return };
        if smooth {
            self.slid = p.scroll_now(at, dx, dy);
            self.rest = Some(Instant::now() + STILL);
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
        if !self.mods.ctrl && self.swiped(d) {
            return;
        }
        let d = if self.mods.ctrl { d } else { self.touchpad.slide(d, now) };
        self.wheel(d.0, d.1, true);
    }

    /// Whether the fingers are going back or forward in history instead of scrolling. That takes a clearly sideways
    /// movement over something that can't scroll sideways itself, so a map or a wide table never turns into leaving the page.
    fn swiped(&mut self, d: (f32, f32)) -> bool {
        if let Swipe::Unknown(x, y) = self.swipe {
            let (x, y) = (x + d.0, y + d.1);
            self.swipe = if x.hypot(y) < 6.0 {
                Swipe::Unknown(x, y)
            } else if x.abs() > 2.0 * y.abs()
                && self.layer() == Layer::Page
                && self.can_go(if x < 0.0 { -1 } else { 1 })
                && self.target(Layer::Page).is_some_and(|(p, at)| !p.scroll_now(at, x, 0.0))
            {
                Swipe::Go(x)
            } else {
                Swipe::Scroll
            };
        } else if let Swipe::Go(x) = self.swipe {
            self.swipe = Swipe::Go(x + d.0);
        }
        let Swipe::Go(x) = self.swipe else { return false };
        let (back, part) = (x < 0.0, (x.abs() / SWIPE).min(1.0));
        if self.can_go(if back { -1 } else { 1 }) {
            let slide = 20.0 * part;
            let rect = Rect::new(if back { slide } else { self.size.0 - 48.0 - slide }, (self.top() + self.size.1) / 2.0 - 24.0, 48.0, 48.0);
            Overlay::show(&mut self.arrow, ui::swipe(back, part >= 1.0), rect);
        } else {
            self.arrow = None;
        }
        self.stale[0] = true;
        true
    }

    /// Fingers left the touchpad: the page rolls on if they were moving.
    pub fn lift(&mut self, now: Instant) {
        self.unpinch();
        if let Swipe::Go(x) = std::mem::replace(&mut self.swipe, Swipe::Unknown(0.0, 0.0)) {
            self.arrow = None;
            self.stale[0] = true;
            if x.abs() >= SWIPE {
                self.go(if x < 0.0 { -1 } else { 1 });
            }
            return;
        }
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

    /// Działanie użytkownika odnawia limit pobrań strony i kasuje ostrzeżenie przed zamknięciem.
    fn touch(&mut self) {
        self.tab_mut().files = 0;
        self.warned = false;
    }

    // --- Klawiatura ---

    pub fn key(&mut self, key: Key) {
        self.unpinch();
        self.typed = Instant::now();
        self.note = None;
        if !(self.mods.ctrl && key == Key::Text("w".into())) {
            self.touch();
        }
        // Rozwinięta lista jest częścią strony i przejmuje całą klawiaturę, a inne okienka ustępują skrótom.
        if self.popup.as_ref().is_some_and(Popup::is_select) {
            self.popup_key(&key);
        } else if !self.shortcut(&key) && !self.popup_key(&key) {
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
                ("q", _) => self.quit = self.may_quit(),
                ("n", _) => self.wants.push(Want::NewWindow),
                ("l" | "k", _) => self.enter_field(),
                ("r", _) => self.reload(),
                ("f", _) => self.open_find(),
                ("g", _) if self.find.is_some() => self.find_step(if shift { -1 } else { 1 }),
                ("+" | "=", _) => self.zoom(1),
                ("-", _) => self.zoom(-1),
                ("0", _) => self.zoom(0),
                ("d", _) => self.star(),
                ("o", true) => self.toggle_panel(Section::Marks),
                ("j", _) => self.toggle_panel(Section::Files),
                ("h", _) => self.toggle_panel(Section::History),
                (",", _) => self.toggle_settings(),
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
            Key::Text(t) if t == "F5" => self.reload(),
            Key::Text(t) if t == "F6" => self.enter_field(),
            Key::Text(t) if t == "F3" => if self.find.is_some() { self.find_step(if shift { -1 } else { 1 }) } else { self.open_find() },
            Key::Text(t) if t == "F11" => self.wants.push(Want::Fullscreen),
            // Other function keys mean nothing, and they are not text.
            Key::Text(t) if t.len() > 1 && t.starts_with('F') => {}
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
    pub fn focused_page(&mut self) -> Option<&mut Page> {
        if self.popup.as_ref().is_some_and(Popup::types) {
            return self.list.as_mut().map(|o| &mut o.page);
        }
        match self.focus {
            Focus::Field => self.field_mut().map(|o| &mut o.page),
            Focus::Find => self.find.as_mut().map(|o| &mut o.page),
            Focus::Page => self.page_mut(),
        }
    }

    /// Po każdej zmianie tekstu w polu z fokusem.
    fn typed_in(&mut self) {
        if self.popup.as_ref().is_some_and(Popup::types) {
            return self.typed_popup();
        }
        if self.focus != Focus::Field {
            self.stale[0] = true;
        } else {
            self.mark_field();
            self.refresh_hints();
        }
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
                let text = self.field().map(|b| b.page.text_in("field")).unwrap_or_default();
                if let Some(u) = ui::address(&text, self.engine()) {
                    if mods.alt { self.new_tab(Some(u.into()), true) } else { self.open(u.into()) }
                }
            }
            Key::Escape if self.tab().blank() => self.leave(),
            Key::Escape => self.set_focus(Focus::Page),
            Key::Tab => {
                self.set_focus(Focus::Page);
                self.page_key(key);
            }
            _ => {
                let text = |b: &Browser| b.field().map(|b| b.page.text_in("field"));
                let old = text(self);
                if let Some(b) = self.field_mut() {
                    b.page.key(key, mods);
                }
                // Sam ruch kursora nie otwiera podpowiedzi.
                if text(self) != old { self.typed_in() } else { self.mark_field() }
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
        [sleep, refresh, scripts, moves, self.flooded.then_some(now), self.next_blink(now), self.store.wake_at(), self.saving.map(|s| s.0), self.rest, self.pinched].into_iter().flatten().min()
    }

    fn next_blink(&self, now: Instant) -> Option<Instant> {
        let page = match self.focus {
            _ if self.popup.as_ref().is_some_and(Popup::types) => self.list.as_ref().map(|o| &o.page),
            Focus::Field => self.field().map(|o| &o.page),
            Focus::Find => self.find.as_ref().map(|o| &o.page),
            Focus::Page => self.page(),
        };
        let typing = page.is_some_and(Page::typing);
        let n = (now - self.typed).as_millis() / BLINK.as_millis() + 1;
        // Po dziesięciu sekundach kursor świeci stale, żeby bezczynne okno nie budziło procesora.
        (typing && n <= 20).then(|| self.typed + BLINK * n as u32)
    }

    /// Results from the network and work that depends on the clock.
    pub fn tick(&mut self, now: Instant) {
        self.receive();
        self.sleep(now);
        self.store.tick(now, self.loader.client());
        self.follow_files(now);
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
        if self.pinched.is_some_and(|p| p <= now) {
            self.unpinch();
        }
        if self.rest.is_some_and(|r| r <= now) {
            self.rested();
        }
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
        let popup = self.popup.as_ref().is_some_and(Popup::types);
        let blank = self.tab().blank();
        let bar = self.focus == Focus::Field && !popup && !blank;
        if let Some(p) = match self.focus {
            _ if popup => self.list.as_mut().map(|o| &mut o.page),
            Focus::Field => if blank { &mut self.start } else { &mut self.bar }.as_mut().map(|o| &mut o.page),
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
        self.rested();
    }

    /// The page has stopped under the mouse.
    fn rested(&mut self) {
        if self.rest.take().is_some() {
            self.moved(self.mouse);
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
            self.order_icons();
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
                let own = !self.popup.as_ref().is_some_and(Popup::types);
                (p.focused, p.ratio) = (self.focus == Focus::Page && own, k * zoom);
                let first = p.height() == 0.0;
                let moved = p.outdated();
                p.update(view, &self.fonts, Some(&self.loader));
                if first && let Some(y) = p.url.fragment.as_deref().and_then(|f| p.anchor(f)) && t.history[t.at].scroll == 0.0 {
                    p.scroll_to((0.0, y));
                }
                // Po zmianie układu pod nieruchomą myszą może leżeć inny element.
                if moved && self.rest.is_none() && p.moved_again() {
                    p.update(view, &self.fonts, Some(&self.loader));
                }
                p.paint(k * zoom, &self.fonts, &mut self.glyphs, body, Some(&self.loader));
                if !std::mem::replace(&mut p.shown, true) {
                    t.due = Some(now);
                    rf_net::trace(Some(start), || "first content".into());
                }
                t.drawn = (Instant::now(), start.elapsed());
            } else if let Some(p) = self.start.as_mut().map(|o| &mut o.page).filter(|_| t.blank()) {
                (p.focused, p.ratio) = (self.focus == Focus::Field, k);
                p.update(view, &self.fonts, None);
                if p.moved_again() {
                    p.update(view, &self.fonts, None);
                }
                p.paint(k, &self.fonts, &mut self.glyphs, body, None);
            } else if body.px.len() != body.w * body.h {
                body.blank();
            }
            let below = |list: &Vec<Patch>| list.iter().map(|&[x, y, w, h]| [x, y + top, w, h]).collect();
            fresh = body.fresh.as_ref().map(below);
            if t.page.as_ref().is_some_and(Page::loading) != t.pending.is_some() {
                self.stale[1] = true;
            }
        }
        if std::mem::take(&mut self.stale[1])
            && top > 0
            && let Some(o) = &mut self.bar
        {
            (bar.w, bar.h) = (w, top);
            o.page.focused = self.focus == Focus::Field;
            o.page.update((self.size.0, o.rect.h()), &self.fonts, None);
            if o.page.moved_again() {
                o.page.update((self.size.0, o.rect.h()), &self.fonts, None);
            }
            o.page.paint(k, &self.fonts, &mut self.glyphs, bar, None);
            let own = bar.fresh.clone().unwrap_or_else(|| vec![[0, 0, w, top]]);
            fresh.iter_mut().for_each(|f| f.extend(&own));
        }
        // Popups are laid over the picture anew in every frame, so their places, also the previous ones, start from a clean copy.
        let above: Vec<Patch> = [&self.arrow, &self.status, &self.find, &self.list].into_iter().flatten().map(|o| {
            let far = (SHADOW * k).ceil() + 1.0;
            let px = |v: f32, max: usize| (v.round().max(0.0) as usize).min(max);
            let (x, y) = (px(o.rect.x0 * k - far, w), px(o.rect.y0 * k - far, h));
            [x, y, px(o.rect.x1 * k + far, w) - x, px(o.rect.y1 * k + far, h) - y]
        }).collect();
        fresh.iter_mut().for_each(|f| f.extend(self.above.iter().chain(&above)));
        self.above = above;
        // The window's buffer holds an older frame, so the previous changes have to be made up for too.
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
        for (o, active, round) in [(&mut self.arrow, false, 24.0), (&mut self.status, false, ui::ROUND), (&mut self.find, self.focus == Focus::Find, ui::ROUND), (&mut self.list, true, ui::ROUND)] {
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
            float(out, w, &f, (x0, y0), k, round);
        }
        fresh
    }

    /// Closed tabs are a part of the history too.
    pub fn forget_closed(&mut self) {
        self.closed.clear();
    }

    /// Zapisuje dane użytkownika przed końcem programu.
    pub fn finish(&mut self) {
        // O najświeższych pobraniach okno mogło się jeszcze nie dowiedzieć.
        while let Ok(e) = self.loader.events.try_recv() {
            if let Done::Download(d) = e.done {
                self.files.push(d);
            }
        }
        self.files.iter().for_each(|d| d.cancel());
        // Przerwane pobrania muszą jeszcze po sobie posprzątać.
        let start = Instant::now();
        while self.running() > 0 && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.keep_tabs();
        self.store.finish(self.loader.client());
    }

    // --- Dla testów i pomiarów ---

    /// Czy bieżąca karta skończyła wczytywanie.
    pub fn idle(&self) -> bool {
        let t = self.tab();
        let busy = t.page.as_ref().is_some_and(Page::fetching) || t.due.is_some_and(|d| d < Instant::now() + BLINK / 4);
        // Zegary i zapytania strony mogą nie mieć końca, więc czekamy na nie tylko chwilę.
        self.running() == 0 && !t.loading() && t.pending.is_none() && (!busy || t.loaded.is_some_and(|l| l.elapsed() > 2 * REST))
    }

    /// Uruchamia kod na bieżącej stronie.
    pub fn eval(&mut self, code: &str) -> Result<String, String> {
        self.page_mut().ok_or("no page")?.eval(code)
    }

    /// Usypia wszystkie karty w tle od razu.
    pub fn sleep_now(&mut self) {
        self.sleep(Instant::now() + SLEEP);
    }

    /// Środek elementu strony albo interfejsu w oknie.
    pub fn locate(&self, id: &str) -> Option<(f32, f32)> {
        let zoom = self.tab().zoom;
        let mid = |r: Rect| ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
        for o in [&self.list, &self.find, &self.bar, &self.start].into_iter().flatten() {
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
            "tab {}/{} | {} | {:?} | focus {:?} {} | scroll {:.0} | zoom {} | found {:?} | selected {:?}",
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
