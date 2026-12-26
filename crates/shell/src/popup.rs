//! Popups above the page: the `<select>` list, address suggestions and the panel with bookmarks and history.
//! At most one is open at a time.

use crate::{
    browser::{Browser, Focus, Overlay, Tab, Want},
    menu::{Do, Item as MenuItem},
    store::{Hint, Site, short, shown},
    system,
    pick::{Calendar, Chooser, Colors},
    ui::{self, Row},
};
use rf_engine::{Download, Item, Key, NodeId, Page, Rect, Request, State};
use rf_net::{Url, date};
use rf_text::Spec;
use std::sync::Arc;

/// How many rows the panel shows. Searching finds the rest.
const ROWS: usize = 300;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Section {
    Marks,
    History,
    Files,
}

pub const SECTIONS: [(Section, &str); 3] = [(Section::Marks, "Bookmarks"), (Section::History, "History"), (Section::Files, "Downloads")];

pub enum Kind {
    Select(Vec<Item>),
    Calendar(Calendar),
    Colors(Colors),
    Chooser(Chooser),
    Hints(Vec<Hint>),
    Menu(Vec<MenuItem>),
    Panel { section: Section, sites: Vec<Site>, armed: Option<String> },
    Files(Vec<Arc<Download>>),
    /// The question of a script that waits for the answer.
    Ask,
    /// A server asks for a name and a password.
    Login,
    /// Settings, and the button that has asked its question.
    Settings(Option<String>),
}

pub struct Popup {
    pub kind: Kind,
    /// The field the popup fills in and the page it is on. The panel and the suggestions have none.
    pub field: NodeId,
    page: u64,
    /// The row picked with the keyboard, and the number of rows.
    pub at: Option<usize>,
    count: usize,
}

impl Popup {
    /// Whether the popup has a field of its own to type in.
    pub fn types(&self) -> bool {
        matches!(self.kind, Kind::Panel { .. } | Kind::Files(_) | Kind::Colors(_) | Kind::Chooser(_) | Kind::Settings(_) | Kind::Ask | Kind::Login)
    }

    /// Whether the popup belongs to a field of the page.
    pub fn is_of_page(&self) -> bool {
        self.page != 0
    }

    pub fn is_select(&self) -> bool {
        matches!(self.kind, Kind::Select(_))
    }

    pub fn is_colors(&self) -> bool {
        matches!(self.kind, Kind::Colors(_))
    }

    pub fn is_hints(&self) -> bool {
        matches!(self.kind, Kind::Hints(_))
    }

    /// Whether row `i` can be picked.
    fn free(&self, i: usize) -> bool {
        i < self.count
            && match &self.kind {
                Kind::Select(options) => !options[i].disabled,
                Kind::Menu(items) => items[i].1 != Do::Line,
                _ => true,
            }
    }
}

impl Browser {
    pub fn show_popup(&mut self, kind: Kind, count: usize, html: String, rect: Rect) {
        Overlay::show(&mut self.list, html, rect);
        self.popup = Some(Popup { kind, field: NodeId::ROOT, page: 0, at: None, count });
        self.stale[0] = true;
    }

    /// Shows a popup that fills in a field of the current page.
    pub fn show_field(&mut self, field: NodeId, kind: Kind, count: usize, html: String, rect: Rect) {
        self.show_popup(kind, count, html, rect);
        let page = self.page().map_or(0, |p| p.keyboard());
        if let Some(p) = &mut self.popup {
            (p.field, p.page) = (field, page);
        }
    }

    /// Hands over the popup's field, as long as the page that opened it still has the keyboard.
    pub fn for_field(&mut self, f: impl FnOnce(&mut Page, NodeId)) {
        let Some((field, page)) = self.popup.as_ref().map(|p| (p.field, p.page)) else { return };
        if let Some(p) = self.page_mut().filter(|p| p.keyboard() == page) {
            f(p, field);
        }
    }

    /// Closes the popup of a field whose page is gone.
    pub fn drop_orphan(&mut self) {
        let page = self.page().map_or(0, |p| p.keyboard());
        if self.popup.as_ref().is_some_and(|p| p.page != 0 && p.page != page) {
            self.close_list();
        }
    }

    pub fn close_list(&mut self) {
        // The page shows the colour right away; closing the popup confirms it.
        if let Some(now) = self.popup.as_ref().and_then(|p| if let Kind::Colors(c) = &p.kind { c.changed() } else { None }) {
            self.answer(&now, true);
        }
        if self.popup.take().is_some() {
            self.list = None;
            self.store.rest();
            self.stale[0] = true;
        }
    }

    pub fn point_at(&mut self, to: Option<usize>) {
        let (Some(p), Some(o)) = (&mut self.popup, &mut self.list) else { return };
        if let Some(old) = p.at {
            o.page.set_class(&format!("o{old}"), "o", false);
        }
        if let Some(new) = to {
            o.page.set_class(&format!("o{new}"), "o on", true);
        }
        p.at = to;
        self.stale[0] = true;
    }

    /// A key that moves the pick between rows.
    fn step_key(&mut self, key: &Key) -> bool {
        let Some(p) = &self.popup else { return false };
        let (next, n) = (p.at.map_or(0, |a| a + 1), p.count);
        let free = |i: &usize| p.free(*i);
        let menu = matches!(p.kind, Kind::Menu(_));
        let back = 0..p.at.unwrap_or(0);
        let to = match key {
            Key::Down => (next..n).find(free),
            Key::Up => back.rev().find(free),
            Key::PageDown => (next..n).filter(free).take(10).last(),
            Key::PageUp => back.rev().filter(free).take(10).last(),
            Key::Home if p.is_select() || menu => (0..n).find(free),
            Key::End if p.is_select() || menu => (0..n).rev().find(free),
            _ => return false,
        };
        // A menu is short, so its end leads back to its beginning.
        let to = to.or_else(|| match key {
            Key::Down if menu => (0..n).find(free),
            Key::Up if menu => (0..n).rev().find(free),
            _ => None,
        });
        match to {
            None => {}
            to => self.point_at(to),
        }
        true
    }

    /// A key pressed while a popup is open. `false` means it belongs to someone else.
    pub fn popup_key(&mut self, key: &Key) -> bool {
        let Some(p) = &self.popup else { return false };
        match p.kind {
            Kind::Select(_) => {
                self.select_key(key);
                return true;
            }
            Kind::Calendar(_) => return self.calendar_key(key),
            Kind::Colors(_) => {
                self.colors_key(key);
                return true;
            }
            _ => {}
        }
        if self.step_key(key) {
            return true;
        }
        let Some(p) = &self.popup else { return false };
        let shift = self.mods.shift;
        match key {
            Key::Delete if shift && p.at.is_some() => self.remove(p.at.unwrap_or(0)),
            Key::Enter if p.is_hints() => {
                let Some(i) = p.at else { return false };
                self.choose_row(i, self.mods.alt, true);
            }
            // Tab goes round the suggestions, as in other browsers.
            Key::Tab if p.is_hints() && !self.mods.ctrl => {
                let (at, n) = (p.at.unwrap_or(0), p.count);
                self.point_at(Some((at + if shift { n - 1 } else { 1 }) % n));
            }
            _ if p.is_hints() => return false,
            Key::Escape => self.close_list(),
            // The buttons of the settings are pressed like any others.
            Key::Text(t) if t == " " && matches!(p.kind, Kind::Settings(_)) || matches!(p.kind, Kind::Ask | Kind::Login) && self.list.as_ref().is_some_and(|l| !l.page.typing()) => _ = self.popup_key(&Key::Enter),
            Key::Enter => {
                let own = self.list.as_ref().and_then(|l| l.page.focus().and_then(|(n, _)| l.page.id_of(n)).map(str::to_owned));
                let (at, count) = (p.at, p.count);
                let own_is_field = own.as_deref().is_none_or(|id| id == "query");
                match (own.as_deref(), at) {
                    (Some("name"), _) => _ = self.list.as_mut().map(|l| l.page.focus_on("password")),
                    (Some("password"), _) => self.answer_login("ok"),
                    _ if self.asks() && own_is_field => self.answer_question("ok"),
                    (Some(id), _) if id != "query" => self.popup_click(id, false),
                    _ if self.chooser_enter() => {}
                    (_, Some(i)) => self.choose_row(i, self.mods.ctrl, !self.mods.ctrl),
                    // Enter without a pick takes the only result.
                    _ if count == 1 => self.choose_row(0, self.mods.ctrl, !self.mods.ctrl),
                    _ => {}
                }
            }
            _ => {
                let mods = self.mods;
                if let Some(l) = &mut self.list {
                    l.page.key(key, mods);
                }
                self.typed_popup();
            }
        }
        true
    }

    /// A click on an element of the popup.
    pub fn popup_click(&mut self, id: &str, middle: bool) {
        match self.popup.as_ref().map(|p| &p.kind) {
            Some(Kind::Settings(_)) => return self.settings_click(id),
            Some(Kind::Ask) => return self.answer_question(id),
            Some(Kind::Login) => return self.answer_login(id),
            Some(Kind::Calendar(_)) => return self.calendar_click(id),
            Some(Kind::Colors(_)) => return self.colors_click(id),
            Some(Kind::Chooser(_)) if !id.starts_with('o') || id == "ok" => return self.chooser_click(id),
            _ => {}
        }
        let number = |c: char| id.strip_prefix(c).and_then(|i| i.parse::<usize>().ok());
        let apart = middle || self.mods.ctrl;
        if let Some(i) = number('o') {
            return self.choose_row(i, apart, !apart);
        }
        if let Some(i) = number('x') {
            return self.remove(i);
        }
        if let Some(i) = number('f') {
            return self.take_file(i, true);
        }
        if let Some((s, _)) = number('s').and_then(|i| SECTIONS.get(i)) {
            return self.open_panel(*s);
        }
        let Some(Popup { kind: Kind::Panel { armed, .. }, .. }) = &mut self.popup else { return };
        // Something irreversible needs a second click.
        if armed.as_deref() != Some(id) {
            *armed = Some(id.to_owned());
        } else {
            *armed = None;
            if matches!(id, "wipe" | "cookies") {
                let id = id.to_owned();
                self.clear(&id);
            }
        }
        self.refresh_panel();
    }

    /// The popup's field may have changed.
    pub fn typed_popup(&mut self) {
        self.stale[0] = true;
        match self.popup.as_ref().map(|p| &p.kind) {
            Some(Kind::Chooser(_)) => self.refresh_chooser(),
            _ => self.refresh_panel(),
        }
    }

    /// Takes a row: in this tab or in a new one, in front or in the background.
    fn choose_row(&mut self, i: usize, apart: bool, show: bool) {
        let url = match self.popup.as_ref().filter(|p| p.free(i)).map(|p| &p.kind) {
            Some(Kind::Select(options)) => {
                let option = options[i].node;
                self.for_field(|p, select| p.pick(select, option));
                return self.close_list();
            }
            Some(Kind::Chooser(_)) => return self.choose_file(i),
            Some(Kind::Menu(items)) => {
                let act = items[i].1.clone();
                return self.choose_item(act);
            }
            Some(Kind::Hints(list)) => {
                if let Some(at) = list[i].tab.and_then(|id| self.tabs.iter().position(|t| t.id == id)) {
                    return self.switch(at);
                }
                &list[i].url
            }
            Some(Kind::Panel { sites, .. }) => &sites[i].url,
            Some(Kind::Files(_)) => return self.take_file(i, apart),
            _ => return,
        };
        let Some(url) = Url::parse(url) else { return };
        let request = Request::from(url);
        if apart {
            self.new_tab(Some(request), show);
        } else {
            self.close_list();
            self.open(request);
        }
    }

    /// Opens a finished download, or shows it in its folder. Only kinds of files that can't run as programs are opened.
    fn take_file(&mut self, i: usize, folder: bool) {
        const TAME: &str = " pdf txt md csv jpg jpeg png gif webp avif svg mp3 ogg opus flac wav mp4 webm mkv mov avi epub odt ods odp docx xlsx pptx zip tar gz xz zst bz2 7z rar ";
        let Some(Kind::Files(list)) = self.popup.as_ref().map(|p| &p.kind) else { return };
        let Some(path) = list.get(i).filter(|d| d.state() == State::Done).and_then(|d| d.path()) else { return };
        if !path.exists() {
            return self.say("This file was moved or deleted".into());
        }
        let tame = path.extension().is_some_and(|e| TAME.contains(&format!(" {} ", e.to_string_lossy().to_lowercase())));
        self.wants.push(if tame && !folder { Want::Launch(path) } else { Want::Reveal(path) });
    }

    /// Removes a row from the history or the bookmarks.
    fn remove(&mut self, i: usize) {
        let Some(p) = self.popup.as_ref().filter(|p| i < p.count) else { return };
        let at = p.at;
        match &p.kind {
            Kind::Hints(list) if i > 0 && !list[i].marked && list[i].tab.is_none() => {
                let url = list[i].url.clone();
                self.store.forget(&url);
                self.refresh_hints();
            }
            Kind::Panel { section, sites, .. } => {
                let (section, url) = (*section, sites[i].url.clone());
                if section == Section::Marks { self.store.mark(&url, None) } else { self.store.forget(&url) }
                self.stale[1] = true;
                self.refresh_panel();
            }
            Kind::Files(list) => {
                let d = list[i].clone();
                // The first click cancels a running download, the next one takes it off the list.
                if d.is_running() { d.cancel() } else { self.files.retain(|f| !Arc::ptr_eq(f, &d)) }
                self.stale[1] = true;
                self.refresh_panel();
            }
            _ => return,
        }
        // The pick stays in place, so several rows can be removed one after another.
        if let Some(at) = at
            && let Some(p) = self.popup.as_ref().filter(|p| p.count > 0)
        {
            self.point_at(Some(at.min(p.count - 1)));
        }
    }

    // --- The `<select>` list ---

    /// Where a popup of this size goes: below the page's field, or above it when there is no room. Never over the browser's bar.
    pub fn beside(&self, r: Rect, w: f32, h: f32) -> Rect {
        let (top, zoom, size) = (self.top(), self.tab().zoom, self.size);
        let r = Rect { x0: r.x0 * zoom, x1: r.x1 * zoom, y0: r.y0 * zoom + top, y1: r.y1 * zoom + top };
        let w = w.min(size.0);
        let (below, above) = (size.1 - r.y1 - 4.0, r.y0 - top - 4.0);
        let up = below < h && above > below;
        let h = h.min(if up { above } else { below }.max(ui::ROW * 4.0 + 2.0));
        let y = if up { r.y0 - h } else { r.y1.min(size.1 - h) }.max(top);
        Rect::new(r.x0.clamp(0.0, size.0 - w), y, w, h)
    }

    pub fn open_list(&mut self, select: NodeId, options: Vec<Item>, r: Rect) {
        if options.is_empty() {
            return;
        }
        let spec = Spec { families: &["system-ui".into()], size: 13.0, weight: 500, italic: false, ..Spec::default() };
        let wide = options.iter().map(|o| self.fonts.width(&o.label, &spec)).fold(0.0, f32::max) + 42.0;
        let w = wide.max(r.w() * self.tab().zoom);
        let rect = self.beside(r, w, (options.len() as f32 * ui::ROW + 10.0).min(420.0));
        let at = options.iter().position(|o| o.chosen).unwrap_or(0);
        let html = ui::list(&options);
        let count = options.len();
        self.show_field(select, Kind::Select(options), count, html, rect);
        self.point_at(Some(at));
    }

    fn select_key(&mut self, key: &Key) {
        if self.step_key(key) {
            return;
        }
        let Some(p) = &self.popup else { return };
        let Kind::Select(options) = &p.kind else { return };
        let (at, n) = (p.at.unwrap_or(0), p.count);
        match key {
            Key::Escape => self.close_list(),
            Key::Enter | Key::Tab => self.choose_row(at, false, true),
            Key::Text(t) if t == " " => self.choose_row(at, false, true),
            Key::Text(t) => {
                let t = t.to_lowercase();
                let to = (at + 1..n).chain(0..at).find(|&i| p.free(i) && options[i].label.to_lowercase().starts_with(&t));
                if to.is_some() {
                    self.point_at(to);
                }
            }
            _ => {}
        }
    }

    // --- Address suggestions ---

    /// Shows pages matching the text in the address bar.
    pub fn refresh_hints(&mut self) {
        let Some(b) = self.field().filter(|_| self.focus == Focus::Field) else { return };
        let text = b.page.text_in("field");
        // What was filled in after the typed text is an offer, so it doesn't narrow the search.
        let typed = if self.completed.is_some() { self.own.clone() } else { text.clone() };
        let rect = b.page.by_id("address").and_then(|n| b.page.window_rect(n)).map(|r| Rect { y0: r.y0 + b.rect.y0, y1: r.y1 + b.rect.y0, ..r });
        // The first row says what Enter will do with the text: open an address or search.
        let row = |u: Url, title: &str| Hint { url: u.to_string(), title: title.trim().to_owned(), marked: false, tab: None };
        let site = self.completed.clone().map(|u| row(u, &text));
        let plain = ui::address(&typed, self.engine()).map(|u| row(u, &typed));
        // A page already open in another tab is a better answer than opening it again.
        let words: Vec<String> = typed.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let open = |t: &Tab| {
            let p = t.page.as_ref().filter(|_| t.id != self.tab().id)?;
            let h = Hint { url: p.url.to_string(), title: t.title(), marked: false, tab: Some(t.id) };
            let all = format!("{} {}", short(&h.url), h.title).to_lowercase();
            words.iter().all(|w| all.contains(w)).then_some(h)
        };
        let mut list: Vec<Hint> = site.into_iter().chain(plain).collect();
        let first = list.len();
        list.extend(self.tabs.iter().filter_map(open).take(3));
        let known = self.store.hints(&typed);
        // The completed site is on the list already, so it only lends its name.
        let name = self.completed.as_ref().and_then(|u| known.iter().find(|h| h.url == u.to_string())).map(|h| h.title.clone()).unwrap_or_default();
        // The first row already offers the typed address, so the same page from the history is worth a row only for its title.
        let more = known.into_iter().filter(|h| list.iter().enumerate().all(|(i, l)| l.url != h.url || i < first && self.completed.is_none() && !h.title.is_empty())).collect::<Vec<_>>();
        list.extend(more);
        list.truncate(8);
        let (Some(r), false) = (rect, list.is_empty()) else {
            // The history stays in memory until the field is left, as it will be needed again in a moment.
            if self.popup.take().is_some() {
                self.list = None;
                self.stale[0] = true;
            }
            return;
        };
        let with = format!("Search with {}", ui::ENGINES[self.settings.engine].0);
        let rows: Vec<Row> = list
            .iter()
            .enumerate()
            .map(|(i, h)| Row {
                title: if h.title.is_empty() { shown(&h.url) } else { &h.title },
                after: if i == 0 && self.completed.is_some() { &name } else if i < first || h.title.is_empty() { "" } else { shown(&h.url) },
                side: if h.tab.is_some() { "Switch to tab" } else if i >= first { "" } else if h.url.starts_with(self.engine()) { &with } else { "Open" },
                sign: if h.tab.is_some() { ui::TABBED } else if i >= first { ui::PAST } else if h.url.starts_with(self.engine()) { ui::SEARCH } else { ui::GLOBE },
                star: h.marked,
                ..Row::default()
            })
            .collect();
        let h = (rows.len() as f32 * ui::LINE + 12.0).min(self.size.1 - r.y1 - 14.0).max(ui::LINE);
        let html = ui::hints(&rows);
        let count = list.len();
        self.show_popup(Kind::Hints(list), count, html, Rect::new(r.x0, r.y1 + 4.0, r.w(), h));
        self.point_at(Some(0));
    }

    // --- Panel ---

    /// Opens the panel on the given section, or closes it when it is already there.
    pub fn toggle_panel(&mut self, to: Section) {
        let now = match self.popup.as_ref().map(|p| &p.kind) {
            Some(Kind::Panel { section, .. }) => Some(*section),
            Some(Kind::Files(_)) => Some(Section::Files),
            _ => None,
        };
        if now == Some(to) {
            return self.close_list();
        }
        self.open_panel(to);
    }

    fn open_panel(&mut self, section: Section) {
        self.close_list();
        if self.focus == Focus::Field {
            self.set_focus(Focus::Page);
        }
        if section == Section::Marks {
            self.store.refresh_marks();
        }
        let kind = if section == Section::Files { Kind::Files(vec![]) } else { Kind::Panel { section, sites: vec![], armed: None } };
        self.popup = Some(Popup { kind, field: NodeId::ROOT, page: 0, at: None, count: 0 });
        self.refresh_panel();
        if let Some(l) = &mut self.list {
            l.page.focus_on("query");
        }
    }

    pub fn refresh_panel(&mut self) {
        let at = self.popup.as_ref().and_then(|p| p.at);
        let (section, armed) = match self.popup.as_mut().map(|p| &mut p.kind) {
            Some(Kind::Panel { section, armed, .. }) => (*section, armed.take()),
            Some(Kind::Files(_)) => (Section::Files, None),
            _ => return,
        };
        let query = self.list.as_ref().map(|l| l.page.text_in("query")).unwrap_or_default();
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let fits = |s: &&Site| {
            let text = format!("{} {}", s.url, s.title).to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        if section == Section::Files {
            let files: Vec<_> = self.files.iter().filter(|d| words.iter().all(|w| d.name().to_lowercase().contains(w))).cloned().collect();
            let done: Vec<bool> = files.iter().map(|d| d.state() == State::Done).collect();
            let lines: Vec<_> = files.iter().map(|d| describe(d)).collect();
            let rows: Vec<Row> = lines.iter().zip(&done).map(|((title, under, part), done)| Row { title, under, part: *part, file: *done, close: true, ..Row::default() }).collect();
            let empty = if words.is_empty() { "Nothing downloaded since the browser started." } else { "No matches." };
            self.show_panel(section, &query, &rows, empty, &[], None, Kind::Files(files.clone()));
            // The list refreshes during a download, so the pick has to stay.
            return self.point_at(at.filter(|&i| i < files.len()));
        }
        let sites: Vec<Site> = match section {
            Section::Marks => self.store.marks().iter().rev().filter(fits).take(ROWS).cloned().collect(),
            _ => self.store.past().iter().filter(fits).take(ROWS).cloned().collect(),
        };
        let now = date::now() as i64;
        let local = |t: u64| t as i64 + system::time_offset(t as i64);
        let today = local(now as u64).div_euclid(86_400);
        let mut last = None;
        let labels: Vec<(String, String)> = sites
            .iter()
            .map(|s| {
                if section == Section::Marks {
                    return Default::default();
                }
                let t = local(s.time);
                let day = t.div_euclid(86_400);
                let head = if last.replace(day) == Some(day) { String::new() } else { ui::day(day, today) };
                (head, format!("{:02}:{:02}", t.rem_euclid(86_400) / 3600, t.rem_euclid(3600) / 60))
            })
            .collect();
        let rows: Vec<Row> = sites
            .iter()
            .zip(&labels)
            .map(|(s, (head, time))| Row { head, title: if s.title.is_empty() { shown(&s.url) } else { &s.title }, under: shown(&s.url), side: time, close: true, ..Row::default() })
            .collect();
        let empty = match (section, words.is_empty()) {
            (_, false) => "No matches.",
            (Section::Marks, _) => "No bookmarks yet. Add one with the star in the address bar or Ctrl+D.",
            _ => "History is empty.",
        };
        let foot: &[(&str, &str, &str)] = match section {
            Section::Marks => &[],
            _ => &[("wipe", "Delete history", "Delete all history?"), ("cookies", "Delete cookies and site data", "Sign out of every site?")],
        };
        let kind = Kind::Panel { section, sites: sites.clone(), armed: armed.clone() };
        self.show_panel(section, &query, &rows, empty, foot, armed.as_deref(), kind);
    }

    #[allow(clippy::too_many_arguments)]
    fn show_panel(&mut self, section: Section, query: &str, rows: &[Row], empty: &str, foot: &[(&str, &str, &str)], armed: Option<&str>, kind: Kind) {
        let names: Vec<&str> = SECTIONS.iter().map(|s| s.1).collect();
        let at = SECTIONS.iter().position(|s| s.0 == section).unwrap_or(0);
        let html = ui::panel(&names, at, "Search", query, rows, empty, foot, armed);
        let (top, size) = (self.top(), self.size);
        let w = 440.0f32.min(size.0);
        // As tall as the list, but it doesn't shrink while someone is searching.
        let list = rows.iter().map(|r| if r.head.is_empty() { 44.0 } else { 75.0 } + if r.part.is_some() { 10.0 } else { 0.0 }).sum::<f32>().max(100.0);
        let held = self.list.as_ref().filter(|_| !query.is_empty()).map_or(0.0, |l| l.rect.h());
        let tall = (list + 112.0 + if foot.is_empty() { 0.0 } else { 47.0 }).max(held).min(600.0);
        let rect = Rect::new((size.0 - w - 8.0).max(0.0), top + 4.0, w, tall.min(size.1 - top - 20.0).max(1.0));
        self.show_popup(kind, rows.len(), html, rect);
    }
}

/// Name of a downloaded file, its state in words and its progress.
fn describe(d: &Download) -> (String, String, Option<f32>) {
    let host = d.url.host.clone();
    let from = if host.is_empty() { String::new() } else { format!(" · {host}") };
    let (got, total) = d.progress();
    let (text, part) = match (d.state(), total) {
        (State::Running, Some(t)) => (format!("{} of {}", ui::size(got), ui::size(t)), Some(got as f32 / t.max(1) as f32)),
        (State::Running, None) => (ui::size(got), Some(0.35)),
        (State::Done, _) => (ui::size(got), None),
        (State::Cancelled, _) => ("Cancelled".into(), None),
        (State::Failed(e), _) => (format!("Failed: {e}"), None),
    };
    (d.name(), text + &from, part.map(|p| p.min(1.0)))
}
