//! A page whose script is running, and the reader who doesn't wait for it.
//!
//! In the middle of a script the page lies in its cell and nobody is holding it. The window may take it out for a moment, move
//! the finished picture and put it back. What the reader scrolled stays the reader's until the script ends: a script that asks
//! twice where something is must not get two different answers.

use super::{Glide, Page, live::Stage};
use crate::{Key, Mods};
use rf_dom::NodeId;
use rf_layout::Tree;
use rf_render::{List, Rect};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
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
    offsets: HashMap<NodeId, (f32, f32)>,
    /// The areas inside the page that aren't where the new layout believes them to be.
    pub moved: Vec<(NodeId, (f32, f32))>,
}

/// What the page did with the reader's last movements. Nobody can ask it during its own script, so its last answer counts then,
/// and it hears about the movement afterwards.
#[derive(Clone, Default)]
pub(crate) struct Habits {
    /// It kept the wheel for itself.
    pub wheel: bool,
    /// Keys that it left to the browser, and that scrolled.
    pub free: Vec<Key>,
    /// Keys write, or choose from something. Only a still needs to be told, because it doesn't know the focus.
    pub busy: bool,
    /// Nobody listens for keys at all.
    deaf: bool,
}

/// The way to a page that is running a script.
pub struct Lent {
    cell: Rc<RefCell<Stage>>,
    page: u64,
    deaf: bool,
}

impl Page {
    /// `None` for a page without scripts, which never keeps anyone waiting.
    pub fn lent(&self) -> Option<Lent> {
        self.live.as_ref()?;
        Some(Lent { cell: self.cell()?, page: self.id, deaf: self.is_deaf() })
    }

    /// Whether nobody listens for keys.
    fn is_deaf(&self) -> bool {
        self.runtime().is_none_or(|r| !r.wants("keydown") && !r.wants("keypress"))
    }

    /// Lets the reader move the page while its boxes are being built. The page itself is in the middle of a change, so what goes
    /// to the window is a still: the finished layout and nothing else. It can be moved and painted.
    pub(super) fn breathe(&self, tree: &mut Tree, list: &mut Option<List>, drift: &mut Option<Drift>) {
        let lead = drift.as_ref().map_or(self.lead, |d| d.lead);
        // The commands can't be made in the middle of a layout, so a list that lacks them, or nearly ends here, isn't shown.
        let window = Rect::new(self.scroll.0 + lead.0, self.scroll.1 + lead.1, self.size.0, self.size.1);
        if list.as_ref().is_none_or(|l| !l.covers(&window)) || self.nested() {
            return;
        }
        let Some(frames) = self.still_frames() else { return };
        let Drift { lead, glide, offsets, moved } =
            drift.take().unwrap_or_else(|| Drift { lead: self.lead, glide: self.glide, offsets: self.offsets.clone(), moved: vec![] });
        let view = list.take().map(|l| (std::mem::take(tree), l));
        let (marks, waiting) = (self.marks.clone(), self.waiting);
        let habits = Habits { busy: self.keys_busy(), ..self.habits.clone() };
        let mut still = Page { still: true, shown: self.shown, id: self.id, view, size: self.size, scroll: self.scroll, loupe: self.loupe, lead, glide, offsets, habits, marks, waiting, frames, ..Page::empty() };
        moved.iter().for_each(|&(n, to)| _ = still.scroll_target(Some(n), to));
        STILL.set(Some(still));
        rf_script::pause();
        let mut still = STILL.take().expect("whoever takes the still gives it back");
        // The layout has asked where the areas inside the page are, so it finds them there until it is done.
        let moved: Vec<_> = still.offsets.iter().map(|(&n, &to)| (n, to)).filter(|&(n, to)| to != self.offset(Some(n))).collect();
        moved.iter().for_each(|&(n, _)| _ = still.scroll_target(Some(n), self.offset(Some(n))));
        *drift = Some(Drift { lead: still.lead, glide: still.glide, offsets: std::mem::take(&mut still.offsets), moved });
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

    /// Whether something on the page has the keys for itself.
    fn keys_busy(&self) -> bool {
        let plain = |n: NodeId| (self.doc.is_html(n, "a") || self.doc.is_html(n, "body")) && self.doc.editing_host(n).is_none();
        self.habits.busy || self.state.full.is_some() || self.edit.is_some() || !self.state.focus.is_none_or(plain)
    }

    /// Scrolls with a key in the middle of the page's own script. `false` when the key may mean something else there, so it has
    /// to wait. A key that has scrolled goes to `hear_key` after the script.
    pub fn key_ahead(&mut self, key: &Key, mods: Mods) -> bool {
        let known = self.habits.deaf || self.habits.free.contains(key);
        known && !mods.ctrl && !mods.alt && !(mods.shift && (self.still || self.selection.is_some())) && !self.keys_busy() && self.scroll_key(key, mods)
    }

    /// Tells the page about a key that has scrolled it already.
    pub fn hear_key(&mut self, key: &Key, mods: Mods) {
        self.gesture(false);
        let free = self.offer_key(key, mods);
        self.learn(key, free);
    }

    pub(crate) fn learn(&mut self, key: &Key, free: bool) {
        self.habits.free.retain(|k| k != key);
        // A listener that comes later hasn't answered yet.
        if free && !self.is_deaf() {
            self.habits.free.push(key.clone());
        }
    }

    /// Shows a letter before the page learns about it, because its answer may take many times longer than the letter. The layout
    /// isn't lost: the first script that measures anything needs it too.
    pub(crate) fn echo(&mut self) {
        if self.scripted() && !self.nested() {
            self.fresh();
            self.lend(rf_script::show);
        }
    }

    /// Tells the page about the wheel that has moved it already.
    pub fn hear_wheel(&mut self, at: (f32, f32), dx: f32, dy: f32) {
        if !self.wheel_kid(at, |_, _| true) {
            self.habits.wheel = self.tell_wheel(at, dx, dy, Mods::default());
        }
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
        page.habits.deaf = self.deaf;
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
