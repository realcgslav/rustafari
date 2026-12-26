//! The browser without a window: tabs, navigation, input and the picture. The window and the tests drive it the same way.

use crate::{
    haul::Haul,
    login::Login,
    meanwhile::Meanwhile,
    popup::{Popup, Section},
    settings::Settings,
    store::{Open, Store},
    system::{self, Dirs},
    touchpad::Touchpad,
    ui::{self, Look, Strip},
};
use rf_engine::{Act, Cursor, Direct, Done, Download, Event, Frame, Freight, Glyphs, Key, Load, Loader, Mods, Order, Page, Patch, Rect, Request, Shown, State, Still, beat};
use rf_net::{Response, Url};
use rf_text::{Fonts, Spec};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

/// After this long a background tab gives back its layout and pictures.
const SLEEP: Duration = Duration::from_secs(30);
/// How long the ready parts of a picture wait for another frame.
const SPARE: Duration = Duration::from_secs(2);
/// A page whose scripts go on for twice as long after its `load` counts as done all the same.
const REST: Duration = Duration::from_secs(1);
/// How long results from the network may be handled before the window gets its turn.
const SLICE: Duration = Duration::from_millis(12);
/// How long after the last movement of the page the mouse counts as resting on it.
const STILL: Duration = Duration::from_millis(80);
/// A point with nothing under it.
const NOWHERE: (f32, f32) = (-1.0, -1.0);
/// How long the fingers may rest before a zoomed page is laid out.
const PAUSE: Duration = Duration::from_millis(250);
/// How long the mouse rests on a button before its name appears.
const TIP: Duration = Duration::from_millis(500);
const BLINK: Duration = Duration::from_millis(530);
/// How often the progress of downloads is refreshed.
const STEP: Duration = Duration::from_millis(250);
/// How many files a page may download before the user touches something again.
const FILES: u32 = 10;
/// How many steps back a tab remembers. Chrome has the same limit. A script can add them without end.
const PAST: usize = 50;
/// How long a page that took the whole screen is named on it.
const SIGN: Duration = Duration::from_secs(4);

/// How many steps back and forward of every tab come back after a restart.
const STEPS: usize = 10;

#[derive(Clone)]
pub struct Entry {
    request: Request,
    scroll: f32,
    /// Number of the navigation that loaded the document. Entries that differ only in the fragment share it.
    doc: u64,
}

pub struct Tab {
    pub id: u64,
    pub page: Option<Page>,
    /// Number of the navigation, and the address we are waiting for.
    turn: u64,
    pub pending: Option<Url>,
    /// Whether the page started this navigation and not the user.
    by_page: bool,
    /// A navigation planned by `<meta http-equiv="refresh">`.
    refresh: Option<(Instant, Url)>,
    pub history: Vec<Entry>,
    pub at: usize,
    pub zoom: f32,
    /// The page is only loading, and leaves a lot of free memory behind.
    fresh: bool,
    /// Since when the tab has been in the background. A sleeping one has no value here.
    hidden: Option<Instant>,
    /// When the page's scripts want time again.
    due: Option<Instant>,
    /// The end of the last computation of the picture, and how long it took.
    drawn: (Instant, Duration),
    /// Since when the page has been loaded.
    loaded: Option<Instant>,
    /// How many files the page has downloaded since the user last did something.
    files: u32,
    /// Address of the page's icon and the icon itself, once it is here.
    icon: Option<(String, Option<String>)>,
    /// Whether the icon can't be seen on the bar as it is.
    lost: bool,
    /// How far the tab is from its place on the bar, while it is dragged or makes room.
    pub slide: f32,
    /// The tab whose link opened this one.
    opener: Option<u64>,
    /// Title of a tab from the last time that nobody has looked at yet. Its page is fetched when it is shown.
    later: Option<String>,
    /// The server of the page wants a name and a password.
    pub login: Option<Login>,
    /// The page is being asked for with ones that the reader has just given.
    pub signing: bool,
    /// The page is the answer to a sent form, so it can't be asked for again.
    sent: bool,
}

impl Tab {
    pub fn url(&self) -> String {
        match (&self.pending, &self.page) {
            // As long as the old page is on the screen, it must not sign itself with the address it leads to.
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
            _ => crate::store::shown(&self.url()).to_owned(),
        }
    }

    /// Nothing is open here and nothing is on its way.
    pub(crate) fn blank(&self) -> bool {
        self.page.is_none() && self.pending.is_none() && self.later.is_none()
    }

    fn loading(&self) -> bool {
        self.pending.is_some() || self.page.as_ref().is_some_and(Page::loading)
    }
}

/// A closed tab, so that it can be opened again as it was.
struct Closed {
    history: Vec<Entry>,
    at: usize,
    zoom: f32,
    /// Where it stood among the tabs.
    place: usize,
}

/// A tab held with the mouse.
#[derive(Clone, Copy)]
struct Drag {
    id: u64,
    /// Where the mouse took it, in the window and on the tab.
    from: f32,
    grip: f32,
    /// Whether it has gone far enough not to be a click.
    moving: bool,
}

/// What gets the keyboard.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Focus {
    /// A button of the bar, the one in `ring`.
    Bar,
    Page,
    Field,
    Find,
}

/// A small page of the interface, drawn over the page from the web.
pub struct Overlay {
    html: String,
    pub page: Page,
    pub rect: Rect,
}

impl Overlay {
    /// Replaces the content if anything changed, and keeps the typing and the mouse.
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
    Copy(Load),
    /// Text has been selected. Some systems paste it with the middle button.
    Mark(String),
    Paste,
    /// Paste what was last selected.
    PasteMarked,
    /// The mouse carries something from a page.
    Drag(Freight),
    /// Let the mouse carry the window.
    MoveWindow,
    /// Fill the screen, or go back to the previous size.
    Maximize,
    Minimize,
    /// Open a downloaded file in its program, or show it in its folder.
    Launch(PathBuf),
    Reveal(PathBuf),
    /// Go to the address in the clipboard, or search for the text.
    PasteAndGo,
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
    closed: Vec<Closed>,
    pub focus: Focus,
    /// Size of the window in CSS pixels, and the number of screen pixels in one of them.
    pub size: (f32, f32),
    scale: f32,
    pub bar: Option<Overlay>,
    /// The layout that tabs keep after one is closed with the mouse, so that the next cross comes under the pointer.
    held: Option<Strip>,
    /// The first visible tab when there are too many, and the active one that was last brought into view.
    from: usize,
    shown: (u64, usize),
    dragged: Option<Drag>,
    /// The button of the bar that has the keyboard.
    pub ring: String,
    /// What was pressed on the interface. The page under the mouse may be built anew before the release.
    pressed: Option<String>,
    /// When the name of the button or tab under the still mouse appears, and whether it is there.
    tip: (Option<Instant>, bool),
    /// Whose page has just taken the whole screen, and until when to say so. The page can't take it away.
    pub sign: Option<(Instant, String)>,
    /// What the user typed into the address field, without the end that was filled in.
    pub own: String,
    /// The site the typed text was completed to.
    pub completed: Option<Url>,
    /// Whether the window needs its own buttons for minimizing and maximizing.
    pub buttons: bool,
    /// What an empty tab shows: the logo and the address field, which moves here from the bar.
    start: Option<Overlay>,
    pub(crate) find: Option<Overlay>,
    found: (usize, usize),
    query: String,
    status: Option<Overlay>,
    /// The open popup and its page.
    pub list: Option<Overlay>,
    pub popup: Option<Popup>,
    note: Option<Note>,
    /// Files downloaded since the program started, newest first.
    pub files: Vec<Arc<Download>>,
    /// When to refresh the progress, and how many downloads were running then.
    saving: Option<(Instant, usize)>,
    pub dirs: Dirs,
    /// The folder where choosing a file starts.
    pub files_from: PathBuf,
    /// The user has already tried to close the program during a download.
    warned: bool,
    /// Whether a new tab from a link should stay in the background.
    aside: bool,
    frames: [Frame; 2],
    /// Set when the system can show films by itself: how far from the edges of the window they have to stay.
    pub films: Option<usize>,
    /// Where it showed one in the previous frame.
    film: Option<Rect>,
    /// What the previous frame changed. `None` means the whole picture.
    before: Option<Vec<Patch>>,
    /// Where popups lay in the previous frame, with their shadows.
    above: Vec<Patch>,
    /// Whether the picture of the page and of the bar is out of date.
    pub stale: [bool; 2],
    pub mouse: (f32, f32),
    /// Whether the window fills the screen, and whether the mouse has called the bar.
    full: bool,
    peek: bool,
    pub mods: Mods,
    /// The last press: when, where and which in a row.
    pub last: Option<(Instant, (f32, f32), u8)>,
    /// Whoever got the press of a mouse button also gets its release.
    pub(crate) grabbed: Option<Layer>,
    /// What is being dragged from a page or from another program.
    pub(crate) haul: Option<Haul>,
    /// The tab whose page is running now, if it may be another one than the visible one.
    working: Option<usize>,
    /// Recent crashes, so that a fault outside the page doesn't repeat forever.
    crashes: Vec<Instant>,
    /// Where the bar was pressed. Moving from there carries the whole window.
    carried: Option<(f32, f32)>,
    touchpad: Touchpad,
    /// Whether the last touchpad movement moved the page, so that it may roll on.
    slid: bool,
    /// The wheel scrolls the page itself, since when, and goes on doing so although a frame or an area comes under the mouse.
    latched: Option<Instant>,
    /// The page was scrolled and no frame has shown it yet.
    scrolled: bool,
    /// The page's part of the last frame waits until that frame is on the screen.
    owed: bool,
    /// When what lies under the still mouse is looked up again. While the page moves under it, nothing lights up.
    pub(crate) rest: Option<Instant>,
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
    /// The window can't be seen: it is minimized or completely covered.
    covered: bool,
    pub meanwhile: Meanwhile,
    /// The page has taken the press of the right button.
    righted: bool,
    /// The last press waits for the end of a script, and the keys after it with it.
    aimed: bool,
}

/// A message at the bottom of the window, or next to the page's field it is about.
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
pub(crate) enum Layer {
    Bar,
    Find,
    List,
    Page,
}

/// How far the shadow of a popup reaches.
const SHADOW: f32 = 20.0;

/// Whether a popup lies on this place in the window.
fn lies(&[x, y, w, h]: &Patch, r: &Rect) -> bool {
    !Rect::new(x as f32, y as f32, w as f32, h as f32).and(r).is_empty()
}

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
    let (dark, corner) = (if rf_css::sheet::dark() { 0.32 } else { 0.12 }, r.ceil() as i32);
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
        let mut b = Browser::bare(store.settings(), store, loader, Fonts::system(), dirs);
        b.loader.client().keep_sessions(b.settings.restore);
        if !b.settings.restore {
            b.store.drop_session();
        }
        if let Some(d) = &b.settings.downloads {
            b.dirs.downloads = Some(d.clone());
        }
        if let Some(d) = &b.dirs.downloads {
            b.loader.save_in(d.clone());
        }
        b.new_tab(None, true);
        b
    }

    /// An empty browser that never does anything.
    pub fn stand_in(&self) -> Browser {
        Browser::bare(Settings::default(), Store::default(), self.loader.clone(), self.fonts.for_page(), Dirs::default())
    }

    fn bare(settings: Settings, store: Store, loader: Loader, fonts: Fonts, dirs: Dirs) -> Browser {
        Browser {
            settings,
            store,
            loader,
            fonts,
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
            from: 0,
            shown: (0, 0),
            dragged: None,
            ring: String::new(),
            pressed: None,
            tip: (None, false),
            sign: None,
            own: String::new(),
            completed: None,
            buttons: false,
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
            // A film goes from the decoder straight to the window.
            frames: [Frame::lending(), Frame::default()],
            films: None,
            film: None,
            before: None,
            above: vec![],
            stale: [true; 2],
            mouse: (-1.0, -1.0),
            full: false,
            peek: false,
            mods: Mods::default(),
            last: None,
            grabbed: None,
            haul: None,
            working: None,
            crashes: vec![],
            carried: None,
            touchpad: Touchpad::default(),
            slid: false,
            latched: None,
            scrolled: false,
            owed: false,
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
            meanwhile: Meanwhile::default(),
            aimed: false,
            righted: false,
        }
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
        // Who is signed in lasts as long as the tabs do.
        self.loader.client().keep_sessions(new.restore);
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
        let entry = |(url, scroll): &(String, f32)| Some(Entry { request: Url::parse(url)?.into(), scroll: *scroll, doc: 0 });
        let tabs: Vec<(Open, Vec<Entry>)> = self.store.tabs().into_iter().filter_map(|o| Some((o.history.iter().map(entry).collect::<Option<_>>()?, o))).map(|(h, o)| (o, h)).collect();
        if tabs.is_empty() {
            return;
        }
        let front = tabs.iter().position(|t| t.0.front).unwrap_or(0);
        for (open, history) in tabs {
            self.new_tab(None, false);
            if let Some(t) = self.tabs.last_mut() {
                (t.history, t.at, t.later) = (history, open.at, Some(open.title));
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
            let near = t.history.iter().enumerate().skip(t.at.saturating_sub(STEPS)).take(2 * STEPS + 1);
            let kept: Vec<_> = near.filter(|(k, e)| *k == t.at || e.request.url.is_http() || e.request.url.scheme == "file").collect();
            let at = kept.iter().position(|(k, _)| *k == t.at)?;
            let history = kept.iter().map(|(k, e)| if *k == t.at { (t.url(), scroll) } else { (e.request.url.to_string(), e.scroll) }).collect();
            Some(Open { title: t.title(), front: i == self.at, history, at })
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

    /// Does something with the current page that shows, and may run its scripts.
    pub(crate) fn busy_seen<T>(&mut self, f: impl FnOnce(&mut Page) -> T) -> Option<T> {
        let out = self.busy(self.at, |p, _| f(p));
        self.stale[0] = true;
        out
    }

    /// Height of the interface above the page.
    pub fn top(&self) -> f32 {
        if self.full && !self.peek && !matches!(self.focus, Focus::Field | Focus::Bar) {
            return 0.0;
        }
        ui::BAR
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
        for t in &mut self.tabs {
            t.lost = t.icon.as_ref().and_then(|i| i.1.as_deref()).is_some_and(|src| ui::lost(src, &self.fonts));
        }
        self.stale = [true; 2];
    }

    /// On a full screen the page gets everything, and the bar comes when the mouse touches the top or an address is typed.
    pub fn fill(&mut self, full: bool) {
        if self.full != full {
            (self.full, self.peek) = (full, false);
            self.sign_full(full);
            self.stale = [true; 2];
            self.tell_full(full);
        }
    }

    /// Says whose page has taken the whole screen.
    fn sign_full(&mut self, full: bool) {
        let whose = self.page().filter(|p| full && p.is_full()).map(|p| if p.url.host.is_empty() { "This page".into() } else { ui::tail(&p.url.host, 300.0) });
        self.sign = whose.map(|w| (Instant::now() + SIGN, format!("{w} fills the screen. Press Esc to leave.")));
        self.refresh_status();
    }

    /// The page learns that the screen is all its own, or not any more.
    fn tell_full(&mut self, full: bool) {
        if self.held(self.at) {
            return self.put_off(move |b| b.tell_full(full));
        }
        let view = self.view(self.at);
        self.busy(self.at, |p, fonts| {
            // Scripts measure the page as soon as they hear about it.
            p.work(view, fonts);
            p.filled(full);
        });
        self.tabs[self.at].due = Some(Instant::now());
    }

    // --- Tabs ---

    pub fn new_tab(&mut self, request: Option<Request>, show: bool) {
        self.turn += 1;
        self.add_tab(self.turn, request, show);
    }

    /// Opens a tab with a number that nobody has yet.
    fn add_tab(&mut self, id: u64, request: Option<Request>, show: bool) {
        self.held = None;
        let opener = self.tabs.get(self.at).filter(|_| request.is_some()).map(|t| t.id);
        let tab = Tab { id, page: None, turn: self.turn, pending: None, by_page: false, refresh: None, history: vec![], at: 0, zoom: self.settings.zoom, fresh: false, hidden: Some(Instant::now()), due: None, drawn: (Instant::now(), Duration::ZERO), loaded: None, files: 0, icon: None, lost: false, slide: 0.0, opener, later: None, login: None, signing: false, sent: false };
        // A tab from a link goes after the one it came from, and after those that came from there before.
        let at = match opener {
            Some(id) => self.at + 1 + self.tabs[self.at + 1..].iter().take_while(|t| t.opener == Some(id)).count(),
            None => self.tabs.len(),
        };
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
            // Its scripts hear about it at once.
            (t.hidden, t.due) = (Some(Instant::now()), Some(Instant::now()));
        }
        self.at = to;
        let tab = &mut self.tabs[to];
        (tab.hidden, tab.due) = (None, None);
        if self.tab().later.is_some() {
            self.load(to);
        }
        self.set_focus(if self.tab().blank() { Focus::Field } else { Focus::Page });
        self.feed();
    }

    /// The reader comes to a page. One that nobody has seen yet, and that got no answers to its synchronous requests for that very
    /// reason, may be broken for good. It loads again, now with the patience for a page in front. The answer to a form stays as it is.
    fn feed(&mut self) {
        let t = self.tab();
        let (id, turn) = (t.id, t.turn);
        if self.covered || t.sent || t.pending.is_some() || !t.page.as_ref().is_some_and(|p| !p.shown && p.starved()) {
            return;
        }
        let again = move |b: &mut Browser| {
            if let Some(i) = b.tabs.iter().position(|t| t.id == id && t.turn == turn) {
                b.load(i);
            }
        };
        if self.held(self.at) { self.put_off(again) } else { again(self) }
    }

    /// Closes everything that belonged to the view of the page being left.
    fn leave(&mut self) {
        self.unpinch();
        self.tabs.get_mut(self.at).and_then(|t| t.login.as_mut()).into_iter().for_each(Login::put_off);
        self.close_list();
        self.close_find();
        self.note = None;
        // The name of a link that is no longer under the mouse.
        self.status = None;
        self.start = None;
        self.stale = [true; 2];
    }

    fn close(&mut self, i: usize) {
        if self.held(i) {
            let id = self.tabs[i].id;
            // A script that waits for an answer would never end.
            self.close_list();
            return self.put_off_leaving(i, move |b| b.tabs.iter().position(|t| t.id == id).into_iter().for_each(|i| b.close(i)));
        }
        let i = if self.tabs.len() == 1 {
            if !self.may_quit() {
                return;
            }
            i
        } else {
            let Some(i) = self.let_go(i, |b, i| b.close(i)) else { return };
            i
        };
        self.remember(i);
        let tab = self.tabs.remove(i);
        self.loader.cancel(tab.turn);
        tab.page.iter().for_each(|p| self.loader.cancel(p.id()));
        rf_engine::forget_tab(tab.id);
        if !tab.blank() {
            self.closed.push(Closed { at: tab.at, zoom: tab.zoom, place: i, history: tab.history });
        }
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

    /// Opens the last closed tab where it was, with its history and its place on the page.
    fn reopen(&mut self) {
        let Some(c) = self.closed.pop() else { return };
        self.new_tab(None, true);
        let mut tab = self.tabs.remove(self.at);
        (tab.history, tab.at, tab.zoom) = (c.history, c.at, c.zoom);
        self.at = c.place.min(self.tabs.len());
        self.tabs.insert(self.at, tab);
        self.load(self.at);
        self.set_focus(Focus::Page);
    }

    pub fn can_reopen(&self) -> bool {
        !self.closed.is_empty()
    }

    /// Puts tabs to sleep that have been in the background for long.
    fn sleep(&mut self, now: Instant) {
        let mut freed = false;
        for t in &mut self.tabs {
            if t.hidden.is_some_and(|h| now >= h + SLEEP) && !t.loading() {
                freed = true;
                // Scripts that play a sound, talk to a server or wait for a window they opened go on, and only what can be made again goes away.
                t.hidden = t.page.as_ref().is_some_and(|p| p.sounds() || p.talks() || rf_engine::is_opener(t.id)).then_some(now);
                t.page.iter_mut().for_each(Page::sleep);
            }
        }
        if freed {
            system::trim_memory();
        }
    }

    // --- Navigation ---

    pub fn open(&mut self, request: Request) {
        self.open_in(self.at, request, false);
        self.set_focus(Focus::Page);
    }

    fn open_in(&mut self, i: usize, request: Request, by_page: bool) {
        let later = request.clone();
        let Some(i) = self.let_go(i, move |b, i| b.open_in(i, later, by_page)) else { return };
        self.record(i, Entry { request, scroll: 0.0, doc: 0 });
        self.load(i);
        self.tabs[i].by_page = by_page;
    }

    /// Adds an entry to the history after the current one. Later ones are lost.
    fn record(&mut self, i: usize, e: Entry) {
        self.remember(i);
        let t = &mut self.tabs[i];
        t.history.truncate(t.at + 1);
        t.history.push(e);
        let over = t.history.len().saturating_sub(PAST);
        t.history.drain(..over);
        t.at = t.history.len() - 1;
    }

    fn remember(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        // Until the new page appears, the previous one is still on the screen, and its place is not the one to remember.
        if let (Some(e), Some(p), None) = (t.history.get_mut(t.at), &t.page, &t.pending) {
            e.scroll = p.scroll_y();
        }
    }

    fn load(&mut self, i: usize) {
        self.turn += 1;
        let t = &mut self.tabs[i];
        self.loader.cancel(t.turn);
        // The old page stays visible until the new one comes.
        t.page.iter_mut().for_each(Page::detach);
        (t.turn, t.refresh, t.by_page, t.fresh) = (self.turn, None, false, true);
        (t.later, t.login, t.signing) = (None, None, false);
        let e = &mut t.history[t.at];
        e.doc = self.turn;
        t.pending = Some(e.request.url.clone());
        self.loader.open(self.turn, e.request.clone());
        // Form data is not sent again on a reload or on going back.
        t.sent = e.request.method != "GET";
        if t.sent {
            e.request = e.request.url.clone().into();
        }
        (e.request.reload, e.request.activated) = (false, false);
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
        if self.held(self.at) {
            self.close_list();
            return self.put_off_leaving(self.at, move |b| b.go(step));
        }
        self.go_in(self.at, step, true);
        self.set_focus(Focus::Page);
    }

    fn go_in(&mut self, i: usize, step: isize, by_reader: bool) {
        let Some(to) = self.tabs[i].at.checked_add_signed(step).filter(|&t| t < self.tabs[i].history.len()) else { return };
        let t = &self.tabs[i];
        let same = t.history[to].doc == t.turn && t.pending.is_none();
        let i = if same {
            i
        } else {
            let Some(i) = self.let_go(i, move |b, i| b.go_in(i, step, by_reader)) else { return };
            i
        };
        self.remember(i);
        let t = &mut self.tabs[i];
        t.at = to;
        t.history[to].request.activated = by_reader;
        let e = &t.history[to];
        if let Some(p) = t.page.as_mut().filter(|_| e.doc == t.turn && t.pending.is_none()) {
            // The same document: another fragment, or an entry added by a script.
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
        self.reload_in(self.at, true);
    }

    pub fn reload_in(&mut self, i: usize, by_reader: bool) {
        if !self.tabs[i].history.is_empty() {
            let Some(i) = self.let_go(i, move |b, i| b.reload_in(i, by_reader)) else { return };
            self.remember(i);
            let t = &mut self.tabs[i];
            let r = &mut t.history[t.at].request;
            (r.reload, r.activated) = (true, by_reader);
            self.load(i);
        }
    }

    fn stop(&mut self) {
        let t = &mut self.tabs[self.at];
        self.loader.cancel(t.turn);
        if t.pending.take().is_some() {
            // The tab returns to the page on the screen, so an answer to the abandoned navigation has an outdated number.
            self.turn += 1;
            t.turn = t.page.as_ref().map_or(self.turn, Page::id);
        }
        if let Some(p) = &mut t.page {
            p.stop();
        }
        self.stale[1] = true;
    }

    // --- Downloads ---

    /// The page in tab `i` has started to download a file.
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

    /// Shows the progress and the end of downloads.
    fn follow_files(&mut self, now: Instant) {
        let Some((due, before)) = self.saving else { return };
        let running = self.running();
        if now < due && running == before {
            return;
        }
        if running < before {
            // The newest of those that have finished, because the user doesn't know about it yet.
            let text = self.files.iter().find_map(|d| match d.state() {
                State::Done => Some(format!("Downloaded {}", d.name())),
                State::Failed(_) => Some(format!("Couldn't download {}", d.name())),
                _ => None,
            });
            text.into_iter().for_each(|t| self.say(t));
        }
        self.saving = (running > 0).then_some((now + STEP, running));
        self.refresh_panel();
        self.stale[1] = true;
    }

    /// The answer turned out to be a file, so the tab stays with what it was showing.
    fn go_nowhere(&mut self, i: usize) {
        self.turn += 1;
        let (turn, alone) = (self.turn, self.tabs.len() == 1);
        let t = &mut self.tabs[i];
        t.pending = None;
        match &mut t.page {
            Some(p) => {
                // The navigation that began has interrupted loading the rest of the page.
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
                // A tab opened only for the file goes away, and the one it came from returns.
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

    /// Whether the program may close. Pages with something unsaved ask first. The first time, it warns that this will interrupt a download.
    pub fn may_quit(&mut self) -> bool {
        // Whoever closes the window while it asks means it.
        if self.asks() {
            return true;
        }
        for id in self.tabs.iter().map(|t| t.id).collect::<Vec<_>>() {
            if let Some(i) = self.tabs.iter().position(|t| t.id == id)
                && self.tabs[i].page.as_ref().is_some_and(Page::may_object)
                && self.let_go(i, |b, _| b.quit = b.may_quit()).is_none()
            {
                return false;
            }
        }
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
        let alone = self.tabs.len() == 1;
        let t = &mut self.tabs[i];
        self.loader.cancel(t.turn);
        (t.turn, t.pending, t.refresh, t.due) = (self.turn, None, None, None);
        if let Some(url) = t.history.get(t.at).map(|e| e.request.url.clone()) {
            let page = Page::from_html(url.clone(), &ui::crashed(&url, alone));
            let old = t.page.replace(page);
            // Cleaning up a broken page may fail too.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(old)));
        }
        (self.popup, self.list, self.find, self.bar, self.start, self.status) = (None, None, None, None, None, None);
        (self.grabbed, self.carried, self.focus) = (None, None, Focus::Page);
        self.stale = [true; 2];
        self.crashes.len() < 4
    }

    /// Takes the results of work done in the background.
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
                if let Some(t) = self.tabs.iter_mut().find(|t| t.page.as_ref().is_some_and(|p| p.id() == e.page))
                    && let Some((_, icon)) = &mut t.icon
                {
                    t.lost = data.as_deref().is_some_and(|src| ui::lost(src, &self.fonts));
                    (*icon, self.stale[1]) = (data, true);
                }
                continue;
            }
            // A page also gets the results for its frames.
            let Some(i) = self.tabs.iter().position(|t| t.turn == e.page || t.pending.is_none() && t.page.as_ref().is_some_and(|p| p.holds(e.page))) else { continue };
            self.working = Some(i);
            let t = &mut self.tabs[i];
            if let Some(url) = t.pending.take() {
                // A page that couldn't be opened is replaced by an explanation with a way out.
                let e = match e {
                    Event { page, at, done: Done::Document(Err(why), _) } => {
                        let body = ui::failed(&url, &why, ui::ENGINES[self.settings.engine].1).into_bytes().into();
                        let headers = vec![("content-type".into(), "text/html; charset=utf-8".into())];
                        Event { page, at, done: Done::Document(Ok(Response { url: url.clone(), status: 599, headers, body }), None) }
                    }
                    e => e,
                };
                t.login = if let Done::Document(Ok(r), _) = &e.done { Login::wanted(r, t.signing) } else { None };
                let good = matches!(&e.done, Done::Document(Ok(r), _) if r.status < 400);
                let mut page = Page::from_event(e, &url, &self.loader);
                match page.as_mut().and_then(|p| p.refresh.take()) {
                    // A page in between never appears on the screen or in the history.
                    Some((0.0, to)) => {
                        t.history[t.at] = Entry { request: Request { refer: page.as_ref().map(|p| p.refer).unwrap_or_default(), from: page.map(|p| p.url), ..to.into() }, scroll: 0.0, doc: 0 };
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
                    p.join_tab(t.id, past, e.request.from.as_ref(), e.request.refer);
                    p.scroll_to((0.0, e.scroll));
                    // A reloaded page is not a new visit.
                    let new = t.page.as_ref().is_none_or(|old| old.url != p.url);
                    if good && new {
                        self.store.visit(&p.url, &p.title);
                    }
                }
                (t.due, t.loaded) = (None, None);
                if let Some(old) = std::mem::replace(&mut t.page, page) {
                    // The new page hasn't asked for the whole screen.
                    if self.full && old.is_full() {
                        self.wants.push(Want::Fullscreen);
                    }
                    self.loader.cancel(old.id());
                    system::trim_memory();
                }
                self.keep_tabs();
            } else if t.page.is_some() {
                // A picture decoded ahead of time needs no new frame.
                // A film speaks many times a second, and the bar has nothing to say about it, unless the page waited only for it.
                let film = matches!(e.done, Done::Media(_));
                let loading = t.loading();
                let loader = self.loader.clone();
                let changed = self.busy(i, |p, _| p.accept(e, &loader)).unwrap_or(false);
                let Some(t) = self.tabs.get_mut(i) else { continue };
                (self.stale[0], self.stale[1]) = (self.stale[0] || changed && i == self.at, self.stale[1] || !film || t.loading() != loading);
                t.due = Some(Instant::now());
                continue;
            }
            self.stale[1] = true;
            self.stale[0] |= i == self.at;
        }
        self.working = None;
        self.drop_orphan();
    }

    /// Size of the page's window in its own pixels.
    fn view(&self, i: usize) -> (f32, f32) {
        let zoom = self.tabs[i].zoom;
        (self.size.0 / zoom, ((self.size.1 - self.top()) / zoom).max(1.0))
    }

    /// Gives time to the scripts of the tabs and does what they asked for.
    fn run_scripts(&mut self, now: Instant) {
        self.run_all(now);
        self.working = None;
    }

    fn run_all(&mut self, now: Instant) {
        for i in 0..self.tabs.len() {
            // A page may close windows, so there may be fewer of them by now.
            if i >= self.tabs.len() {
                return;
            }
            self.working = Some(i);
            let view = self.view(i);
            let t = &mut self.tabs[i];
            let front = i == self.at;
            if !front && (t.hidden.is_none() || !t.loading() && t.due.is_none_or(|d| d > now)) {
                continue;
            }
            let Some(p) = &mut t.page else {
                // A blank tab has nothing to do, and a time left here would wake us over and over.
                t.due = None;
                continue;
            };
            let title = p.title.clone();
            // The first picture comes before further scripts, which may take long.
            if front && !p.shown && p.ready() && !self.covered {
                self.stale[0] = true;
                t.due = None;
                continue;
            }
            let loading = p.loading();
            p.noticed(front && !self.covered);
            let id = t.id;
            let wait = self.busy(i, |p, fonts| p.work(view, fonts)).flatten();
            // The reader may have switched, opened or moved tabs in the meantime.
            let Some(i) = self.tabs.iter().position(|t| t.id == id) else { continue };
            let front = i == self.at;
            let t = &mut self.tabs[i];
            let Some(p) = &mut t.page else { continue };
            // Pages nobody sees all take their turn at the same moment, once a second.
            let rests = !(front && !self.covered || p.scripts_loading() || p.sounds());
            t.due = wait.map(|w| if rests { beat(now + w.max(Duration::from_millis(1))) } else { now + w });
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
                self.act_in(id, Some(act), quiet);
            }
        }
        self.aside = false;
    }

    /// Does what a page asked for when its scripts ran. The reader may have moved or closed tabs before they ended.
    fn act_in(&mut self, tab: u64, act: Option<Act>, background: bool) {
        if let Some(i) = self.tabs.iter().position(|t| t.id == tab) {
            self.act(i, act, background);
        }
    }

    /// Does what the page in tab `i` asked for.
    pub(crate) fn act(&mut self, i: usize, act: Option<Act>, background: bool) {
        if i == self.at {
            self.note = None;
        }
        match act {
            Some(Act::Go { mut request, tab, replace }) => {
                let Some(page) = self.tabs.get(i).and_then(|t| t.page.as_ref()) else { return };
                // A frame may have started the navigation, and then its address is the one that counts.
                let from = request.from.get_or_insert_with(|| page.url.clone()).clone();
                let to = &request.url;
                // A page from the web can't open files from the disk, nor addresses that pretend to be other pages.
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
                        let again = Act::Go { request: request.clone(), tab, replace };
                        let Some(i) = self.let_go(i, move |b, i| b.act(i, Some(again), background)) else { return };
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
            Some(Act::Window(id, order)) => self.order(id, order, background),
            Some(Act::Reload(activated)) => {
                let t = &mut self.tabs[i];
                // Now it is the page itself that asks for its address.
                t.history[t.at].request.from = t.page.as_ref().map(|p| p.url.clone());
                self.reload_in(i, activated);
                self.tabs[i].by_page = true;
            }
            Some(Act::Step(n)) => self.go_in(i, n as isize, false),
            Some(Act::State { url, replace }) => {
                let t = &mut self.tabs[i];
                // The old page no longer changes the history while we wait for the next one.
                if t.pending.is_none() {
                    if replace {
                        t.history[t.at].request = url.into();
                    } else {
                        // The same page going on, such as the next video. A change of the fragment alone is not that yet.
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
            Some(Act::Copy(s)) => self.wants.push(Want::Copy(Load::plain(&s))),
            Some(Act::Full(on)) if i == self.at => {
                if self.full == on {
                    // The reader may have made the window full before, and then only the bar is missing already.
                    self.sign_full(on);
                    self.tell_full(on);
                } else {
                    self.wants.push(Want::Fullscreen);
                }
            }
            Some(Act::Full(_)) => {}
            Some(Act::Note(s)) => self.note = Some(Note { text: s.to_owned(), field: true }),
            Some(Act::Done | Act::Pick(_)) | None => {}
        }
    }

    /// Does what a page wants from a window that it, or the page that opened it, has opened.
    fn order(&mut self, id: u64, order: Order<Request>, background: bool) {
        let known = self.tabs.iter().position(|t| t.id == id);
        match (order, known) {
            (Order::Open(r) | Order::Go(r), _) if !(r.url.is_http() || r.url.to_string() == "about:blank") => rf_engine::forget_tab(if known.is_none() { id } else { 0 }),
            (Order::Open(r), None) => self.add_tab(id, Some(r), !background),
            (Order::Go(r), Some(i)) => {
                let t = &mut self.tabs[i];
                // The empty page a window began with is not worth going back to.
                if t.history.len() == 1 && t.history[0].request.url.scheme == "about" {
                    t.history[0].request = r;
                    self.load(i);
                    self.tabs[i].by_page = true;
                } else {
                    self.open_in(i, r, true);
                }
            }
            (Order::Reload, Some(i)) => self.reload_in(i, false),
            (Order::Focus, Some(i)) if i != self.at => self.switch(i),
            // A script can close its window, but not the whole browser.
            (Order::Close, Some(i)) if self.tabs.len() > 1 => {
                let opener = self.tabs[i].opener.filter(|_| i == self.at);
                self.close(i);
                if let Some(to) = opener.and_then(|o| self.tabs.iter().position(|t| t.id == o)).filter(|_| self.tabs.iter().all(|t| t.id != id)) {
                    self.switch(to);
                }
            }
            _ => {}
        }
    }

    /// Goes to a fragment of the same page.
    fn jump(&mut self, i: usize, request: Request) {
        self.remember(i);
        let t = &mut self.tabs[i];
        let Some(p) = &mut t.page else { return };
        p.url = request.url.clone();
        p.head_for_fragment();
        p.jumped();
        let e = Entry { request, scroll: p.scroll_y(), doc: t.turn };
        t.history.truncate(t.at + 1);
        t.history.push(e);
        t.at += 1;
        self.stale = [true; 2];
    }

    // --- Focus and the bar ---

    pub fn set_focus(&mut self, f: Focus) {
        // An empty tab has nothing else to type in.
        let f = if f == Focus::Page && self.tab().blank() { Focus::Field } else { f };
        self.focus = f;
        (self.own, self.completed) = (String::new(), None);
        if f != Focus::Field && self.popup.as_ref().is_some_and(Popup::is_hints) {
            self.close_list();
        }
        self.stale = [true; 2];
        self.typed = Instant::now();
        if f != Focus::Field
            && let Some(b) = &mut self.bar
        {
            // A forgotten text must not come back the next time someone enters the bar.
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
        self.show_active();
        let t = self.tab();
        let titles: Vec<String> = self.tabs.iter().map(|t| if t.pending.is_some() && !t.by_page { t.url() } else { t.title() }).collect();
        let url = t.url();
        let own = t.page.is_some() && Url::parse(&url).is_some_and(|u| u.is_http() || u.scheme == "file");
        let marked = own.then(|| self.store.marked(&url));
        let t = self.tab();
        let blank = t.blank();
        let look = Look {
            url: &url,
            typing: self.focus == Focus::Field,
            back: t.at > 0,
            forward: t.at + 1 < t.history.len(),
            // Steps rather than a moving bar: an idle wait must not cost a frame.
            loading: t.loading().then(|| if t.pending.is_some() { 0.15 } else if t.page.as_ref().is_some_and(Page::ready) { 0.7 } else { 0.4 }),
            zoom: self.odd_zoom(),
            marked,
            files: (!self.files.is_empty()).then(|| self.portion()),
            tabs: self.tabs.iter().zip(&titles).map(|(t, title)| ui::Tab {
                id: t.id,
                title,
                icon: t.icon.as_ref().and_then(|i| i.1.as_deref()),
                host: t.page.as_ref().map(|p| &p.url).or_else(|| Some(&t.history.first().filter(|_| t.later.is_some())?.request.url)).map(|u| u.host.trim_start_matches("www.").to_owned()).unwrap_or_default(),
                loading: t.loading(),
                blank: t.blank(),
                lost: t.lost,
                slide: t.slide,
            }).collect(),
            at: self.at,
            from: self.from,
            strip: self.strip(),
            ring: if self.focus == Focus::Bar { &self.ring } else { "" },
            window: self.size.0,
            buttons: self.buttons,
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

    /// The zoom, when it is not the usual one.
    fn odd_zoom(&self) -> Option<f32> {
        Some(self.zoomed()).filter(|z| *z != self.settings.zoom)
    }

    fn strip(&self) -> Strip {
        let extra = if self.files.is_empty() { 0.0 } else { 32.0 } + if self.odd_zoom().is_some() { 52.0 } else { 0.0 } + if self.buttons { 64.0 } else { 0.0 };
        self.held.unwrap_or_else(|| Strip::new(self.tabs.len(), self.size.0, extra))
    }

    /// Keeps the first visible tab within reason, and brings a newly active one into view.
    fn show_active(&mut self) {
        let fit = self.strip().fit;
        let now = (self.tab().id, fit);
        if std::mem::replace(&mut self.shown, now) != now {
            self.from = self.from.min(self.at).max((self.at + 1).saturating_sub(fit));
        }
        self.from = self.from.min(self.tabs.len().saturating_sub(fit));
    }

    /// Orders the icons of loaded pages.
    fn order_icons(&mut self) {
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
        let strip = self.strip();
        self.close(i);
        self.held = Some(strip);
    }

    /// The dragged tab follows the mouse, and the ones it passes make room.
    fn drag_tab(&mut self) {
        let Some(d) = &mut self.dragged else { return };
        d.moving |= (self.mouse.0 - d.from).abs() > 5.0;
        let d = *d;
        let Some(at) = self.tabs.iter().position(|t| t.id == d.id).filter(|_| d.moving) else { return };
        let (strip, slid) = (self.strip(), self.sliding());
        let last = (self.from + strip.fit).min(self.tabs.len()) - 1;
        let x = (self.mouse.0 - d.grip - strip.start).clamp(0.0, (last - self.from) as f32 * strip.step());
        let to = self.from + (x / strip.step()).round() as usize;
        let mut tab = self.tabs.remove(at);
        tab.slide = x - (to - self.from) as f32 * strip.step();
        self.tabs.insert(to, tab);
        let (passed, way) = if to > at { (at..to, 1.0) } else { (to + 1..at + 1, -1.0) };
        if !rf_css::sheet::calm() {
            self.tabs[passed].iter_mut().for_each(|t| t.slide += way * strip.step());
        }
        if !slid {
            self.frame = Instant::now();
        }
        (self.at, self.stale[1]) = (to, true);
    }

    /// Whether tabs are on their way to their places. The dragged one waits for the mouse.
    fn sliding(&self) -> bool {
        self.tabs.iter().any(|t| t.slide != 0.0 && self.dragged.is_none_or(|d| d.id != t.id))
    }

    /// The buttons of the bar that the keyboard can reach: those before the address, or those after it.
    fn stops(&self, after: bool) -> Vec<String> {
        let Some(p) = self.bar.as_ref().map(|b| &b.page) else { return vec![] };
        let all: &[&str] = if after { &["star", &format!("x{}", self.tab().id), "new", "zoom", "files", "books", "least", "most", "quit"] } else { &["back", "forward", "reload"] };
        let on = |id: &str| match id {
            "back" => self.can_go(-1),
            "forward" => self.can_go(1),
            "reload" => !self.tab().blank(),
            _ => p.by_id(id).is_some(),
        };
        all.iter().filter(|id| on(id)).map(|id| id.to_string()).collect()
    }

    /// Gives the keyboard to the first button before or after the address, or to the last one.
    fn enter_bar(&mut self, after: bool, last: bool) -> bool {
        let stops = self.stops(after);
        let Some(id) = (if last { stops.last() } else { stops.first() }) else { return false };
        self.set_focus(Focus::Bar);
        self.ring = id.clone();
        true
    }

    /// Tab goes from the page to the buttons before the address, the address, the buttons after it, and back to the page.
    /// Arrows go between the buttons.
    fn bar_key(&mut self, key: &Key) {
        let back = self.mods.shift;
        let (left, right) = (self.stops(false), self.stops(true));
        let before = left.contains(&self.ring);
        let all = [left, right].concat();
        let at = all.iter().position(|id| *id == self.ring);
        match key {
            Key::Left | Key::Right if !all.is_empty() => {
                let step = if *key == Key::Left { all.len() - 1 } else { 1 };
                self.ring = all[at.map_or(0, |i| (i + step) % all.len())].clone();
                self.stale[1] = true;
            }
            Key::Enter => self.push(at.is_some()),
            Key::Text(t) if t == " " => self.push(at.is_some()),
            Key::Tab if before != back => self.enter_field(),
            Key::Tab => {
                self.set_focus(Focus::Page);
                self.page_key(key);
            }
            Key::Escape => self.set_focus(Focus::Page),
            _ => {}
        }
    }

    /// Presses the button that has the keyboard. If it goes away with that, the page gets the keyboard back.
    fn push(&mut self, there: bool) {
        if there {
            self.command(&self.ring.clone(), false);
        }
        if self.focus == Focus::Bar {
            self.refresh_bar();
            if ![self.stops(false), self.stops(true)].concat().contains(&self.ring) {
                self.set_focus(Focus::Page);
            }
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
            // The first click selects the whole address, the next one places the caret.
            "field" if self.focus != Focus::Field => {
                self.last = None;
                if middle { self.close_here(self.at) } else { self.enter_field() }
            }
            "prev" => self.find_step(-1),
            "next" => self.find_step(1),
            "close" => self.close_find(),
            "star" => self.star(),
            "files" => self.toggle_panel(Section::Files),
            "least" => self.wants.push(Want::Minimize),
            "most" => self.wants.push(Want::Maximize),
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

    /// How much of the running downloads is already here. `None` when nothing is running.
    fn portion(&self) -> Option<f32> {
        let all: Vec<_> = self.files.iter().filter(|d| d.is_running()).map(|d| d.progress()).collect();
        let (got, total) = all.iter().fold((0, 0), |a, p| (a.0 + p.0, a.1 + p.1.unwrap_or(0)));
        // Without an announced length the bar stands still, but shows that something is going on.
        let known = all.iter().all(|p| p.1.is_some()) && total > 0;
        (!all.is_empty()).then(|| if known { (got as f32 / total as f32).min(1.0) } else { 0.35 })
    }

    /// A message at the bottom of the window.
    pub fn say(&mut self, text: String) {
        self.note = Some(Note { text, field: false });
        self.refresh_status();
    }

    /// Adds the current page to the bookmarks or removes it from them.
    fn star(&mut self) {
        let Some(p) = self.page().filter(|p| p.url.is_http() || p.url.scheme == "file") else { return };
        let (url, title) = (p.url.to_string(), p.title.clone());
        let on = !self.store.marked(&url);
        self.store.mark(&url, on.then_some(&title));
        self.refresh_panel();
        self.stale[1] = true;
        self.say(if on { "Bookmark added" } else { "Bookmark removed" }.into());
    }

    // --- Zoom and find ---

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
        let Some((k, _)) = self.page().and_then(|p| p.loupe) else { return self.tab().zoom };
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

    /// Saves the PDF file in the tab.
    fn save_file(&mut self) -> bool {
        let act = self.page_mut().and_then(|p| p.save_paper());
        let any = act.is_some();
        if any {
            self.act(self.at, act, false);
        }
        any
    }

    fn search(&mut self) {
        let query = self.query.clone();
        self.found = self.page_mut().map_or((0, 0), |p| p.find(&query));
        self.refresh_find();
    }

    /// More of the text may have come since it was searched.
    fn recount(&mut self) {
        if self.find.is_none() || self.query.is_empty() {
            return;
        }
        let now = self.page().map_or(self.found, |p| p.found());
        if self.found.1 == 0 && now.1 > 0 {
            // The first match is what the reader wants to see.
            self.find_step(0);
        } else if now != self.found {
            self.found = now;
            self.refresh_find();
        }
    }

    fn find_step(&mut self, step: isize) {
        self.found = self.page_mut().map_or((0, 0), |p| p.find_step(step));
        self.refresh_find();
    }

    fn refresh_find(&mut self) {
        let w = 360.0_f32.min(self.size.0);
        let rect = Rect::new((self.size.0 - w - 8.0).max(0.0), self.top() + 4.0, w, 44.0);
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

    pub(crate) fn layer(&self) -> Layer {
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

    /// The page of a layer, and the mouse in its coordinates.
    pub(crate) fn target(&mut self, l: Layer) -> Option<(&mut Page, (f32, f32))> {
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

    /// Like `target`, for what may run the page's scripts.
    pub(crate) fn reach<T>(&mut self, l: Layer, f: impl FnOnce(&mut Page, (f32, f32)) -> T) -> Option<T> {
        let (_, at) = self.target(l)?;
        if l == Layer::Page && !self.tab().blank() {
            return self.busy(self.at, |p, _| f(p, at));
        }
        self.target(l).map(|(p, at)| f(p, at))
    }

    /// Whether what the mouse does in the layer `l` has to wait for the end of a script.
    pub(crate) fn waits(&self, l: Layer) -> bool {
        self.held(self.at) && (l == Layer::Page || l == Layer::List && self.popup.as_ref().is_some_and(Popup::is_of_page))
    }

    /// Whether the keyboard belongs to a page whose script is running.
    fn keys_wait(&self) -> bool {
        self.held(self.at) && self.focus == Focus::Page && self.popup.as_ref().is_none_or(Popup::is_of_page)
    }

    /// Whether the key can be taken even during a layout: it scrolls, or it waits for the page and not for the browser.
    pub fn can_glance_key(&self, key: &Key) -> bool {
        self.keys_wait() && !self.is_shortcut(key)
    }

    /// Repeats an action after the script, with the mouse where it was.
    pub(crate) fn redo(&mut self, f: impl FnOnce(&mut Browser) + 'static) {
        let was = (self.mouse, self.mods);
        self.put_off(move |b| {
            let now = (b.mouse, b.mods);
            (b.mouse, b.mods) = was;
            b.aimed = false;
            f(b);
            (b.mouse, b.mods) = now;
            b.rest = Some(Instant::now());
        });
    }

    /// Whether a button of the mouse is down and moves something.
    pub(crate) fn is_dragging(&self) -> bool {
        self.grabbed.is_some() || self.carried.is_some() || self.dragged.is_some()
    }

    pub(crate) fn mark(&mut self, l: Layer) {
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
        if self.mouse != to {
            self.latched = None;
        }
        self.mouse = to;
        if self.hauls() {
            return self.haul_over();
        }
        self.drag_tab();
        if self.full && self.popup.is_none() {
            let near = (0.0..if self.peek { self.top() + 8.0 } else { 3.0 }).contains(&to.1);
            if std::mem::replace(&mut self.peek, near) != near {
                self.stale = [true; 2];
            }
        }
        if self.held.is_some() && !(0.0..ui::BAR).contains(&to.1) {
            (self.held, self.stale[1]) = (None, true);
        }
        let now = self.grabbed.unwrap_or_else(|| self.layer());
        let held = self.held(self.at);
        for l in [Layer::Bar, Layer::Find, Layer::List, Layer::Page] {
            // What lies under the mouse is looked up after the script, unless the page's scrollbar is being pulled.
            if l == Layer::Page && held && !self.page().is_some_and(Page::pulled) {
                self.rest = Some(Instant::now());
                continue;
            }
            if self.reach(l, |p, at| p.moved((l == now).then_some(at))) == Some(true) {
                self.mark(l);
            }
        }
        self.start_haul();
        if self.hauls() {
            return;
        }
        let wait = now == Layer::Bar && self.grabbed.is_none() && self.tip_text().is_some();
        self.tip = if wait { (Some(Instant::now() + TIP).filter(|_| !self.tip.1), self.tip.1) } else { (None, false) };
        if now == Layer::List && self.grabbed.is_some() && self.popup.as_ref().is_some_and(Popup::is_colors) {
            self.colors_changed();
        }
        self.refresh_status();
    }

    /// What the button or the tab under the mouse is: its name, something quieter, and where it begins.
    fn tip_text(&mut self) -> Option<(String, String, f32)> {
        let over = self.bar.as_mut()?.page.node_at(self.mouse);
        let p = &self.bar.as_ref()?.page;
        let mut id = if self.focus == Focus::Bar { &*self.ring } else { over.and_then(|n| p.id_of(n))? };
        let named = |name: &str, keys: &str| Some((name.to_owned(), keys.to_owned()));
        let tab = id.strip_prefix('t').and_then(|s| s.parse::<u64>().ok()).and_then(|id| self.tabs.iter().find(|t| t.id == id));
        let (text, more) = match id {
            "back" if self.can_go(-1) => named("Back", "Alt+Left"),
            "forward" if self.can_go(1) => named("Forward", "Alt+Right"),
            "reload" => if self.tab().loading() { named("Stop", "Esc") } else { named("Reload", "Ctrl+R") },
            "new" => named("New tab", "Ctrl+T"),
            "star" => named(if self.page().is_some_and(|p| self.store.starred(&p.url.to_string())) { "Remove bookmark" } else { "Bookmark this page" }, "Ctrl+D"),
            "files" => named("Downloads", "Ctrl+J"),
            "books" => named("Menu", ""),
            "zoom" => named("Back to the usual size", "Ctrl+0"),
            "least" => named("Minimize", ""),
            "most" => named("Maximize", ""),
            "quit" => named("Close window", "Ctrl+Q"),
            _ if self.focus == Focus::Bar => named("Close tab", "Ctrl+W"),
            // The whole title, which a tab rarely has room for.
            _ => {
                let t = tab.or_else(|| Some(self.tab()).filter(|_| id == "field" && self.focus != Focus::Field))?;
                id = if tab.is_some() { id } else { "field" };
                Some((t.title(), ui::site(&t.url()).unwrap_or_default())).filter(|_| !t.blank())
            }
        }?;
        Some((text, more, p.window_rect(p.by_id(id)?)?.x0))
    }

    /// How much room a text takes in a note.
    pub(crate) fn note_width(&self, s: &str) -> f32 {
        let spec = Spec { families: &["system-ui".into()], size: 12.0, weight: 400, italic: false, ..Spec::default() };
        if s.is_empty() { 0.0 } else { self.fonts.width(s, &spec) + 8.0 }
    }

    /// The address of the link under the mouse, the message next to a field, or the name of a button.
    pub(crate) fn refresh_status(&mut self) {
        if self.glancing() {
            return;
        }
        let (size, top, zoom) = (self.size, self.top(), self.tab().zoom);
        let named = !self.hauls() && self.tip.1 || self.focus == Focus::Bar && self.popup.is_none();
        let tip = if named { self.tip_text() } else { None };
        let page = self.tabs[self.at].page.as_ref();
        let link = || page.filter(|_| self.popup.is_none()).and_then(Page::hovered_link).map(|u| u.to_string());
        let old = self.status.as_ref().map(|o| (o.html.clone(), o.rect));
        // The sign of a full screen comes before everything, so that a page can't cover it.
        let sign = self.sign.as_ref().map(|s| s.1.clone());
        let carried = self.haul.as_ref().map(|h| h.label());
        let held = carried.is_some();
        let text = sign.clone().or_else(|| carried.unwrap_or_else(|| self.note.as_ref().map(|n| n.text.clone()).or_else(link))).map(|t| (t, String::new(), None));
        if let Some((text, more, under)) = text.or(tip.map(|(text, more, x)| (text, more, Some(x)))) {
            let width = |s: &str| self.note_width(s);
            let w = (width(&text) + width(&more) + 13.0).min(size.0 * 0.6).ceil();
            let field = page.filter(|_| self.note.as_ref().is_some_and(|n| n.field)).and_then(Page::focus_rect);
            let (x, y) = match field {
                _ if sign.is_some() => ((size.0 - w) / 2.0, top + 24.0),
                _ if held => ((self.mouse.0 + 14.0).min(size.0 - w - 4.0).max(0.0), (self.mouse.1 + 12.0).min(size.1 - ui::NOTE - 4.0)),
                _ if let Some(x) = under => (x.min(size.0 - w - 8.0).max(8.0), top + 4.0),
                Some(r) => ((r.x0 * zoom).min(size.0 - w).max(0.0), (r.y1 * zoom + top + 4.0).clamp(top, size.1 - ui::NOTE)),
                // The label makes way for the mouse by going to the other side of the window.
                None => (if self.mouse.0 < w + 30.0 && self.mouse.1 > size.1 - 60.0 { size.0 - w - 8.0 } else { 8.0 }, size.1 - ui::NOTE - 8.0),
            };
            Overlay::show(&mut self.status, ui::bubble(&text, &more), Rect::new(x, y, w, ui::NOTE));
        } else {
            self.status = None;
        }
        if self.status.as_ref().map(|o| (&o.html, o.rect)) != old.as_ref().map(|o| (&o.0, o.1)) {
            self.stale[0] = true;
        }
    }

    /// A press of the left or the middle button.
    pub fn press(&mut self, middle: bool) {
        self.press_now(middle, false);
    }

    /// `late` is a press that had to wait for a script. The keyboard has followed it already, and may be elsewhere by now.
    fn press_now(&mut self, middle: bool, late: bool) {
        // Whoever got the last thing never said that it had it.
        self.haul_end(0);
        let l = self.layer();
        if self.asks() && l == Layer::Page {
            return;
        }
        if self.waits(l) && !(l == Layer::Page && self.target(l).is_some_and(|(p, at)| p.on_bar(at))) {
            // The keyboard follows the click at once. The keys after it wait as well, and shortcuts don't have to.
            if l == Layer::Page {
                self.set_focus(Focus::Page);
            }
            self.redo(move |b| b.press_now(middle, true));
            self.aimed = true;
            return;
        }
        self.aimed = false;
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
            // A click beside a popup only closes it. Suggestions must not take the click, because they open by themselves during typing.
            let own = p.is_hints();
            self.close_list();
            if !own {
                return;
            }
        }
        self.grabbed = Some(l);
        (self.tip, self.pressed) = ((None, false), self.id_under(l));
        self.touch();
        let was_typing = self.focus == Focus::Field;
        match l {
            Layer::Page if !late => self.set_focus(Focus::Page),
            Layer::Find => self.set_focus(Focus::Find),
            _ => {}
        }
        let mods = self.mods;
        if middle {
            self.reach(l, Page::press_middle);
            return self.mark(l);
        }
        let Some((p, at)) = self.target(l) else { return };
        if l == Layer::Bar {
            let id = p.node_at(at).and_then(|n| p.id_of(n));
            let (on_field, empty) = (id == Some("field"), empty(id));
            let strip = self.strip();
            let own = if on_field && !was_typing && strip.apart.is_none() { Some(self.tab().id) } else { None };
            let Some((p, _)) = self.target(l) else { return };
            let id = p.node_at(at).and_then(|n| p.id_of(n));
            let tab = own.or_else(|| id?.strip_prefix('t')?.parse::<u64>().ok());
            // While an address is being typed, dragging over it selects text.
            self.carried = (!(on_field && was_typing)).then_some(self.mouse);
            // The only tab has nowhere else to go, so it carries the window like the rest of the bar.
            if let Some(i) = self.tabs.iter().position(|t| Some(t.id) == tab).filter(|_| self.tabs.len() > 1) {
                let x = strip.start + (i.saturating_sub(self.from)) as f32 * strip.step();
                (self.dragged, self.carried) = (Some(Drag { id: self.tabs[i].id, from: self.mouse.0, grip: self.mouse.0 - x, moving: false }), None);
                if i != self.at {
                    self.switch(i);
                    // This click has done its work and must not open the address too.
                    self.pressed = None;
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
        let tab = self.tab().id;
        let act = if around { None } else { self.reach(l, |p, at| p.press(at, clicks, mods)).flatten() };
        if (start || l != Layer::Page) && let Some((p, _)) = self.target(l) {
            p.fasten();
        }
        self.touchpad.stop();
        self.mark(l);
        if l == Layer::Page {
            self.act_in(tab, act, false);
        } else if l == Layer::List && self.popup.as_ref().is_some_and(Popup::is_colors) {
            self.colors_changed();
        }
        self.typed = now;
    }

    /// The right button opens a menu for what is under it. An empty part of the bar has the window's own menu.
    pub fn press_right(&mut self) {
        if self.asks() {
            return;
        }
        if self.waits(self.layer()) {
            return self.redo(Browser::press_right);
        }
        self.close_list();
        self.note = None;
        self.tip = (None, false);
        let (l, typing) = (self.layer(), self.focus == Focus::Field);
        let ours = l != Layer::Page || self.tab().blank();
        let Some((p, at)) = self.target(l) else { return };
        let node = p.node_at(at);
        let id = node.and_then(|n| p.id_of(n)).unwrap_or_default().to_owned();
        let editable = node.is_some_and(|n| p.document().is_editable(n));
        if ours && editable {
            // A click puts the caret there, but keeps the text that is already selected.
            if !p.has_selection() {
                self.press(false);
                self.release(false);
                self.last = None;
            }
            return self.field_menu(self.mouse);
        }
        match l {
            Layer::Bar if empty(Some(&*id).filter(|s| !s.is_empty())) => self.wants.push(Want::WindowMenu),
            Layer::Bar if id == "field" && !typing => {
                self.enter_field();
                self.field_menu(self.mouse);
            }
            Layer::Bar => {
                if let Some(tab) = id.strip_prefix(['t', 'x']).and_then(|s| s.parse().ok()).or_else(|| Some(self.tab().id).filter(|_| id == "star")) {
                    self.tab_menu(tab, Some(self.mouse));
                }
            }
            Layer::Page if !ours => {
                self.set_focus(Focus::Page);
                let mods = self.mods;
                match self.reach(l, |p, at| p.press_right(at, mods)).flatten() {
                    Some(under) => self.page_menu(under, self.mouse),
                    None => self.righted = true,
                }
                self.stale[0] = true;
            }
            _ => {}
        }
    }

    /// The release of the right button belongs to a page that has taken the press.
    pub fn release_right(&mut self) {
        if self.waits(Layer::Page) {
            return self.redo(Browser::release_right);
        }
        if std::mem::take(&mut self.righted) {
            let mods = self.mods;
            self.reach(Layer::Page, |p, at| p.release_right(at, mods));
            self.stale[0] = true;
        }
    }

    /// The press is over without a click: something else has the mouse now.
    pub(crate) fn forget_press(&mut self) {
        (self.grabbed, self.pressed, self.carried, self.dragged, self.last) = (None, None, None, None, None);
    }

    /// Gives the selected text to the system, in case the reader wants to paste it with the middle button.
    fn tell_marked(&mut self) {
        if let Some(p) = self.focused_page().filter(|p| p.has_selection()) {
            let text = p.selected_text();
            if !text.is_empty() {
                self.wants.push(Want::Mark(text));
            }
        }
    }

    /// The identifier of what lies under the mouse on a layer of the interface.
    pub(crate) fn id_under(&mut self, l: Layer) -> Option<String> {
        let (p, at) = self.target(l).filter(|_| l != Layer::Page)?;
        p.node_at(at).and_then(|n| p.id_of(n)).map(str::to_owned)
    }

    pub fn release(&mut self, middle: bool) {
        if self.hauls() {
            self.haul_drop();
            return;
        }
        if self.aimed || self.grabbed.is_some_and(|l| self.waits(l)) && !self.page().is_some_and(Page::pulled) {
            return self.redo(move |b| b.release(middle));
        }
        let dragged = self.dragged.take().is_some_and(|d| d.moving);
        if dragged {
            (self.frame, self.stale[1]) = (Instant::now(), true);
            if rf_css::sheet::calm() {
                self.tabs.iter_mut().for_each(|t| t.slide = 0.0);
            }
        }
        self.carried = None;
        let Some(l) = self.grabbed.take() else { return };
        let (mods, pressed, tab) = (self.mods, self.pressed.take().filter(|_| !dragged), self.tab().id);
        let same = self.id_under(l).filter(|id| Some(id) == pressed.as_ref());
        let done = self.reach(l, |p, at| {
            let (node, act) = p.release(at, mods, middle);
            (act, node.and_then(|n| p.id_of(n)).map(str::to_owned))
        });
        let Some((act, id)) = done else { return };
        // A popup's own click may begin on one part of a row and end on another.
        let id = if l == Layer::List { id.or(same) } else { same };
        self.mark(l);
        self.tell_marked();
        if middle && act.is_none() && self.reach(l, Page::aim).unwrap_or(false) {
            if l == Layer::Page {
                self.set_focus(if self.tab().blank() { Focus::Field } else { Focus::Page });
            }
            return self.wants.push(Want::PasteMarked);
        }
        match (l, id) {
            (Layer::Page, _) => {
                self.aside = middle || mods.ctrl;
                self.act_in(tab, act, middle || mods.ctrl);
            }
            (Layer::List, id) => {
                if let Some(id) = id {
                    self.popup_click(&id, middle);
                }
                // A click beside the fields of a popup doesn't take the keyboard from them.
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

    /// The wheel or the touchpad. `smooth` means a movement that is already smooth by itself.
    pub fn wheel(&mut self, dx: f32, dy: f32, smooth: bool) {
        if self.mods.ctrl {
            // A gesture that has begun to zoom the page goes on doing so.
            if self.pinched.is_none() && dy != 0.0 && self.layer() == Layer::Page && !self.asks() && self.target(Layer::Page).is_some_and(|(p, at)| p.takes_zoom(at, dy)) {
                return self.mark(Layer::Page);
            }
            return if smooth { self.stretch(dy) } else if dy != 0.0 { self.zoom_at_mouse(if dy < 0.0 { 1 } else { -1 }) };
        }
        self.unpinch();
        let l = self.layer();
        if l == Layer::Page {
            if self.asks() {
                return;
            }
            self.close_list();
        }
        if l == Layer::Bar && dx + dy != 0.0 {
            // Tabs that don't fit come into view.
            self.from = if dx + dy < 0.0 { self.from.saturating_sub(1) } else { self.from + 1 };
            return self.mark(l);
        }
        let (dx, dy) = if self.mods.shift && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
        let idle = !self.gliding();
        let latched = l == Layer::Page && self.is_latched();
        let moved = if latched {
            // Nothing that the page still has to do or to say can change this any more, so nothing comes before it.
            self.target(l).map(|(p, _)| (p.scroll_on(dx, dy, smooth), true))
        } else {
            // The page may listen for the wheel and take its time, and the next movements don't wait for that.
            self.reach(l, |p, at| {
                let was = p.heading();
                let moved = if smooth { p.scroll_now(at, dx, dy) } else { p.wheel(at, dx, dy) };
                (moved, p.heading() != was)
            })
        };
        let Some((moved, own)) = moved else { return };
        if l == Layer::Page && own {
            self.latched = Some(Instant::now());
        }
        if l == Layer::Page && (latched || self.held(self.at)) {
            let old = self.meanwhile.wheeled.replace((dx, dy));
            if let Some(d) = old {
                self.meanwhile.wheeled = Some((d.0 + dx, d.1 + dy));
            } else {
                self.put_off(|b| {
                    let (dx, dy) = b.meanwhile.wheeled.take().unwrap_or_default();
                    b.reach(Layer::Page, |p, at| p.hear_wheel(at, dx, dy));
                });
            }
        }
        if smooth {
            self.slid = moved;
            self.rest = Some(Instant::now() + STILL);
        }
        if idle {
            self.frame = Instant::now();
        }
        self.scrolled |= l == Layer::Page;
        self.mark(l);
        self.refresh_status();
    }

    /// Whether the wheel belongs to the page itself. Chrome, too, forgets it after half a second without a movement.
    pub fn is_latched(&self) -> bool {
        self.latched.is_some_and(|t| t.elapsed() < Duration::from_millis(500))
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
                && self.reach(Layer::Page, |p, at| !p.scroll_now(at, x, 0.0)) == Some(true)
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
            let rect = Rect::new(if back { slide } else { self.size.0 - 40.0 - slide }, (self.top() + self.size.1) / 2.0 - 20.0, 40.0, 40.0);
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
        let latched = l == Layer::Page && self.is_latched();
        self.latched = None;
        if let Some(v) = roll.filter(|_| std::mem::take(&mut self.slid) && !self.mods.ctrl)
            && let Some((p, at)) = self.target(l)
            && p.fling(if latched { NOWHERE } else { at }, if v.0 == 0.0 && shift { (v.1, 0.0) } else { v })
        {
            self.frame = now;
        }
    }

    pub fn cursor(&mut self) -> Cursor {
        if let Some(h) = &self.haul {
            return if h.effect == 0 { Cursor::NotAllowed } else { Cursor::Grabbing };
        }
        let l = self.grabbed.unwrap_or_else(|| self.layer());
        self.target(l).map_or(Cursor::Default, |(p, _)| p.cursor())
    }

    pub fn left_window(&mut self) {
        if self.grabbed.is_none() && !self.hauls() {
            self.moved((-1.0, -1.0));
        }
    }

    /// An action of the user renews the page's limit of downloads and clears the warning about closing.
    pub(crate) fn touch(&mut self) {
        self.tab_mut().files = 0;
        self.warned = false;
    }

    // --- Keyboard ---

    pub fn key(&mut self, key: Key) {
        if self.keys_wait() && !self.is_shortcut(&key) {
            let (mods, idle) = (self.mods, !self.gliding());
            if self.pinched.is_none() && self.page_mut().is_some_and(|p| p.key_ahead(&key, mods)) {
                self.typed = Instant::now();
                if idle {
                    self.frame = self.typed;
                }
                self.stale[0] = true;
                return self.redo(move |b| _ = b.busy(b.at, |p, _| p.hear_key(&key, mods)));
            }
            return self.redo(move |b| b.key(key));
        }
        if key == Key::Escape && self.hauls() {
            return self.haul_end(0);
        }
        self.unpinch();
        self.typed = Instant::now();
        self.note = None;
        if !(self.mods.ctrl && key == Key::Text("w".into())) {
            self.touch();
        }
        self.need_field();
        // An open list is part of the page and takes the whole keyboard, while other popups give way to shortcuts.
        if self.popup.as_ref().is_some_and(Popup::is_select) {
            self.popup_key(&key);
        } else if !self.shortcut(&key) && !self.popup_key(&key) {
            match self.focus {
                Focus::Field => self.field_key(&key),
                Focus::Find => self.find_key(&key),
                Focus::Page => self.page_key(&key),
                Focus::Bar => self.bar_key(&key),
            }
        }
        self.refresh_status();
    }

    /// The release of a key. Only the page's scripts care.
    pub fn key_up(&mut self, key: &Key) {
        if self.keys_wait() {
            let key = key.clone();
            return self.redo(move |b| b.key_up(&key));
        }
        let mods = self.mods;
        if self.focus == Focus::Page {
            self.busy(self.at, |p, _| p.key_up(key, mods));
        }
    }

    /// Whether the key may be a shortcut of the browser, which doesn't wait for a page.
    fn is_shortcut(&self, key: &Key) -> bool {
        self.mods.ctrl || self.mods.alt || *key == Key::Menu || matches!(key, Key::Text(t) if t.len() > 1 && t.starts_with('F'))
    }

    /// The browser's shortcuts. They come first, so that a page can't take them over.
    fn shortcut(&mut self, key: &Key) -> bool {
        let Mods { ctrl, shift, alt } = self.mods;
        let n = self.tabs.len();
        match key {
            Key::Text(t) if ctrl && !alt => match (t.as_str(), shift) {
                ("t", false) => self.new_tab(None, true),
                ("t", true) => self.reopen(),
                ("w", _) => self.close(self.at),
                ("q", _) => self.quit = self.may_quit(),
                ("n", _) => self.wants.push(Want::NewWindow),
                ("l" | "k", _) => self.enter_field(),
                ("r", _) => self.reload(),
                ("f", _) => self.open_find(),
                ("s", _) => return self.save_file(),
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
                    let (stopped, own) = p.carry(if t == "x" { "cut" } else { "copy" }, &Load::default());
                    let load = if stopped { own } else { Load::plain(&p.selected_text()) };
                    if load.texts.iter().any(|t| !t.1.is_empty()) {
                        if t == "x" && !stopped {
                            p.cut();
                        }
                        self.wants.push(Want::Copy(load));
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
            Key::Menu => self.menu_by_key(),
            Key::Text(t) if t == "F10" && shift => self.menu_by_key(),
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

    /// The page being typed in: the bar, find, or the page from the web.
    pub fn focused_page(&mut self) -> Option<&mut Page> {
        if self.popup.as_ref().is_some_and(Popup::types) {
            return self.list.as_mut().map(|o| &mut o.page);
        }
        match self.focus {
            Focus::Field => self.field_mut().map(|o| &mut o.page),
            Focus::Find => self.find.as_mut().map(|o| &mut o.page),
            Focus::Page => self.page_mut(),
            Focus::Bar => None,
        }
    }

    /// After every change of the text in the focused field.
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

    /// The user may type before the first frame of a new tab, when its field isn't there yet.
    fn need_field(&mut self) {
        if self.focus == Focus::Field && self.field().is_none() {
            self.refresh_bar();
        }
    }

    pub fn paste(&mut self, load: Load) {
        self.write(move |p| _ = p.paste(&load));
    }

    /// Text from an input method.
    pub fn insert(&mut self, text: &str) {
        let text = text.to_owned();
        self.write(move |p| _ = p.insert(&text));
    }

    fn write(&mut self, how: impl FnOnce(&mut Page) + 'static) {
        if self.keys_wait() {
            // Boxed, because the type would hold itself otherwise.
            let how: Box<dyn FnOnce(&mut Page)> = Box::new(how);
            return self.redo(move |b| b.write(how));
        }
        self.typed = Instant::now();
        self.need_field();
        if self.focus == Focus::Page && !self.popup.as_ref().is_some_and(Popup::types) {
            self.busy_seen(how);
        } else if let Some(p) = self.focused_page() {
            how(p);
        }
        self.typed_field();
    }

    /// The text of the address field was changed at once and not by a key.
    pub(crate) fn typed_field(&mut self) {
        self.completed = None;
        self.own = self.field().map(|b| b.page.text_in("field")).unwrap_or_default();
        self.typed_in();
    }

    fn field_key(&mut self, key: &Key) {
        let mods = self.mods;
        match key {
            Key::Enter => {
                let text = self.field().map(|b| b.page.text_in("field")).unwrap_or_default();
                if let Some(u) = self.completed.take().or_else(|| ui::address(&text, self.engine())) {
                    if mods.alt { self.new_tab(Some(u.into()), true) } else { self.open(u.into()) }
                }
            }
            Key::Escape if self.tab().blank() => self.leave(),
            Key::Escape => self.set_focus(Focus::Page),
            Key::Tab => _ = self.enter_bar(!mods.shift, mods.shift) || self.enter_bar(true, false),
            _ => {
                let text = |b: &Browser| b.field().map(|b| b.page.text_in("field"));
                let old = text(self);
                if let Some(b) = self.field_mut() {
                    b.page.key(key, mods);
                }
                let new = text(self);
                // Moving the caret alone doesn't open the suggestions.
                if new == old {
                    return self.mark_field();
                }
                let new = new.unwrap_or_default();
                // Only writing on is completed, so that deleting really deletes.
                let on = matches!(key, Key::Text(t) if new.strip_prefix(&*self.own) == Some(t));
                (self.own, self.completed) = (new, None);
                if on {
                    self.complete();
                }
                self.typed_in();
            }
        }
    }

    /// Writes the rest of a known site after the typed text. It stays selected, so the next letter replaces it.
    fn complete(&mut self) {
        let Some((url, rest)) = self.store.complete(&self.own) else { return };
        self.completed = Some(url);
        if let Some(p) = self.field_mut().map(|b| &mut b.page) {
            p.paste(&Load::plain(&rest));
            for _ in rest.chars() {
                p.key(&Key::Left, Mods { shift: true, ..Mods::default() });
            }
        }
    }

    /// Opens the text from the clipboard as if it had been typed.
    pub fn go_to(&mut self, text: &str) {
        if let Some(u) = ui::address(&text.split_whitespace().collect::<Vec<_>>().join(" "), self.engine()) {
            self.open(u.into());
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
        let tab = self.tab().id;
        let act = self.busy_seen(|p| p.key(key, mods)).flatten();
        if idle {
            self.frame = Instant::now();
        }
        match (&act, key) {
            (None, Key::Tab) if !mods.ctrl => if !self.enter_bar(mods.shift, mods.shift) {
                self.enter_field();
            },
            (None, Key::Escape) if self.find.is_some() => self.close_find(),
            (None, Key::Escape) if self.tab().loading() => self.stop(),
            _ => {
                self.aside = mods.ctrl;
                self.act_in(tab, act, mods.ctrl);
            }
        }
    }

    // --- Time ---

    fn gliding(&self) -> bool {
        self.page().is_some_and(Page::gliding) || self.list.as_ref().is_some_and(|l| l.page.gliding())
    }

    /// How far beyond the page's edge the mouse went while selecting text. The page then scrolls that way.
    fn pull(&self) -> f32 {
        if !self.page().is_some_and(Page::selecting) {
            return 0.0;
        }
        (self.mouse.1 - self.size.1 + 8.0).max(0.0) + (self.mouse.1 - self.top()).min(0.0)
    }

    /// Whether something the reader did isn't on the screen yet, whatever the page itself has to show.
    pub fn owes_reader(&self) -> bool {
        self.scrolled || self.gliding() || self.stale[1]
    }

    pub fn is_covered(&self) -> bool {
        self.covered
    }

    /// The window went out of sight or came back. A film that rested wakes up when it is painted.
    pub fn cover(&mut self, on: bool) {
        self.covered = on;
        self.stale[0] |= !on;
        // The scripts of the page hear about it at once.
        self.tabs[self.at].due = Some(Instant::now());
        self.feed();
    }

    /// Whether a new frame has to be shown. Nobody sees a covered window, so what has changed waits until it is uncovered.
    pub fn needs_draw(&self) -> bool {
        !self.covered && (self.stale != [false; 2] || self.sliding() || self.gliding() || self.pull() != 0.0 || !self.in_script() && self.page().is_some_and(|p| p.wants_frame() && p.ready()))
    }

    /// When the pixels that only make the next frame faster go away.
    fn spare_until(&self) -> Option<Instant> {
        self.frames[0].heavy().then(|| self.frame + SPARE)
    }

    /// When to wake the browser if nothing else happens.
    pub fn wake_at(&self) -> Option<Instant> {
        let sleep = self.tabs.iter().filter(|t| !t.loading()).filter_map(|t| t.hidden).min().map(|h| h + SLEEP);
        let refresh = self.tabs.iter().filter_map(|t| t.refresh.as_ref()).map(|r| r.0).min();
        let scripts = self.tabs.iter().enumerate().filter(|(i, t)| *i == self.at || t.hidden.is_some()).filter_map(|(_, t)| t.due).min();
        let now = Instant::now();
        // A background tab doesn't move the picture, so only the visible one wakes us. What moves already is drawn when the screen
        // asks for a frame, and an alarm for "now" would only spin until then.
        let moves = self.page().filter(|p| p.ready() && !self.covered).and_then(Page::moves_in).filter(|d| !d.is_zero()).map(|d| now + d);
        [sleep, refresh, scripts, moves, (self.flooded || self.is_behind()).then_some(now), self.next_blink(now), self.store.wake_at(), self.saving.map(|s| s.0), self.rest, self.tip.0, self.sign.as_ref().map(|s| s.0), self.haul_wakes(), self.pinched, self.spare_until()].into_iter().flatten().min()
    }

    fn next_blink(&self, now: Instant) -> Option<Instant> {
        let page = match self.focus {
            _ if self.popup.as_ref().is_some_and(Popup::types) => self.list.as_ref().map(|o| &o.page),
            Focus::Field => self.field().map(|o| &o.page),
            Focus::Find => self.find.as_ref().map(|o| &o.page),
            Focus::Page => self.page(),
            Focus::Bar => None,
        };
        let typing = page.is_some_and(Page::typing);
        let n = (now - self.typed).as_millis() / BLINK.as_millis() + 1;
        // After ten seconds the caret stays lit, so that an idle window doesn't wake the processor.
        (typing && n <= 20).then(|| self.typed + BLINK * n as u32)
    }

    /// Results from the network and work that depends on the clock.
    pub fn tick(&mut self, now: Instant) {
        self.catch_up_anew();
        self.receive();
        self.offer_login();
        self.sleep(now);
        if self.spare_until().is_some_and(|t| now >= t) {
            self.frames[0].rest();
        }
        self.store.tick(now, self.loader.client());
        self.follow_files(now);
        // The finished page is already on the screen, so we give back what loading alone was using.
        let t = &mut self.tabs[self.at];
        let ready = t.fresh && !t.loading() && !self.stale[0];
        if ready {
            t.fresh = false;
            t.page.iter().for_each(Page::lighten);
        }
        if ready || t.page.as_ref().is_some_and(Page::rested) {
            system::trim_memory();
        }
        if self.owed && !self.scrolled && !self.in_script() {
            self.page_frame();
        }
        self.run_scripts(now);
        if self.pinched.is_some_and(|p| p <= now) {
            self.unpinch();
        }
        if self.rest.is_some_and(|r| r <= now) {
            self.rested();
        }
        if self.sign.as_ref().is_some_and(|s| s.0 <= now) {
            self.sign = None;
            self.refresh_status();
        }
        self.haul_tick(now);
        if self.tip.0.is_some_and(|t| t <= now) {
            self.tip = (None, true);
            self.refresh_status();
        }
        if let Some(i) = self.tabs.iter().position(|t| t.refresh.as_ref().is_some_and(|r| r.0 <= now)) {
            let (_, url) = self.tabs[i].refresh.take().unwrap();
            // Reloading the same page keeps the place where one was reading.
            let t = &self.tabs[i];
            if t.history[t.at].request.url == url {
                self.remember(i);
                self.load(i);
            } else {
                let (from, refer) = (t.page.as_ref().map(|p| p.url.clone()), t.page.as_ref().map(|p| p.refer).unwrap_or_default());
                self.open_in(i, Request { from, refer, ..url.into() }, true);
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
            Focus::Bar => None,
        } && p.blink != on
        {
            p.blink = on;
            self.stale[usize::from(bar)] |= p.typing();
        }
    }

    /// Moves smooth scrolling on by `dt` seconds.
    fn advance(&mut self, dt: f32) {
        if self.sliding() {
            let held = self.dragged.map(|d| d.id);
            for t in self.tabs.iter_mut().filter(|t| Some(t.id) != held) {
                t.slide *= (-18.0 * dt).exp();
                if t.slide.abs() < 0.5 {
                    t.slide = 0.0;
                }
            }
            self.stale[1] = true;
        }
        if let Some(l) = self.list.as_mut().filter(|l| l.page.gliding()) {
            l.page.tick(dt);
            if !l.page.gliding() {
                l.page.moved_again();
            }
            self.stale[0] = true;
        }
        let t = &mut self.tabs[self.at];
        if let Some(p) = t.page.as_mut().filter(|p| p.gliding()) {
            p.tick(dt);
            self.stale[0] = true;
            if !p.gliding() {
                // Something else may lie under the still mouse now. The page hears about it after this picture: its scripts
                // would hold the picture up, and whoever draws holds the window.
                self.rest = Some(Instant::now());
            }
        }
    }

    /// Scrolls the page while the mouse selects text beyond its edge. Its scripts hear about it, so not in the middle of drawing.
    fn follow_pull(&mut self) {
        let pull = self.pull();
        if pull != 0.0 {
            let dt = self.frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
            self.reach(Layer::Page, |p, at| p.scroll_now(at, 0.0, pull * 12.0 * dt));
            self.moved(self.mouse);
            self.stale[0] = true;
        }
    }

    /// Ends smooth movements at once, for repeatable screenshots.
    pub fn settle(&mut self) {
        while self.gliding() || self.sliding() {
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

    // --- The picture ---

    pub fn pixels(&self) -> (usize, usize) {
        ((self.size.0 * self.scale).round() as usize, (self.size.1 * self.scale).round() as usize)
    }

    /// Gives the page's scripts their turn before a frame. Drawing itself runs none, because whoever draws holds the window.
    pub fn animate(&mut self) {
        if self.in_script() {
            return;
        }
        self.follow_pull();
        // The reader sees a scrolled page before the page hears about it. Its scripts would hold back every single picture,
        // and what they change comes with the next one.
        if self.scrolled {
            self.owed = true;
        } else {
            // What a click has just asked for, such as a followed link, doesn't wait for the next tick either.
            self.run_scripts(Instant::now());
            self.page_frame();
        }
        // Laid out here and not while drawing, because here the reader may go on scrolling.
        if self.page().is_some_and(|p| p.ready() && p.outdated()) {
            let (view, loader) = (self.view(self.at), self.loader.clone());
            let still = self.rest.is_none();
            self.busy(self.at, |p, fonts| {
                p.update(view, fonts, Some(&loader));
                // After a change of the layout, another element may lie under the still mouse.
                if still && !p.is_early() && p.moved_again() {
                    p.update(view, fonts, Some(&loader));
                }
            });
            self.stale[0] = true;
        }
    }

    /// The page's own part of a frame: its callbacks, events and animations.
    fn page_frame(&mut self) {
        self.owed = false;
        if self.page().is_some_and(|p| p.wants_frame() && p.ready()) {
            self.stale[0] |= self.busy(self.at, |p, _| p.frame()).unwrap_or(false);
        }
    }

    /// Draws the window into a buffer of `pixels()` size. Computes only what has changed.
    pub fn draw(&mut self, out: &mut [u32], age: u8) -> Option<Vec<Patch>> {
        let now = Instant::now();
        let dt = (now - self.frame).as_secs_f32().clamp(0.001, 0.05);
        self.frame = now;
        self.advance(dt);
        self.scrolled = false;
        let (w, h) = self.pixels();
        let k = self.scale;
        let top = ((self.top() * k).round() as usize).min(h);
        // The bar tells about pages, and a still knows neither its title nor its state.
        let bar_waits = self.glancing();
        if self.stale[1] && !bar_waits {
            self.order_icons();
            self.refresh_bar();
        }
        let zoom = self.tab().zoom;
        let view = self.view(self.at);
        let held = self.held(self.at);
        let loading = self.tab().loading();
        // Films stay whole units of the window, and those have to be whole pixels.
        let direct = self.films.filter(|_| k.fract() == 0.0 && self.has_film()).map(|far| Direct {
            unit: k,
            area: Rect { x0: far as f32, y0: 0.0, x1: (w - far) as f32, y1: (h - top - far) as f32 },
            covered: self.popups((w, h), k).iter().map(|&[x, y, w, h]| Rect::new(x as f32, y as f32 - top as f32, w as f32, h as f32)).collect(),
        });
        let body = &mut self.frames[0];
        if (body.w, body.h) != (w, h - top) || body.direct != direct {
            (body.direct, self.stale[0]) = (direct, true);
        }
        let mut fresh = Some(Vec::new());
        if std::mem::take(&mut self.stale[0]) {
            (body.w, body.h) = (w, h - top);
            let t = &mut self.tabs[self.at];
            // Until the new page has its styles, the previous picture stays.
            if let Some(p) = t.page.as_mut().filter(|p| p.ready()) {
                let start = Instant::now();
                let own = !self.popup.as_ref().is_some_and(Popup::types);
                (p.focused, p.ratio) = (self.focus == Focus::Page && own, k * zoom);
                if !held && p.outdated() {
                    self.rest.get_or_insert(now);
                }
                // In the middle of a script only the finished layout can be shown.
                if held { p.look_ahead(&self.loader) } else { p.update(view, &self.fonts, Some(&self.loader)) }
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
        }
        self.recount();
        // The new layout may have ordered pictures, or found that nothing is left to wait for.
        if !bar_waits && self.tab().loading() != loading {
            self.refresh_bar();
            self.stale[1] = true;
        }
        if !bar_waits
            && std::mem::take(&mut self.stale[1])
            && top > 0
            && let Some(o) = &mut self.bar
        {
            let bar = &mut self.frames[1];
            (bar.w, bar.h) = (w, top);
            o.page.focused = self.focus == Focus::Field;
            o.page.update((self.size.0, o.rect.h()), &self.fonts, None);
            if o.page.moved_again() {
                o.page.update((self.size.0, o.rect.h()), &self.fonts, None);
            }
            o.page.paint(k, &self.fonts, &mut self.glyphs, bar, None);
            let own = bar.fresh.clone().unwrap_or_else(|| vec![[0, 0, w, top]]);
            fresh.iter_mut().for_each(|f| f.extend(&own));
            if self.focus == Focus::Bar {
                // Only now it is known where the button with the keyboard is, and its name goes under it.
                self.refresh_status();
            }
        }
        // Popups are laid over the picture anew in every frame, so their places, also the previous ones, start from a clean copy.
        let above = self.popups((w, h), k);
        // A popup that has come or moved just now may lie on a film, and then the page has to paint it.
        self.stale[0] |= self.frames[0].direct.as_ref().is_some_and(|d| d.covered.len() != above.len() || self.film().is_some_and(|f| above.iter().any(|p| lies(p, &f.1))));
        fresh.iter_mut().for_each(|f| f.extend(self.above.iter().chain(&above)));
        self.above = above;
        let film = self.film().map(|f| f.1);
        let was = std::mem::replace(&mut self.film, film).filter(|r| Some(*r) != film);
        if let (Some(f), Some(r)) = (&mut fresh, was) {
            f.push([r.x0, r.y0, r.w(), r.h()].map(|v| v as usize));
        }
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
                frame.row(x, own, &mut out[y * w + x..][..pw]);
            }
        }
        for (o, active, round) in [(&mut self.arrow, false, 20.0), (&mut self.status, false, ui::SMALL), (&mut self.find, self.focus == Focus::Find, ui::ROUND), (&mut self.list, true, ui::ROUND)] {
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

    /// The places of popups with their shadows.
    fn popups(&self, (w, h): (usize, usize), k: f32) -> Vec<Patch> {
        [&self.arrow, &self.status, &self.find, &self.list].into_iter().flatten().map(|o| {
            let far = (SHADOW * k).ceil() + 1.0;
            let px = |v: f32, max: usize| (v.round().max(0.0) as usize).min(max);
            let (x, y) = (px(o.rect.x0 * k - far, w), px(o.rect.y0 * k - far, h));
            [x, y, px(o.rect.x1 * k + far, w) - x, px(o.rect.y1 * k + far, h) - y]
        }).collect()
    }

    /// The film that the system has to show above this frame, its place in the window, and how far down the page begins.
    pub fn film(&self) -> Option<(&Arc<Still>, Rect, &Shown, usize)> {
        let (still, shown) = self.frames[0].film()?;
        let top = self.pixels().1 - self.frames[0].h;
        let r = shown.place;
        Some((still, Rect { y0: r.y0 + top as f32, y1: r.y1 + top as f32, ..r }, shown, top))
    }

    /// Whether the page has a film.
    pub fn has_film(&self) -> bool {
        self.frames[0].has_film
    }

    /// Closed tabs are a part of the history too.
    pub fn forget_closed(&mut self) {
        self.closed.clear();
    }

    /// Saves the user's data before the program ends.
    pub fn finish(&mut self) {
        // The window may not have heard of the newest downloads yet.
        while let Ok(e) = self.loader.events.try_recv() {
            if let Done::Download(d) = e.done {
                self.files.push(d);
            }
        }
        self.files.iter().for_each(|d| d.cancel());
        // Interrupted downloads still have to clean up after themselves.
        let start = Instant::now();
        while self.running() > 0 && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.keep_tabs();
        self.store.finish(self.loader.client());
    }

    // --- For tests and measurements ---

    /// Whether the address of a link is on the screen.
    #[cfg(test)]
    pub fn shows_link(&self) -> bool {
        self.status.is_some()
    }

    /// Whether ready parts of the picture wait for another frame.
    #[cfg(test)]
    pub fn keeps_pixels(&self) -> bool {
        self.frames[0].heavy()
    }

    /// Whether the current tab has finished loading.
    pub fn idle(&self) -> bool {
        let t = self.tab();
        let busy = t.page.as_ref().is_some_and(|p| p.fetching() || p.fills_in()) || t.due.is_some_and(|d| d < Instant::now() + BLINK / 4);
        // A page's timers and requests may never end, so we wait for them only a moment.
        !self.is_behind() && self.running() == 0 && !t.loading() && t.pending.is_none() && (!busy || t.loaded.is_some_and(|l| l.elapsed() > 2 * REST))
    }

    /// Runs code on the current page.
    pub fn eval(&mut self, code: &str) -> Result<String, String> {
        self.busy_seen(|p| p.eval(code)).ok_or("no page")?
    }

    /// Puts all background tabs to sleep at once.
    pub fn sleep_now(&mut self) {
        self.sleep(Instant::now() + SLEEP);
    }

    /// The middle of an element of the page or of the interface, in the window.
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
