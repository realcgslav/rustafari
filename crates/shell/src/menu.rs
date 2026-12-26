//! Menus: the browser's own and the ones under the right button. Most items only press a keyboard shortcut,
//! so the menu always shows the shortcut that really works, and there is one place where each thing is done.

use crate::{
    browser::{Browser, Focus, Want},
    popup::{Kind, Popup},
    ui,
};
use rf_engine::{Act, Key, Mods, Page, Rect, Request, Under};
use rf_net::{Url, percent_decode};

#[derive(Clone, PartialEq, Debug)]
pub enum Do {
    /// A line between parts of the menu.
    Line,
    /// Presses the shortcut shown next to the label.
    Keys(&'static str),
    /// Opens in a new tab, in front or in the background.
    Open(Url, bool),
    Copy(String),
    /// Saves a file to the folder with downloads.
    Save(Box<Act>),
    PasteAndGo,
    /// Closes every tab but this one.
    CloseOthers(u64),
    Reload(u64),
}

pub type Item = (String, Do);

/// Reads a shortcut such as `Ctrl+Shift+T`.
pub fn keys(s: &str) -> Option<(Mods, Key)> {
    let (mut mods, mut name) = (Mods::default(), s.trim());
    while let Some((m, rest)) = name.split_once('+').filter(|p| !p.1.is_empty()) {
        match m {
            "Ctrl" => mods.ctrl = true,
            "Shift" => mods.shift = true,
            "Alt" => mods.alt = true,
            _ => return None,
        }
        name = rest;
    }
    let key = match name {
        "Enter" => Key::Enter,
        "Tab" => Key::Tab,
        "Escape" => Key::Escape,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "Left" => Key::Left,
        "Right" => Key::Right,
        "Up" => Key::Up,
        "Down" => Key::Down,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "Menu" => Key::Menu,
        "Space" => Key::Text(" ".into()),
        // A function key keeps its capital letter, so it is never mistaken for typed text.
        f if f.len() > 1 && f.starts_with('F') => Key::Text(f.into()),
        c => Key::Text(c.to_lowercase()),
    };
    Some((mods, key))
}

fn press(label: &str, keys: &'static str) -> Item {
    (label.into(), Do::Keys(keys))
}

fn line() -> Item {
    (String::new(), Do::Line)
}

/// Text for a menu, cut to a length that fits.
fn brief(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 24 { s.chars().take(23).chain(['…']).collect() } else { s }
}

impl Browser {
    /// Shows a menu with a corner at `at`, moved back into the window where it would stick out.
    fn open_menu(&mut self, items: Vec<Item>, at: (f32, f32)) {
        self.close_list();
        let (top, size) = (self.top(), self.size);
        let rows: Vec<(&str, &str)> = items.iter().map(|(label, act)| (label.as_str(), if let Do::Keys(k) = act { *k } else { "" })).collect();
        let html = ui::menu(&rows);
        let h = items.iter().map(|i| if i.1 == Do::Line { ui::RULE } else { ui::ITEM }).sum::<f32>() + 12.0;
        let (w, h) = (256.0f32.min(size.0), h.min(size.1 - top));
        let rect = Rect::new(at.0.min(size.0 - w - 8.0).max(0.0), at.1.min(size.1 - h - 8.0).max(0.0), w, h);
        let count = items.len();
        self.show_popup(Kind::Menu(items), count, html, rect);
    }

    pub fn main_menu(&mut self) {
        let mut items = vec![press("New tab", "Ctrl+T"), press("New window", "Ctrl+N")];
        if self.can_reopen() {
            items.push(press("Reopen closed tab", "Ctrl+Shift+T"));
        }
        items.extend([line(), press("Bookmarks", "Ctrl+Shift+O"), press("History", "Ctrl+H"), press("Downloads", "Ctrl+J")]);
        if let Some(p) = self.page() {
            let marked = self.store.starred(&p.url.to_string());
            items.extend([line(), press(if marked { "Remove bookmark" } else { "Bookmark this page" }, "Ctrl+D"), press("Find on this page", "Ctrl+F"), press("Zoom in", "Ctrl++"), press("Zoom out", "Ctrl+-"), press("Actual size", "Ctrl+0")]);
        }
        items.extend([line(), press("Settings", "Ctrl+,"), press("Full screen", "F11"), press("Close window", "Ctrl+Q")]);
        self.open_menu(items, (self.size.0, self.top() + 4.0));
    }

    /// The menu of a tab, at `at` or under the tab.
    pub fn tab_menu(&mut self, id: u64, at: Option<(f32, f32)>) {
        let mut items = vec![press("New tab", "Ctrl+T")];
        if self.can_reopen() {
            items.push(press("Reopen closed tab", "Ctrl+Shift+T"));
        }
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else { return };
        let url = tab.page.as_ref().map(|p| p.url.clone());
        if let Some(url) = url {
            items.extend([line(), ("Reload".into(), Do::Reload(id)), ("Duplicate".into(), Do::Open(url, true))]);
        }
        items.extend([line(), ("Close other tabs".into(), Do::CloseOthers(id))]);
        let below = self.locate(&format!("t{id}")).map_or(0.0, |p| p.0);
        self.open_menu(items, at.unwrap_or((below, self.top())));
    }

    /// The menu of a field in the interface or on the page.
    pub fn field_menu(&mut self, at: (f32, f32)) {
        let chosen = self.focused_page().is_some_and(|p| !p.selected_text().is_empty());
        let mut items = if chosen { vec![press("Cut", "Ctrl+X"), press("Copy", "Ctrl+C")] } else { vec![] };
        items.push(press("Paste", "Ctrl+V"));
        if self.focus == Focus::Field && !self.popup.as_ref().is_some_and(Popup::types) {
            items.push(("Paste and go".into(), Do::PasteAndGo));
        }
        items.push(press("Select all", "Ctrl+A"));
        self.open_menu(items, at);
    }

    /// The menu of what lies on the page at `at`.
    pub fn page_menu(&mut self, under: Under, at: (f32, f32)) {
        if under.field {
            return self.field_menu(at);
        }
        let Some(p) = self.page() else { return };
        let (text, url) = (p.selected_text(), p.url.clone());
        let mut items = vec![];
        if let Some(to) = under.link {
            // Only a page from the disk may lead to other files.
            if to.is_http() || to.scheme == "file" && url.scheme == "file" {
                items.push(("Open link in new tab".into(), Do::Open(to.clone(), false)));
            }
            items.extend(under.file.map(|act| ("Save link".into(), Do::Save(act.into()))));
            // The reader wants to write to the address and not to `mailto:`.
            let (name, bare) = match &*to.scheme {
                "mailto" => ("Copy e-mail address", to.path.split('?').next()),
                "tel" => ("Copy phone number", Some(&*to.path)),
                _ => ("Copy link address", None),
            };
            items.extend([(name.into(), Do::Copy(bare.map_or_else(|| to.to_string(), |s| String::from_utf8_lossy(&percent_decode(s)).into_owned()))), line()]);
        }
        if let Some((from, act)) = under.picture {
            if from.is_http() && from != url {
                items.push(("Open picture in new tab".into(), Do::Open(from.clone(), false)));
            }
            items.push(("Save picture".into(), Do::Save(act.into())));
            if from.is_http() {
                items.push(("Copy picture address".into(), Do::Copy(from.to_string())));
            }
            items.push(line());
        }
        if !text.trim().is_empty() {
            items.push(press("Copy", "Ctrl+C"));
            items.extend(ui::search(&text, self.engine()).map(|u| (format!("Search for “{}”", brief(&text)), Do::Open(u, true))));
            items.push(line());
        }
        // A menu is about one thing: the page has its rows only where there is nothing more exact.
        if items.pop().is_none() {
            if self.can_go(-1) {
                items.push(press("Back", "Alt+Left"));
            }
            if self.can_go(1) {
                items.push(press("Forward", "Alt+Right"));
            }
            items.extend([press("Reload", "Ctrl+R"), line(), press("Select all", "Ctrl+A"), press(if self.store.starred(&url.to_string()) { "Remove bookmark" } else { "Bookmark this page" }, "Ctrl+D"), ("Copy page address".into(), Do::Copy(url.to_string()))]);
        }
        self.open_menu(items, at);
    }

    /// The menu of whatever has the keyboard. Its first row is picked, so that Enter works at once.
    pub fn menu_by_key(&mut self) {
        self.close_list();
        match self.focus {
            Focus::Bar if matches!(&*self.ring, "star" | "back" | "forward" | "reload") || self.ring.starts_with('x') => self.tab_menu(self.tab().id, None),
            Focus::Bar => {}
            Focus::Page => {
                let (top, zoom) = (self.top(), self.tab().zoom);
                if let Some((under, (x, y))) = self.busy_seen(Page::menu_by_key).flatten() {
                    self.page_menu(under, (x * zoom, y * zoom + top));
                }
            }
            Focus::Field | Focus::Find => {
                let o = if self.focus == Focus::Find { self.find.as_ref() } else { self.field() };
                let at = o.and_then(|o| Some((o.page.focus_rect()?, o.rect))).map_or((0.0, self.top()), |(r, o)| (o.x0 + r.x0, o.y0 + r.y1 + 4.0));
                self.field_menu(at);
            }
        }
        if self.popup.is_some() {
            self.point_at(Some(0));
        }
    }

    pub fn choose_item(&mut self, act: Do) {
        self.close_list();
        match act {
            Do::Line => {}
            Do::Keys(k) => {
                let Some((mods, key)) = keys(k) else { return };
                let before = std::mem::replace(&mut self.mods, mods);
                self.key(key);
                self.mods = before;
            }
            Do::Open(url, show) => {
                let (from, refer) = (self.page().map(|p| p.url.clone()), self.page().map(|p| p.refer).unwrap_or_default());
                self.new_tab(Some(Request { from, refer, activated: true, ..url.into() }), show);
            }
            Do::Copy(text) => {
                self.wants.push(Want::Copy(rf_engine::Load::plain(&text)));
                self.say("Copied".into());
            }
            Do::Save(act) => self.act(self.at, Some(*act), false),
            Do::PasteAndGo => self.wants.push(Want::PasteAndGo),
            Do::CloseOthers(id) => self.close_others(id),
            Do::Reload(id) => {
                if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                    self.reload_in(i, true);
                }
            }
        }
    }
}
