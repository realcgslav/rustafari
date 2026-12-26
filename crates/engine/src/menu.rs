//! The right button: the page hears about it first, and unless it has a menu of its own, the browser learns what lies there.

use crate::{
    events::{LEFT, RIGHT},
    input::{Act, Mods},
    page::Page,
    text::Pos,
};
use rf_dom::NodeId;
use rf_net::{Request, Url};
use rf_script::Field;

/// What a menu can be about.
#[derive(Debug, Default)]
pub struct Under {
    pub link: Option<Url>,
    /// The picture's address, and what saves it.
    pub picture: Option<(Url, Act)>,
    /// The file behind the link.
    pub file: Option<Act>,
    /// Whether one can write there.
    pub field: bool,
}

impl Page {
    /// A press of the right button. `None` when the page has taken it. With Shift the reader gets the browser's menu whatever
    /// the page says.
    pub fn press_right(&mut self, at: (f32, f32), mods: Mods) -> Option<Under> {
        self.glide = None;
        if let Some(under) = self.press_kid(at, |p, at| p.press_right(at, mods)) {
            if under.is_some() {
                self.let_go();
            }
            return under;
        }
        let n = self.node_at(at);
        self.set_hover(n);
        if self.tell_press(n, at, 1, mods, RIGHT) {
            self.point_right(n.filter(|&n| self.doc.is_connected(n)), at);
        }
        if !self.tell_menu(n, at, mods, true) && !mods.shift {
            return None;
        }
        // The menu gets the release.
        self.buttons = 0.0;
        Some(self.about(n))
    }

    /// The release of the right button after a press that the page has taken.
    pub fn release_right(&mut self, at: (f32, f32), mods: Mods) {
        if self.release_right_kid(at, mods) {
            return;
        }
        let up = self.node_at(at);
        self.tell_release(up, at, mods, RIGHT);
        self.tell_aux(up, at, mods, RIGHT.0);
    }

    /// The menu asked for with the keyboard: what it is about and where it goes. `None` when the page has shown its own.
    pub fn menu_by_key(&mut self) -> Option<(Under, (f32, f32))> {
        let place = self.focus_rect().map(|r| (r.x0 + 4.0, r.y1.min(r.y0 + 24.0)));
        if let Some(out) = self.in_focus(Page::menu_by_key) {
            return out.map(|(under, at)| (under, place.unwrap_or(at)));
        }
        let at = place.unwrap_or((8.0, 8.0));
        let n = self.state.focus;
        self.tell_menu(n, at, Mods::default(), false).then(|| (self.about(n), at))
    }

    fn tell_menu(&mut self, n: Option<NodeId>, at: (f32, f32), mods: Mods, mouse: bool) -> bool {
        let (button, held) = if mouse { RIGHT } else { (LEFT.0, 0.0) };
        self.mouse(n, "contextmenu", at, mods, &[("button", Field::Num(button)), ("buttons", Field::Num(held))])
    }

    /// The keyboard and the caret follow the right button, but what is already selected under it stays.
    fn point_right(&mut self, n: Option<NodeId>, at: (f32, f32)) {
        let target = n.into_iter().flat_map(|n| [n].into_iter().chain(self.doc.flat_ancestors(n))).find(|&n| self.focusable(n));
        let writes = target.is_some_and(|n| self.doc.is_editable(n));
        self.set_focus(target, writes);
        if let Some(n) = target.filter(|_| writes) {
            self.selection = None;
            let to = self.field_point(n, at).map_or(0, |p| self.offset_at(n, p));
            if let Some(e) = self.edit.as_mut().filter(|e| e.range().is_empty() || !(e.range().start..=e.range().end).contains(&to)) {
                e.go(to, false);
            }
        } else if !self.on_selection(at, n) {
            self.selection = None;
            if let Some(h) = n.and_then(|n| self.doc.editing_host(n)) {
                (self.marked.chosen, self.marked.caret) = (None, self.place_near(at, Some(h)));
            }
        }
        self.remark();
        self.tell_selection();
    }

    /// Whether the selected text of the page lies under a point of the window, or beside it in the same line of `n`,
    /// so that nobody has to aim at a short word.
    pub(crate) fn on_selection(&self, (x, y): (f32, f32), n: Option<NodeId>) -> bool {
        let ends = self.selection.filter(|(a, b): &(Pos, Pos)| a != b).and_then(|(a, b)| Some([self.spot_of(a)?, self.spot_of(b)?]));
        ends.is_some_and(|e| {
            let order = crate::marks::Order::new(self, &self.view.as_ref().unwrap().0);
            let e = if order.comes_first(e[0], e[1]) { e } else { [e[1], e[0]] };
            let beside = n.is_some_and(|n| e.iter().any(|s| self.doc.ancestors(s.0).any(|a| a == n)));
            self.range_boxes(e).iter().any(|[l, t, w, h]| (*t..t + h).contains(&y) && (beside || (*l..l + w).contains(&x)))
        })
    }

    fn about(&mut self, n: Option<NodeId>) -> Under {
        let Some(n) = n else { return Under::default() };
        let link = self.link(n);
        let name = self.anchor_of(n).and_then(|a| self.doc.attr(a, "download")).unwrap_or_default().to_owned();
        let picture = Some(n).filter(|&n| self.doc.is_html(n, "img") || self.doc.is_html(n, "input")).and_then(|n| self.image_key(n));
        Under {
            picture: picture.and_then(|u| Some((u.clone(), self.keep(&u, String::new())?))),
            file: link.as_ref().filter(|u| u.is_http()).and_then(|u| self.keep(u, name)),
            link,
            field: self.doc.is_editable(n) || self.doc.editing_host(n).is_some(),
        }
    }

    /// What saves the file at an address for the reader, whatever the page is allowed to do by itself.
    fn keep(&mut self, url: &Url, name: String) -> Option<Act> {
        // What is behind a `blob:` address only the page knows.
        let data = if url.scheme == "blob" { Some(self.script(|r| r.blob(url)).flatten()?) } else { None };
        let request = Request { dest: "empty", from: Some(self.sender()), within: self.within(), ..url.clone().into() };
        Some(Act::Save { request, name, data })
    }
}
