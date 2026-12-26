//! Mysz i klawiatura: fokus, pola formularzy, zaznaczanie i przewijanie.

use crate::{
    edit::{Edit, Step},
    events::{LEFT, MIDDLE},
    form,
    page::{Page, controls::Part},
    text::Pos,
};
use rf_css::{selector::stir, style::{Cursor, WritingMode}};
use rf_dom::{Control, NodeId, Ns};
use rf_layout::{Id, Kind};
use rf_script::{Load, Order};
use rf_net::{Request, Url};
use rf_render::{Hit, Motion, Rect, thumb, wide};
use rf_text::Fonts;
use std::path::PathBuf;

/// Klawisz niezależny od systemu okien.
#[derive(Clone, PartialEq, Debug)]
pub enum Key {
    /// Wpisany tekst, a z Ctrl lub Alt nazwa klawisza.
    Text(String),
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// The key that opens a menu.
    Menu,
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Skutek zdarzenia, którym zajmuje się okno.
#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    /// Strona obsłużyła zdarzenie sama.
    Done,
    /// Przejście pod adres, w nowej karcie albo w tej samej.
    Go { request: Request, tab: bool, replace: bool },
    /// Zapisanie pliku. `data` to treść, którą strona ma u siebie, i jej typ.
    Save { request: Request, name: String, data: Option<(String, Vec<u8>)> },
    /// Something for a tab that a script opened, by its number.
    Window(u64, Order<Request>),
    /// The page asks for itself once more, perhaps because of what the reader did.
    Reload(bool),
    /// A script walks through the history of the tab.
    Step(i32),
    /// Skrypt zmienił adres bez wczytywania strony.
    State { url: Url, replace: bool },
    /// Otwarcie okienka, w którym wypełnia się pole: listy, kalendarza, kolorów albo wyboru plików.
    Pick(NodeId),
    /// A script puts text on the clipboard.
    Copy(String),
    /// Komunikat dla użytkownika.
    Note(&'static str),
    /// Something on the page wants the whole screen, or gives it back. The page waits for [`Page::filled`].
    Full(bool),
}

/// Czego potrzebuje okienko, w którym wypełnia się pole.
pub enum Ask {
    List(Vec<Item>),
    /// Atrybut `accept` i czy wolno wybrać wiele plików.
    Files { accept: String, many: bool },
    Color(String),
    /// Rodzaj pola (`date`, `month`, `week`, `datetime-local`), wartość i granice.
    Date { kind: String, value: String, min: String, max: String },
}

/// Pozycja rozwijanej listy.
pub struct Item {
    pub node: NodeId,
    pub label: String,
    pub disabled: bool,
    pub chosen: bool,
    /// Nagłówek grupy, którego nie da się wybrać.
    pub group: bool,
}

/// Co przeciąga mysz.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Drag {
    Page,
    Field(NodeId),
    /// Uchwyt pola `<input type=range>` i wartość sprzed przeciągania.
    Slider(NodeId, f64),
    /// A part of the controls of a film.
    Film(NodeId, Part),
    /// Suwak okna albo pudełka, oś i miejsce chwytu na suwaku.
    Bar { target: Option<NodeId>, axis: usize, grab: f32 },
}

impl Drag {
    pub(crate) fn node(&self) -> Option<NodeId> {
        match *self {
            Drag::Page => None,
            Drag::Field(n) | Drag::Slider(n, _) | Drag::Film(n, _) => Some(n),
            Drag::Bar { target, .. } => target,
        }
    }
}

/// Płynne przewijanie do celu. Bez elementu przewija się cała strona.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Glide {
    pub target: Option<NodeId>,
    pub to: (f32, f32),
    /// In how many seconds the remaining distance shrinks e times.
    pub pace: f32,
}

/// The pace of a page that rolls on after the fingers lift, and of one that follows the wheel and the keyboard.
pub const FLING: f32 = 0.4;
const STEP: f32 = 0.05;

/// Suwak: do kogo należy, oś, prostokąt w oknie strony i odcinek toru.
struct Bar {
    target: Option<NodeId>,
    axis: usize,
    thumb: Rect,
    track: Rect,
}

fn axis(p: (f32, f32), i: usize) -> f32 {
    if i == 0 { p.0 } else { p.1 }
}

impl Page {
    // --- Wskaźnik ---

    pub(crate) fn hit(&mut self, at: (f32, f32)) -> Option<Hit> {
        // What can be hit is known only together with the paint commands.
        self.completed();
        let (tree, list) = self.view.as_ref()?;
        let (hit, veils) = list.hit_all(tree, at, self.scroll);
        // A drawing that lets the pointer through may have parts that don't. Maps are made this way.
        for v in veils.into_iter().rev() {
            if let Some(svg) = self.drawing_in(v.id)
                && !self.drawn_at(svg, v.at, true).is_empty()
            {
                return Some(v);
            }
        }
        hit
    }

    /// The `<svg>` that the box belongs to, if it is one.
    fn drawing_in(&self, id: Id) -> Option<NodeId> {
        let b = &self.view.as_ref()?.0.boxes[id];
        b.node.filter(|&n| b.kind == Kind::Replaced && self.doc.ns(n) == Some(Ns::Svg))
    }

    /// The same among what is ready to be painted.
    pub(crate) fn hit_ready(&self, at: (f32, f32)) -> Option<Hit> {
        let (tree, list) = self.view.as_ref()?;
        list.hit(tree, at, self.scroll)
    }

    /// The element under a point of the window, which may be a part of a drawing.
    pub fn node_at(&mut self, at: (f32, f32)) -> Option<NodeId> {
        self.nodes_at(at, true).into_iter().next()
    }

    /// The same with the other parts of the same drawing that lie under the point, unless `one` is enough. The topmost comes first.
    pub(crate) fn nodes_at(&mut self, at: (f32, f32), one: bool) -> Vec<NodeId> {
        let Some(hit) = self.hit(at) else { return vec![] };
        let Some(svg) = self.drawing_in(hit.id) else { return self.node_of(hit).into_iter().collect() };
        let mut all = self.drawn_at(svg, hit.at, one);
        if all.is_empty() || !one {
            all.push(svg);
        }
        all
    }

    /// The element with a box under a point of the window.
    pub(crate) fn boxed_at(&mut self, at: (f32, f32)) -> Option<NodeId> {
        let hit = self.hit(at)?;
        self.node_of(hit)
    }

    fn node_of(&self, hit: Hit) -> Option<NodeId> {
        let (tree, _) = self.view.as_ref()?;
        let node = tree.boxes[hit.id].node.or_else(|| {
            // Pudełko pseudoelementu lub anonimowe należy do najbliższego elementu wyżej.
            let parents = tree.parents();
            std::iter::successors(Some(hit.id), |&i| Some(parents[i]).filter(|&p| p != i)).find_map(|i| tree.boxes[i].node)
        })?;
        if self.doc.element_name(node).is_some() { Some(node) } else { self.doc.flat_parent(node) }
    }

    /// Whether the mouse is on the label that stands in for the missing `<summary>` of this `<details>`.
    pub(crate) fn on_label(&self, n: NodeId) -> bool {
        let named = self.doc.is_html(n, "details") && self.doc.summary(n).is_none();
        let (Some(at), Some((tree, _)), true) = (self.mouse, &self.view, named) else { return false };
        let (Some(own), Some(rect)) = (tree.box_of(n), self.window_rect(n)) else { return false };
        // The label stands first and is as wide as the element.
        tree.boxes[own].children.first().is_some_and(|&c| at.1 >= rect.y0 && at.1 - rect.y0 < tree.boxes[c].y + tree.boxes[c].h - tree.boxes[own].y)
    }

    /// Łańcuchy przodków, których stan się zmienia. Wspólni przodkowie zostają w tym samym stanie.
    fn touched(&self, old: Option<NodeId>, new: Option<NodeId>) -> Vec<NodeId> {
        let chain = |n: Option<NodeId>| -> Vec<NodeId> { n.into_iter().flat_map(|n| [n].into_iter().chain(self.doc.flat_ancestors(n))).collect() };
        let (a, b) = (chain(old), chain(new));
        let common = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
        let mut out = [&a[..a.len() - common], &b[..b.len() - common]].concat();
        // `:focus` i `:active` dotyczą samego elementu, także gdy jest przodkiem drugiego.
        out.extend(old.into_iter().chain(new));
        out.sort_by_key(|n| n.index());
        out.dedup();
        out
    }

    pub(crate) fn set_hover(&mut self, n: Option<NodeId>) {
        if self.state.hover != n {
            let touched = self.touched(self.state.hover, n);
            self.change(stir::HOVER, &touched, |p| p.state.hover = n);
        }
    }

    pub(crate) fn set_active(&mut self, n: Option<NodeId>) {
        if self.state.active != n {
            let touched = self.touched(self.state.active, n);
            self.change(stir::ACTIVE, &touched, |p| p.state.active = n);
        }
    }

    /// Ruch myszy. Zwraca, czy trzeba odświeżyć obraz.
    pub fn moved(&mut self, at: Option<(f32, f32)>) -> bool {
        if let Some(changed) = self.move_kids(at) {
            return changed;
        }
        let new = std::mem::replace(&mut self.mouse, at) != at;
        if at.is_some_and(|at| self.pull_away(at)) {
            return true;
        }
        if let (Some(drag), Some(at)) = (self.drag, at) {
            let old = self.state.hover;
            if self.scripted() {
                let n = self.node_at(at);
                self.set_hover(n);
            }
            self.tell_move(old, new);
            return self.dragged(drag, at);
        }
        let old = self.state.hover;
        let n = at.and_then(|p| self.node_at(p));
        self.set_hover(n);
        self.tell_move(old, new);
        self.film_pointed(new);
        self.outdated()
    }

    /// Mysz jest nad ramką w elemencie `n`. Jej ruchy nie dochodzą do strony.
    pub(crate) fn hover_kid(&mut self, n: NodeId) {
        let old = self.state.hover;
        self.set_hover(Some(n));
        self.tell_move(old, false);
    }

    /// Sprawdza jeszcze raz, co leży pod nieruchomą myszą.
    pub fn moved_again(&mut self) -> bool {
        self.drag.is_none() && self.moved(self.mouse)
    }

    fn dragged(&mut self, drag: Drag, at: (f32, f32)) -> bool {
        match drag {
            Drag::Page => {
                let Some(to) = self.pos_at(at) else { return false };
                let Some((from, old)) = self.selection else { return false };
                self.selection = Some((from, to));
                if from != to {
                    self.marked.caret = None;
                }
                if old == to {
                    return false;
                }
            }
            Drag::Field(n) => {
                let Some(to) = self.field_point(n, at).map(|p| self.offset_at(n, p)) else { return false };
                let Some(e) = &mut self.edit else { return false };
                e.go(to, true);
                self.reveal = Some(n);
            }
            Drag::Slider(n, _) => {
                let (Some(r), Some(across)) = (self.window_rect(n), self.sliding(n)) else { return false };
                let (a, b, p, thick) = if across.0 { (r.y0, r.y1, at.1, r.w()) } else { (r.x0, r.x1, at.0, r.h()) };
                // Uchwyt ma stały rozmiar, więc jego środek nie dochodzi do końców toru.
                let thumb = self.view.as_ref().and_then(|v| v.0.slider_thumb(v.0.box_of(n)?).map(|t| v.0.boxes[t].w));
                let half = thumb.unwrap_or(thick.min(16.0)) / 2.0;
                let k = ((p - a - half) / (b - a - 2.0 * half).max(1.0)).clamp(0.0, 1.0) as f64;
                let range = self.doc.range(n);
                self.slide(n, range.min + if across.1 { 1.0 - k } else { k } * (range.max - range.min));
                return true;
            }
            Drag::Film(n, part) => {
                self.film_dragged(n, part, at);
                return true;
            }
            Drag::Bar { target, axis: i, grab } => {
                let Some(bar) = self.all_bars().into_iter().find(|b| b.target == target && b.axis == i) else { return false };
                let (t0, t1) = if i == 0 { (bar.track.x0, bar.track.x1) } else { (bar.track.y0, bar.track.y1) };
                let long = if i == 0 { bar.thumb.w() } else { bar.thumb.h() };
                let k = ((axis(at, i) - grab - t0 - 2.0) / (t1 - t0 - long - 4.0).max(1.0)).clamp(0.0, 1.0);
                let (mut to, room) = (self.offset(target), self.room(target));
                *(if i == 0 { &mut to.0 } else { &mut to.1 }) = room[i].0 + k * (room[i].1 - room[i].0);
                return self.scroll_target(target, to);
            }
        }
        self.remark();
        self.tell_selection();
        true
    }

    /// Punkt okna we współrzędnych układu pola, nawet gdy leży poza nim.
    pub(crate) fn field_point(&self, n: NodeId, at: (f32, f32)) -> Option<(f32, f32)> {
        let (tree, list) = self.view.as_ref()?;
        let mut id = tree.box_of(n)?;
        while tree.boxes[id].lines.is_empty() {
            id = *tree.boxes[id].children.first()?;
        }
        let t = list.clips[list.clip_of_lines(tree, id) as usize].total;
        Some((at.0 + self.scroll.0 - t.0, at.1 + self.scroll.1 - t.1))
    }

    /// Wciśnięcie lewego przycisku. `clicks` to liczba szybkich kliknięć w tym samym miejscu.
    pub fn press(&mut self, at: (f32, f32), clicks: u8, mods: Mods) -> Option<Act> {
        self.glide = None;
        if let Some(act) = self.press_kid(at, |p, at| p.press(at, clicks, mods)) {
            return act;
        }
        if let Some(bar) = self.bar_at(at) {
            let (start, long) = if bar.axis == 0 { (bar.thumb.x0, bar.thumb.w()) } else { (bar.thumb.y0, bar.thumb.h()) };
            let grab = axis(at, bar.axis) - start;
            // Kliknięcie w tor obok suwaka przenosi go środkiem pod wskaźnik.
            let grab = if (0.0..long).contains(&grab) { grab } else { long / 2.0 };
            let drag = Drag::Bar { target: bar.target, axis: bar.axis, grab };
            self.drag = Some(drag);
            self.dragged(drag, at);
            return Some(Act::Done);
        }
        let n = self.node_at(at);
        self.set_hover(n);
        // The page hears nothing about the controls, as in Chrome. Otherwise a page that plays and pauses on a click would do it twice.
        if let Some(act) = n.and_then(|n| self.film_press(n, at)) {
            return Some(act);
        }
        self.set_active(n);
        self.clicks = clicks;
        if !self.tell_press(n, at, clicks, mods, LEFT) {
            return Some(Act::Done);
        }
        // Skrypt mógł przebudować stronę pod myszą.
        let n = n.filter(|&n| self.doc.is_connected(n));
        let chain: Vec<NodeId> = n.into_iter().flat_map(|n| [n].into_iter().chain(self.doc.flat_ancestors(n))).collect();
        let target = chain.iter().copied().find(|&n| self.focusable(n));
        let same = target.is_some() && target == self.state.focus;
        self.set_focus(target, target.is_some_and(|n| self.doc.is_editable(n)));
        if clicks == 1 && !mods.shift {
            self.lift = self.lift_at(n, at);
        }
        if self.keeps_selection() {
            return Some(Act::Done);
        }
        // The user's choice wins over one that a script made before the last layout.
        (self.marked.chosen, self.marked.caret) = (None, None);
        if let Some(n) = target.filter(|&n| self.doc.is_editable(n)) {
            self.selection = None;
            let to = self.field_point(n, at).map_or(0, |p| self.offset_at(n, p));
            let e = self.edit.as_mut()?;
            e.column = None;
            match clicks {
                1 => e.go(to, mods.shift && same),
                2 => {
                    let r = crate::edit::word_at(e.text(), to);
                    e.select(r);
                }
                _ => e.select_all(),
            }
            self.drag = Some(Drag::Field(n));
        } else {
            let host = n.and_then(|n| self.doc.editing_host(n));
            let label = host.is_none() && chain.iter().any(|&n| self.anchor_of(n) == Some(n) || self.doc.control(n).is_some() || self.doc.is_html(n, "summary"));
            let pos = if label { None } else { self.pos_at(at) };
            match (pos, self.selection) {
                (Some(p), Some((from, _))) if mods.shift => self.selection = Some((from, p)),
                (Some(p), _) if clicks >= 2 => self.select_around(p, clicks > 2),
                (p, _) => self.selection = p.map(|p| (p, p)),
            }
            if let Some(h) = host.filter(|_| clicks == 1 && !mods.shift) {
                self.marked.caret = self.place_near(at, Some(h));
            }
            // What can be carried away isn't selected by dragging over it.
            self.drag = pos.filter(|_| clicks == 1 && self.lift.is_none()).map(|_| Drag::Page);
        }
        if let Some(n) = target.filter(|&n| self.doc.control(n) == Some(Control::Range)) {
            let drag = Drag::Slider(n, self.doc.range(n).value);
            self.drag = Some(drag);
            self.dragged(drag, at);
        }
        self.remark();
        self.tell_selection();
        let list = target.filter(|&n| self.doc.control(n) == Some(Control::Select) && !self.doc.is_listbox(n));
        Some(list.map_or(Act::Done, Act::Pick))
    }

    /// Puszczenie lewego lub środkowego przycisku. Kliknięcie liczy się, gdy wciśnięto go nad tym samym elementem.
    pub fn release(&mut self, at: (f32, f32), mods: Mods, middle: bool) -> (Option<NodeId>, Option<Act>) {
        if let Some(act) = self.release_kid(at, mods, middle) {
            return (None, act);
        }
        if let Some(Drag::Film(n, part)) = self.drag {
            self.drag = None;
            return (None, Some(self.film_released(n, part, at)));
        }
        if self.keeps_selection() && !middle {
            self.unselect(at);
        }
        self.lift = None;
        let up = self.node_at(at);
        self.tell_release(up, at, mods, if middle { MIDDLE } else { LEFT });
        let pressed = self.state.active.filter(|&n| self.doc.is_connected(n));
        self.set_active(None);
        let drag = self.drag.take();
        if let Some(Drag::Slider(n, before)) = drag
            && self.doc.range(n).value != before
        {
            self.note(rf_script::Note::Changed(n));
        }
        let selected = drag == Some(Drag::Page) && self.selection.is_some_and(|s| s.0 != s.1);
        if matches!(drag, Some(Drag::Bar { .. })) || !self.scripted() && (selected || matches!(drag, Some(Drag::Field(n)) if !self.doc.has_picker(n))) {
            return (None, None);
        }
        let chain = |n: Option<NodeId>| n.into_iter().flat_map(|n| [n].into_iter().chain(self.doc.flat_ancestors(n)));
        let Some(n) = chain(pressed).find(|&a| chain(up).any(|b| a == b)) else { return (None, None) };
        let clicks = std::mem::replace(&mut self.clicks, 1);
        let act = self.tell_click(n, at, clicks, mods, middle);
        (Some(n), act.unwrap_or_else(|| self.activate(n, at, middle || mods.ctrl).or_else(|| if middle { None } else { self.film_clicked(n, clicks) })))
    }

    /// A click on selected text that nobody carried away.
    fn unselect(&mut self, at: (f32, f32)) {
        if let Some(n) = self.state.focus.filter(|&n| self.doc.is_editable(n)) {
            let to = self.field_point(n, at).map_or(0, |p| self.offset_at(n, p));
            self.edit.iter_mut().for_each(|e| e.go(to, false));
        } else {
            self.selection = self.pos_at(at).map(|p| (p, p));
            let host = self.node_at(at).and_then(|n| self.doc.editing_host(n));
            (self.marked.chosen, self.marked.caret) = (None, host.and_then(|h| self.place_near(at, Some(h))));
        }
        self.remark();
        self.tell_selection();
    }

    /// Wciśnięcie środkowego przycisku nie przenosi fokusu ani nie zaznacza tekstu.
    pub fn press_middle(&mut self, at: (f32, f32)) {
        if self.press_kid(at, |p, at| p.press_middle(at)).is_some() {
            return;
        }
        let n = self.node_at(at);
        self.set_active(n);
        self.tell_press(self.state.active, at, 1, Mods::default(), MIDDLE);
    }

    /// Działanie klikniętego elementu albo jego najbliższego przodka, który ma jakieś działanie.
    fn activate(&mut self, n: NodeId, at: (f32, f32), tab: bool) -> Option<Act> {
        for n in [n].into_iter().chain(self.doc.flat_ancestors(n)).collect::<Vec<_>>() {
            if self.anchor_of(n) == Some(n) {
                let url = self.link(n)?;
                let file = self.doc.attr(n, "download").and_then(|_| self.paper_file());
                if let Some(act) = self.save(n, &url, file) {
                    return Some(act);
                }
                let target = self.doc.attr(n, "target").map(str::to_owned);
                return Some(self.leave_for(Request { activated: true, ..self.follows(n, url) }, target.as_deref(), tab, false));
            }
            if let Some(kind) = self.doc.control(n) {
                if self.doc.is_disabled(n) {
                    return None;
                }
                match kind {
                    Control::Submit | Control::Image => {
                        let r = self.window_rect(n).unwrap_or_default();
                        return self.submit(self.doc.form_of(n)?, Some(n), (at.0 - r.x0, at.1 - r.y0), tab);
                    }
                    Control::Reset => self.reset(self.doc.form_of(n)?),
                    _ if self.doc.has_picker(n) => return Some(Act::Pick(n)),
                    Control::Check => self.check(&[n], n, !self.doc.is_checked(n)),
                    Control::Radio => self.check(&self.doc.radio_group(n), n, true),
                    _ => return None,
                }
                return Some(Act::Done);
            }
            if self.doc.is_html(n, "option") {
                let list = self.doc.ancestors(n).find(|&p| self.doc.control(p) == Some(Control::Select))?;
                self.choose(list, n);
                return Some(Act::Done);
            }
            if self.doc.is_html(n, "label") {
                let target = match self.doc.attr(n, "for") {
                    Some(id) => self.doc.descendants(self.doc.scope(n)).find(|&c| self.doc.attr(c, "id") == Some(id)),
                    None => self.doc.descendants(n).find(|&c| self.doc.control(c).is_some()),
                };
                let target = target.filter(|&c| self.doc.control(c).is_some() && !self.doc.is_disabled(c))?;
                self.set_focus(Some(target), self.doc.is_editable(target));
                return self.activate(target, at, tab).or(Some(Act::Done));
            }
            let folder = if self.on_label(n) { Some(n) } else { self.doc.parent(n).filter(|&d| self.doc.is_html(n, "summary") && self.doc.is_html(d, "details")) };
            if let Some(d) = folder {
                if self.doc.attr(d, "open").is_some() { self.doc.remove_attr(d, "open") } else { self.doc.set_attr(d, "open", "") }
                self.stale.push(d);
                return Some(Act::Done);
            }
        }
        None
    }

    /// Kształt wskaźnika nad ostatnim położeniem myszy.
    pub fn cursor(&mut self) -> Cursor {
        let Some(at) = self.mouse else { return Cursor::Default };
        if let Some(c) = self.cursor_kid() {
            return c;
        }
        if self.bar_at(at).is_some() {
            return Cursor::Default;
        }
        let Some(hit) = self.hit(at) else { return Cursor::Default };
        if self.drawing_in(hit.id).is_some() {
            let style = self.node_at(at).and_then(|n| self.style_for(n, "cursor"));
            return style.map(|s| s.0.cursor).filter(|c| *c != Cursor::Auto).unwrap_or(Cursor::Default);
        }
        let Some((tree, _)) = &self.view else { return Cursor::Default };
        let b = &tree.boxes[hit.id];
        match b.style.cursor {
            Cursor::Auto if matches!(b.kind, Kind::Text(_)) && b.style.selectable => Cursor::Text,
            Cursor::Auto => Cursor::Default,
            c => c,
        }
    }

    /// Adres odnośnika pod myszą.
    pub fn hovered_link(&self) -> Option<Url> {
        self.over_peek(Page::hovered_link).unwrap_or_else(|| self.link(self.state.hover?))
    }

    // --- Fokus ---

    pub(crate) fn focusable(&self, n: NodeId) -> bool {
        let d = &self.doc;
        if let Some(kind) = d.control(n) {
            return kind != Control::Hidden && !d.is_disabled(n);
        }
        self.anchor_of(n) == Some(n) || d.attr(n, "tabindex").is_some_and(|t| t.trim().parse::<i32>().is_ok()) || d.is_html(n, "summary") || d.editing_host(n) == Some(n) || self.has_controls(n) || self.can_enter(n)
    }

    pub(crate) fn set_focus(&mut self, n: Option<NodeId>, visible: bool) {
        let old = self.state.focus;
        if old == n && self.state.focus_visible == visible {
            return;
        }
        let touched = self.touched(old, n);
        self.change(stir::FOCUS, &touched, |p| (p.state.focus, p.state.focus_visible) = (n, visible));
        if old != n {
            if let (Some(o), Some(e)) = (old, &self.edit) {
                self.doc.choose(o, e.anchor(), e.caret());
            }
            self.focus_moved(old, n);
            self.reset_edit();
            // Opuszczone pole znów pokazuje swój początek.
            if let Some(o) = old.filter(|&o| self.doc.is_editable(o) && self.doc.control(o) != Some(Control::TextArea)) {
                self.scroll_target(Some(o), (0.0, 0.0));
            }
            self.remark();
        }
    }

    /// Zaczyna pisanie od bieżącej wartości pola z fokusem.
    pub(crate) fn reset_edit(&mut self) {
        self.edit = self.state.focus.filter(|&n| self.doc.is_editable(n)).map(|n| {
            let max = self.doc.attr(n, "maxlength").and_then(|m| m.trim().parse().ok());
            let mut e = Edit::new(self.doc.value(n).into_owned(), self.doc.control(n) == Some(Control::TextArea), max);
            let (from, to) = self.doc.chosen(n);
            e.go(from, false);
            e.go(to, true);
            e
        });
        self.enter_host();
    }

    /// Przenosi fokus do następnego lub poprzedniego elementu. Zwraca `false` za ostatnim.
    pub(crate) fn tab(&mut self, back: bool) -> bool {
        let boxes: std::collections::HashSet<NodeId> = self.view.iter().flat_map(|v| &v.0.boxes).filter(|b| b.style.visible).filter_map(|b| b.node).collect();
        let index = |n: NodeId| self.doc.attr(n, "tabindex").and_then(|t| t.trim().parse::<i32>().ok()).unwrap_or(0);
        // Z grupy przycisków opcji fokus dostaje tylko zaznaczony.
        let quiet = |n: NodeId| self.doc.control(n) == Some(Control::Radio) && !self.doc.is_checked(n) && self.doc.radio_group(n).iter().any(|&r| self.doc.is_checked(r));
        let mut list: Vec<NodeId> = self.doc.descendants(NodeId::ROOT).filter(|&n| self.focusable(n) && index(n) >= 0 && boxes.contains(&n) && !quiet(n)).collect();
        list.sort_by_key(|&n| if index(n) > 0 { index(n) } else { i32::MAX });
        let at = self.state.focus.and_then(|f| list.iter().position(|&n| n == f));
        let to = match (at, back) {
            (Some(i), true) => i.checked_sub(1),
            (Some(i), false) => Some(i + 1),
            (None, true) => list.len().checked_sub(1),
            (None, false) => Some(0),
        };
        let next = to.and_then(|i| list.get(i).copied());
        self.selection = None;
        self.set_focus(next, true);
        if let Some(e) = &mut self.edit {
            e.select_all();
        }
        self.reveal = next;
        if let Some(n) = next {
            self.tab_into(n, back);
        }
        next.is_some()
    }

    // --- Pola ---

    fn check(&mut self, group: &[NodeId], n: NodeId, on: bool) {
        self.change(stir::VALUE, group, |p| {
            for &r in group {
                p.doc.set_checked(r, on && r == n);
            }
        });
        self.restyle.extend(group);
    }

    /// Wybiera pozycję listy.
    pub fn choose(&mut self, select: NodeId, option: NodeId) {
        if self.doc.is_disabled(option) || self.doc.is_disabled(select) {
            return;
        }
        let many = self.doc.attr(select, "multiple").is_some();
        let options: Vec<NodeId> = self.doc.options(select).collect();
        let on = !many || !self.doc.is_checked(option);
        self.change(stir::VALUE, &options, |p| {
            for &o in options.iter().filter(|&&o| !many || o == option) {
                p.doc.set_checked(o, on && o == option);
            }
        });
        if !self.doc.is_listbox(select) {
            self.stale.push(select);
        }
        self.tell_input(select, "", "");
        self.note(rf_script::Note::Changed(select));
    }

    /// Czego potrzebuje okienko pola, o które poprosiła strona z fokusem.
    pub fn ask(&self, n: NodeId) -> Option<Ask> {
        if let Some(ask) = self.focus_peek(|p| p.ask(n)) {
            return ask;
        }
        let d = &self.doc;
        let get = |a: &str| d.attr(n, a).unwrap_or_default().trim().to_owned();
        Some(match d.control(n)? {
            Control::Select => Ask::List(self.list(n)),
            _ if !d.has_picker(n) => return None,
            Control::File => Ask::Files { accept: get("accept"), many: d.attr(n, "multiple").is_some() },
            Control::Color => Ask::Color(d.value(n).into_owned()),
            _ => Ask::Date { kind: get("type").to_ascii_lowercase(), value: d.value(n).into_owned(), min: get("min"), max: get("max") },
        })
    }

    /// Wpisuje do pola wartość wybraną w okienku. `done` kończy zmianę, więc strona dostaje też `change`.
    pub fn answer(&mut self, n: NodeId, text: &str, done: bool) {
        if self.in_focus(|p| p.answer(n, text, done)).is_some() || !self.doc.is_connected(n) || !self.doc.has_picker(n) || self.doc.control(n) == Some(Control::File) {
            return;
        }
        self.put(n, text.to_owned());
        if done && self.state.focus == Some(n) && self.doc.is_editable(n) {
            self.settle_field(n);
        } else if done {
            self.note(rf_script::Note::Changed(n));
        }
    }

    /// Zmienia wartość pola w imieniu użytkownika.
    fn put(&mut self, n: NodeId, text: String) {
        if *self.doc.value(n) == *text {
            return;
        }
        self.change(stir::VALUE, &[n], |p| p.doc.set_value(n, text));
        self.stale.push(n);
        if self.state.focus == Some(n) {
            self.reset_edit();
        }
        self.tell_input(n, "", "");
    }

    /// Oddaje polu pliki, które wybrał użytkownik. Nic innego nie daje stronie dostępu do dysku.
    pub fn attach(&mut self, n: NodeId, paths: &[PathBuf]) {
        if self.in_focus(|p| p.attach(n, paths)).is_some() || !self.doc.is_connected(n) || !self.doc.has_picker(n) || self.doc.control(n) != Some(Control::File) {
            return;
        }
        if self.doc.files(n).iter().map(|f| &f.path).eq(paths) {
            return;
        }
        let many = if self.doc.attr(n, "multiple").is_some() { usize::MAX } else { 1 };
        let files = paths.iter().take(many).filter_map(|p| form::picked(p)).collect();
        self.change(stir::VALUE, &[n], |p| p.doc.set_files(n, files));
        self.stale.push(n);
        self.tell_input(n, "", "");
        self.note(rf_script::Note::Changed(n));
    }

    /// Czy suwak stoi pionowo i czy rośnie w stronę początku osi.
    fn sliding(&self, n: NodeId) -> Option<(bool, bool)> {
        let (tree, _) = self.view.as_ref()?;
        let s = &tree.boxes[tree.box_of(n)?].style;
        Some((s.writing_mode.vertical(), s.rtl != (s.writing_mode == WritingMode::SidewaysLr)))
    }

    /// Przesuwa uchwyt do najbliższej dozwolonej wartości.
    fn slide(&mut self, n: NodeId, to: f64) {
        let r = self.doc.range(n);
        let to = r.fit(to);
        if to != r.value {
            self.put(n, to.to_string());
        }
    }

    /// Pozycje listy razem z nagłówkami grup.
    fn list(&self, select: NodeId) -> Vec<Item> {
        let d = &self.doc;
        let chosen = d.selected(select);
        d.descendants(select)
            .filter_map(|n| {
                if d.is_html(n, "option") {
                    return Some(Item { node: n, label: d.label(n), disabled: d.is_disabled(n), chosen: chosen == Some(n), group: false });
                }
                d.is_html(n, "optgroup").then(|| Item { node: n, label: d.attr(n, "label").unwrap_or_default().to_owned(), disabled: true, chosen: false, group: true })
            })
            .collect()
    }

    pub(crate) fn reset(&mut self, form: NodeId) {
        let fields: Vec<NodeId> = self.doc.controls(Some(form)).collect();
        let all: Vec<NodeId> = fields.iter().copied().chain(fields.iter().flat_map(|&f| self.doc.options(f))).collect();
        self.change(stir::VALUE, &all, |p| all.iter().for_each(|&n| p.doc.reset_control(n)));
        self.restyle.extend(&fields);
        self.stale.extend(fields.iter().filter(|&&n| self.doc.is_editable(n) || self.doc.control(n) == Some(Control::Select)));
    }

    fn submit(&mut self, form: NodeId, button: Option<NodeId>, at: (f32, f32), tab: bool) -> Option<Act> {
        let free = |n: NodeId, a: &str| self.doc.attr(n, a).is_some();
        if !free(form, "novalidate") && !button.is_some_and(|b| free(b, "formnovalidate"))
            && let Some(n) = form::missing(&self.doc, form)
        {
            self.set_focus(Some(n), true);
            self.reveal = Some(n);
            return Some(Act::Note("Please fill out this field to send the form."));
        }
        if !self.forms() {
            return Some(Act::Done);
        }
        let request = form::request(&self.doc, form, button, at, &self.url, self.base())?;
        let target = button.and_then(|b| self.doc.attr(b, "formtarget")).or_else(|| self.doc.attr(form, "target"));
        let target = target.map(str::to_owned);
        Some(self.leave_for(Request { activated: true, refer: self.follows(form, request.url.clone()).refer, ..request }, target.as_deref(), tab, false))
    }

    /// Enter w polu wysyła formularz tak, jakby naciśnięto jego pierwszy przycisk.
    fn submit_by_enter(&mut self, n: NodeId) -> Option<Act> {
        self.settle_field(n);
        let form = self.doc.form_of(n)?;
        if let Some(b) = form::default_button(&self.doc, form) {
            return if self.doc.is_disabled(b) || self.submit_by_script(form, Some(b)) { Some(Act::Done) } else { self.submit(form, Some(b), (0.0, 0.0), false) };
        }
        // Bez przycisku wysyła się tylko formularz z jednym polem tekstowym.
        let fields = self.doc.controls(Some(form)).filter(|&f| matches!(self.doc.control(f), Some(Control::Text | Control::Password))).count();
        if fields > 1 || self.submit_by_script(form, None) { Some(Act::Done) } else { self.submit(form, None, (0.0, 0.0), false) }
    }

    /// Po zmianie w edytowanym polu przepisuje wartość do dokumentu.
    fn commit(&mut self, changed: bool) {
        let (Some(n), Some(e)) = (self.state.focus, &self.edit) else { return };
        if changed {
            let text = e.text().to_owned();
            self.change(stir::VALUE, &[n], |p| p.doc.set_value(n, text));
            self.stale.push(n);
        }
        self.blink = true;
        self.reveal = Some(n);
    }

    /// Zmienia pole z fokusem, o ile wolno w nim pisać. `kind` i `data` opisują zmianę skryptom.
    pub(crate) fn write(&mut self, kind: &str, data: &str, f: impl FnOnce(&mut Edit) -> bool) -> bool {
        if self.state.focus.is_none_or(|n| self.doc.attr(n, "readonly").is_some()) {
            return false;
        }
        if self.edit.is_some() && let Some(n) = self.state.focus && !self.may_write(n, kind, data) {
            return true;
        }
        let Some(e) = &mut self.edit else { return false };
        let changed = f(e);
        self.commit(changed);
        if let Some(n) = self.state.focus.filter(|_| changed) {
            self.echo();
            self.tell_input(n, kind, data);
        }
        true
    }

    /// Text that didn't come from the clipboard, for example from an input method.
    pub fn insert(&mut self, text: &str) -> bool {
        if let Some(done) = self.in_focus(|p| p.insert(text)) {
            return done;
        }
        if self.writes_in().is_some() {
            self.edit_host("insertText", text, false, false);
            return true;
        }
        self.write("insertText", text, |e| e.insert(text))
    }

    pub fn paste(&mut self, load: &Load) -> bool {
        if let Some(done) = self.in_focus(|p| p.paste(load)) {
            return done;
        }
        if self.carry("paste", load).0 {
            return true;
        }
        let Some(text) = load.text("text/plain") else { return false };
        if self.writes_in().is_some() {
            self.edit_host("insertFromPaste", text, false, false);
            return true;
        }
        self.write("insertFromPaste", text, |e| e.insert(text))
    }

    /// Usuwa zaznaczony tekst pola po wycięciu do schowka.
    pub fn cut(&mut self) {
        if self.in_focus(Page::cut).is_some() {
            return;
        }
        if self.writes_in().is_some() {
            return self.edit_host("deleteByCut", "", false, false);
        }
        self.write("deleteByCut", "", |e| !e.range().is_empty() && e.delete(Step::Left));
    }

    // --- Klawiatura ---

    /// `None` oznacza, że strona nie używa tego klawisza.
    pub fn key(&mut self, key: &Key, mods: Mods) -> Option<Act> {
        // Klawisz, którego nie użyła ramka z fokusem, przewija jeszcze stronę wokół niej.
        if let Some(act) = self.key_kid(key, mods) {
            if act.is_some() {
                return act;
            }
        } else {
            // Escape only takes things away, so it doesn't let a page do anything.
            if *key != Key::Escape {
                self.gesture(false);
            }
            if !self.offer_key(key, mods) {
                self.learn(key, false);
                return Some(Act::Done);
            }
        }
        if *key == Key::Escape && self.is_full() {
            return Some(Act::Full(false));
        }
        if let Some(act) = self.film_key(key, mods) {
            return Some(act);
        }
        if let Some(act) = self.key_in_control(key, mods) {
            return Some(act);
        }
        let word = mods.ctrl;
        let own = self.selection.filter(|_| mods.shift).and_then(|s| self.along_text(s.1.node, key));
        match own.as_ref().unwrap_or(key) {
            Key::Tab if !mods.ctrl => return self.tab(mods.shift).then_some(Act::Done),
            Key::Text(t) if mods.ctrl && t == "a" => {
                self.select_page();
                self.select_paper(true);
                self.remark();
                self.tell_selection();
            }
            Key::Left | Key::Right if mods.shift && self.selection.is_some() => {
                let step = match (own.as_ref().unwrap_or(key), word) {
                    (Key::Left, false) => Step::Left,
                    (Key::Left, true) => Step::WordLeft,
                    (_, false) => Step::Right,
                    _ => Step::WordRight,
                };
                self.extend_selection(step, 0);
                self.remark();
                self.tell_selection();
            }
            Key::Up | Key::Down if mods.shift && self.selection.is_some() => {
                self.extend_selection(Step::Left, if own.as_ref() == Some(&Key::Up) { -1 } else { 1 });
                self.remark();
                self.tell_selection();
            }
            _ if mods.alt => return None,
            _ if self.scroll_key(key, mods) => {
                self.learn(key, true);
                if self.unused() {
                    return None;
                }
            }
            _ => return None,
        }
        Some(Act::Done)
    }

    /// `false` when the page has kept the key for itself.
    pub(crate) fn offer_key(&mut self, key: &Key, mods: Mods) -> bool {
        let printed = matches!(key, Key::Enter) || matches!(key, Key::Text(_)) && !mods.ctrl && !mods.alt;
        self.tell_key("keydown", key, mods) && (!printed || self.tell_key("keypress", key, mods))
    }

    /// The keys that scroll the page.
    pub(crate) fn scroll_key(&mut self, key: &Key, mods: Mods) -> bool {
        let page = 0.9 * if self.view.as_ref().is_some_and(|v| v.0.flow.swap) { self.size.0 } else { self.size.1 };
        match key {
            Key::Down => self.glide_by(None, 0.0, 60.0),
            Key::Up => self.glide_by(None, 0.0, -60.0),
            Key::Left => self.glide_by(None, -60.0, 0.0),
            Key::Right => self.glide_by(None, 60.0, 0.0),
            Key::Text(t) if t == " " && !mods.ctrl => self.glide_along(if mods.shift { -page } else { page }),
            Key::PageDown => self.glide_along(page),
            Key::PageUp => self.glide_along(-page),
            Key::Home => self.glide_along(-1e9),
            Key::End => self.glide_along(1e9),
            _ => return false,
        }
        true
    }

    fn key_in_control(&mut self, key: &Key, mods: Mods) -> Option<Act> {
        let n = self.state.focus?;
        let kind = self.doc.control(n);
        if self.edit.is_some() {
            return self.key_in_text(n, key, mods);
        }
        if self.writes_in().is_some() {
            return self.key_in_host(key, mods);
        }
        let space = matches!(key, Key::Text(t) if t == " ") && !mods.ctrl;
        match (kind, key) {
            (Some(Control::Select), Key::Up | Key::Down) if !mods.alt => {
                let options: Vec<NodeId> = self.doc.options(n).filter(|&o| !self.doc.is_disabled(o)).collect();
                let at = options.iter().position(|&o| self.doc.selected(n) == Some(o)).unwrap_or(0);
                let to = if *key == Key::Up { at.saturating_sub(1) } else { (at + 1).min(options.len().saturating_sub(1)) };
                if let Some(&o) = options.get(to) {
                    self.choose(n, o);
                }
                Some(Act::Done)
            }
            (Some(Control::Select), Key::Text(t)) if !space && !mods.ctrl && !mods.alt => {
                // Litera przechodzi do następnej pozycji, która się od niej zaczyna.
                let options: Vec<NodeId> = self.doc.options(n).filter(|&o| !self.doc.is_disabled(o)).collect();
                let at = options.iter().position(|&o| self.doc.selected(n) == Some(o)).map_or(0, |i| i + 1);
                let starts = |o: &&NodeId| self.doc.label(**o).to_lowercase().starts_with(&t.to_lowercase());
                if let Some(&o) = options[at..].iter().chain(&options[..at]).find(starts) {
                    self.choose(n, o);
                }
                Some(Act::Done)
            }
            (Some(Control::Range), Key::Left | Key::Right | Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End) if !mods.ctrl && !mods.alt => {
                let r = self.doc.range(n);
                let step = r.step.unwrap_or((r.max - r.min) / 100.0);
                let far = ((r.max - r.min) / 10.0).max(step);
                let side = if self.sliding(n).is_some_and(|s| !s.0 && s.1) { -step } else { step };
                self.slide(n, match key {
                    Key::Left => r.value - side,
                    Key::Right => r.value + side,
                    Key::Up => r.value + step,
                    Key::Down => r.value - step,
                    Key::PageUp => r.value + far,
                    Key::PageDown => r.value - far,
                    Key::Home => r.min,
                    _ => r.max,
                });
                if self.doc.range(n).value != r.value {
                    self.note(rf_script::Note::Changed(n));
                }
                Some(Act::Done)
            }
            (Some(Control::Select), Key::Enter | Key::Down | Key::Text(_)) if !self.doc.is_listbox(n) && (space || *key == Key::Enter || mods.alt) => Some(Act::Pick(n)),
            (Some(Control::Radio), Key::Up | Key::Down | Key::Left | Key::Right) => {
                let group: Vec<NodeId> = self.doc.radio_group(n).into_iter().filter(|&r| !self.doc.is_disabled(r)).collect();
                let at = group.iter().position(|&r| r == n)?;
                let step = if matches!(key, Key::Up | Key::Left) { group.len() - 1 } else { 1 };
                let next = group[(at + step) % group.len()];
                if !self.click_by_key(next, false) {
                    self.check(&self.doc.radio_group(n), next, true);
                }
                self.set_focus(Some(next), true);
                Some(Act::Done)
            }
            (Some(Control::Check | Control::Radio), Key::Enter) => self.submit_by_enter(n),
            (Some(Control::Text | Control::Password | Control::TextArea | Control::Select | Control::Hidden), _) => None,
            (Some(_), _) if (space || *key == Key::Enter) && self.click_by_key(n, false) => Some(Act::Done),
            (None, Key::Enter) if self.click_by_key(n, mods.ctrl) => Some(Act::Done),
            (None, _) if space && self.doc.is_html(n, "summary") && self.click_by_key(n, false) => Some(Act::Done),
            (Some(_), _) if space || *key == Key::Enter => self.activate(n, (0.0, 0.0), false).or(Some(Act::Done)),
            (None, Key::Enter) => self.activate(n, (0.0, 0.0), mods.ctrl),
            (None, _) if space && self.doc.is_html(n, "summary") => self.activate(n, (0.0, 0.0), false),
            _ => None,
        }
    }

    /// Strzałka naciśnięta w piśmie pionowym jako ruch wzdłuż wiersza albo między wierszami.
    fn along_text(&self, n: NodeId, key: &Key) -> Option<Key> {
        let (tree, _) = self.view.as_ref()?;
        let flow = tree.flow_of(tree.boxes.iter().rposition(|b| b.node == Some(n))?);
        let to = match key {
            Key::Left => (-1.0, 0.0),
            Key::Right => (1.0, 0.0),
            Key::Up => (0.0, -1.0),
            Key::Down => (0.0, 1.0),
            _ => return None,
        };
        Some(match flow.inverse().point(to) {
            (x, _) if x < 0.0 => Key::Left,
            (x, _) if x > 0.0 => Key::Right,
            (_, y) if y < 0.0 => Key::Up,
            _ => Key::Down,
        })
    }

    fn key_in_text(&mut self, n: NodeId, key: &Key, mods: Mods) -> Option<Act> {
        let own = self.along_text(n, key);
        let key = own.as_ref().unwrap_or(key);
        let lines = self.doc.control(n) == Some(Control::TextArea);
        let (word, extend) = (mods.ctrl, mods.shift);
        let step = match key {
            _ if mods.alt => None,
            Key::Left => Some(if word { Step::WordLeft } else { Step::Left }),
            Key::Right => Some(if word { Step::WordRight } else { Step::Right }),
            Key::Home => Some(if word { Step::Start } else { Step::LineStart }),
            Key::End => Some(if word { Step::End } else { Step::LineEnd }),
            _ => None,
        };
        if let Some(step) = step {
            self.edit.as_mut()?.step(step, extend);
            self.commit(false);
            return Some(Act::Done);
        }
        match key {
            Key::Text(t) if mods.ctrl => match t.as_str() {
                "a" => {
                    self.edit.as_mut()?.select_all();
                    self.commit(false);
                }
                "z" => drop(self.write("historyUndo", "", |e| e.undo(mods.shift))),
                "y" => drop(self.write("historyRedo", "", |e| e.undo(true))),
                _ => return None,
            },
            Key::Text(t) if !mods.alt => drop(self.write("insertText", t, |e| e.insert(t))),
            Key::Backspace => drop(self.write("deleteContentBackward", "", |e| e.delete(if word { Step::WordLeft } else { Step::Left }))),
            Key::Delete => drop(self.write("deleteContentForward", "", |e| e.delete(if word { Step::WordRight } else { Step::Right }))),
            Key::Enter if lines => drop(self.write("insertLineBreak", "", |e| e.insert("\n"))),
            Key::Enter => return self.submit_by_enter(n),
            Key::Down if self.doc.has_picker(n) => return Some(Act::Pick(n)),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown if lines || matches!(key, Key::Up | Key::Down) => {
                let rows = match key {
                    Key::Up => -1,
                    Key::Down => 1,
                    Key::PageUp => -8,
                    _ => 8,
                };
                self.vertical = Some((rows, extend));
                self.commit(false);
            }
            _ => return None,
        }
        Some(Act::Done)
    }

    /// Ruch kursora między wierszami wymaga aktualnego układu, więc czeka na `update`.
    pub(crate) fn move_rows(&mut self, fonts: &Fonts) {
        let (Some((rows, extend)), Some(n)) = (self.vertical.take(), self.state.focus) else { return };
        let Some(e) = &self.edit else { return };
        let Some((_, at)) = self.place(n, e.caret(), fonts) else { return };
        if let (Some((to, x)), Some(e)) = (self.row_step(n, at, e.column, rows), &mut self.edit) {
            e.go(to, extend);
            e.column = Some(x);
        }
    }

    // --- Przewijanie ---

    pub(crate) fn scroller_of(&self, n: NodeId) -> Option<usize> {
        let (tree, list) = self.view.as_ref()?;
        list.clips.iter().rposition(|c| matches!(&c.motion, Motion::Scroll(s) if tree.boxes[s.id].node == Some(n)))
    }

    pub(crate) fn offset(&self, target: Option<NodeId>) -> (f32, f32) {
        let Some(n) = target else { return self.scroll };
        self.offsets.get(&n).copied().unwrap_or_default()
    }

    pub(crate) fn room(&self, target: Option<NodeId>) -> [(f32, f32); 2] {
        match target {
            None => self.reader_room(),
            Some(n) => self.scroller_of(n).map_or([(0.0, 0.0); 2], |i| self.view.as_ref().unwrap().1.room(i)),
        }
    }

    pub(crate) fn scroll_target(&mut self, target: Option<NodeId>, to: (f32, f32)) -> bool {
        let Some(n) = target else { return self.scroll_to(to) };
        let Some(i) = self.scroller_of(n) else { return false };
        let (_, list) = self.view.as_mut().unwrap();
        let moved = list.scroll(i, to);
        if let Motion::Scroll(s) = &list.clips[i].motion {
            self.offsets.insert(n, s.offset);
        }
        self.settle();
        if moved {
            self.scrolled(target);
        }
        moved
    }

    /// Whether the mouse is holding a scrollbar.
    pub fn pulled(&self) -> bool {
        matches!(self.drag, Some(Drag::Bar { .. }))
    }

    pub fn on_bar(&mut self, at: (f32, f32)) -> bool {
        self.bar_at(at).is_some()
    }

    /// Suwak pod wskaźnikiem. Pudełko zakryte innym elementem nie oddaje swojego.
    fn bar_at(&mut self, at: (f32, f32)) -> Option<Bar> {
        let bar = self.all_bars().into_iter().find(|b| b.track.holds(at))?;
        let Some(n) = bar.target else { return Some(bar) };
        let hit = self.hit(at)?;
        let (tree, list) = self.view.as_ref()?;
        let mut clip = hit.clip as usize;
        let mut inside = tree.boxes[hit.id].node == Some(n);
        while clip != 0 && !inside {
            inside = matches!(&list.clips[clip].motion, Motion::Scroll(s) if tree.boxes[s.id].node == Some(n));
            clip = list.clips[clip].parent as usize;
        }
        inside.then_some(bar)
    }

    /// Suwaki okna i przewijanych pudełek, od wierzchu.
    fn all_bars(&self) -> Vec<Bar> {
        let Some((tree, list)) = &self.view else { return vec![] };
        let size = self.size;
        let tracks = [Rect::new(0.0, size.1 - 12.0, size.0, 12.0), Rect::new(size.0 - 12.0, 0.0, 12.0, size.1)];
        let own = self.bars();
        let mut out: Vec<Bar> = (0..2).filter_map(|axis| own[axis].map(|thumb| Bar { target: None, axis, thumb, track: tracks[axis] })).collect();
        for (i, c) in list.clips.iter().enumerate().rev() {
            let Motion::Scroll(s) = &c.motion else { continue };
            let (room, Some(target)) = (list.room(i), tree.boxes[s.id].node) else { continue };
            let (r, t) = (c.shape.rect, list.clips[c.parent as usize].total);
            let r = Rect::new(r.x0 + t.0 - self.scroll.0, r.y0 + t.1 - self.scroll.1, r.w(), r.h());
            for axis in 0..2 {
                if ![s.user.0, s.user.1][axis] || !wide(room[axis]) {
                    continue;
                }
                let (view, offset) = if axis == 0 { (r.w(), s.offset.0) } else { (r.h(), s.offset.1) };
                let (a, l) = thumb(offset, view, room[axis]);
                let (thumb, track) = if axis == 0 {
                    (Rect::new(r.x0 + a, r.y1 - 8.0, l, 5.0), Rect::new(r.x0, r.y1 - 12.0, r.w(), 12.0))
                } else {
                    (Rect::new(r.x1 - 8.0, r.y0 + a, 5.0, l), Rect::new(r.x1 - 12.0, r.y0, 12.0, r.h()))
                };
                out.push(Bar { target: Some(target), axis, thumb, track });
            }
        }
        out
    }

    /// Kółko myszy przewija najgłębsze pudełko pod wskaźnikiem, które ma jeszcze dokąd się przewinąć.
    /// Zwraca, czy ruch na coś się przydał. Resztę dostaje strona wokół ramki.
    pub fn wheel(&mut self, at: (f32, f32), dx: f32, dy: f32) -> bool {
        if self.wheel_kid(at, |p, at| p.wheel(at, dx, dy)) {
            return true;
        }
        if self.told.is_none() {
            self.habits.wheel = self.tell_wheel(at, dx, dy, Mods::default());
        }
        if self.habits.wheel {
            return true;
        }
        self.completed();
        let target = self.scroller_at(at, dx, dy);
        let (dx, dy) = if target.is_none() && !wide(self.reader_room()[1]) { self.along(dx, dy) } else { (dx, dy) };
        self.glide_by(target, dx, dy);
        self.glide.is_some()
    }

    /// Whether the page itself takes a zooming movement, which it sees as a wheel with Ctrl. Maps and drawing boards do.
    pub fn takes_zoom(&mut self, at: (f32, f32), dy: f32) -> bool {
        self.wheel_kid(at, |p, at| p.takes_zoom(at, dy)) || self.tell_wheel(at, 0.0, dy, Mods { ctrl: true, ..Mods::default() })
    }

    /// Where a glide is heading. A rolling page has no destination of its own, so a new movement starts from where it is.
    fn goal(&self, target: Option<NodeId>) -> Option<(f32, f32)> {
        self.glide.filter(|g| g.target == target && g.pace == STEP).map(|g| g.to)
    }

    /// The innermost area under the point that can still move in the given direction. `None` means the page itself.
    /// It looks only at what is ready to be painted: call `completed` first, unless the page is just being laid out.
    pub(crate) fn scroller_at(&self, at: (f32, f32), dx: f32, dy: f32) -> Option<NodeId> {
        let mut clip = self.hit_ready(at).map_or(0, |h| {
            // Puste miejsce w przewijanym pudełku należy do niego, a nie do obszaru, w którym ono leży.
            let own = |c: &rf_render::Clip| matches!(&c.motion, Motion::Scroll(s) if s.id == h.id);
            self.view.as_ref().and_then(|v| v.1.clips.iter().position(own)).map_or(h.clip, |i| i as u32)
        });
        while let (true, Some((tree, list))) = (clip != 0, &self.view) {
            let c = &list.clips[clip as usize];
            if let Motion::Scroll(s) = &c.motion
                && let Some(n) = tree.boxes[s.id].node
            {
                let goal = self.goal(Some(n)).unwrap_or(s.offset);
                let room = list.room(clip as usize);
                let free = |on: bool, v: f32, d: f32, (min, max): (f32, f32)| on && (d < 0.0 && v > min + 0.5 || d > 0.0 && v < max - 0.5);
                if free(s.user.0, goal.0, dx, room[0]) || free(s.user.1, goal.1, dy, room[1]) {
                    return Some(n);
                }
            }
            clip = c.parent;
        }
        None
    }

    /// Lets the area under the point roll on at `v` pixels per second and slow down by itself.
    pub fn fling(&mut self, at: (f32, f32), v: (f32, f32)) -> bool {
        if self.wheel_kid(at, |p, at| p.fling(at, v)) {
            return true;
        }
        self.completed();
        let target = self.scroller_at(at, v.0, v.1);
        let v = if target.is_none() && !wide(self.reader_room()[1]) { self.along(v.0, v.1) } else { v };
        let (from, room) = (self.offset(target), self.reader_room());
        let v = if target.is_none() { (if wide(room[0]) { v.0 } else { 0.0 }, if wide(room[1]) { v.1 } else { 0.0 }) } else { v };
        // The end of the page doesn't shorten the distance, or the page would brake long before reaching it.
        self.glide = Some(Glide { target, to: (from.0 + v.0 * FLING, from.1 + v.1 * FLING), pace: FLING });
        true
    }

    /// Strona pisana pionowo ciągnie się w bok, więc ruch „w dół” prowadzi tam, gdzie przybywa jej treści.
    fn along(&self, dx: f32, dy: f32) -> (f32, f32) {
        let Some((tree, _)) = self.view.as_ref().filter(|v| v.0.flow.swap) else { return (dx, dy) };
        (dx + if tree.back.0 { -dy } else { dy }, 0.0)
    }

    fn glide_along(&mut self, by: f32) {
        let (dx, dy) = self.along(0.0, by);
        self.glide_by(None, dx, dy);
    }

    fn glide_by(&mut self, target: Option<NodeId>, dx: f32, dy: f32) {
        let from = self.goal(target).unwrap_or_else(|| self.offset(target));
        let room = self.room(target);
        let to = ((from.0 + dx).clamp(room[0].0, room[0].1), (from.1 + dy).clamp(room[1].0, room[1].1));
        self.glide = (to != self.offset(target)).then_some(Glide { target, to, pace: STEP });
    }

    /// Przewija od razu, bez płynnego dojazdu, np. za gestem gładzika.
    pub fn scroll_now(&mut self, at: (f32, f32), dx: f32, dy: f32) -> bool {
        self.glide = None;
        if self.wheel_kid(at, |p, at| p.scroll_now(at, dx, dy)) {
            return true;
        }
        self.wheel(at, dx, dy);
        self.glide.take().is_some_and(|g| self.scroll_target(g.target, g.to))
    }

    /// Goes on with a gesture that scrolls the page itself, whatever comes under the mouse meanwhile. The page hears about it
    /// and can't stop it any more, as in Chrome.
    pub fn scroll_on(&mut self, dx: f32, dy: f32, smooth: bool) -> bool {
        let (dx, dy) = if !wide(self.reader_room()[1]) { self.along(dx, dy) } else { (dx, dy) };
        if smooth {
            self.glide = None;
        }
        self.glide_by(None, dx, dy);
        if smooth { self.glide.take().is_some_and(|g| self.scroll_to(g.to)) } else { self.glide.is_some() }
    }

    /// Where the page itself is, or where it is going.
    pub fn heading(&self) -> (f32, f32) {
        self.goal(None).unwrap_or(self.scroll)
    }

    pub fn gliding(&self) -> bool {
        self.glide.is_some() || self.any_kid(|p| p.glide.is_some())
    }

    /// Kolejna klatka płynnego przewijania po `dt` sekundach.
    pub fn tick(&mut self, dt: f32) {
        self.each_kid(|p| p.glide_on(dt));
        self.glide_on(dt);
    }

    fn glide_on(&mut self, dt: f32) {
        let Some(g) = self.glide else { return };
        let from = self.offset(g.target);
        let k = 1.0 - (-dt / g.pace).exp();
        let rolls = g.pace != STEP;
        // A rolling page stops when it becomes too slow. Crawling over the last few pixels would only look like lag.
        let rest = if rolls { 6.0 } else { 0.75 };
        let near = (g.to.0 - from.0).abs() < rest && (g.to.1 - from.1).abs() < rest;
        let to = if near && !rolls { g.to } else { (from.0 + (g.to.0 - from.0) * k, from.1 + (g.to.1 - from.1) * k) };
        if !self.scroll_target(g.target, to) || near {
            // Something else lies under the still mouse now. Whoever moves the page tells it, but not in the middle of drawing.
            self.glide = None;
        }
    }

    // --- Dla interfejsu przeglądarki ---

    pub fn by_id(&self, id: &str) -> Option<NodeId> {
        self.doc.descendants(NodeId::ROOT).find(|&n| self.doc.attr(n, "id") == Some(id))
    }

    pub fn text_in(&self, id: &str) -> String {
        self.by_id(id).map(|n| self.doc.value(n).into_owned()).unwrap_or_default()
    }

    /// Ustawia fokus na elemencie o podanym identyfikatorze i zaznacza całą jego treść.
    pub fn focus_on(&mut self, id: &str) {
        self.set_focus(self.by_id(id), true);
        if let Some(e) = &mut self.edit {
            e.select_all();
        }
        self.remark();
    }

    /// Zmienia klasę elementu interfejsu i przewija do niego.
    pub fn set_class(&mut self, id: &str, class: &str, reveal: bool) {
        self.set_attr(id, "class", class);
        if reveal {
            self.reveal = self.by_id(id);
        }
    }

    /// Zmienia atrybut elementu interfejsu.
    pub fn set_attr(&mut self, id: &str, name: &str, value: &str) {
        let Some(n) = self.by_id(id) else { return };
        self.doc.set_attr(n, name, value);
        self.restyle.push(n);
    }

    /// Wpisuje wartość do pola interfejsu, w którym nikt teraz nie pisze.
    pub fn set_text(&mut self, id: &str, value: &str) {
        let Some(n) = self.by_id(id).filter(|&n| self.edit.is_none() || self.state.focus != Some(n)) else { return };
        self.doc.set_value(n, value.to_owned());
        self.stale.push(n);
    }

    /// Czy trwa zaznaczanie tekstu strony myszą.
    pub fn selecting(&self) -> bool {
        self.drag == Some(Drag::Page) || self.focus_peek(Page::selecting).unwrap_or(false)
    }

    pub fn blur(&mut self) {
        self.set_focus(None, false);
    }

    /// Czy pisze się teraz w polu, więc widać kursor.
    pub fn typing(&self) -> bool {
        self.focus_peek(Page::typing).unwrap_or(self.edit.is_some() || self.writes_in().is_some())
    }

    /// Element z fokusem i wpisywana w nim treść, do odczytu w testach i w interfejsie.
    pub fn focus(&self) -> Option<(NodeId, Option<&str>)> {
        self.state.focus.map(|n| (n, self.edit.as_ref().map(Edit::text)))
    }

    /// Przejmuje pisanie i mysz z poprzedniej wersji tej samej strony interfejsu.
    pub fn adopt(&mut self, old: &mut Page) {
        (self.mouse, self.focused, self.blink) = (old.mouse, old.focused, old.blink);
        let same = |p: &Page, n: NodeId| old.doc.attr(n, "id").and_then(|id| p.by_id(id));
        self.scroll = old.scroll;
        for (&n, &at) in &old.offsets {
            if let Some(n) = same(self, n) {
                self.offsets.insert(n, at);
            }
        }
        if let Some(n) = old.state.focus.and_then(|n| same(self, n)) {
            let edit = old.edit.take();
            if let Some(e) = &edit {
                self.doc.set_value(n, e.text().to_owned());
            }
            self.set_focus(Some(n), old.state.focus_visible);
            self.edit = edit;
        }
    }

    pub fn has_selection(&self) -> bool {
        self.selection.is_some_and(|(a, b): (Pos, Pos)| a != b) || self.edit.as_ref().is_some_and(|e| !e.range().is_empty())
    }
}
