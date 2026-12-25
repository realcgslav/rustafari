//! What the reader does while a page's script is running.
//!
//! Everything lives on one thread. Chrome keeps scrolling smooth with another one, which needs its own copy of the page's picture
//! in memory. Here the engine stops a script every fraction of a millisecond anyway, to look at its limits, and asks us then
//! whether something is waiting. The finished layout can be moved and painted at such a moment, and the browser's own bar has
//! nothing to do with the script at all. What a page has to be told waits until its script ends.
//!
//! A layout that a script asked for stops in the same way while it builds its boxes, the longest part. All there is then is a still
//! of the page, so only the page itself scrolls and gets painted, and anything else waits the few dozen milliseconds.

use crate::browser::{Browser, Layer};
use rf_engine::{Lent, Page};
use rf_text::Fonts;
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Handles what is waiting: input and frames.
pub type Desk = Rc<dyn Fn(&mut Browser)>;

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
    /// What has to wait for the end of the script.
    later: Vec<Box<dyn FnOnce(&mut Browser)>>,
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
        if let Some(t) = self.browser.tabs.iter_mut().find(|t| t.id == self.tab) {
            t.page = self.page.take();
        }
    }
}

impl Browser {
    /// Does something with the page of tab `i` that may run its scripts. The reader doesn't wait for them.
    pub fn busy<T>(&mut self, i: usize, f: impl FnOnce(&mut Page, &Fonts) -> T) -> Option<T> {
        let t = self.tabs.get_mut(i)?;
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
        for f in std::mem::take(&mut self.meanwhile.later) {
            f(self);
        }
        out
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

    /// Whether the wheel moves the page itself, so that it doesn't have to wait even for a layout.
    pub fn can_glance(&mut self) -> bool {
        let l = self.layer();
        l == Layer::Page && !self.mods.ctrl && self.popup.is_none() && self.target(l).is_some_and(|(p, at)| p.is_bare(at))
    }

    pub fn put_off(&mut self, f: impl FnOnce(&mut Browser) + 'static) {
        self.meanwhile.later.push(Box::new(f));
    }

    fn attend(&mut self) -> bool {
        if !self.meanwhile.waiting.load(Ordering::Relaxed) {
            return false;
        }
        let Some(desk) = self.meanwhile.desk.clone() else { return false };
        let Some((tab, page)) = self.meanwhile.running.as_ref().and_then(|(id, l)| Some((*id, l.take()?))) else { return false };
        self.meanwhile.still = page.is_still();
        let place = |b: &mut Browser| b.tabs.iter().position(|t| t.id == tab);
        if let Some(i) = place(self) {
            self.tabs[i].page = Some(page);
        }
        desk(self);
        self.meanwhile.still = false;
        // Nothing closes the tab meanwhile, see `put_off`.
        if let Some(page) = place(self).and_then(|i| self.tabs[i].page.take())
            && let Some((_, l)) = &self.meanwhile.running
        {
            l.put(page);
        }
        true
    }
}
