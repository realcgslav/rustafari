//! Dragging links, pictures, text and whatever a page makes draggable, and dropping files and texts onto a page.
//!
//! The page where it begins and the page where it ends may be different ones, or in another program. So a page only tells what
//! it gives away ([`Page::lifted`]) and what it would do with something held over it ([`Page::drag_over`]); the browser stands between.

use crate::{
    events::LEFT,
    form,
    input::Mods,
    page::{Nook, Page},
};
use rf_dom::{Control, NodeId};
use rf_layout::Id;
use rf_render::Rect;
use rf_script::{Access, Field};
pub use rf_script::{Load, Parcel};
use std::{ops::Range, path::PathBuf, rc::Rc};

/// What may become of a dragged thing.
pub const COPY: u8 = 1;
pub const MOVE: u8 = 2;
pub const LINK: u8 = 4;
/// The page hasn't said, so everything is allowed.
pub const UNSET: u8 = 8;

const ALLOWED: [(&str, u8); 9] = [("none", 0), ("copy", COPY), ("move", MOVE), ("link", LINK), ("copyMove", COPY | MOVE), ("copyLink", COPY | LINK), ("linkMove", LINK | MOVE), ("all", COPY | MOVE | LINK), ("uninitialized", UNSET)];

fn name(effect: u8) -> &'static str {
    ALLOWED.iter().find(|a| a.1 == effect).map_or("none", |a| a.0)
}

fn effect(name: &str) -> u8 {
    ALLOWED.iter().find(|a| a.0 == name).map_or(0, |a| a.1)
}

/// How far the mouse goes with the button down before it carries something away.
const FAR: f32 = 5.0;

/// Something held over a page.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Freight {
    pub load: Load,
    /// `COPY`, `MOVE` and `LINK` together, or `UNSET`.
    pub allowed: u8,
    /// Selected text from a place where one writes: it moves unless the reader wants a copy.
    pub moves: bool,
    /// What to show next to the mouse.
    pub label: String,
}

impl Freight {
    /// Files from outside.
    pub fn files(paths: &[PathBuf]) -> Freight {
        let files = paths.iter().filter_map(|p| form::picked(p)).map(Parcel::Disk).collect();
        Freight { load: Load { texts: vec![], files }, allowed: COPY | MOVE | LINK, ..Freight::default() }
    }

    fn may(&self, effect: u8) -> bool {
        self.allowed & (effect | UNSET) != 0
    }

    /// What happens if the page under the mouse has no wish of its own.
    fn usual(&self, mods: Mods) -> u8 {
        let link = self.allowed == LINK || self.allowed == LINK | MOVE || self.allowed == UNSET && !self.moves && self.load.text("text/uri-list").is_some();
        let asked = match (mods.ctrl, mods.shift) {
            (true, true) => LINK,
            (true, false) => COPY,
            (false, true) => MOVE,
            _ => 0,
        };
        match () {
            _ if asked != 0 && self.may(asked) => asked,
            _ if self.moves && self.may(MOVE) || self.allowed == MOVE => MOVE,
            _ if link => LINK,
            _ if self.may(COPY) => COPY,
            _ => 0,
        }
    }

    /// What a text field does with it.
    fn written(&self, mods: Mods) -> u8 {
        match () {
            _ if self.words().is_none() => 0,
            _ if self.may(MOVE) && (self.moves && !mods.ctrl || !self.may(COPY)) => MOVE,
            _ if self.may(COPY) => COPY,
            _ => 0,
        }
    }

    fn words(&self) -> Option<&str> {
        self.load.text("text/plain").or_else(|| self.load.text("text/uri-list")).filter(|t| !t.is_empty())
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.load.files.iter().filter_map(|f| if let Parcel::Disk(f) = f { Some(f.path.clone()) } else { None }).collect()
    }
}

/// What lies under a pressed button and can be taken away.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Lift {
    what: What,
    /// The element that hears about it.
    node: NodeId,
    at: (f32, f32),
    /// It is in the air.
    going: bool,
    /// The browser hasn't been told yet.
    fresh: Option<Freight>,
}

#[derive(Clone, PartialEq, Debug)]
enum What {
    /// An element with `draggable`, a link or a picture.
    Thing,
    /// The selected text of the page.
    Text,
    /// The selected text of a field.
    Field(NodeId, Range<usize>),
}

/// What the page says to something held over it.
#[derive(Default)]
pub(crate) struct Over {
    node: Option<NodeId>,
    /// A frame that has it instead of the page.
    kid: Option<Rc<Nook>>,
    effect: u8,
    /// Whether a script takes care of it.
    own: bool,
    /// Where a text would land.
    pub(crate) caret: Option<(Id, Rect)>,
}

impl Page {
    // --- Where it begins ---

    /// What a press at a point could carry away.
    pub(crate) fn lift_at(&mut self, n: Option<NodeId>, at: (f32, f32)) -> Option<Lift> {
        let n = n?;
        let lift = |what, node| Some(Lift { what, node, at, going: false, fresh: None });
        if let Some(f) = self.state.focus.filter(|&f| f == n && self.doc.is_editable(f) && self.doc.control(f) != Some(Control::Password)) {
            let (r, to) = (self.edit.as_ref()?.range(), self.offset_at(f, self.field_point(f, at)?));
            return if r.contains(&to) { lift(What::Field(f, r), f) } else { None };
        }
        if self.on_selection(at, None) {
            return lift(What::Text, n);
        }
        let chain: Vec<NodeId> = [n].into_iter().chain(self.doc.flat_ancestors(n)).collect();
        let node = chain.into_iter().find(|&n| match self.doc.attr(n, "draggable") {
            Some(v) if v.eq_ignore_ascii_case("true") => true,
            Some(v) if v.eq_ignore_ascii_case("false") => false,
            _ => self.anchor_of(n) == Some(n) || self.doc.is_html(n, "img") && self.image_key(n).is_some(),
        })?;
        // In a text that one writes, dragging over a link selects.
        if self.doc.editing_host(node).is_some() && self.doc.attr(node, "draggable").is_none() { None } else { lift(What::Thing, node) }
    }

    /// Whether the press was on selected text, which stays selected in case it is carried away.
    pub(crate) fn keeps_selection(&self) -> bool {
        self.lift.as_ref().is_some_and(|l| l.what != What::Thing)
    }

    /// In the interface only text can be taken away, and not its buttons and pictures.
    pub fn fasten(&mut self) {
        self.lift.take_if(|l| l.what == What::Thing);
    }

    /// Puts the caret under the mouse, for pasting there. Returns whether one can write in this place.
    pub fn aim(&mut self, at: (f32, f32)) -> bool {
        if let Some((_, k, p)) = self.under(at) {
            return self.into(&k, |c| c.aim(p)).unwrap_or(false);
        }
        let Some(n) = self.node_at(at) else { return false };
        let field = self.doc.is_editable(n) && !self.doc.is_disabled(n) && self.doc.attr(n, "readonly").is_none();
        if !field && self.doc.editing_host(n).is_none() {
            return false;
        }
        self.press(at, 1, Mods::default());
        self.release(at, Mods::default(), false);
        true
    }

    /// The button moved. Once it is far enough, what lies under it goes along, unless the page objects.
    pub(crate) fn pull_away(&mut self, at: (f32, f32)) -> bool {
        let far = |l: &mut Lift| !l.going && (l.at.0 - at.0).hypot(l.at.1 - at.1) > FAR;
        let Some(l) = self.lift.take_if(far) else { return false };
        if !self.doc.is_connected(l.node) {
            return false;
        }
        let f = self.freight(&l);
        let heard = self.drag_event("dragstart", l.node, l.at, Mods::default(), Access::Write, &f, 0);
        let mut f = f;
        if let Some((go, allowed, _, load)) = heard {
            if !go {
                return false;
            }
            (f.load.texts, f.allowed) = (load.texts, allowed);
        }
        // Until a page says something, its element is only an element.
        if l.what == What::Thing && self.doc.attr(l.node, "draggable").is_none() && f.load.is_empty() {
            return false;
        }
        self.mouse(Some(l.node), "pointercancel", at, Mods::default(), &[("button", Field::Num(LEFT.0))]);
        (self.drag, self.buttons) = (None, 0.0);
        self.set_active(None);
        self.lift = Some(Lift { going: true, fresh: Some(f), ..l });
        true
    }

    fn freight(&mut self, l: &Lift) -> Freight {
        let brief = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = match &l.what {
            What::Text => Some((self.marked_text(), self.doc.editing_host(l.node).is_some())),
            What::Field(n, r) => Some((self.doc.value(*n).get(r.clone()).unwrap_or_default().to_owned(), self.doc.attr(*n, "readonly").is_none())),
            What::Thing => None,
        };
        if let Some((text, moves)) = text {
            return Freight { label: brief(&text), load: Load::plain(&text), allowed: UNSET, moves };
        }
        let picture = if self.doc.is_html(l.node, "img") { self.image_key(l.node) } else { None };
        let (link, alt) = (self.link(l.node), self.doc.attr(l.node, "alt").unwrap_or_default().to_owned());
        // A picture in a link is taken together with the link, as in Chrome.
        let Some(url) = link.as_ref().or(picture.as_ref()).filter(|u| u.scheme != "javascript").map(ToString::to_string) else {
            return Freight { label: brief(&self.doc.text_content(l.node)), allowed: UNSET, ..Freight::default() };
        };
        let name = Some(brief(&if picture.is_some() { alt } else { self.doc.text_content(self.anchor_of(l.node).unwrap_or(l.node)) })).filter(|s| !s.is_empty());
        let quoted = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
        let shown = match &picture {
            Some(p) => format!("<img src=\"{}\" alt=\"{}\">", quoted(&p.to_string()), quoted(name.as_deref().unwrap_or_default())),
            None => quoted(name.as_deref().unwrap_or(&url)),
        };
        let html = if link.is_some() { format!("<a href=\"{}\">{shown}</a>", quoted(&url)) } else { shown };
        let texts = [("text/uri-list", url.clone()), ("text/plain", url.clone()), ("text/html", html)];
        Freight { label: name.unwrap_or(url), load: Load { texts: texts.map(|(k, t)| (k.to_owned(), t)).into(), files: vec![] }, allowed: UNSET, moves: false }
    }

    /// What has just begun to be dragged. The mouse belongs to the browser from now on.
    pub fn lifted(&mut self) -> Option<Freight> {
        if let Some(f) = self.in_grabbed(Page::lifted).flatten() {
            self.let_go();
            return Some(f);
        }
        self.lift.as_mut()?.fresh.take()
    }

    /// The place where the dragging began hears that it goes on.
    pub fn drag_on(&mut self, at: (f32, f32), mods: Mods) {
        self.where_lifted(at, &mut |p, l, at| {
            p.drag_event("drag", l.node, at, mods, Access::Peek, &Freight { allowed: UNSET, ..Freight::default() }, 0);
            p.lift = Some(l);
        });
    }

    /// The dragging has ended with `effect`.
    pub fn drag_done(&mut self, at: (f32, f32), effect: u8) {
        self.where_lifted(at, &mut |p, l, at| {
            // Text that went to another page or program is taken away here.
            if effect == MOVE {
                p.take_away(&l);
            }
            p.drag_event("dragend", l.node, at, Mods::default(), Access::Peek, &Freight { allowed: UNSET, ..Freight::default() }, effect);
        });
    }

    fn where_lifted(&mut self, at: (f32, f32), f: &mut dyn FnMut(&mut Page, Lift, (f32, f32))) {
        self.each_kid_at(at, |p, at| p.where_lifted(at, f));
        if let Some(l) = self.lift.take_if(|l| l.going) {
            f(self, l, at);
        }
    }

    fn take_away(&mut self, l: &Lift) {
        match &l.what {
            What::Field(n, r) if self.state.focus == Some(*n) => {
                let r = r.clone();
                self.write("deleteByDrag", "", |e| {
                    e.select(r);
                    e.delete(crate::edit::Step::Left)
                });
            }
            What::Text if self.doc.editing_host(l.node).is_some() => self.edit_host("deleteByDrag", "", false, false),
            _ => {}
        }
    }

    // --- Where it ends ---

    /// Something is held over the page. What would become of it here, 0 when the page doesn't want it.
    pub fn drag_over(&mut self, at: (f32, f32), f: &Freight, mods: Mods) -> u8 {
        if let Some((_, k, p)) = self.under(at) {
            if !self.over.as_ref().and_then(|o| o.kid.as_ref()).is_some_and(|o| Rc::ptr_eq(o, &k)) {
                self.drag_out(f);
                self.over = Some(Over { kid: Some(k.clone()), ..Over::default() });
            }
            return self.into(&k, |c| c.drag_over(p, f, mods)).unwrap_or(0);
        }
        if self.over.as_ref().is_some_and(|o| o.kid.is_some()) {
            self.drag_out(f);
        }
        let Some(n) = self.node_at(at).or_else(|| self.root()) else { return 0 };
        let old = self.over.as_ref().and_then(|o| o.node);
        if old != Some(n) {
            self.drag_event("dragenter", n, at, mods, Access::Peek, f, f.usual(mods));
            if let Some(o) = old.filter(|&o| self.doc.is_connected(o)) {
                self.drag_event("dragleave", o, at, mods, Access::Peek, f, 0);
            }
        }
        let heard = self.drag_event("dragover", n, at, mods, Access::Peek, f, f.usual(mods));
        let own = heard.filter(|h| !h.0).map(|h| h.2);
        let (usual, caret) = if own.is_some() { (0, None) } else { self.usual_drop(n, at, f, mods) };
        let effect = own.map_or(usual, |e| if f.may(e) { e } else { 0 });
        let caret = caret.and_then(|(n, to)| match to {
            Place::Field(i) => self.place(n, i, self.fonts.as_deref()?),
            Place::Text(s) => self.caret_rect(s),
        });
        self.repaint |= self.over.as_ref().and_then(|o| o.caret) != caret;
        self.over = Some(Over { node: Some(n), kid: None, effect, own: own.is_some(), caret });
        effect
    }

    /// What the browser itself does with something dropped on an element, and where a text lands.
    fn usual_drop(&mut self, n: NodeId, at: (f32, f32), f: &Freight, mods: Mods) -> (u8, Option<(NodeId, Place)>) {
        let chain: Vec<NodeId> = [n].into_iter().chain(self.doc.flat_ancestors(n)).collect();
        if let Some(&c) = chain.iter().find(|&&n| self.doc.control(n).is_some()) {
            if self.doc.is_disabled(c) {
                return (0, None);
            }
            if self.doc.control(c) == Some(Control::File) {
                return (if f.paths().is_empty() || !f.may(COPY) { 0 } else { COPY }, None);
            }
            if !self.doc.is_editable(c) || self.doc.attr(c, "readonly").is_some() {
                return (0, None);
            }
            let effect = f.written(mods);
            let place = self.field_point(c, at).map(|p| (c, Place::Field(self.offset_at(c, p))));
            return (if place.is_some() { effect } else { 0 }, place.filter(|_| effect != 0));
        }
        match self.doc.editing_host(n) {
            Some(h) if self.scripted() && f.written(mods) != 0 => {
                let place = self.place_near(at, Some(h)).map(|s| (h, Place::Text(s)));
                (if place.is_some() { f.written(mods) } else { 0 }, place)
            }
            _ => (0, None),
        }
    }

    /// It went elsewhere, or was given up.
    pub fn drag_out(&mut self, f: &Freight) {
        let Some(o) = self.over.take() else { return };
        self.repaint |= o.caret.is_some();
        if let Some(k) = o.kid {
            self.into(&k, |c| c.drag_out(f));
        } else if let Some(n) = o.node.filter(|&n| self.doc.is_connected(n)) {
            self.drag_event("dragleave", n, self.mouse.unwrap_or_default(), Mods::default(), Access::Peek, f, 0);
        }
    }

    /// It was let go here. What became of it, or `None` when the page has nothing to do with it.
    pub fn drop_here(&mut self, at: (f32, f32), f: &Freight, mods: Mods) -> Option<u8> {
        // The page may have changed since the mouse last moved.
        if self.drag_over(at, f, mods) == 0 {
            let refused = self.refuses();
            self.drag_out(f);
            return refused.then_some(0);
        }
        self.dropped(at, f, mods)
    }

    /// Whether a script has said that nothing may be dropped here.
    fn refuses(&self) -> bool {
        self.over.as_ref().is_some_and(|o| o.own || o.kid.as_ref().is_some_and(|k| k.peek(Page::refuses)))
    }

    fn dropped(&mut self, at: (f32, f32), f: &Freight, mods: Mods) -> Option<u8> {
        let o = self.over.take()?;
        self.repaint |= o.caret.is_some();
        if let Some(k) = o.kid {
            let (_, _, p) = self.under(at)?;
            return self.into(&k, |c| c.dropped(p, f, mods)).flatten();
        }
        let n = o.node?;
        self.gesture(false);
        if let Some((false, _, effect, _)) = self.drag_event("drop", n, at, mods, Access::Read, f, o.effect) {
            return Some(if f.may(effect) { effect } else { 0 });
        }
        if o.own || !self.doc.is_connected(n) {
            return Some(0);
        }
        let (effect, place) = self.usual_drop(n, at, f, mods);
        let Some((to, place)) = place else {
            let c = [n].into_iter().chain(self.doc.flat_ancestors(n)).find(|&n| self.doc.control(n) == Some(Control::File))?;
            self.attach(c, &f.paths());
            return Some(effect);
        };
        let text = f.words()?.to_owned();
        // What is moved within the page goes away first, and then nobody has to take it away at the end.
        let own = self.lift.as_mut().filter(|l| l.going && effect == MOVE).map(|l| (std::mem::replace(&mut l.what, What::Thing), l.node));
        match place {
            Place::Field(mut i) => {
                match own {
                    Some((What::Field(from, r), _)) if from == to && (r.start..=r.end).contains(&i) => return Some(0),
                    Some((what, node)) => {
                        if let What::Field(from, r) = &what
                            && *from == to
                            && i > r.end
                        {
                            i -= r.len();
                        }
                        self.take_away(&Lift { what, node, at, going: true, fresh: None });
                    }
                    None => {}
                }
                self.set_focus(Some(to), true);
                self.selection = None;
                self.write("insertFromDrop", &text, |e| {
                    e.go(i, false);
                    let done = e.insert(&text);
                    let end = e.caret();
                    e.select(i.min(end)..end);
                    done
                });
            }
            Place::Text(s) => {
                if own.is_some() && self.on_selection(at, None) {
                    return Some(0);
                }
                let within = matches!(own, Some((What::Text, _)));
                if let Some((what, node)) = own.filter(|_| !within) {
                    self.take_away(&Lift { what, node, at, going: true, fresh: None });
                }
                self.set_focus(Some(to), true);
                self.script(|r| r.put(s, &text, within));
                (self.blink, self.repaint) = (true, true);
            }
        }
        self.remark();
        self.tell_selection();
        Some(effect)
    }

    /// Tells an element about the dragging. `None` when nobody listens.
    fn drag_event(&mut self, kind: &str, n: NodeId, at: (f32, f32), mods: Mods, access: Access, f: &Freight, effect_now: u8) -> Option<(bool, u8, u8, Load)> {
        let mut fields = Page::point(at, mods);
        fields.push(("buttons", Field::Num(if matches!(kind, "drop" | "dragend") { 0.0 } else { 1.0 })));
        let (go, allowed, now, load) = self.script(|r| if r.wants(kind) { r.drag(Some(n), kind, &fields, access, &f.load, (name(f.allowed), name(effect_now))) } else { None }).flatten()?;
        Some((go, effect(&allowed), effect(&now), load))
    }
}

/// Where a text lands: in a field, or in an element that one writes in.
enum Place {
    Field(usize),
    Text(crate::marks::Spot),
}
