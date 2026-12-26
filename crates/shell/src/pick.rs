//! Popups that fill in a page's fields: the calendar, the colour picker and the file picker.
//!
//! The page gets only what the user picks here. It learns nothing about the folders and files on the list.

use crate::{
    browser::Browser,
    popup::{Kind, Popup},
    settings::Settings,
    system,
    ui::{self, Row},
};
use rf_engine::{Ask, Key, NodeId, Rect, accepts};
use rf_net::date;
use std::path::{Path, PathBuf};

/// How many files the list shows. Searching finds the rest.
const ROWS: usize = 300;

// --- Calendar ---

#[derive(Clone, Copy, PartialEq, Debug)]
enum Unit {
    Day,
    Week,
    Month,
}

/// Days are counted from the start of 1970. A week is its Monday and a month is its first day.
#[derive(Clone, Debug)]
pub struct Calendar {
    unit: Unit,
    /// The time of day to keep in a `datetime-local` field.
    time: Option<String>,
    chosen: Option<i64>,
    at: i64,
    min: i64,
    max: i64,
}

impl Unit {
    fn start(self, day: i64) -> i64 {
        match self {
            Unit::Day => day,
            Unit::Week => day - (day + 3).rem_euclid(7),
            Unit::Month => {
                let (y, m, _) = date::civil(day);
                date::days(y, m, 1)
            }
        }
    }

    fn parse(self, s: &str) -> Option<i64> {
        let mut parts = s.split('-');
        let year = parts.next().filter(|y| y.len() >= 4)?.parse().ok().filter(|y| (1..=9999).contains(y))?;
        let second = parts.next()?;
        if self == Unit::Week {
            let week: i64 = second.strip_prefix('W')?.parse().ok().filter(|w| (1..=53).contains(w))?;
            return Some(self.start(date::days(year, 1, 4)) + (week - 1) * 7);
        }
        let month = second.parse().ok().filter(|m| (1..=12).contains(m))?;
        let day = if self == Unit::Month { 1 } else { parts.next()?.get(..2)?.parse().ok()? };
        let out = date::days(year, month, day);
        (date::civil(out) == (year, month, day)).then_some(out)
    }

    fn write(self, day: i64) -> String {
        let (y, m, d) = date::civil(day);
        match self {
            Unit::Day => format!("{y:04}-{m:02}-{d:02}"),
            Unit::Month => format!("{y:04}-{m:02}"),
            Unit::Week => {
                let (year, week) = week(day);
                format!("{year:04}-W{week:02}")
            }
        }
    }
}

/// ISO 8601 year and week number: Thursday decides.
fn week(monday: i64) -> (i64, i64) {
    let year = date::civil(monday + 3).0;
    (year, (monday + 3 - date::days(year, 1, 1)) / 7 + 1)
}

/// Moves by months and shortens the day to the length of the new month.
fn months(day: i64, by: i64) -> i64 {
    let (y, m, d) = date::civil(day);
    let all = y * 12 + m - 1 + by;
    let first = |all: i64| date::days(all.div_euclid(12), all.rem_euclid(12) + 1, 1);
    (first(all) + d - 1).min(first(all + 1) - 1)
}

fn today() -> i64 {
    let now = date::now() as i64;
    (now + system::time_offset(now)).div_euclid(86_400)
}

impl Calendar {
    fn new(kind: &str, value: &str, min: &str, max: &str) -> Calendar {
        let unit = match kind {
            "week" => Unit::Week,
            "month" => Unit::Month,
            _ => Unit::Day,
        };
        let time = (kind == "datetime-local").then(|| value.split_once(['T', ' ']).map(|t| t.1.to_owned()).filter(|t| !t.is_empty())).map(|t| {
            t.unwrap_or_else(|| {
                let now = date::now() as i64;
                let s = (now + system::time_offset(now)).rem_euclid(86_400);
                format!("{:02}:{:02}", s / 3600, s / 60 % 60)
            })
        });
        let (first, last) = (date::days(1, 1, 1), date::days(9999, 12, 31));
        let (min, max) = (unit.parse(min).unwrap_or(first), unit.parse(max).unwrap_or(last));
        let chosen = unit.parse(value);
        let at = chosen.unwrap_or_else(|| unit.start(today())).min(max).max(min);
        Calendar { unit, time, chosen, at, min, max }
    }

    fn value(&self, day: i64) -> String {
        let text = self.unit.write(day);
        self.time.as_ref().map_or(text.clone(), |t| format!("{text}T{t}"))
    }

    fn free(&self, day: i64) -> bool {
        (self.min..=self.max).contains(&day)
    }

    /// Moves the pick and stops it at the limits.
    fn go(&mut self, to: i64) {
        self.at = self.unit.start(to).min(self.max).max(self.min);
    }

    fn html(&self) -> String {
        const SHORT: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let (year, month, _) = date::civil(self.at);
        let now = self.unit.start(today());
        let class = |day: i64, out: bool| {
            let marks = [("off", !self.free(day)), ("out", out), ("now", day == now), ("on", self.chosen == Some(day)), ("at", day == self.at)];
            marks.iter().filter(|m| m.1).map(|m| m.0).collect::<Vec<_>>().join(" ")
        };
        let (title, grid) = if self.unit == Unit::Month {
            let cell = |m: i64| {
                let day = date::days(year, m, 1);
                format!("<div class='d m {}' id=d{day}>{}</div>", class(day, false), SHORT[m as usize - 1])
            };
            (year.to_string(), (1..=12).map(cell).collect::<String>())
        } else {
            let first = date::days(year, month, 1);
            let start = Unit::Week.start(first);
            let weeks = self.unit == Unit::Week;
            let mut out: String = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().map(|d| format!("<div class=w>{d}</div>")).collect();
            if weeks {
                out = format!("<div class=w></div>{out}");
            }
            for day in start..start + 42 {
                if weeks && (day - start) % 7 == 0 {
                    out += &format!("<div class=w>{}</div>", week(day).1);
                }
                let (_, m, d) = date::civil(day);
                let unit = self.unit.start(day);
                out += &format!("<div class='d {}' id=d{day}>{d}</div>", class(unit, m != month));
            }
            (format!("{} {year}", ui::MONTHS[month as usize - 1]), out)
        };
        let columns = match self.unit {
            Unit::Month => 3,
            Unit::Week => 8,
            Unit::Day => 7,
        };
        let now = match self.unit {
            Unit::Day => "Today",
            Unit::Week => "This week",
            Unit::Month => "This month",
        };
        ui::calendar(&title, columns, &grid, now)
    }
}

// --- Colours ---

#[derive(Clone, Debug)]
pub struct Colors {
    before: String,
    now: String,
}

impl Colors {
    /// The new colour, if it differs from the one at opening.
    pub fn changed(&self) -> Option<String> {
        (self.now != self.before).then(|| self.now.clone())
    }
}

fn parse_color(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    let full = if s.len() == 3 && s.is_ascii() { s.chars().flat_map(|c| [c, c]).collect() } else { s.to_owned() };
    if !full.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(&full, 16).ok().filter(|_| full.len() == 6)?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Hue in degrees, saturation and brightness in percent.
fn hsv(c: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = c.map(|v| v as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = match max {
        _ if d == 0.0 => 0.0,
        m if m == r => ((g - b) / d).rem_euclid(6.0),
        m if m == g => (b - r) / d + 2.0,
        _ => (r - g) / d + 4.0,
    };
    [h * 60.0, if max > 0.0 { d / max * 100.0 } else { 0.0 }, max * 100.0]
}

fn rgb([h, s, v]: [f32; 3]) -> [u8; 3] {
    [5.0, 3.0, 1.0].map(|n: f32| {
        let k = (n + h / 60.0).rem_euclid(6.0);
        (255.0 * v / 100.0 * (1.0 - s / 100.0 * k.min(4.0 - k).clamp(0.0, 1.0))).round() as u8
    })
}

// --- Files ---

struct Entry {
    path: PathBuf,
    name: String,
    dir: bool,
}

pub struct Chooser {
    dir: PathBuf,
    /// Contents of the folder, folders first.
    all: Vec<Entry>,
    /// Rows on the screen; `None` is the parent folder.
    shown: Vec<Option<usize>>,
    error: Option<String>,
    accept: String,
    many: bool,
    /// Whether to show files the page does not want as well.
    any: bool,
    /// Whether a folder is being chosen, not a file.
    folder: bool,
    picked: Vec<PathBuf>,
}

impl Chooser {
    fn enter(&mut self, dir: PathBuf) {
        let read = |dir: &Path| -> std::io::Result<Vec<Entry>> {
            let entry = |e: std::fs::DirEntry| {
                // A link leads to a file or a folder; sockets and devices cannot be sent.
                let kind = e.file_type().ok().filter(|k| !k.is_symlink()).or_else(|| Some(std::fs::metadata(e.path()).ok()?.file_type()))?;
                (kind.is_dir() || kind.is_file()).then(|| Entry { name: e.file_name().to_string_lossy().into_owned(), path: e.path(), dir: kind.is_dir() })
            };
            let mut all: Vec<Entry> = std::fs::read_dir(dir)?.flatten().filter_map(entry).collect();
            all.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase()));
            Ok(all)
        };
        (self.all, self.error) = match read(&dir) {
            Ok(all) => (all, None),
            Err(_) => (vec![], Some("This folder can't be read.".into())),
        };
        self.dir = dir;
    }

    /// Works out what is visible for `query`. Only a leading dot shows hidden files.
    fn filter(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        let query = if is_path(&query) { "" } else { &query };
        let fits = |e: &Entry| {
            let name = e.name.to_lowercase();
            (query.starts_with('.') || !name.starts_with('.')) && name.contains(query) && (e.dir || !self.folder && (self.any || accepts(&self.accept, &e.name)))
        };
        let up = self.dir.parent().filter(|_| query.is_empty()).map(|_| None);
        self.shown = up.into_iter().chain((0..self.all.len()).filter(|&i| fits(&self.all[i])).take(ROWS).map(Some)).collect();
    }
}

fn is_path(s: &str) -> bool {
    s.starts_with('/') || s.starts_with('~') || cfg!(windows) && s.get(1..2) == Some(":")
}

impl Browser {
    /// Opens the popup of the field the current page asked for.
    pub fn open_field(&mut self, field: NodeId) {
        let Some(p) = self.page() else { return };
        let (Some(ask), rect) = (p.ask(field), p.place_of(field)) else { return };
        self.close_list();
        // A hidden file field works too: pages click it from the script of their own button.
        let rect = rect.unwrap_or_default();
        match ask {
            Ask::List(options) => self.open_list(field, options, rect),
            Ask::Date { kind, value, min, max } => {
                let c = Calendar::new(&kind, &value, &min, &max);
                self.show_calendar(field, c);
            }
            Ask::Color(value) => {
                let now = hex(parse_color(&value).unwrap_or_default());
                let html = ui::colors(&now);
                let rect = self.beside(rect, 264.0, 214.0);
                self.show_field(field, Kind::Colors(Colors { before: now.clone(), now }), 0, html, rect);
                self.paint_colors(hsv(parse_color(&value).unwrap_or_default()));
                if let Some(l) = &mut self.list {
                    l.page.focus_on("h");
                }
            }
            Ask::Files { accept, many } => {
                let mut c = Chooser { dir: PathBuf::new(), all: vec![], shown: vec![], error: None, accept, many, any: false, folder: false, picked: vec![] };
                c.enter(self.files_from.clone());
                self.show_chooser(field, c, None);
                if let Some(l) = &mut self.list {
                    l.page.focus_on("query");
                }
            }
        }
    }

    // --- Calendar ---

    fn show_calendar(&mut self, field: NodeId, c: Calendar) {
        let r = self.page().and_then(|p| p.place_of(field)).unwrap_or_default();
        let html = c.html();
        let rect = self.beside(r, 268.0, 320.0);
        self.show_field(field, Kind::Calendar(c), 0, html, rect);
    }

    /// A key pressed with the calendar open. Typing goes on to the field and closes the calendar.
    pub fn calendar_key(&mut self, key: &Key) -> bool {
        let Some(Popup { field, kind: Kind::Calendar(c), .. }) = &self.popup else { return false };
        let (field, mut c) = (*field, c.clone());
        let by_month = c.unit == Unit::Month;
        let to = match key {
            Key::Left | Key::Right => {
                let step = if *key == Key::Left { -1 } else { 1 };
                match c.unit {
                    Unit::Day => c.at + step,
                    Unit::Week => c.at + 7 * step,
                    Unit::Month => months(c.at, step),
                }
            }
            Key::Up => if by_month { months(c.at, -3) } else { c.at - 7 },
            Key::Down => if by_month { months(c.at, 3) } else { c.at + 7 },
            Key::PageUp => months(c.at, if by_month { -12 } else { -1 }),
            Key::PageDown => months(c.at, if by_month { 12 } else { 1 }),
            Key::Enter => {
                self.choose_day(c.at);
                return true;
            }
            Key::Escape => {
                self.close_list();
                return true;
            }
            _ => {
                self.close_list();
                return false;
            }
        };
        c.go(to);
        self.show_calendar(field, c);
        true
    }

    pub fn calendar_click(&mut self, id: &str) {
        let Some(Popup { field, kind: Kind::Calendar(c), .. }) = &self.popup else { return };
        let (field, mut c) = (*field, c.clone());
        let page = if c.unit == Unit::Month { 12 } else { 1 };
        match id {
            "prev" => c.go(months(c.at, -page)),
            "next" => c.go(months(c.at, page)),
            "today" => return self.choose_day(c.unit.start(today())),
            "clear" => {
                self.answer("", true);
                return self.close_list();
            }
            _ => {
                if let Some(day) = id.strip_prefix('d').and_then(|d| d.parse().ok()) {
                    self.choose_day(c.unit.start(day));
                }
                return;
            }
        }
        self.show_calendar(field, c);
    }

    fn choose_day(&mut self, day: i64) {
        let Some(Popup { kind: Kind::Calendar(c), .. }) = &self.popup else { return };
        if c.free(day) {
            let text = c.value(day);
            self.answer(&text, true);
            self.close_list();
        }
    }

    // --- Colours ---

    pub fn colors_key(&mut self, key: &Key) {
        match key {
            Key::Escape => {
                // Giving up restores the previous colour.
                if let Some(Popup { kind: Kind::Colors(c), .. }) = &mut self.popup {
                    let old = c.before.clone();
                    c.now = old.clone();
                    self.answer(&old, false);
                }
                self.close_list();
            }
            Key::Enter => self.close_list(),
            _ => {
                let mods = self.mods;
                if let Some(l) = &mut self.list
                    && l.page.key(key, mods).is_none()
                    && *key == Key::Tab
                {
                    l.page.focus_on(if mods.shift { "hex" } else { "h" });
                }
                self.colors_changed();
            }
        }
    }

    pub fn colors_click(&mut self, id: &str) {
        if let Some(c) = id.strip_prefix('w').and_then(|i| i.parse::<usize>().ok()).and_then(|i| ui::SWATCHES.get(i)) {
            self.paint_colors(hsv(parse_color(c).unwrap_or_default()));
        }
    }

    /// A slider or the hex field may have changed.
    pub fn colors_changed(&mut self) {
        let Some(l) = &self.list else { return };
        self.stale[0] = true;
        let typing = l.page.focus().is_some_and(|(n, _)| l.page.id_of(n) == Some("hex"));
        if !typing {
            let to = ["h", "s", "v"].map(|id| l.page.text_in(id).parse().unwrap_or(0.0));
            return self.paint_colors(to);
        }
        let Some(c) = parse_color(&l.page.text_in("hex")) else { return };
        if matches!(&self.popup, Some(Popup { kind: Kind::Colors(old), .. }) if old.now != hex(c)) {
            self.paint_colors(hsv(c));
        }
    }

    /// Shows the colour in the popup and on the page. The popup is not rebuilt, as someone may be dragging a slider.
    fn paint_colors(&mut self, [h, s, v]: [f32; 3]) {
        let text = hex(rgb([h, s, v]));
        let (Some(l), Some(Popup { kind: Kind::Colors(c), .. })) = (&mut self.list, &mut self.popup) else { return };
        let same = std::mem::replace(&mut c.now, text.clone()) == text;
        for (id, value) in [("h", h), ("s", s), ("v", v)] {
            if l.page.text_in(id).parse() != Ok(value) {
                l.page.set_text(id, &value.round().to_string());
            }
        }
        l.page.set_text("hex", &text);
        let ends = |a: [f32; 3], b: [f32; 3]| format!("background: linear-gradient(to right, {}, {})", hex(rgb(a)), hex(rgb(b)));
        l.page.set_attr("s", "style", &ends([h, 0.0, v], [h, 100.0, v]));
        l.page.set_attr("v", "style", &ends([h, s, 0.0], [h, s, 100.0]));
        l.page.set_attr("now", "style", &format!("background: {text}"));
        if !same {
            self.answer(&text, false);
        }
        self.stale[0] = true;
    }

    // --- Files ---

    /// Asks where downloaded files should go.
    pub fn choose_folder(&mut self) {
        self.close_list();
        let mut c = Chooser { dir: PathBuf::new(), all: vec![], shown: vec![], error: None, accept: String::new(), many: false, any: false, folder: true, picked: vec![] };
        c.enter(self.dirs.downloads.clone().unwrap_or_else(|| self.dirs.home.clone()));
        self.show_chooser(NodeId::ROOT, c, None);
        if let Some(l) = &mut self.list {
            l.page.focus_on("query");
        }
    }

    fn show_chooser(&mut self, field: NodeId, mut c: Chooser, at: Option<usize>) {
        let query = self.list.as_ref().map(|l| l.page.text_in("query")).unwrap_or_default();
        c.filter(&query);
        let path = c.dir.to_string_lossy().into_owned();
        let sizes: Vec<String> = c.shown.iter().map(|e| e.map(|i| &c.all[i]).filter(|e| !e.dir).and_then(|e| Some(ui::size(std::fs::metadata(&e.path).ok()?.len()))).unwrap_or_default()).collect();
        let rows: Vec<Row> = c
            .shown
            .iter()
            .zip(&sizes)
            .enumerate()
            .map(|(i, (e, size))| {
                let entry = e.map(|e| &c.all[e]);
                let sign = match entry {
                    None => ui::UP,
                    Some(e) if e.dir => ui::FOLDER,
                    Some(e) if c.picked.contains(&e.path) => ui::CHECKED,
                    Some(_) if c.many => ui::EMPTY,
                    Some(_) => ui::PAPER,
                };
                Row { head: if i == 0 { &path } else { "" }, title: entry.map_or("Parent folder", |e| &e.name), side: size, sign, ..Row::default() }
            })
            .collect();
        let ready = format!("Choose ({})", c.picked.len());
        let mut foot = vec![];
        if c.folder {
            foot.push(("ok", "Save downloads here", ""));
        }
        if c.many {
            foot.push(("ok", &*ready, ""));
        }
        foot.push(("cancel", "Cancel", ""));
        if !c.accept.is_empty() {
            foot.push(("any", if c.any { "Matching files only" } else { "All files" }, ""));
        }
        let empty = c.error.clone().unwrap_or_else(|| "No matches.".into());
        let place = self.places().iter().position(|p| p.1 == c.dir).unwrap_or(usize::MAX);
        let names: Vec<&str> = self.places().iter().map(|p| p.0).collect();
        let html = ui::panel(&names, place, "Search or type a path", &query, &rows, &empty, &foot, None);
        let (top, size, count) = (self.top(), self.size, rows.len());
        let (w, h) = (620.0f32.min(size.0 - 24.0), (size.1 - top - 24.0).clamp(1.0, 520.0));
        self.show_field(field, Kind::Chooser(c), count, html, Rect::new(((size.0 - w) / 2.0).max(0.0), top + 12.0, w, h));
        self.point_at(at.filter(|&i| i < count));
    }

    /// Places to start looking for a file from.
    fn places(&self) -> Vec<(&'static str, PathBuf)> {
        let own = [("Home", Some(self.dirs.home.clone())), ("Downloads", self.dirs.downloads.clone())];
        own.into_iter().filter_map(|(n, p)| Some((n, p?))).collect()
    }

    /// Takes the popup's state out, to show it again.
    fn take_chooser(&mut self) -> Option<(NodeId, Chooser, Option<usize>)> {
        match self.popup.take() {
            Some(Popup { field, kind: Kind::Chooser(c), at, .. }) => Some((field, c, at)),
            other => {
                self.popup = other;
                None
            }
        }
    }

    pub fn refresh_chooser(&mut self) {
        if let Some((field, c, at)) = self.take_chooser() {
            self.show_chooser(field, c, at);
        }
    }

    fn enter_dir(&mut self, dir: PathBuf) {
        let Some((field, mut c, _)) = self.take_chooser() else { return };
        c.enter(dir);
        // A new folder starts with an empty search.
        self.list = None;
        self.show_chooser(field, c, None);
        if let Some(l) = &mut self.list {
            l.page.focus_on("query");
        }
    }

    pub fn choose_file(&mut self, i: usize) {
        let Some(Popup { kind: Kind::Chooser(c), .. }) = &mut self.popup else { return };
        let Some(&entry) = c.shown.get(i) else { return };
        let Some(e) = entry.map(|e| &c.all[e]) else {
            let up = c.dir.parent().map(Path::to_owned);
            return up.into_iter().for_each(|d| self.enter_dir(d));
        };
        let (path, dir) = (e.path.clone(), e.dir);
        if dir {
            return self.enter_dir(path);
        }
        if !c.many {
            return self.attach(vec![path]);
        }
        match c.picked.iter().position(|p| *p == path) {
            Some(i) => drop(c.picked.remove(i)),
            None => c.picked.push(path),
        }
        self.refresh_chooser();
    }

    /// Enter in the search field: goes to the typed path or confirms the chosen files.
    pub fn chooser_enter(&mut self) -> bool {
        let Some(Popup { kind: Kind::Chooser(c), at, .. }) = &self.popup else { return false };
        let query = self.list.as_ref().map(|l| l.page.text_in("query")).unwrap_or_default();
        let query = query.trim();
        if is_path(query) {
            let path = query.strip_prefix('~').map_or_else(|| PathBuf::from(query), |rest| self.dirs.home.join(rest.trim_start_matches('/')));
            if path.is_dir() {
                self.enter_dir(path);
            } else if let Some(dir) = path.parent().filter(|_| path.is_file()) {
                // The file is only pointed at. Otherwise a page could open this popup under someone's hands
                // and have them type a path without knowing it, as it once worked in other browsers.
                self.enter_dir(dir.to_owned());
                self.point_at_file(&path);
            } else {
                self.say("No such file".into());
            }
            return true;
        }
        let ready = !c.picked.is_empty() && (at.is_none() || self.mods.ctrl);
        if ready {
            self.chooser_click("ok");
        }
        ready
    }

    /// Searches for the file by name and points at it.
    fn point_at_file(&mut self, path: &Path) {
        let Some((name, l)) = path.file_name().zip(self.list.as_mut()) else { return };
        l.page.paste(&rf_engine::Load::plain(&name.to_string_lossy()));
        self.refresh_chooser();
        let Some(Popup { kind: Kind::Chooser(c), .. }) = &self.popup else { return };
        let at = c.shown.iter().position(|e| e.is_some_and(|e| c.all[e].path == path));
        self.point_at(at);
    }

    pub fn chooser_click(&mut self, id: &str) {
        if let Some((_, dir)) = id.strip_prefix('s').and_then(|i| i.parse::<usize>().ok()).and_then(|i| self.places().into_iter().nth(i)) {
            return self.enter_dir(dir);
        }
        let Some(Popup { kind: Kind::Chooser(c), .. }) = &mut self.popup else { return };
        match id {
            "ok" if !c.picked.is_empty() => {
                let all = std::mem::take(&mut c.picked);
                self.attach(all);
            }
            "ok" if c.folder => {
                let s = Settings { downloads: Some(std::mem::take(&mut c.dir)), ..self.settings.clone() };
                self.set(s);
                self.toggle_settings();
            }
            "cancel" if c.folder => self.toggle_settings(),
            "cancel" => self.close_list(),
            "any" => {
                c.any = !c.any;
                self.refresh_chooser();
            }
            _ => {}
        }
    }

    fn attach(&mut self, paths: Vec<PathBuf>) {
        if let Some(dir) = paths.first().and_then(|p| p.parent()) {
            self.files_from = dir.to_owned();
        }
        self.for_field(|p, n| p.attach(n, &paths));
        self.close_list();
    }

    // --- Shared ---

    /// Gives the field its value, as long as the page that asked is still here.
    pub fn answer(&mut self, text: &str, done: bool) {
        self.for_field(|p, n| p.answer(n, text, done));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        for (unit, text) in [(Unit::Day, "2024-02-29"), (Unit::Month, "2025-12"), (Unit::Week, "2026-W53"), (Unit::Week, "2025-W01"), (Unit::Week, "2020-W53")] {
            assert_eq!(unit.write(unit.parse(text).unwrap()), text);
        }
        for (unit, text) in [(Unit::Day, "2023-02-29"), (Unit::Day, "2024-13-01"), (Unit::Month, "2024"), (Unit::Week, "2024-W54"), (Unit::Day, ""), (Unit::Day, "24-1-1"), (Unit::Day, "2024-01-żó")] {
            assert_eq!(unit.parse(text), None, "{text}");
        }
        let day = |s| Unit::Day.parse(s).unwrap();
        assert_eq!(months(day("2024-01-31"), 1), day("2024-02-29"));
        assert_eq!(months(day("2024-01-15"), -1), day("2023-12-15"));
        let c = Calendar::new("datetime-local", "2024-05-06T07:08", "2024-05-02", "");
        assert_eq!((c.value(day("2024-05-07")), c.free(day("2024-05-01"))), ("2024-05-07T07:08".into(), false));
    }

    #[test]
    fn colours() {
        for c in ["#000000", "#ffffff", "#1f7a4d", "#ff0000", "#0000ff", "#c0ffee", "#808080"] {
            assert_eq!(hex(rgb(hsv(parse_color(c).unwrap()))), c);
        }
        assert_eq!(parse_color("fa0"), Some([255, 170, 0]));
        assert_eq!((parse_color("#12"), parse_color("żółty"), parse_color("+12345")), (None, None, None));
    }
}
