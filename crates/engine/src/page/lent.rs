//! A page whose script is running, and the reader who doesn't wait for it.
//!
//! In the middle of a script the page lies in its cell and nobody is holding it. The window may take it out for a moment, move
//! the finished picture and put it back. What the reader scrolled stays the reader's until the script ends: a script that asks
//! twice where something is must not get two different answers.

use super::{Page, live::Stage};
use std::{cell::RefCell, rc::Rc};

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

    /// The script has ended, so it may learn how far the reader went in the meantime.
    pub fn caught_up(&mut self) {
        let (x, y) = std::mem::take(&mut self.lead);
        if (x, y) != (0.0, 0.0) {
            self.scroll_to((self.scroll.0 + x, self.scroll.1 + y));
        }
    }

    /// Orders the pictures the window is getting close to. The rest of the update waits for the script.
    pub fn look_ahead(&mut self, loader: &super::Loader) {
        self.approach(loader);
        self.place_kids();
    }

    fn move_by(&mut self, (x, y): (f32, f32)) {
        let [across, down] = self.window_room();
        self.scroll = ((self.scroll.0 + x).clamp(across.0, across.1), (self.scroll.1 + y).clamp(down.0, down.1));
        self.settle();
    }
}

impl Lent {
    /// Takes the page out, with the window where the reader has it. `None` when something is in the middle of changing the page.
    pub fn take(&self) -> Option<Page> {
        let mut cell = self.cell.try_borrow_mut().ok().filter(|c| c.0.id == self.page && c.0.view.is_some())?;
        let mut page = std::mem::replace(&mut cell.0, Page::empty());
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
        self.cell.borrow_mut().0 = page;
    }
}
