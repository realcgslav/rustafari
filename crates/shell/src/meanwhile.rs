//! What the reader does while a page's script is running.
//!
//! Everything lives on one thread. Chrome keeps scrolling smooth with another one, which needs its own copy of the page's picture
//! in memory. Here the engine stops a script every fraction of a millisecond anyway, to look at its limits, and asks us then
//! whether something is waiting. The finished layout can be moved and painted at such a moment, and the browser's own bar has
//! nothing to do with the script at all. What a page has to be told waits until its script ends.
//!
//! A layout that a script asked for stops in the same way while it builds its boxes, the longest part. All there is then is a still
//! of the page, so only the page itself scrolls and gets painted, and anything else waits the few dozen milliseconds.

use crate::{
    browser::{Browser, Layer},
    popup::{Kind, Popup},
    ui,
};
use rf_engine::{Lent, Page, Question, Reader, Rect};
use rf_text::Fonts;
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Handles what is waiting: input and frames. With `true` it sleeps first until something comes.
pub type Desk = Rc<dyn Fn(&mut Browser, bool)>;

/// What the browser needs for that.
#[derive(Default)]
pub struct Meanwhile {
    pub desk: Option<Desk>,
    /// Whether there is anything for the desk to do. Another thread sets it.
    pub waiting: Arc<AtomicBool>,
    /// The tab whose script is running now, and the way to its page.
    running: Option<(u64, Lent)>,
    /// Whether the window has only a still of that page.
    still: bool,
    /// How far the wheel has moved the page that has yet to hear about it.
    pub wheeled: Option<(f32, f32)>,
    /// What has to wait for the end of the script.
    later: Vec<Box<dyn FnOnce(&mut Browser)>>,
    /// Those things are being done now.
    catching_up: bool,
    /// What the reader has answered to a script.
    pub answer: Option<String>,
    /// The page that asked last, how many times, and whether the reader wants no more of it.
    pub asked: (u64, u32, bool),
    /// The reader is leaving the page whose script is running.
    gone: bool,
    /// An empty browser that stands in for the real one while that one is parked.
    spare: Option<Box<Browser>>,
}

thread_local! {
    /// The browser, while a script is running.
    static PARKED: Cell<Option<Box<Browser>>> = const { Cell::new(None) };
}

/// The engine asks between two instructions of a script. Says whether that took any time.
pub fn pause() -> bool {
    let Some(b) = PARKED.take() else { return false };
    let mut b = Parked(Some(b));
    b.0.as_mut().is_some_and(|b| b.attend())
}

/// The page has something to show before its scripts go on.
pub fn show() {
    let mut b = Parked(PARKED.take());
    if let Some(b) = &mut b.0 {
        b.with_page(|b, desk| {
            b.stale[0] = true;
            desk(b, false);
        });
    }
}

/// A script asks the reader and waits for the answer. The browser goes on meanwhile.
pub fn ask(text: &str, q: &Question) -> Option<String> {
    let mut b = Parked(Some(PARKED.take()?));
    b.0.as_mut()?.ask(text, q)
}

/// Where the reader is while a page's script is running.
pub fn reader() -> Option<Reader> {
    let b = PARKED.take()?;
    let at = match &b.meanwhile.running {
        _ if b.meanwhile.gone || b.quit => Reader::Leaving,
        Some(r) if r.0 != b.tab().id || b.is_covered() => Reader::Elsewhere,
        _ => Reader::Here,
    };
    PARKED.set(Some(b));
    Some(at)
}

/// Puts the browser back in its place, also when something fails on the way.
struct Parked(Option<Box<Browser>>);

impl Drop for Parked {
    fn drop(&mut self) {
        PARKED.set(self.0.take());
    }
}

/// The page that is being worked on, and the browser waiting for it.
struct Work<'a> {
    browser: &'a mut Browser,
    tab: u64,
    page: Option<Page>,
}

impl Drop for Work<'_> {
    fn drop(&mut self) {
        if let Some(mut b) = PARKED.take() {
            std::mem::swap(self.browser, &mut b);
            self.browser.meanwhile.spare = Some(b);
        }
        self.browser.meanwhile.running = None;
        self.browser.meanwhile.gone = false;
        rf_engine::leaving(false);
        if let Some(t) = self.browser.tabs.iter_mut().find(|t| t.id == self.tab) {
            t.page = self.page.take();
        }
    }
}

impl Browser {
    /// Does something with the page of tab `i` that may run its scripts. The reader doesn't wait for them.
    pub fn busy<T>(&mut self, i: usize, f: impl FnOnce(&mut Page, &Fonts) -> T) -> Option<T> {
        // What came first is done first, and it may close tabs.
        let id = self.tabs.get(i)?.id;
        self.catch_up();
        let t = self.tabs.iter_mut().find(|t| t.id == id)?;
        let lent = self.meanwhile.desk.is_some().then(|| t.page.as_ref()?.lent()).flatten();
        let Some(lent) = lent.filter(|_| self.meanwhile.running.is_none()) else {
            return t.page.as_mut().map(|p| f(p, &self.fonts));
        };
        let (tab, page) = (t.id, t.page.take());
        let fonts = self.fonts.for_page();
        self.meanwhile.running = Some((tab, lent));
        let mut spare = self.meanwhile.spare.take().unwrap_or_else(|| Box::new(self.stand_in()));
        std::mem::swap(self, &mut spare);
        PARKED.set(Some(spare));
        let mut work = Work { browser: self, tab, page };
        let out = work.page.as_mut().map(|p| {
            let out = f(p, &fonts);
            p.caught_up();
            out
        });
        drop(work);
        self.catch_up();
        out
    }

    /// Does what had to wait for the end of a script. That runs scripts again, and what has to wait for those stays for the next
    /// turn. Done at once it would nest: a page that answers the wheel slower than the wheel turns once used up the whole stack.
    pub fn catch_up(&mut self) {
        if self.meanwhile.catching_up || self.in_script() {
            return;
        }
        self.meanwhile.catching_up = true;
        for f in std::mem::take(&mut self.meanwhile.later) {
            f(self);
        }
        self.meanwhile.catching_up = false;
    }

    /// The same at the beginning of a turn, when nothing can be in the middle of it any more, even after a panic.
    pub fn catch_up_anew(&mut self) {
        self.meanwhile.catching_up &= self.in_script();
        self.catch_up();
    }

    /// Whether something still has to be done and nothing stands in the way.
    pub fn is_behind(&self) -> bool {
        !self.meanwhile.later.is_empty() && !self.in_script()
    }

    /// Whether a script of tab `i` is running, so its page can only be looked at and moved.
    pub fn held(&self, i: usize) -> bool {
        self.meanwhile.running.as_ref().is_some_and(|r| self.tabs.get(i).is_some_and(|t| t.id == r.0))
    }

    /// Whether any script is running.
    pub fn in_script(&self) -> bool {
        self.meanwhile.running.is_some()
    }

    /// Whether a page is being laid out right now. Only what `can_glance` allows may be done.
    pub fn glancing(&self) -> bool {
        self.meanwhile.still
    }

    /// Whether the wheel moves the page or an area inside it, so that it doesn't have to wait even for a layout. A frame does.
    pub fn can_glance(&mut self) -> bool {
        let l = self.layer();
        l == Layer::Page && !self.mods.ctrl && self.popup.is_none() && (self.is_latched() || self.target(l).is_some_and(|(p, at)| !p.frame_scrolls(at)))
    }

    /// The same for what takes the reader away from tab `i`. A script that waits for its server gives up.
    pub fn put_off_leaving(&mut self, i: usize, f: impl FnOnce(&mut Browser) + 'static) {
        if self.held(i) {
            self.meanwhile.gone = true;
            rf_engine::leaving(true);
        }
        self.put_off(f);
    }

    pub fn put_off(&mut self, f: impl FnOnce(&mut Browser) + 'static) {
        self.meanwhile.later.push(Box::new(f));
    }

    /// Asks before tab `i` is left when its page has something unsaved. Returns where the tab is, or `None` when the reader stays.
    /// While a script runs nothing can be asked: then `again` is called after it.
    pub fn let_go(&mut self, i: usize, again: impl FnOnce(&mut Browser, usize) + 'static) -> Option<usize> {
        let t = &self.tabs[i];
        let id = t.id;
        if self.held(i) || self.in_script() && t.page.as_ref().is_some_and(Page::may_object) {
            self.put_off_leaving(i, move |b| if let Some(i) = b.tabs.iter().position(|t| t.id == id) { again(b, i) });
            return None;
        }
        // A window that can't be seen must not wait for an answer.
        if t.pending.is_some() || !t.page.as_ref().is_some_and(|p| p.ready() && p.may_object()) || self.meanwhile.desk.is_none() || self.is_covered() {
            return Some(i);
        }
        let place = |b: &Browser| b.tabs.iter().position(|t| t.id == id);
        let objects = self.busy(i, |p, _| {
            rf_engine::leaving(true);
            p.objects()
        }) == Some(true);
        let i = place(self)?;
        if !objects {
            return Some(i);
        }
        if i != self.at {
            self.switch(i);
        }
        self.busy(i, |p, _| p.lend(|| ask("Changes you made may not be saved.", &Question::Leave))).flatten()?;
        place(self)
    }

    fn attend(&mut self) -> bool {
        self.meanwhile.waiting.load(Ordering::Relaxed) && self.with_page(|b, desk| desk(b, false)).is_some()
    }

    /// Whether a script waits for an answer.
    pub fn asks(&self) -> bool {
        matches!(&self.popup, Some(Popup { kind: Kind::Ask, .. }))
    }

    /// Chrome shows such a question for a tab in the background when the reader comes back to it. Here all tabs would stand
    /// still until then, so the question gets a refusal, and so does everything that the reader leaves without an answer.
    fn ask(&mut self, text: &str, q: &Question) -> Option<String> {
        let front = self.meanwhile.running.as_ref().is_some_and(|r| r.0 == self.tab().id);
        if !front || self.is_covered() {
            return None;
        }
        self.with_page(|b, desk| {
            let page = b.page().map_or(0, Page::id);
            let asked = &mut b.meanwhile.asked;
            if asked.0 != page {
                *asked = (page, 0, false);
            }
            // The browser's own question doesn't count.
            let own = *q == Question::Leave;
            asked.1 += u32::from(!own);
            if asked.2 && !own {
                return None;
            }
            let again = asked.1 > 1 && !own;
            b.show_question(text, q, again);
            while b.asks() && !b.quit {
                desk(b, true);
            }
            b.meanwhile.answer.take()
        })?
    }

    fn show_question(&mut self, text: &str, q: &Question, again: bool) {
        self.close_list();
        self.meanwhile.answer = None;
        let host = self.page().map_or(String::new(), |p| p.url.host.to_string());
        self.show_sheet(Kind::Ask, ui::question(&host, text, q, again), if matches!(q, Question::Text(_)) { "query" } else { "ok" });
    }

    /// Shows a question at the top of the page, as tall as its text, with the keyboard in its element `first`.
    pub fn show_sheet(&mut self, kind: Kind, html: String, first: &str) {
        let (top, size) = (self.top(), self.size);
        let (w, most) = (420.0f32.min(size.0 - 16.0), (size.1 - top - 24.0).max(1.0));
        let rect = |h: f32| Rect::new(((size.0 - w) / 2.0).max(0.0), top + 8.0, w, h);
        self.show_popup(kind, 0, html, rect(most));
        if let Some(l) = &mut self.list {
            l.page.update((w, most), &self.fonts, None);
            let tall = l.page.by_id("all").and_then(|n| l.page.window_rect(n)).map_or(most, |r| r.h() + 2.0);
            l.rect = rect(tall.min(most));
            l.page.focus_on(first);
        }
    }

    /// The reader's answer.
    pub fn answer_question(&mut self, id: &str) {
        match id {
            "ok" => self.meanwhile.answer = Some(self.list.as_ref().map_or(String::new(), |l| l.page.text_in("query"))),
            "enough" => self.meanwhile.asked.2 = true,
            "no" => {}
            _ => return,
        }
        self.close_list();
    }

    /// Does something with the browser whole, the page of the running script included. `None` when that page can't be taken now.
    fn with_page<T>(&mut self, f: impl FnOnce(&mut Browser, Desk) -> T) -> Option<T> {
        let desk = self.meanwhile.desk.clone()?;
        let (tab, page) = self.meanwhile.running.as_ref().and_then(|(id, l)| Some((*id, l.take()?)))?;
        let still = page.is_still();
        let place = |b: &mut Browser| b.tabs.iter().position(|t| t.id == tab);
        if let Some(i) = place(self) {
            self.tabs[i].page = Some(page);
        }
        self.meanwhile.still = still;
        let out = f(self, desk);
        self.meanwhile.still = false;
        // Nothing closes the tab meanwhile, see `put_off`.
        if let Some(page) = place(self).and_then(|i| self.tabs[i].page.take())
            && let Some((_, l)) = &self.meanwhile.running
        {
            l.put(page);
        }
        Some(out)
    }
}
