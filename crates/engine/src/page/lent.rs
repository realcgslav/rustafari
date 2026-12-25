//! A page whose script is running, and the reader who doesn't wait for it.
//!
//! In the middle of a script the page lies in its cell and nobody is holding it. The window may take it out for a moment, move
//! the finished picture and put it back. What the reader scrolled stays the reader's until the script ends: a script that asks
//! twice where something is must not get two different answers.

use super::{Glide, Page, live::Stage};
use rf_layout::Tree;
use rf_render::{List, Rect};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

thread_local! {
    /// What can be shown of the page that is being laid out.
    static STILL: Cell<Option<Page>> = const { Cell::new(None) };
}

/// How the reader has moved a page during its layout.
pub(super) struct Drift {
    pub lead: (f32, f32),
    pub glide: Option<Glide>,
}

/// The way to a page that is running a script.
pub struct Lent {
    cell: Rc<RefCell<Stage>>,
    page: u64,
}

impl Page {
    /// `None` for a page without scripts, which never keeps anyone waiting.
    pub fn lent(&self) -> Option<Lent> {
        self.live.as_ref()?;
        Some(Lent { cell: self.cell()?, page: self.id })
    }

    /// Lets the reader move the page while its boxes are being built. The page itself is in the middle of a change, so what goes
    /// to the window is a still: the finished layout and nothing else. It can be moved and painted.
    pub(super) fn breathe(&self, tree: &mut Tree, list: &mut Option<List>, drift: &mut Option<Drift>) {
        let (lead, glide) = drift.as_ref().map_or((self.lead, self.glide), |d| (d.lead, d.glide));
        // Areas inside the page can't be moved, because the new layout has asked about their places already.
        // The commands can't be made in the middle of a layout, so a list that lacks them, or nearly ends here, isn't shown.
        let window = Rect::new(self.scroll.0 + lead.0, self.scroll.1 + lead.1, self.size.0, self.size.1);
        if list.as_ref().is_none_or(|l| !l.covers(&window)) || self.nested() || glide.is_some_and(|g| g.target.is_some()) {
            return;
        }
        let Some(frames) = self.still_frames() else { return };
        let view = list.take().map(|l| (std::mem::take(tree), l));
        let (marks, waiting) = (self.marks.clone(), self.waiting);
        STILL.set(Some(Page { still: true, id: self.id, view, size: self.size, scroll: self.scroll, loupe: self.loupe, lead, glide, marks, waiting, frames, ..Page::empty() }));
        rf_script::pause();
        let still = STILL.take().expect("whoever takes the still gives it back");
        *drift = Some(Drift { lead: still.lead, glide: still.glide });
        if let Some((t, l)) = still.view {
            (*tree, *list) = (t, Some(l));
        }
    }

    pub fn is_still(&self) -> bool {
        self.still
    }

    /// Whether the point belongs to the page itself, and not to an area or a frame that scrolls on its own.
    pub fn is_bare(&self, at: (f32, f32)) -> bool {
        !self.frame_scrolls(at) && [-1.0, 1.0].iter().all(|&d| self.scroller_at(at, d, d).is_none())
    }

    /// The script has ended, so it may learn how far the reader went in the meantime.
    pub fn caught_up(&mut self) {
        let (x, y) = std::mem::take(&mut self.lead);
        if (x, y) != (0.0, 0.0) {
            self.scroll_to((self.scroll.0 + x, self.scroll.1 + y));
        }
    }

    /// Orders the pictures the window is getting close to. The rest of the update waits for the script.
    pub fn look_ahead(&mut self, loader: &super::Loader) {
        if !self.still {
            self.approach(loader);
            self.place_kids();
        }
    }

    fn move_by(&mut self, (x, y): (f32, f32)) {
        let [across, down] = self.window_room();
        self.scroll = ((self.scroll.0 + x).clamp(across.0, across.1), (self.scroll.1 + y).clamp(down.0, down.1));
        self.settle();
    }
}

impl Lent {
    /// Takes the page out, or its still, with the window where the reader has it. `None` when something is in the middle of
    /// changing the page.
    pub fn take(&self) -> Option<Page> {
        let whole = || {
            let mut cell = self.cell.try_borrow_mut().ok().filter(|c| c.0.id == self.page && c.0.view.is_some())?;
            Some(std::mem::replace(&mut cell.0, Page::empty()))
        };
        let still = STILL.take().filter(|p| p.id == self.page);
        let mut page = still.or_else(whole)?;
        let (told, lead) = (page.scroll, std::mem::take(&mut page.lead));
        if lead != (0.0, 0.0) {
            page.move_by(lead);
        }
        page.told = Some(told);
        Some(page)
    }

    /// Gives the page back to its script, which finds the window where it left it.
    pub fn put(&self, mut page: Page) {
        if let Some(told) = page.told.take()
            && told != page.scroll
        {
            page.lead = (page.scroll.0 - told.0, page.scroll.1 - told.1);
            page.scroll = told;
            page.settle();
        }
        if page.still {
            return STILL.set(Some(page));
        }
        self.cell.borrow_mut().0 = page;
    }
}
