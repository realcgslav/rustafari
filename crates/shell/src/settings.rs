//! The user's choices and the sheet where they are made. Only what matters: every row here is a promise to keep it working.

use crate::{
    browser::Browser,
    popup::{Kind, Popup},
    ui::{self, ENGINES},
};
use rf_engine::Rect;
use rf_net::record;
use std::path::PathBuf;

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    /// Number of the search engine in [`ENGINES`].
    pub engine: usize,
    /// Whether the tabs from the last time come back at the start.
    pub restore: bool,
    /// Dark or light colours, or the system's choice.
    pub dark: Option<bool>,
    /// Where downloads go, if not to the system's folder.
    pub downloads: Option<PathBuf>,
    pub zoom: f32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { engine: 0, restore: false, dark: None, downloads: None, zoom: 1.0 }
    }
}

impl Settings {
    /// Reads lines of a name and a value. What is unknown or damaged stays at its default.
    pub fn read(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let Ok([name, value]) = <[String; 2]>::try_from(record::fields(line)) else { continue };
            match &*name {
                "search" => s.engine = ENGINES.iter().position(|e| e.0 == value).unwrap_or(0),
                "start" => s.restore = value == "tabs",
                "colors" => s.dark = ["light", "dark"].iter().position(|v| *v == value).map(|i| i == 1),
                "downloads" => s.downloads = Some(PathBuf::from(value)).filter(|p| p.is_absolute()),
                "zoom" => s.zoom = value.parse().ok().filter(|z| ui::ZOOMS.contains(z)).unwrap_or(1.0),
                _ => {}
            }
        }
        s
    }

    /// The choices that differ from the defaults.
    pub fn lines(&self) -> String {
        let folder = self.downloads.as_ref().map(|p| p.to_string_lossy().into_owned());
        let all = [
            ("search", (self.engine > 0).then(|| ENGINES[self.engine].0.to_owned())),
            ("start", self.restore.then(|| "tabs".into())),
            ("colors", self.dark.map(|d| if d { "dark" } else { "light" }.into())),
            ("downloads", folder),
            ("zoom", (self.zoom != 1.0).then(|| self.zoom.to_string())),
        ];
        all.into_iter().filter_map(|(name, value)| Some(record::line(&[name, &value?]) + "\n")).collect()
    }
}

/// A number with its thousands apart, and the word after it.
fn count(n: usize, one: &str, many: &str) -> String {
    let digits = n.to_string();
    let apart: String = digits.char_indices().flat_map(|(i, c)| (i > 0 && (digits.len() - i) % 3 == 0).then_some('\u{202f}').into_iter().chain([c])).collect();
    format!("{apart} {}", if n == 1 { one } else { many })
}

impl Browser {
    pub fn toggle_settings(&mut self) {
        if matches!(&self.popup, Some(Popup { kind: Kind::Settings(_), .. })) {
            return self.close_list();
        }
        self.close_list();
        // Another window may have changed them.
        if self.dirs.data.is_some() {
            let now = self.store.settings();
            let old = std::mem::replace(&mut self.settings, now);
            self.apply(&old);
        }
        self.show_settings(None);
    }

    /// Shows the sheet. `armed` is the button that has asked its question.
    fn show_settings(&mut self, armed: Option<&str>) {
        let s = &self.settings;
        let folder = self.dirs.downloads.as_ref().map_or("Nowhere".into(), |d| match d.strip_prefix(&self.dirs.home) {
            Ok(rest) if !rest.as_os_str().is_empty() => rest.to_string_lossy().into_owned(),
            _ => d.to_string_lossy().into_owned(),
        });
        let known = self.loader.client().cookie_sites();
        let (pages, sites) = (count(self.store.past().len(), "page", "pages"), count(known, "site", "sites"));
        let data = [
            ui::Data { id: "wipe", title: "History", now: pages.clone(), ask: format!("Deletes {pages} from the history and the list of closed tabs. Bookmarks, cookies and downloaded files stay."), act: "Delete history" },
            ui::Data { id: "cookies", title: "Cookies and site data", now: if known > 0 { format!("From {sites}") } else { "No cookies".into() }, ask: format!("Signs you out everywhere. Deletes {}, what sites stored here and saved copies of their files. History and bookmarks stay.", if known > 0 { format!("the cookies of {sites}") } else { "cookies".into() }), act: "Delete site data" },
        ];
        let look = s.dark.map_or(0, |d| 1 + usize::from(d));
        let html = ui::settings(look, s.engine, s.restore, s.zoom, &folder, &data, armed);
        let (top, size) = (self.top(), self.size);
        let (w, most) = (560.0f32.min(size.0 - 16.0), (size.1 - top - 24.0).max(1.0));
        // A question makes the sheet longer, but nothing may move from under the mouse.
        let held = self.list.as_ref().filter(|_| matches!(&self.popup, Some(Popup { kind: Kind::Settings(_), .. }))).map(|l| l.rect.y0);
        let rect = |h: f32| {
            let room = size.1 - top - h;
            Rect::new(((size.0 - w) / 2.0).max(0.0), held.unwrap_or(top + room * 0.4).min(top + room - 8.0).max(top + 8.0), w, h)
        };
        self.show_popup(Kind::Settings(armed.map(str::to_owned)), 0, html, rect(most));
        // The sheet is as tall as what is on it.
        if let Some(l) = &mut self.list {
            l.page.update((w, most), &self.fonts, None);
            let tall = l.page.by_id("all").and_then(|n| l.page.window_rect(n)).map_or(most, |r| r.h() + 2.0);
            l.rect = rect(tall.min(most));
        }
    }

    pub fn settings_click(&mut self, id: &str) {
        let Some(Popup { kind: Kind::Settings(armed), .. }) = &self.popup else { return };
        let sure = armed.as_deref() == Some(id);
        let mut s = self.settings.clone();
        let number = |name: &str| id.strip_prefix(name).and_then(|n| n.parse::<usize>().ok());
        let step = |up: bool| if up { ui::ZOOMS.into_iter().find(|&v| v > s.zoom) } else { ui::ZOOMS.into_iter().rev().find(|&v| v < s.zoom) };
        match id {
            "less" | "more" => s.zoom = step(id == "more").unwrap_or(s.zoom),
            "folder" => return self.choose_folder(),
            "done" => return self.close_list(),
            "wipe" | "cookies" if !sure => return self.show_settings(Some(id)),
            "wipe" | "cookies" => self.clear(id),
            _ => {
                if let Some(i) = number("look") {
                    s.dark = [None, Some(false), Some(true)].get(i).copied().flatten();
                } else if let Some(i) = number("engine").filter(|i| *i < ENGINES.len()) {
                    s.engine = i;
                } else if let Some(i) = number("start") {
                    s.restore = i == 1;
                }
            }
        }
        self.set(s);
        self.show_settings(None);
    }

    /// Makes these the user's choices, at once and for the next time.
    pub fn set(&mut self, s: Settings) {
        let old = std::mem::replace(&mut self.settings, s);
        if self.settings != old {
            self.store.set(&self.settings);
            self.apply(&old);
        }
    }

    /// Deletes the history or the data of sites, whichever button was pressed.
    pub fn clear(&mut self, what: &str) {
        match what {
            "wipe" => {
                self.store.wipe_history();
                self.forget_closed();
                self.say("History deleted".into());
            }
            _ => {
                self.loader.client().wipe_cookies();
                // Sites keep sign-in data in localStorage as well.
                rf_engine::forget_sites();
                self.store.save_now();
                self.say("Cookies and site data deleted".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_survive_a_file() {
        let s = Settings { engine: 2, restore: true, dark: Some(true), downloads: Some("/a folder/with\ttab".into()), zoom: 1.25 };
        assert_eq!(Settings::read(&s.lines()), s);
        assert_eq!(Settings::default().lines(), "");
        assert_eq!(Settings::read("search\tNobody\nzoom\t77\ncolors\tpink\ndownloads\there\nnonsense"), Settings::default());
        assert_eq!((count(1, "page", "pages"), count(1234567, "page", "pages")), ("1 page".into(), "1\u{202f}234\u{202f}567 pages".into()));
    }
}
