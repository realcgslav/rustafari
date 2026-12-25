//! What sites keep between visits: `localStorage`, `sessionStorage` and the records of `IndexedDB`.
//!
//! A shelf is an ordered map in memory, read from its file when a page first asks for it. The file is a log: a change
//! costs only its own bytes, however much the site keeps. Whoever owns the disk takes the changes from [`changes`]
//! and appends them, so that scripts never wait for it. Without a folder everything lasts until the program exits.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    ops::Bound,
    path::{Path, PathBuf},
    rc::Rc,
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

pub(crate) type Place = Rc<RefCell<Shelf>>;

thread_local! {
    /// By the name of the place and the tab. What outlives a tab has the tab 0.
    static PLACES: RefCell<HashMap<(String, u64), Place>> = RefCell::default();
    static DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// The folder for the data of sites. Set before the first page.
pub fn keep_sites(dir: PathBuf) {
    DIR.set(Some(dir));
}

/// The shelf of a site, shared by all its pages.
pub(crate) fn open(name: String, tab: u64) -> Place {
    PLACES.with_borrow_mut(|p| {
        p.entry((name, tab))
            .or_insert_with_key(|(name, tab)| {
                let path = DIR.with_borrow(|d| d.as_ref().filter(|_| *tab == 0).map(|d| d.join(file(name))));
                let map = path.as_ref().and_then(|p| std::fs::read(p).ok()).map(|b| replay(&b)).unwrap_or_default();
                let used = map.iter().map(|(k, v)| k.len() + v.len()).sum();
                Rc::new(RefCell::new(Shelf { map, used, log: path.map(|_| vec![]) }))
            })
            .clone()
    })
}

/// Forgets the session data of a closed tab.
pub fn forget_tab(tab: u64) {
    PLACES.with_borrow_mut(|p| p.retain(|k, _| k.1 != tab || tab == 0));
}

/// Empties the storage of every site, in open pages too. The files are deleted by whoever writes them.
pub fn forget_sites() {
    PLACES.with_borrow(|p| {
        for s in p.values() {
            let mut s = s.borrow_mut();
            let log = s.log.take().map(|_| vec![]);
            *s = Shelf { log, ..Shelf::default() };
        }
    });
}

/// Changes since the last call: the file and what to append to it.
pub fn site_changes() -> Vec<(PathBuf, Vec<u8>)> {
    PLACES.with_borrow(|p| {
        let log = |((name, _), s): (&(String, u64), &Place)| Some((PathBuf::from(file(name)), std::mem::take(s.borrow_mut().log.as_mut().filter(|l| !l.is_empty())?)));
        p.iter().filter_map(log).collect()
    })
}

/// Whether [`site_changes`] would give anything.
pub fn sites_changed() -> bool {
    PLACES.with_borrow(|p| p.values().any(|s| s.borrow().log.as_ref().is_some_and(|l| !l.is_empty())))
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
        let restart = || PLACES.with_borrow_mut(HashMap::clear);
        for i in 0..5000_u32 {
            place().borrow_mut().put(b"often", Some(i.to_string().into_bytes()));
            if i % 1000 == 0 {
                save();
            }
        }
        place().borrow_mut().put(b"b", Some(vec![0; 9]));
        place().borrow_mut().put(b"gone", Some(vec![1]));
        place().borrow_mut().put(b"gone", None);
        assert!(sites_changed());
        save();
        assert!(!sites_changed());
        restart();
        assert_eq!((place().borrow().len(), place().borrow().used()), (2, 5 + 4 + 1 + 9));
        // The history of the key is not kept forever.
        let path = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        assert!(std::fs::metadata(&path).unwrap().len() < 70_000);
        // An interrupted save costs only what it was writing.
        std::fs::write(&path, [std::fs::read(&path).unwrap(), vec![5, 0, 0, 0, 1]].concat()).unwrap();
        restart();
        assert_eq!(place().borrow().get(b"often"), Some(&b"4999"[..]));
        place().borrow_mut().put(b"later", Some(vec![7]));
        save();
        restart();
        assert_eq!(place().borrow().get(b"later"), Some(&[7][..]));
        place().borrow_mut().put(b"x", None);
        forget_sites();
        assert_eq!(place().borrow().len(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
