//! User data on disk: cookies, browsing history and bookmarks.
//!
//! Every file is a list of lines with tab-separated fields. Several windows share the same files, so each one applies
//! only its own changes, under a common lock. A background thread does the writing.

use crate::{settings::Settings, system};
use rf_net::{Changes, Client, Url, date, record};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// How long to wait after the first change, so that several are saved at once.
const DELAY: Duration = Duration::from_secs(5);
/// How many pages the history remembers. Older ones are dropped.
const MOST: usize = 10_000;
/// How many of them may be of one server, so that a page that keeps changing its address doesn't push out all the others.
const OF_ONE: usize = MOST / 4;

const COOKIES: &str = "cookies";
/// Exists only when the reader wants the tabs from the last time.
const SESSION: &str = "cookies-session";
const HISTORY: &str = "history";
const MARKS: &str = "bookmarks";
const SETTINGS: &str = "settings";
const TABS: &str = "tabs";
/// The folder with what sites keep themselves, a file for each.
const SITES: &str = "sites";
const TABLES: &str = "tables";

/// A page from the history, or a bookmark.
#[derive(Clone, PartialEq, Debug)]
pub struct Site {
    pub url: String,
    pub title: String,
    /// When it was last opened, or when the bookmark was made, in seconds.
    pub time: u64,
    /// Number of visits.
    pub count: u32,
}

impl Site {
    fn line(&self) -> String {
        record::line(&[&self.url, &self.title, &self.time.to_string(), &self.count.to_string()]) + "\n"
    }

    fn from_line(line: &str) -> Option<Site> {
        let [url, title, time, count] = <[String; 4]>::try_from(record::fields(line)).ok()?;
        Some(Site { url, title, time: time.parse().ok()?, count: count.parse().ok()? }).filter(|s| !s.url.is_empty())
    }
}

/// An open tab, as it comes back at the next start.
#[derive(Clone, PartialEq, Debug)]
pub struct Open {
    pub title: String,
    /// Whether this is the one on the screen.
    pub front: bool,
    /// Addresses the tab went through with their places on the page, and which one is open.
    pub history: Vec<(String, f32)>,
    pub at: usize,
}

impl Open {
    fn line(&self) -> String {
        let mut all = vec![self.title.clone(), if self.front { "1" } else { "0" }.into(), self.at.to_string()];
        all.extend(self.history.iter().flat_map(|(url, scroll)| [url.clone(), format!("{scroll:.0}")]));
        record::line(&all.iter().map(String::as_str).collect::<Vec<_>>()) + "\n"
    }

    fn from_line(line: &str) -> Option<Open> {
        let all = record::fields(line);
        // An older version kept only the open address: its fields were address, title, place and front.
        if let [url, title, scroll, front] = &all[..] {
            return Some(Open { title: title.clone(), front: front == "1", history: vec![(url.clone(), scroll.parse().ok()?)], at: 0 });
        }
        let [title, front, at, history @ ..] = &all[..] else { return None };
        let history = history.chunks_exact(2).map(|e| Some((e[0].clone(), e[1].parse().ok()?))).collect::<Option<Vec<_>>>()?;
        Some(Open { title: title.clone(), front: front == "1", at: at.parse().ok().filter(|&at| at < history.len())?, history })
    }
}

/// Merges entries with the same address, given oldest first. The result is newest first.
fn merged(all: Vec<Site>) -> Vec<Site> {
    let (mut list, mut at): (Vec<Site>, HashMap<String, usize>) = Default::default();
    for s in all.into_iter().rev() {
        match at.get(&s.url) {
            Some(&i) => {
                let old = &mut list[i];
                old.count = old.count.saturating_add(s.count);
                old.time = old.time.max(s.time);
                if old.title.is_empty() {
                    old.title = s.title;
                }
            }
            None => {
                at.insert(s.url.clone(), list.len());
                list.push(s);
            }
        }
    }
    list.sort_by_key(|s| std::cmp::Reverse(s.time));
    list
}

/// The newest pages that the history keeps, from a list that begins with them.
fn kept(mut list: Vec<Site>) -> Vec<Site> {
    let mut hosts: HashMap<String, usize> = HashMap::new();
    if list.len() > OF_ONE {
        list.retain(|s| {
            let n = hosts.entry(Url::parse(&s.url).map(|u| u.host).unwrap_or_default()).or_default();
            *n += 1;
            *n <= OF_ONE
        });
    }
    list.truncate(MOST);
    list
}

fn read(path: &Path) -> io::Result<String> {
    match std::fs::read(path) {
        Ok(b) => Ok(String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        // A file that cannot be read must not be replaced with an empty one.
        Err(e) => Err(e),
    }
}

/// Replaces a file. An interruption at any moment leaves either the old or the new content, whole.
fn update(path: &Path, f: impl FnOnce(&str) -> String) -> io::Result<()> {
    let old = read(path)?;
    let new = f(&old);
    let temp = path.with_extension("new");
    if new == old {
        // An interrupted save may have left data here that the user has deleted since.
        let _ = std::fs::remove_file(&temp);
        return Ok(());
    }
    let mut file = system::private_file().write(true).truncate(true).open(&temp)?;
    file.write_all(new.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&temp, path)
}

/// Removes a file, and what an interrupted save may have left of it.
fn remove(path: &Path) -> io::Result<()> {
    for p in [path, &path.with_extension("new")] {
        std::fs::remove_file(p).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })?;
    }
    Ok(())
}

/// Changes waiting to be saved.
#[derive(Default)]
struct Todo {
    cookies: Option<Changes>,
    /// Addresses removed from the history. They are dropped before new visits are appended.
    gone: Vec<String>,
    wiped: bool,
    /// The history has grown and has to be rebuilt.
    compact: bool,
    visits: Vec<Site>,
    /// An address and its bookmark; `None` removes it.
    marks: Vec<(String, Option<Site>)>,
    /// The whole new content of a file.
    settings: Option<String>,
    tabs: Option<String>,
    /// All data of sites goes away before the changes below are written.
    emptied: bool,
    /// Bytes to append to files of sites.
    sites: Vec<(PathBuf, Vec<u8>)>,
    /// What the engine learned about scripts goes away before the new things below are written.
    unlearned: bool,
    tables: Vec<Tables>,
}

/// A file and what to put in it: hashes of scripts and what the engine learned about them.
type Tables = (PathBuf, Vec<([u8; 32], Vec<u8>)>);

impl Todo {
    fn is_empty(&self) -> bool {
        self.cookies.is_none() && self.gone.is_empty() && !self.wiped && !self.compact && self.visits.is_empty() && self.marks.is_empty() && self.settings.is_none() && self.tabs.is_none() && !self.emptied && self.sites.is_empty() && !self.unlearned && self.tables.is_empty()
    }

    fn forget(&mut self, url: &str) {
        self.visits.retain(|v| v.url != url);
        self.gone.push(url.to_owned());
    }

    fn wipe(&mut self) {
        (self.wiped, self.compact) = (true, false);
        self.visits.clear();
        self.gone.clear();
        self.unlearn();
    }

    /// Hashes of scripts tell which sites were open, so they go with the history and with the data of sites.
    fn unlearn(&mut self) {
        self.unlearned = true;
        self.tables.clear();
    }

    fn empty_sites(&mut self) {
        self.emptied = true;
        self.sites.clear();
        self.unlearn();
    }

    /// Adds changes made after these.
    fn join(&mut self, later: Todo) {
        if later.emptied {
            self.empty_sites();
        }
        self.sites.extend(later.sites);
        if later.wiped {
            self.wipe();
        }
        self.tables.extend(later.tables);
        later.gone.iter().for_each(|u| self.forget(u));
        self.compact |= later.compact;
        self.visits.extend(later.visits);
        self.marks.extend(later.marks);
        self.settings = later.settings.or(self.settings.take());
        self.tabs = later.tabs.or(self.tabs.take());
        match (&mut self.cookies, later.cookies) {
            (Some(a), Some(b)) => a.join(b),
            (a, b) => *a = a.take().or(b),
        }
    }

    fn write(&self, dir: &Path) -> io::Result<()> {
        system::private_dir(dir)?;
        let lock = system::private_file().write(true).truncate(false).open(dir.join("lock"))?;
        // Some network drives have no locks. Saving is still safe then, two windows may only overtake each other.
        let _ = lock.lock();
        if let Some(c) = &self.cookies {
            update(&dir.join(COOKIES), |old| c.apply(old, false))?;
        }
        let history = dir.join(HISTORY);
        if self.wiped {
            update(&history, |_| String::new())?;
        } else if self.compact || !self.gone.is_empty() {
            update(&history, |old| {
                let all = merged(old.lines().filter_map(Site::from_line).filter(|s| !self.gone.contains(&s.url)).collect());
                kept(all).iter().rev().map(Site::line).collect()
            })?;
        }
        if !self.visits.is_empty() {
            // Appending a line costs the same however long the history is. Reading skips a truncated line.
            let mut f = system::private_file().append(true).open(&history)?;
            let text: String = self.visits.iter().map(Site::line).collect();
            f.write_all(format!("{}{text}", if ends_whole(&history) { "" } else { "\n" }).as_bytes())?;
        }
        for (name, text) in [(SETTINGS, &self.settings), (TABS, &self.tabs)] {
            if let Some(t) = text {
                update(&dir.join(name), |_| t.clone())?;
            }
        }
        // The setting on the disk decides, as another window may have changed it.
        if (self.settings.is_some() || self.cookies.is_some()) && !Settings::read(&read(&dir.join(SETTINGS))?).restore {
            remove(&dir.join(SESSION))?;
        } else if let Some(c) = &self.cookies {
            update(&dir.join(SESSION), |old| c.apply(old, true))?;
        }
        let sites = dir.join(SITES);
        let tables = dir.join(TABLES);
        for (dir, gone) in [(&sites, self.emptied), (&tables, self.unlearned)] {
            if gone && let Err(e) = std::fs::remove_dir_all(dir)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
        }
        if !self.sites.is_empty() {
            system::private_dir(&sites)?;
        }
        for (name, more) in &self.sites {
            rf_engine::write_site(&sites.join(name), more, |p| system::private_file().write(true).truncate(true).open(p))?;
        }
        if !self.tables.is_empty() {
            system::private_dir(&tables)?;
        }
        for (path, new) in &self.tables {
            // Without them the next visit is only slower, so they never stop the rest from being saved.
            _ = rf_engine::write_tables(path, new, |p| system::private_file().write(true).truncate(true).open(p));
        }
        if !self.marks.is_empty() {
            update(&dir.join(MARKS), |old| {
                let mut all: Vec<Site> = old.lines().filter_map(Site::from_line).collect();
                change(&mut all, &self.marks);
                all.iter().map(Site::line).collect()
            })?;
        }
        Ok(())
    }
}

/// Whether the last line of the file is complete.
fn ends_whole(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let mut last = [b'\n'];
    if let Ok(mut f) = File::open(path)
        && f.seek(SeekFrom::End(-1)).is_ok()
    {
        let _ = f.read(&mut last);
    }
    last == *b"\n"
}

fn change(all: &mut Vec<Site>, by: &[(String, Option<Site>)]) {
    for (url, mark) in by {
        all.retain(|s| s.url != *url);
        all.extend(mark.clone());
    }
}

#[derive(Default)]
pub struct Store {
    /// Without a directory everything lasts only until the program exits.
    dir: Option<PathBuf>,
    todo: Arc<Mutex<Todo>>,
    /// When to save the waiting changes.
    due: Option<Instant>,
    worker: Option<JoinHandle<()>>,
    /// Bookmarks, oldest first, from the first time they are asked for.
    marks: Option<Vec<Site>>,
    /// The history, only while someone types in the address bar or browses it.
    past: Option<Vec<Site>>,
    /// The lock that makes the open tabs this window's to remember.
    own: Option<File>,
}

impl Store {
    pub fn new(dir: Option<PathBuf>, client: &Client) -> Store {
        if let Some(d) = &dir {
            client.keep_cookies([d.join(COOKIES), d.join(SESSION)]);
            rf_engine::keep_sites(d.join(SITES));
            rf_engine::keep_tables(d.join(TABLES));
        }
        Store { dir, ..Store::default() }
    }

    fn change(&mut self, f: impl FnOnce(&mut Todo)) {
        f(&mut self.todo.lock().unwrap());
        self.due.get_or_insert_with(|| Instant::now() + DELAY);
    }

    fn sites(&self, name: &str) -> Vec<Site> {
        let text = self.dir.as_ref().and_then(|d| read(&d.join(name)).ok()).unwrap_or_default();
        text.lines().filter_map(Site::from_line).collect()
    }

    // --- History ---

    pub fn visit(&mut self, url: &Url, title: &str) {
        self.add(url, title, 1);
    }

    /// The page set its title only after loading.
    pub fn titled(&mut self, url: &Url, title: &str) {
        self.add(url, title, 0);
    }

    fn add(&mut self, url: &Url, title: &str, count: u32) {
        // The rest is content typed into the address, or the browser's own pages.
        if !(url.is_http() || url.scheme == "file") {
            return;
        }
        let url = url.to_string();
        self.past = None;
        self.change(|t| match t.visits.iter_mut().rfind(|v| v.url == url && count == 0) {
            Some(v) => v.title = title.to_owned(),
            None => t.visits.push(Site { url, title: title.to_owned(), time: date::now(), count }),
        });
        if self.dir.is_none() {
            // Without a disk the list must not grow forever.
            let mut t = self.todo.lock().unwrap();
            let over = t.visits.len().saturating_sub(MOST);
            t.visits.drain(..over);
        }
    }

    /// Pages, most recently visited first.
    pub fn past(&mut self) -> &[Site] {
        if self.past.is_none() {
            // A running save may have taken the changes without having written them yet.
            self.join_worker();
            let mut all = self.sites(HISTORY);
            let lines = all.len();
            let todo = self.todo.clone();
            let t = todo.lock().unwrap();
            all.retain(|s| !t.wiped && !t.gone.contains(&s.url));
            all.extend(t.visits.iter().cloned());
            drop(t);
            let list = merged(all);
            if self.dir.is_some() && (list.len() > MOST + MOST / 10 || lines > 2 * list.len() + MOST / 2) {
                self.change(|t| t.compact = true);
            }
            self.past = Some(kept(list));
        }
        self.past.as_deref().unwrap_or_default()
    }

    /// Frees the history from memory.
    pub fn rest(&mut self) {
        self.past = None;
    }

    pub fn forget(&mut self, url: &str) {
        self.past.iter_mut().for_each(|p| p.retain(|s| s.url != url));
        self.change(|t| t.forget(url));
        self.save_now();
    }

    pub fn wipe_history(&mut self) {
        self.past = None;
        // Tables that pages have left but nobody has taken yet would be written after the deletion.
        drop(rf_engine::table_changes());
        self.change(Todo::wipe);
        self.save_now();
    }

    /// Suggestions for the text typed in the address bar.
    pub fn hints(&mut self, text: &str) -> Vec<Hint> {
        self.past();
        self.marks();
        hints(text, self.marks.as_deref().unwrap_or_default(), self.past.as_deref().unwrap_or_default(), date::now())
    }

    /// The site that starts with the typed text and is visited most: its address and the letters that are missing.
    pub fn complete(&mut self, typed: &str) -> Option<(Url, String)> {
        self.past();
        self.marks();
        complete(typed, self.past.iter().chain(&self.marks).flatten(), date::now())
    }

    // --- Bookmarks ---

    pub fn marks(&mut self) -> &[Site] {
        if self.marks.is_none() {
            self.marks = Some(self.sites(MARKS));
        }
        self.marks.as_deref().unwrap_or_default()
    }

    /// Reads the bookmarks again, as another window may have changed them.
    pub fn refresh_marks(&mut self) {
        if self.dir.is_some() {
            self.join_worker();
            let mut all = self.sites(MARKS);
            change(&mut all, &self.todo.lock().unwrap().marks);
            self.marks = Some(all);
        }
    }

    /// The same without reading the disk, once the bar has asked.
    pub fn starred(&self, url: &str) -> bool {
        self.marks.iter().flatten().any(|m| m.url == url)
    }

    pub fn marked(&mut self, url: &str) -> bool {
        self.marks().iter().any(|m| m.url == url)
    }

    /// Adds or removes a bookmark.
    pub fn mark(&mut self, url: &str, title: Option<&str>) {
        let new = title.map(|t| Site { url: url.to_owned(), title: t.to_owned(), time: date::now(), count: 0 });
        self.marks();
        let one = (url.to_owned(), new);
        self.marks.iter_mut().for_each(|m| change(m, std::slice::from_ref(&one)));
        self.change(|t| t.marks.push(one));
        self.save_now();
    }

    // --- Settings and tabs ---

    /// The newest content of a small file, saved or still waiting to be.
    fn text(&mut self, name: &str, waiting: impl Fn(&Todo) -> Option<String>) -> String {
        self.join_worker();
        let waiting = waiting(&self.todo.lock().unwrap());
        waiting.or_else(|| read(&self.dir.as_ref()?.join(name)).ok()).unwrap_or_default()
    }

    pub fn settings(&mut self) -> Settings {
        Settings::read(&self.text(SETTINGS, |t| t.settings.clone()))
    }

    /// Forgets what an earlier run has kept of its session.
    pub fn drop_session(&self) {
        if let Some(Err(e)) = self.dir.as_ref().map(|d| remove(&d.join(SESSION))) {
            eprintln!("could not delete the cookies of the last session: {e}");
        }
    }

    pub fn set(&mut self, s: &Settings) {
        self.change(|t| t.settings = Some(s.lines()));
        self.save_now();
    }

    /// Whether the open tabs are this window's to remember. The first window that asks has them until it closes.
    pub fn claim_tabs(&mut self) -> bool {
        if self.own.is_none() {
            let file = self.dir.as_ref().and_then(|d| {
                // The very first change of a setting comes before the folder exists.
                system::private_dir(d).ok()?;
                system::private_file().write(true).truncate(false).open(d.join("window")).ok()
            });
            self.own = file.filter(|f| f.try_lock().is_ok());
        }
        self.own.is_some()
    }

    /// Tabs from the last time.
    pub fn tabs(&mut self) -> Vec<Open> {
        self.text(TABS, |t| t.tabs.clone()).lines().filter_map(Open::from_line).collect()
    }

    /// Remembers the open tabs, or with none of them forgets the old ones.
    pub fn keep_tabs(&mut self, tabs: &[Open]) {
        let text: String = tabs.iter().map(Open::line).collect();
        self.change(|t| t.tabs = Some(text));
    }

    /// Deletes everything that sites have kept, also in open pages.
    pub fn empty_sites(&mut self) {
        rf_engine::forget_sites();
        drop(rf_engine::table_changes());
        self.change(Todo::empty_sites);
        self.save_now();
    }

    // --- Saving ---

    /// The user's own decisions do not wait: a deleted page must not come back after a crash.
    pub fn save_now(&mut self) {
        self.due = Some(Instant::now());
    }

    pub fn wake_at(&self) -> Option<Instant> {
        self.due.filter(|_| self.dir.is_some())
    }

    /// Saves in the background whatever has waited long enough.
    pub fn tick(&mut self, now: Instant, client: &Client) {
        let Some(dir) = self.dir.clone() else { return };
        if self.due.is_none() && (client.cookies_changed() || rf_engine::sites_changed() || rf_engine::tables_changed()) {
            self.due = Some(now + DELAY);
        }
        if self.due.is_none_or(|d| d > now) || self.worker.as_ref().is_some_and(|w| !w.is_finished()) {
            return;
        }
        self.due = None;
        self.gather(client);
        let todo = self.todo.clone();
        self.worker = std::thread::Builder::new().name("save".into()).spawn(move || save(&todo, &dir)).ok();
    }

    fn gather(&self, client: &Client) {
        let cookies = client.cookie_changes();
        self.todo.lock().unwrap().join(Todo { cookies, sites: rf_engine::site_changes(), tables: rf_engine::table_changes(), ..Todo::default() });
    }

    fn join_worker(&mut self) {
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }

    /// Saves everything at once, for example before the program exits.
    pub fn finish(&mut self, client: &Client) {
        let Some(dir) = self.dir.clone() else { return };
        self.join_worker();
        self.gather(client);
        self.due = None;
        save(&self.todo, &dir);
    }
}

fn save(todo: &Mutex<Todo>, dir: &Path) {
    let mine = std::mem::take(&mut *todo.lock().unwrap());
    if mine.is_empty() {
        return;
    }
    if let Err(e) = mine.write(dir) {
        eprintln!("could not save data in {}: {e}", dir.display());
        // The changes stay and go out with the next save.
        let mut now = todo.lock().unwrap();
        let later = std::mem::replace(&mut *now, mine);
        now.join(later);
    }
}

/// A suggestion in the address bar.
#[derive(Clone, PartialEq, Debug)]
pub struct Hint {
    pub url: String,
    pub title: String,
    pub marked: bool,
    /// The tab where the page is already open.
    pub tab: Option<u64>,
}

/// The address without the parts nobody types.
pub fn short(url: &str) -> &str {
    let s = url.split_once("://").filter(|p| !p.0.contains(':')).map_or(url, |p| p.1);
    s.strip_prefix("www.").unwrap_or(s)
}

fn complete<'a>(typed: &str, sites: impl Iterator<Item = &'a Site>, now: u64) -> Option<(Url, String)> {
    let start = typed.to_lowercase();
    let start = start.strip_prefix("www.").unwrap_or(&start);
    if start.is_empty() {
        return None;
    }
    let mut all: HashMap<&str, (f32, &str)> = HashMap::new();
    for s in sites {
        let host = short(&s.url).split(['/', '?', '#']).next().unwrap_or_default();
        if host.len() > start.len() && host.starts_with(start) && s.url.starts_with("http") {
            let days = now.saturating_sub(s.time) as f32 / 86_400.0;
            let e = all.entry(host).or_insert((0.0, &s.url));
            e.0 += (1.0 + s.count as f32) / (1.0 + days / 14.0);
        }
    }
    let (host, (_, url)) = all.into_iter().max_by(|a, b| a.1.0.total_cmp(&b.1.0).then_with(|| b.0.cmp(a.0)))?;
    let front = Url::parse(&url[..url.find(host)? + host.len()])?;
    Some((front, host[start.len()..].to_owned()))
}

/// The address as it is shown: a front page is only the name of its site.
pub fn shown(url: &str) -> &str {
    let s = short(url);
    s.strip_suffix('/').filter(|host| !host.contains('/')).unwrap_or(s)
}

/// Pages matching the typed text, best first.
fn hints(text: &str, marks: &[Site], past: &[Site], now: u64) -> Vec<Hint> {
    let typed = text.trim().to_lowercase();
    let whole = short(&typed);
    let words: Vec<&str> = typed.split_whitespace().map(short).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return vec![];
    }
    let starts = |text: &str, w: &str| text.match_indices(w).any(|(i, _)| !text[..i].chars().next_back().is_some_and(char::is_alphanumeric));
    let score = |s: &Site| -> Option<f32> {
        let (url, title) = (short(&s.url).to_lowercase(), s.title.to_lowercase());
        // What stands after the question mark of a page without a title is mostly the machinery of a redirect.
        let url = if title.is_empty() { url.split('?').next().unwrap_or_default().to_owned() } else { url };
        let host = url.split('/').next().unwrap_or_default();
        let mut fit = if url.starts_with(whole) { 8.0 } else { 0.0 };
        for w in &words {
            fit += match () {
                _ if starts(host, w) => 4.0,
                _ if starts(&title, w) => 3.0,
                _ if starts(&url, w) => 2.0,
                _ if url.contains(w) || title.contains(w) => 1.0,
                _ => return None,
            };
        }
        // A server's front page is usually better than a random page below it.
        fit += if url.trim_end_matches('/') == host { 1.0 } else { 0.0 };
        let days = now.saturating_sub(s.time) as f32 / 86_400.0;
        Some(fit * (1.0 + (1.0 + s.count as f32).ln()) * (0.4 + 1.0 / (1.0 + days / 14.0)))
    };
    let mut best: HashMap<&str, (f32, &Site, bool)> = HashMap::new();
    for (list, marked) in [(past, false), (marks, true)] {
        for s in list {
            if let Some(v) = score(s) {
                let e = best.entry(&s.url).or_insert((0.0, s, false));
                e.0 += if marked { v * 1.5 } else { v };
                e.2 |= marked;
            }
        }
    }
    let mut list: Vec<_> = best.into_values().collect();
    list.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.url.cmp(&b.1.url)));
    list.into_iter().take(7).map(|(_, s, marked)| Hint { url: s.url.clone(), title: s.title.clone(), marked, tab: None }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rustafari-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn at(url: &str) -> Url {
        Url::parse(url).unwrap()
    }

    fn urls(list: &[Site]) -> Vec<&str> {
        list.iter().map(|s| &*s.url).collect()
    }

    #[test]
    fn two_windows_share_a_file() {
        let (d, client) = (dir("okna"), Client::default());
        let mut a = Store::new(Some(d.clone()), &client);
        let mut b = Store::new(Some(d.clone()), &client);
        a.visit(&at("https://a.pl/"), "");
        a.titled(&at("https://a.pl/"), "A\ta\nż");
        b.visit(&at("https://b.pl/"), "B");
        b.mark("https://b.pl/", Some("B"));
        a.mark("https://a.pl/", Some("A"));
        a.finish(&client);
        b.finish(&client);
        a.visit(&at("https://a.pl/"), "");
        assert_eq!(a.past().len(), 2);
        let first = a.past().iter().find(|s| s.url == "https://a.pl/").unwrap();
        assert_eq!((first.count, &*first.title), (2, "A\ta\nż"));
        a.refresh_marks();
        assert_eq!(urls(a.marks()), ["https://a.pl/", "https://b.pl/"]);
        a.forget("https://b.pl/");
        a.mark("https://a.pl/", None);
        a.finish(&client);
        let mut c = Store::new(Some(d.clone()), &client);
        assert_eq!(urls(c.past()), ["https://a.pl/"]);
        assert_eq!(urls(c.marks()), ["https://b.pl/"]);
        // A truncated line does not break the ones after it.
        std::fs::write(d.join(HISTORY), "https://a.pl/\tA\t1\t1\nhttps://uc").unwrap();
        c.visit(&at("https://c.pl/"), "C");
        c.finish(&client);
        c.rest();
        assert_eq!(urls(c.past()), ["https://c.pl/", "https://a.pl/"]);
        c.wipe_history();
        c.visit(&at("https://d.pl/"), "D");
        c.finish(&client);
        c.rest();
        assert_eq!(urls(c.past()), ["https://d.pl/"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&d), 0o700);
            for f in std::fs::read_dir(&d).unwrap().flatten() {
                assert_eq!(mode(&f.path()), 0o600, "{:?}", f.path());
            }
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn failed_save_keeps_changes() {
        let (d, client) = (dir("blad"), Client::default());
        std::fs::create_dir_all(d.join(HISTORY)).unwrap();
        let mut s = Store::new(Some(d.clone()), &client);
        s.visit(&at("https://a.pl/"), "A");
        s.finish(&client);
        std::fs::remove_dir(d.join(HISTORY)).unwrap();
        s.visit(&at("https://b.pl/"), "B");
        s.finish(&client);
        assert_eq!(std::fs::read_to_string(d.join(HISTORY)).unwrap().lines().count(), 2);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// What the engine learned about scripts goes with the history and with the data of sites, also when it hasn't been
    /// written yet. What comes later stays.
    #[test]
    fn deleting_takes_tables_too() {
        let (d, client) = (dir("tables"), Client::default());
        let file = |name: &str| d.join(TABLES).join(name);
        let learn = |s: &mut Store, name: &str| s.change(|t| t.tables.push((file(name), vec![([1; 32], vec![1])])));
        let mut s = Store::new(Some(d.clone()), &client);
        for delete in [Store::wipe_history, Store::empty_sites] {
            learn(&mut s, "written");
            s.finish(&client);
            assert!(file("written").exists());
            learn(&mut s, "waiting");
            delete(&mut s);
            learn(&mut s, "later");
            s.finish(&client);
            assert_eq!([file("written").exists(), file("waiting").exists(), file("later").exists()], [false, false, true]);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn large_history() {
        let (d, client) = (dir("duza"), Client::default());
        std::fs::create_dir_all(&d).unwrap();
        let line = |i: usize| Site { url: format!("https://serwer{}.pl/strona/{i}", i % 500), title: format!("Tytuł strony numer {i}"), time: 1_000_000 + i as u64, count: 1 }.line();
        std::fs::write(d.join(HISTORY), (0..12_000).map(line).collect::<String>()).unwrap();
        let mut s = Store::new(Some(d.clone()), &client);
        assert_eq!((s.past().len(), &*s.past()[0].url), (MOST, "https://serwer499.pl/strona/11999"));
        s.finish(&client);
        assert_eq!(read(&d.join(HISTORY)).unwrap().lines().count(), MOST);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn one_server_does_not_fill_the_history() {
        let (d, client) = (dir("flood"), Client::default());
        let mut s = Store::new(Some(d.clone()), &client);
        s.visit(&at("https://a.example/"), "A");
        (0..MOST + 5).for_each(|i| s.visit(&at(&format!("https://b.example/{i}")), "B"));
        s.finish(&client);
        assert_eq!((s.past().len(), s.past().iter().any(|s| s.url == "https://a.example/")), (OF_ONE + 1, true));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn suggestions() {
        let now = 1_000_000_000;
        let site = |url: &str, title: &str, days: u64, count: u32| Site { url: url.into(), title: title.into(), time: now - days * 86_400, count };
        let past = [
            site("https://www.wiki.pl/", "Wiki", 1, 3),
            site("https://www.wiki.pl/Rust", "Rust, język", 0, 1),
            site("https://rust-lang.org/", "Rust Programming Language", 40, 9),
            site("https://inne.pl/artykul?o=crust", "O chlebie", 0, 1),
        ];
        let marks = [site("https://doc.rust-lang.org/std/", "std", 400, 0)];
        let find = |t: &str| hints(t, &marks, &past, now).into_iter().map(|h| h.url).collect::<Vec<_>>();
        assert_eq!(find("wi")[0], "https://www.wiki.pl/");
        assert_eq!(find("https://www.wiki.pl/r"), ["https://www.wiki.pl/Rust"]);
        assert_eq!(find("rust").len(), 4);
        assert_eq!(find("rust")[0], "https://rust-lang.org/");
        assert_eq!(find("rust").last().unwrap(), "https://inne.pl/artykul?o=crust", "the middle of a word is the weakest");
        assert_eq!(find("język wiki"), ["https://www.wiki.pl/Rust"]);
        assert!(find("nic takiego").is_empty() && find("  ").is_empty());
        assert!(hints("std", &marks, &past, now)[0].marked);
        let whole = |t: &str| complete(t, past.iter().chain(&marks), now).map(|(url, rest)| (url.to_string(), rest));
        assert_eq!(whole("wi"), Some(("https://www.wiki.pl/".into(), "ki.pl".into())));
        assert_eq!(whole("www.WIK"), Some(("https://www.wiki.pl/".into(), "i.pl".into())));
        assert_eq!((whole(""), whole("wiki.pl"), whole("lang")), (None, None, None));
    }
}
