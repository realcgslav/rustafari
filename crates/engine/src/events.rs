//! Mysz i klawiatura jako zdarzenia dla skryptów. Strona bez skryptów tędy nie przechodzi.

use crate::{
    input::{Act, Key, Mods},
    page::Page,
};
use rf_dom::{Control, NodeId};
use rf_net::Request;
use rf_script::Field;

/// Przycisk myszy w numeracji zdarzeń: numer i bit w `buttons`.
pub(crate) const LEFT: (f64, f64) = (0.0, 1.0);
pub(crate) const MIDDLE: (f64, f64) = (1.0, 4.0);
pub(crate) const RIGHT: (f64, f64) = (2.0, 2.0);

impl Page {
    /// Rozsyła zdarzenie, o ile ktoś na nie czeka. `false`, gdy skrypt zatrzymał domyślne działanie.
    fn send(&mut self, target: Option<NodeId>, iface: &str, kind: &str, flags: (bool, bool, bool), fields: &[(&str, Field)]) -> bool {
        self.script(|r| !r.wants(kind) || r.dispatch(target, iface, kind, flags, fields)).unwrap_or(true)
    }

    /// Element, do którego trafia zdarzenie bez konkretnego celu.
    pub(crate) fn root(&self) -> Option<NodeId> {
        let find = |tag: &str| self.doc.children(NodeId::ROOT).chain(self.doc.children(NodeId::ROOT).flat_map(|h| self.doc.children(h))).find(|&n| self.doc.is_html(n, tag));
        find("body").or_else(|| find("html"))
    }

    pub(crate) fn mouse(&mut self, n: Option<NodeId>, kind: &str, at: (f32, f32), mods: Mods, more: &[(&str, Field)]) -> bool {
        let quiet = matches!(kind, "mouseenter" | "mouseleave" | "pointerenter" | "pointerleave");
        let pointer = kind.starts_with("pointer") || matches!(kind, "click" | "auxclick" | "contextmenu");
        let mut fields = Page::point(at, mods);
        if pointer {
            fields.extend([("pointerId", Field::Num(1.0)), ("pointerType", Field::Text("mouse".into())), ("isPrimary", Field::Bool(true))]);
        }
        fields.extend_from_slice(more);
        let iface = if kind == "wheel" { "WheelEvent" } else if pointer { "PointerEvent" } else { "MouseEvent" };
        self.send(n.or_else(|| self.root()), iface, kind, (!quiet, !quiet, true), &fields)
    }

    /// Where the mouse is and which keys are held, for an event.
    pub(crate) fn point(at: (f32, f32), mods: Mods) -> Vec<(&'static str, Field)> {
        vec![
            ("view", Field::Window),
            ("clientX", Field::Num(at.0 as f64)),
            ("clientY", Field::Num(at.1 as f64)),
            ("screenX", Field::Num(at.0 as f64)),
            ("screenY", Field::Num(at.1 as f64)),
            ("ctrlKey", Field::Bool(mods.ctrl)),
            ("shiftKey", Field::Bool(mods.shift)),
            ("altKey", Field::Bool(mods.alt)),
        ]
    }

    /// Mysz przeszła z elementu `old` nad `new`.
    fn crossed(&mut self, old: Option<NodeId>, new: Option<NodeId>, at: (f32, f32)) {
        let mods = Mods::default();
        let chain = |p: &Page, n: Option<NodeId>| -> Vec<NodeId> { n.into_iter().flat_map(|n| [n].into_iter().chain(p.doc.flat_ancestors(n))).filter(|&n| p.doc.element_name(n).is_some()).collect() };
        let (left, entered) = (chain(self, old), chain(self, new));
        for (out, over, leave, enter) in [("pointerout", "pointerover", "pointerleave", "pointerenter"), ("mouseout", "mouseover", "mouseleave", "mouseenter")] {
            if old.is_some() {
                self.mouse(old, out, at, mods, &[("relatedTarget", Field::Node(new))]);
                for &n in left.iter().filter(|n| !entered.contains(n)) {
                    self.mouse(Some(n), leave, at, mods, &[("relatedTarget", Field::Node(new))]);
                }
            }
            if new.is_some() {
                self.mouse(new, over, at, mods, &[("relatedTarget", Field::Node(old))]);
                for &n in entered.iter().rev().filter(|n| !left.contains(n)) {
                    self.mouse(Some(n), enter, at, mods, &[("relatedTarget", Field::Node(old))]);
                }
            }
        }
    }

    /// Po ruchu myszy: `old` to element, nad którym była wcześniej.
    pub(crate) fn tell_move(&mut self, old: Option<NodeId>, moved: bool) {
        if !self.scripted() {
            return;
        }
        let (new, at) = (self.state.hover, self.mouse.unwrap_or((-1.0, -1.0)));
        if old != new {
            self.crossed(old, new, at);
        }
        if moved && new.is_some() {
            let held = [("buttons", Field::Num(self.buttons))];
            self.mouse(new, "pointermove", at, Mods::default(), &held);
            self.mouse(new, "mousemove", at, Mods::default(), &held);
        }
    }

    /// Wciśnięcie przycisku. `false`, gdy strona nie chce, żeby przeniosło fokus i zaczęło zaznaczanie.
    pub(crate) fn tell_press(&mut self, n: Option<NodeId>, at: (f32, f32), clicks: u8, mods: Mods, (button, bit): (f64, f64)) -> bool {
        if !self.scripted() {
            return true;
        }
        self.gesture(false);
        self.buttons = bit;
        let fields = [("button", Field::Num(button)), ("buttons", Field::Num(bit)), ("detail", Field::Num(clicks as f64))];
        // Zatrzymanie `pointerdown` wyłącza późniejsze zdarzenia myszy, ale nie fokus. Tak rozróżniają je przeglądarki.
        !self.mouse(n, "pointerdown", at, mods, &fields) || self.mouse(n, "mousedown", at, mods, &fields)
    }

    /// Puszczenie przycisku nad elementem `up`.
    pub(crate) fn tell_release(&mut self, up: Option<NodeId>, at: (f32, f32), mods: Mods, (button, _): (f64, f64)) {
        self.buttons = 0.0;
        if self.scripted() {
            let fields = [("button", Field::Num(button)), ("detail", Field::Num(1.0))];
            self.mouse(up, "pointerup", at, mods, &fields);
            self.mouse(up, "mouseup", at, mods, &fields);
        }
    }

    /// A click of another button than the left one. `false` when the page has stopped it.
    pub(crate) fn tell_aux(&mut self, n: Option<NodeId>, at: (f32, f32), mods: Mods, button: f64) -> bool {
        self.mouse(n, "auxclick", at, mods, &[("button", Field::Num(button)), ("detail", Field::Num(1.0))])
    }

    /// Kliknięcie razem z domyślnym działaniem elementu. `None`, gdy strona nie ma skryptów i zrobi to sam silnik.
    pub(crate) fn tell_click(&mut self, n: NodeId, at: (f32, f32), clicks: u8, mods: Mods, middle: bool) -> Option<Option<Act>> {
        if !self.scripted() {
            return None;
        }
        self.gesture(middle || mods.ctrl);
        if middle {
            // Środkowy przycisk otwiera odnośnik w nowej karcie, o ile strona go nie zatrzyma.
            let link = self.anchor_of(n);
            let go = self.tell_aux(Some(n), at, mods, MIDDLE.0);
            return Some(link.filter(|_| go).and_then(|n| Some(self.follows(n, self.link(n)?))).map(|r| self.leave_for(Request { activated: true, ..r }, None, true, false)));
        }
        let list = self.doc.ancestors(n).find(|&p| self.doc.is_html(n, "option") && self.doc.control(p) == Some(Control::Select));
        if let Some(list) = list {
            self.choose(list, n);
        }
        let fields = [
            ("view", Field::Window),
            ("clientX", Field::Num(at.0 as f64)),
            ("clientY", Field::Num(at.1 as f64)),
            ("screenX", Field::Num(at.0 as f64)),
            ("screenY", Field::Num(at.1 as f64)),
            ("ctrlKey", Field::Bool(mods.ctrl)),
            ("shiftKey", Field::Bool(mods.shift)),
            ("altKey", Field::Bool(mods.alt)),
            ("pointerId", Field::Num(1.0)),
            ("pointerType", Field::Text("mouse".into())),
            ("detail", Field::Num(clicks as f64)),
        ];
        // Kliknięcie rozsyłamy zawsze, bo nawet bez nasłuchów wykonuje działanie elementu.
        let go = self.script(|r| r.dispatch(Some(n), "PointerEvent", "click", (true, true, true), &fields)) == Some(true);
        if clicks == 2 {
            self.mouse(Some(n), "dblclick", at, mods, &[("detail", Field::Num(2.0))]);
        }
        let film = if go { self.film_clicked(n, clicks) } else { None };
        Some(film.or(Some(Act::Done)))
    }

    /// The mouse wheel. `true` when the page has taken it over.
    pub(crate) fn tell_wheel(&mut self, at: (f32, f32), dx: f32, dy: f32, mods: Mods) -> bool {
        // Finding the element may take a layout, so not for nobody.
        self.runtime().is_some_and(|r| r.wants("wheel")) && {
            let n = self.node_at(at);
            !self.mouse(n, "wheel", at, mods, &[("deltaX", Field::Num(dx as f64)), ("deltaY", Field::Num(dy as f64))])
        }
    }

    /// Klawisz. `false`, gdy strona go przejęła.
    pub(crate) fn tell_key(&mut self, kind: &str, key: &Key, mods: Mods) -> bool {
        if !self.scripted() {
            return true;
        }
        let (name, code, number) = names(key, mods);
        let press = kind == "keypress";
        let char_code = name.chars().next().filter(|_| name.chars().count() == 1).map_or(13, |c| c as u32);
        let number = if press { char_code } else { number };
        let fields = [
            ("view", Field::Window),
            ("key", Field::Text(name)),
            ("code", Field::Text(code)),
            ("keyCode", Field::Num(number as f64)),
            ("which", Field::Num(number as f64)),
            ("charCode", Field::Num(if press { char_code as f64 } else { 0.0 })),
            ("ctrlKey", Field::Bool(mods.ctrl)),
            ("shiftKey", Field::Bool(mods.shift)),
            ("altKey", Field::Bool(mods.alt)),
        ];
        let target = self.state.focus.or_else(|| self.root());
        self.send(target, "KeyboardEvent", kind, (true, true, true), &fields)
    }

    /// Puszczenie klawisza.
    pub fn key_up(&mut self, key: &Key, mods: Mods) {
        if self.key_up_kid(key, mods) {
            return;
        }
        self.tell_key("keyup", key, mods);
    }

    /// The user changed what is selected on the page.
    pub(crate) fn tell_selection(&mut self) {
        if self.picked() != self.marked.heard {
            self.marked.heard = self.picked();
            self.script(|r| r.dispatch(Some(NodeId::ROOT), "Event", "selectionchange", (false, false, false), &[]));
        }
    }

    /// Asks the page whether the field may change like this.
    pub(crate) fn may_write(&mut self, n: NodeId, kind: &str, data: &str) -> bool {
        let mut fields = vec![("inputType", Field::Text(kind.into()))];
        if !data.is_empty() {
            fields.push(("data", Field::Text(data.into())));
        }
        self.send(Some(n), "InputEvent", "beforeinput", (true, true, true), &fields)
    }

    pub(crate) fn tell_input(&mut self, n: NodeId, kind: &str, data: &str) {
        self.gesture(false);
        self.script(|r| r.typed(n, kind, data));
    }

    /// Kliknięcie klawiaturą. `false`, gdy strona nie ma skryptów.
    pub(crate) fn click_by_key(&mut self, n: NodeId, apart: bool) -> bool {
        self.gesture(apart);
        self.scripted() && self.script(|r| r.click(n)).is_some()
    }

    /// Wysłanie formularza klawiszem Enter. `false`, gdy strona nie ma skryptów.
    pub(crate) fn submit_by_script(&mut self, form: NodeId, button: Option<NodeId>) -> bool {
        self.gesture(false);
        self.scripted() && self.script(|r| r.submit(form, button)).is_some()
    }
}

/// Nazwa klawisza, jego miejsce na klawiaturze i dawny numer.
fn names(key: &Key, mods: Mods) -> (String, String, u32) {
    let named = |name: &str, code: u32| (name.to_owned(), name.to_owned(), code);
    match key {
        Key::Enter => named("Enter", 13),
        Key::Tab => named("Tab", 9),
        Key::Escape => named("Escape", 27),
        Key::Backspace => named("Backspace", 8),
        Key::Delete => named("Delete", 46),
        Key::Left => named("ArrowLeft", 37),
        Key::Up => named("ArrowUp", 38),
        Key::Right => named("ArrowRight", 39),
        Key::Down => named("ArrowDown", 40),
        Key::Home => named("Home", 36),
        Key::End => named("End", 35),
        Key::PageUp => named("PageUp", 33),
        Key::PageDown => named("PageDown", 34),
        Key::Menu => named("ContextMenu", 93),
        Key::Text(t) if t == " " => (" ".into(), "Space".into(), 32),
        Key::Text(t) => {
            let c = t.chars().next().unwrap_or(' ');
            let up = c.to_ascii_uppercase();
            let (code, number) = match up {
                'A'..='Z' => (format!("Key{up}"), up as u32),
                '0'..='9' => (format!("Digit{c}"), c as u32),
                '/' | '?' => ("Slash".into(), 191),
                '.' | '>' => ("Period".into(), 190),
                ',' | '<' => ("Comma".into(), 188),
                '-' | '_' => ("Minus".into(), 189),
                '=' | '+' => ("Equal".into(), 187),
                ';' | ':' => ("Semicolon".into(), 186),
                _ => (String::new(), 0),
            };
            let text = if mods.shift && mods.ctrl { t.to_uppercase() } else { t.clone() };
            (text, code, number)
        }
    }
}
