//! Dragging: from a page, within it, between tabs, and from other programs.
//!
//! Where the system carries things between windows, it moves the mouse too and calls `haul_to`, `haul_drop` and `haul_end`. Elsewhere the
//! browser does the same with its own mouse, inside its window. So pages can't tell the difference, and tests need no window.

use crate::{
    browser::{Browser, Focus, Layer, Want},
    ui,
};
use rf_engine::{COPY, Freight, Frame, Glyphs, LINK, MOVE, Page, Parcel, Rect};
use rf_net::{Request, Url};
use std::time::{Duration, Instant};

/// Something in the air.
pub(crate) struct Haul {
    freight: Freight,
    /// The tab and the layer where it began. `None` when it comes from another program.
    from: Option<(u64, Layer)>,
    /// Which page has it over itself.
    over: Option<(u64, Layer)>,
    pub(crate) effect: u8,
    /// The background tab under the mouse, and when it comes to the front.
    wait: Option<(u64, Instant)>,
    /// The button is up already, but the page's script still runs.
    falls: bool,
    /// The system shows what is being carried.
    pub(crate) shown: bool,
}

/// How long a thing is held over a tab before the tab opens. Chrome and Firefox take about as long.
const SPRING: Duration = Duration::from_millis(600);
/// How many addresses one drop may open.
const MOST: usize = 10;

impl Haul {
    /// What to write next to the mouse.
    pub(crate) fn label(&self) -> Option<String> {
        Some(brief(&self.freight)).filter(|t| !self.shown && self.from.is_some() && !t.is_empty())
    }

    /// The addresses it leads to. A page can't make the browser open anything but the web.
    fn leads(&self, engine: &str, words: bool) -> Vec<Url> {
        let outside = self.from.is_none();
        let files = self.freight.load.files.iter().filter_map(|f| if let Parcel::Disk(f) = f { system_url(&f.path) } else { None });
        if outside && !self.freight.load.files.is_empty() {
            return files.take(MOST).collect();
        }
        let links: Vec<Url> = self.freight.load.text("text/uri-list").unwrap_or_default().lines().filter(|l| !l.starts_with('#')).filter_map(|l| Url::parse(l.trim())).filter(Url::is_http).take(MOST).collect();
        if !links.is_empty() || !words {
            return links;
        }
        let text = self.freight.load.text("text/plain").unwrap_or_default();
        ui::address(&text.split_whitespace().collect::<Vec<_>>().join(" "), engine).filter(|u| u.is_http()).into_iter().collect()
    }
}

/// A file as an address.
fn system_url(path: &std::path::Path) -> Option<Url> {
    let mut s = String::from("file://");
    for b in path.to_str()?.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { s.push(b as char) } else { s += &format!("%{b:02X}") }
    }
    Url::parse(&s)
}

/// The first words of what is carried.
fn brief(f: &Freight) -> String {
    let mut t: String = f.label.chars().take(48).collect();
    if t.len() < f.label.len() {
        t = format!("{}…", t.trim_end());
    }
    t
}

impl Browser {
    /// The page under the pressed button may have something to give away.
    pub(crate) fn start_haul(&mut self) {
        let Some(l) = self.grabbed else { return };
        let Some(freight) = self.target(l).and_then(|(p, _)| p.lifted()) else { return };
        let from = Some((self.tab().id, l));
        self.forget_press();
        self.wants.push(Want::Drag(freight.clone()));
        self.haul = Some(Haul { freight, from, over: None, effect: 0, wait: None, falls: false, shown: false });
        self.haul_over();
    }

    pub(crate) fn hauls(&self) -> bool {
        self.haul.is_some()
    }

    /// Something from another program is over the window.
    pub fn haul_in(&mut self, freight: Freight) {
        self.close_list();
        self.haul = Some(Haul { freight, from: None, over: None, effect: 0, wait: None, falls: false, shown: true });
    }

    /// One more file from outside, on systems that tell of them one by one.
    pub fn haul_file(&mut self, path: &std::path::Path) {
        let mut f = Freight::files(&[path.to_owned()]);
        match self.haul.as_mut().filter(|h| h.from.is_none()) {
            Some(h) => h.freight.load.files.append(&mut f.load.files),
            None => self.haul_in(f),
        }
        self.haul_over();
    }

    /// The system carries what began here, so it also shows it.
    pub fn haul_shown(&mut self) {
        self.haul.iter_mut().for_each(|h| h.shown = true);
        self.refresh_status();
    }

    /// What is in the air has moved. Returns what would become of it.
    pub fn haul_to(&mut self, at: (f32, f32)) -> u8 {
        self.mouse = at;
        self.haul_over();
        self.haul.as_ref().map_or(0, |h| h.effect)
    }

    pub(crate) fn haul_over(&mut self) {
        let Some(mut h) = self.haul.take_if(|h| !h.falls) else { return };
        let (x, y) = self.mouse;
        let inside = Rect::new(0.0, 0.0, self.size.0, self.size.1).holds((x, y));
        let l = self.layer();
        let now = (self.tab().id, l);
        if h.over != Some(now) || !inside {
            self.haul_off(&mut h);
        }
        if inside && self.waits(l) {
            // The page hears about it after its script.
            self.rest = Some(Instant::now() + Duration::from_millis(16));
            self.haul = Some(h);
            return;
        }
        let mods = self.mods;
        if let Some((tab, l)) = h.from {
            self.in_layer(tab, l, |p, at| p.drag_on(at, mods));
        }
        h.effect = 0;
        if inside {
            let f = &h.freight;
            h.effect = self.reach(l, |p, at| p.drag_over(at, f, mods)).unwrap_or(0);
            h.over = Some(now);
            self.mark(l);
            // What nobody on the page wants, the browser may open.
            let own = l == Layer::Page && h.from.is_some();
            if h.effect == 0 && !own && matches!(l, Layer::Bar | Layer::Page) && !h.leads(self.engine(), l == Layer::Bar).is_empty() {
                h.effect = [COPY, LINK, MOVE].into_iter().find(|e| h.freight.allowed & (e | rf_engine::UNSET) != 0).unwrap_or(0);
            }
            let tab = self.id_under(Layer::Bar).filter(|_| l == Layer::Bar).and_then(|id| id.strip_prefix('t')?.parse().ok()).filter(|&t| t != now.0);
            if h.wait.map(|w| w.0) != tab {
                h.wait = tab.map(|t| (t, Instant::now() + SPRING));
            }
        } else {
            h.wait = None;
        }
        self.haul = Some(h);
        self.refresh_status();
    }

    /// The page that had it over itself loses it.
    fn haul_off(&mut self, h: &mut Haul) {
        h.wait = None;
        if let Some((tab, l)) = h.over.take() {
            self.in_layer(tab, l, |p, _| p.drag_out(&h.freight));
            self.mark(l);
        }
    }

    /// Runs something on a layer, also of a tab that is in the background by now.
    fn in_layer(&mut self, tab: u64, l: Layer, f: impl FnOnce(&mut Page, (f32, f32))) {
        if tab == self.tab().id {
            self.reach(l, f);
        } else if let Some(i) = self.tabs.iter().position(|t| t.id == tab).filter(|&i| l == Layer::Page && !self.held(i)) {
            let at = self.mouse;
            self.busy(i, |p, _| f(p, at));
        }
    }

    /// It has left the window, and may come back only if it began here.
    pub fn haul_leave(&mut self) {
        let Some(mut h) = self.haul.take_if(|h| !h.falls) else { return };
        self.haul_off(&mut h);
        h.effect = 0;
        self.haul = Some(h).filter(|h| h.from.is_some());
        self.stale = [true; 2];
    }

    /// It has been let go over the window. Returns what became of it.
    pub fn haul_drop(&mut self) -> u8 {
        if !self.hauls() {
            return 0;
        }
        let l = self.layer();
        if self.waits(l) {
            self.haul.iter_mut().for_each(|h| h.falls = true);
            self.redo(|b| {
                b.haul.iter_mut().for_each(|h| h.falls = false);
                b.haul_drop();
            });
            return self.haul.as_ref().map_or(0, |h| h.effect);
        }
        self.haul_over();
        let Some(mut h) = self.haul.take() else { return 0 };
        self.touch();
        let (mods, f) = (self.mods, &h.freight);
        let inside = h.over == Some((self.tab().id, l));
        let done = if inside { self.reach(l, |p, at| p.drop_here(at, f, mods)).flatten() } else { None };
        h.over = None;
        let effect = match done {
            Some(e) => {
                let field = l == Layer::Bar || self.tab().blank();
                if e != 0 && matches!(l, Layer::Bar | Layer::Page) {
                    self.set_focus(if field { Focus::Field } else { Focus::Page });
                }
                if field {
                    self.typed_field();
                }
                e
            }
            None if h.effect != 0 => {
                self.haul_open(&h, l);
                h.effect
            }
            None => 0,
        };
        self.haul = Some(h);
        self.haul_end(effect);
        effect
    }

    /// Opens what was dropped. The page that is open stays, because something may be written in it.
    fn haul_open(&mut self, h: &Haul, l: Layer) {
        let all = h.leads(self.engine(), l == Layer::Bar);
        let here = self.tab().blank() || l == Layer::Bar && self.id_under(l).as_deref() == Some("field");
        for (i, url) in all.into_iter().enumerate() {
            if i == 0 && here {
                self.open(url.into());
            } else {
                // Like from a link: the reader stays where they are, unless this came from another program.
                let from = self.page().filter(|_| h.from.is_some()).map(|p| p.url.clone());
                self.new_tab(Some(Request { from, activated: true, ..url.into() }), i == 0 && h.from.is_none());
            }
        }
    }

    /// The end, here or in another window. `effect` is 0 when it was given up.
    pub fn haul_end(&mut self, effect: u8) {
        let Some(mut h) = self.haul.take() else { return };
        self.haul_off(&mut h);
        if let Some((tab, l)) = h.from {
            self.in_layer(tab, l, |p, at| p.drag_done(at, effect));
        }
        self.stale = [true; 2];
        self.rest = Some(Instant::now());
        self.refresh_status();
    }

    pub(crate) fn haul_wakes(&self) -> Option<Instant> {
        Some(self.haul.as_ref()?.wait?.1)
    }

    /// Something has been held over a tab for long enough.
    pub(crate) fn haul_tick(&mut self, now: Instant) {
        let Some((id, _)) = self.haul.as_mut().and_then(|h| h.wait.take_if(|w| w.1 <= now)) else { return };
        if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
            self.switch(i);
            self.haul_over();
        }
    }

    /// A small picture of what is carried, for systems that show it themselves: its size and pixels with transparency.
    pub fn haul_icon(&mut self, k: f32) -> Option<(usize, usize, Vec<u32>)> {
        let text = brief(&self.haul.as_ref()?.freight);
        let w = (self.note_width(&text) + 5.0).min(320.0).ceil();
        let mut page = ui::page(&ui::bubble(&text, ""));
        page.update((w, ui::NOTE), &self.fonts, None);
        let mut f = Frame::new((w * k) as usize, (ui::NOTE * k) as usize);
        page.paint(k, &self.fonts, &mut Glyphs::default(), &mut f, None);
        let (r, w, h) = (ui::SMALL * k, f.w as f32, f.h as f32);
        for (i, px) in f.px.iter_mut().enumerate() {
            let (x, y) = ((i % f.w) as f32 + 0.5, (i / f.w) as f32 + 0.5);
            let (dx, dy) = ((r - x).max(x - w + r).max(0.0), (r - y).max(y - h + r).max(0.0));
            let cover = ((r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0) * 230.0) as u32;
            let part = |s: u32| ((*px >> s & 255) * cover / 255) << s;
            *px = cover << 24 | part(16) | part(8) | part(0);
        }
        Some((f.w, f.h, f.px))
    }
}
