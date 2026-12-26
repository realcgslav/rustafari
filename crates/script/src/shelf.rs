//! What sites keep between visits: `localStorage`, `sessionStorage` and the records of `IndexedDB`.
//!
//! A shelf is an ordered map in memory, read from its file when a page first asks for it. The file is a log: a change
//! costs only its own bytes, however much the site keeps. Whoever owns the disk takes the changes from [`changes`]
//! and appends them, so that scripts never wait for it. Without a folder everything lasts until the program exits.

use crate::{
    locks::Table,
    messages::{Channel, lock},
    windows::Window,
    worker::Meeting,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    ops::Bound,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

type Map = BTreeMap<Vec<u8>, Vec<u8>>;

#[derive(Default)]
pub(crate) struct Shelf {
    map: Map,
    /// Bytes of all keys and values.
    used: usize,
    /// Changes not taken yet. `None` when there is nowhere to write them.
    log: Option<Vec<u8>>,
}

pub(crate) type Place = Arc<Mutex<Shelf>>;

/// The shelves of all sites. Workers use those of the pages that started them.
#[derive(Default)]
pub(crate) struct Shelves {
    /// By the name of the place and the tab. What outlives a tab has the tab 0.
    places: Mutex<HashMap<(String, u64), Place>>,
    /// Locks of the sites that have used any.
    locks: Mutex<HashMap<String, Arc<Table>>>,
    dir: Mutex<Option<PathBuf>>,
    /// What the engine learned about scripts.
    pub tables: crate::tables::Waiting,
    /// Tabs that scripts may reach, by their numbers.
    pub windows: Mutex<HashMap<u64, Window>>,
    /// Open objects `BroadcastChannel` of all tabs and workers.
    pub channels: Mutex<Vec<Channel>>,
    /// Shared workers by their site, address and name.
    pub workers: Mutex<HashMap<(String, String, String), Meeting>>,
}

thread_local! {
    static MINE: RefCell<Arc<Shelves>> = RefCell::default();
}

pub(crate) fn mine() -> Arc<Shelves> {
    MINE.with_borrow(Arc::clone)
}

/// Makes this thread use the shelves of another one.
pub(crate) fn share(all: Arc<Shelves>) {
    MINE.set(all);
}

/// The folder for the data of sites. Set before the first page.
pub fn keep_sites(dir: PathBuf) {
    *lock(&mine().dir) = Some(dir);
}

/// The name of the place of an origin. Within pages of a foreign site it has a separate one for each such site.
pub fn place_of(origin: &str, top: Option<&str>) -> String {
    origin.to_owned() + &top.map(|t| format!(" w {t}")).unwrap_or_default()
}

fn db(place: String) -> String {
    place + " db"
}

/// What empties a place when its server asks for it, on any thread. `storage` is `localStorage`, databases, and
/// `sessionStorage` of all tabs, and `cache` is what the engine learned about scripts.
pub fn site_clearer() -> impl Fn(&str, &str, Option<&str>) + Send + Sync {
    let all = mine();
    move |kind, origin, top| {
        let name = place_of(origin, top);
        if kind == "cache" {
            return all.tables.forget(&name);
        }
        // Pages may not have asked for the files yet.
        let mut gone = vec![open_in(&all, db(name.clone()), 0), open_in(&all, name.clone(), 0)];
        gone.extend(lock(&all.places).iter().filter(|(k, _)| k.0 == name && k.1 != 0).map(|(_, s)| s.clone()));
        gone.iter().for_each(|s| lock(s).empty());
    }
}

/// The shelf of a site, shared by all its pages.
pub(crate) fn open(name: String, tab: u64) -> Place {
    open_in(&mine(), name, tab)
}

fn open_in(all: &Shelves, name: String, tab: u64) -> Place {
    let mut places = lock(&all.places);
    let made = places.entry((name, tab)).or_insert_with_key(|(name, tab)| {
        let path = lock(&all.dir).as_ref().filter(|_| *tab == 0).map(|d| d.join(file(name)));
        let map = path.as_ref().and_then(|p| std::fs::read(p).ok()).map(|b| replay(&b)).unwrap_or_default();
        let used = map.iter().map(|(k, v)| k.len() + v.len()).sum();
        Arc::new(Mutex::new(Shelf { map, used, log: path.map(|_| vec![]) }))
    });
    made.clone()
}

/// The shelf with the databases of a site.
pub(crate) fn records(site: String) -> Place {
    open(db(site), 0)
}

/// The locks of a site.
pub(crate) fn locks(site: &str) -> Arc<Table> {
    lock(&mine().locks).entry(site.to_owned()).or_default().clone()
}

/// A window opened by a script begins with a copy of the session data of its opener.
pub(crate) fn copy_session(from: u64, to: u64) {
    let all = mine();
    let mut places = lock(&all.places);
    let copies: Vec<_> = places.iter().filter(|(k, _)| k.1 == from && from != 0).map(|((name, _), s)| {
        let s = lock(s);
        ((name.clone(), to), Arc::new(Mutex::new(Shelf { map: s.map.clone(), used: s.used, log: None })))
    }).collect();
    places.extend(copies);
}

/// Forgets a closed tab and its session data.
pub fn forget_tab(tab: u64) {
    lock(&mine().windows).remove(&tab);
    lock(&mine().places).retain(|k, _| k.1 != tab || tab == 0);
}

/// Empties the storage of every site, in open pages too. The files are deleted by whoever writes them.
pub fn forget_sites() {
    for s in lock(&mine().places).values() {
        let mut s = lock(s);
        let log = s.log.take().map(|_| vec![]);
        *s = Shelf { log, ..Shelf::default() };
    }
}

/// Changes since the last call: the file and what to append to it.
pub fn site_changes() -> Vec<(PathBuf, Vec<u8>)> {
    let log = |((name, _), s): (&(String, u64), &Place)| Some((PathBuf::from(file(name)), std::mem::take(lock(s).log.as_mut().filter(|l| !l.is_empty())?)));
    lock(&mine().places).iter().filter_map(log).collect()
}

/// Whether [`site_changes`] would give anything.
pub fn sites_changed() -> bool {
    lock(&mine().places).values().any(|s| lock(s).log.as_ref().is_some_and(|l| !l.is_empty()))
}

/// Appends changes to a file, and writes it anew when most of it is history.
pub fn write_site(path: &Path, more: &[u8], open: impl Fn(&Path) -> std::io::Result<std::fs::File>) -> std::io::Result<()> {
    use std::io::Write;
    let old = match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        other => other?,
    };
    let whole = whole(&old);
    let mut all = old;
    let damaged = all.len() != whole;
    all.truncate(whole);
    all.extend(more);
    let map = replay(&all);
    let live: usize = map.iter().map(|(k, v)| 8 + k.len() + v.len()).sum();
    if map.is_empty() {
        return std::fs::remove_file(path).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    }
    if !damaged && whole > 0 && all.len() <= 2 * live + (64 << 10) {
        return std::fs::OpenOptions::new().append(true).open(path)?.write_all(more);
    }
    let mut new = Vec::with_capacity(live);
    map.iter().for_each(|(k, v)| record(&mut new, k, Some(v)));
    let temp = path.with_extension("new");
    let mut f = open(&temp)?;
    f.write_all(&new)?;
    drop(f);
    std::fs::rename(&temp, path)
}

/// The length of a removed value.
const GONE: u32 = u32::MAX;

fn record(log: &mut Vec<u8>, k: &[u8], v: Option<&[u8]>) {
    log.extend((k.len() as u32).to_le_bytes());
    log.extend(v.map_or(GONE, |v| v.len() as u32).to_le_bytes());
    log.extend(k);
    log.extend(v.unwrap_or_default());
}

/// One record from the front of the log: its key, its value and the rest.
fn split(b: &[u8]) -> Option<(&[u8], Option<&[u8]>, &[u8])> {
    let (k, b) = b.split_first_chunk::<4>()?;
    let (v, b) = b.split_first_chunk::<4>()?;
    let (k, b) = b.split_at_checked(u32::from_le_bytes(*k) as usize)?;
    match u32::from_le_bytes(*v) {
        GONE => Some((k, None, b)),
        n => b.split_at_checked(n as usize).map(|(v, b)| (k, Some(v), b)),
    }
}

/// How much of the log is made of complete records. A crash may have cut the last one.
fn whole(log: &[u8]) -> usize {
    let mut rest = log;
    while let Some((_, _, b)) = split(rest) {
        rest = b;
    }
    log.len() - rest.len()
}

fn replay(mut log: &[u8]) -> Map {
    let mut map = Map::new();
    while let Some((k, v, rest)) = split(log) {
        match v {
            Some(v) => map.insert(k.to_vec(), v.to_vec()),
            None => map.remove(k),
        };
        log = rest;
    }
    map
}

/// The name of the file: the place with everything unusual written as `%XX`. Very long ones end with a hash.
fn file(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        match b {
            b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' => out.push(b as char),
            _ => out += &format!("%{b:02X}"),
        }
    }
    if out.len() > 200 {
        let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
        out.truncate(180);
        out += &format!("%{hash:016x}");
    }
    out
}

impl Shelf {
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn used(&self) -> usize {
        self.used
    }
    pub fn get(&self, k: &[u8]) -> Option<&[u8]> {
        self.map.get(k).map(Vec::as_slice)
    }
    /// Changes or removes a value and gives back the old one.
    pub fn put(&mut self, k: &[u8], v: Option<Vec<u8>>) -> Option<Vec<u8>> {
        if self.get(k) == v.as_deref() {
            return v;
        }
        if let Some(log) = &mut self.log {
            record(log, k, v.as_deref());
        }
        self.used += v.as_ref().map_or(0, |v| k.len() + v.len());
        let old = match v {
            Some(v) => self.map.insert(k.to_vec(), v),
            None => self.map.remove(k),
        };
        self.used -= old.as_ref().map_or(0, |v| k.len() + v.len());
        old
    }
    pub fn empty(&mut self) {
        let all: Vec<_> = self.map.keys().cloned().collect();
        all.iter().for_each(|k| _ = self.put(k, None));
    }
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &Vec<u8>> {
        self.map.keys()
    }
    /// Keys from `from` up to `to`, without the latter.
    pub fn range(&self, from: &[u8], to: &[u8]) -> impl DoubleEndedIterator<Item = (&Vec<u8>, &Vec<u8>)> {
        // An empty range must not begin after its end.
        self.map.range::<[u8], _>((Bound::Included(from), Bound::Excluded(to.max(from))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_finds_its_data_again() {
        let dir = std::env::temp_dir().join(format!("rf-shelf-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        keep_sites(dir.clone());
        let place = || open("https://a.pl:80 w b".into(), 0);
        let save = || site_changes().into_iter().for_each(|(p, b)| write_site(&dir.join(p), &b, |p| std::fs::File::create(p)).unwrap());
        let restart = || lock(&mine().places).clear();
        for i in 0..5000_u32 {
            lock(&place()).put(b"often", Some(i.to_string().into_bytes()));
            if i % 1000 == 0 {
                save();
            }
        }
        lock(&place()).put(b"b", Some(vec![0; 9]));
        lock(&place()).put(b"gone", Some(vec![1]));
        lock(&place()).put(b"gone", None);
        assert!(sites_changed());
        save();
        assert!(!sites_changed());
        restart();
        let size = |s: &Shelf| (s.len(), s.used());
        assert_eq!(size(&lock(&place())), (2, 5 + 4 + 1 + 9));
        // The history of the key is not kept forever.
        let path = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        assert!(std::fs::metadata(&path).unwrap().len() < 70_000);
        // An interrupted save costs only what it was writing.
        std::fs::write(&path, [std::fs::read(&path).unwrap(), vec![5, 0, 0, 0, 1]].concat()).unwrap();
        restart();
        assert_eq!(lock(&place()).get(b"often"), Some(&b"4999"[..]));
        lock(&place()).put(b"later", Some(vec![7]));
        save();
        restart();
        assert_eq!(lock(&place()).get(b"later"), Some(&[7][..]));
        // The server of the site may want it all gone, also from a file nobody has opened yet.
        let other = open("https://a.pl:80".into(), 0);
        lock(&other).put(b"o", Some(vec![1]));
        lock(&records("https://a.pl:80 w b".into())).put(b"r", Some(vec![1]));
        lock(&open("https://a.pl:80 w b".into(), 7)).put(b"s", Some(vec![1]));
        save();
        lock(&mine().places).retain(|k, _| k.1 == 7);
        let clear = site_clearer();
        std::thread::spawn(move || clear("storage", "https://a.pl:80", Some("b"))).join().unwrap();
        save();
        let left = |tab| lock(&open("https://a.pl:80 w b".into(), tab)).len();
        assert_eq!((left(0), left(7), lock(&records("https://a.pl:80 w b".into())).len()), (0, 0, 0));
        restart();
        assert_eq!((left(0), lock(&open("https://a.pl:80".into(), 0)).len()), (0, 1));
        lock(&place()).put(b"x", Some(vec![1]));
        forget_sites();
        assert_eq!(lock(&place()).len(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
