//! What the engine learned about the functions of scripts, kept between visits, so that next time it doesn't read those
//! that nobody calls.
//!
//! Each site has one file, named by a hash, because a list of files shouldn't say where the reader has been. A page
//! reads it when its first bigger script comes and forgets it once it has loaded. A script is recognised by a hash of its
//! whole text and of the engine, so a table never meets another script or another engine. The file begins with a hash of
//! the rest: a damaged one is the same as none.
//!
//! Without a folder nothing is kept. That is how private windows should have it: with [`Shelves`](crate::shelf) of their
//! own that have none.

use crate::{
    messages::lock,
    shelf,
    world::{R, world},
};
use rf_js::{ENGINE, Known, Value, Vm};
use rf_net::crypto;
use std::{
    collections::HashMap,
    fs, io,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

type Key = [u8; 32];
type Table = (Key, Vec<u8>);

/// Shorter scripts are read faster than their tables are found.
const LEAST: usize = 4 << 10;
/// Bytes for one site, and for all of them.
const SITE: usize = 1 << 20;
const ALL: u64 = 24 << 20;
/// No table is longer when unpacked.
const MOST: u64 = 16 << 20;
/// A file takes at least this much of the disk.
const BLOCK: u64 = 4 << 10;
/// After that many milliseconds the page is asked whether it has loaded, and that many times.
const QUIET: f64 = 5000.0;
const TRIES: i32 = 6;

fn sha(parts: &[&[u8]]) -> Key {
    crypto::sha("SHA-256", &parts.concat()).and_then(|h| h.try_into().ok()).expect("SHA-256 has 32 bytes")
}

/// The tables of one document.
#[derive(Default)]
pub(crate) enum Tables {
    /// Nothing has asked yet.
    #[default]
    New,
    Open {
        path: PathBuf,
        old: HashMap<Key, Vec<u8>>,
        /// Scripts of this document.
        asked: Vec<Key>,
    },
    /// The page has loaded, or it can't keep anything.
    Closed,
}

/// The file of the page's site.
fn path(vm: &Vm) -> Option<PathBuf> {
    let place = world(vm).host.borrow().place()?;
    shelf::mine().tables.path(&place)
}

/// What an earlier visit learned about this script. After the page has loaded, the engine is asked what it learned now.
pub(crate) fn known(vm: &mut Vm, src: &str, module: bool) -> Option<Known> {
    let w = world(vm);
    if src.len() < LEAST || matches!(*w.tables.borrow(), Tables::Closed) {
        return None;
    }
    if matches!(*w.tables.borrow(), Tables::New) {
        let Some(path) = path(vm) else {
            w.tables.replace(Tables::Closed);
            return None;
        };
        let mut old: HashMap<_, _> = read(&path).into_iter().collect();
        old.extend(lock(&shelf::mine().tables.waiting).get(&path).cloned().unwrap_or_default());
        w.tables.replace(Tables::Open { path, old, asked: Vec::new() });
        wait(vm, TRIES);
    }
    let key = sha(&[ENGINE.as_bytes(), &[module as u8], src.as_bytes()]);
    match &mut *w.tables.borrow_mut() {
        Tables::Open { old, asked, .. } => {
            asked.push(key);
            Some(Known { key, table: old.remove(&key).and_then(|t| unzip(&t)) })
        }
        _ => None,
    }
}

fn wait(vm: &mut Vm, tries: i32) {
    let f = vm.native_fn("", 1, |vm, a| {
        let left = a.at(vm, 0).as_int().unwrap_or(0);
        if left > 0 && world(vm).ready.get() != "complete" { wait(vm, left - 1) } else { learned(vm) }
        Ok(Value::UNDEFINED)
    });
    let w = world(vm);
    let now = w.now();
    w.timers.borrow_mut().later(now, QUIET, f.into(), Value::int(tries));
}

/// Leaves what the engine learned for whoever writes to the disk.
fn learned(vm: &mut Vm) {
    let Tables::Open { path, asked, .. } = world(vm).tables.replace(Tables::Closed) else { return };
    let new: Vec<Table> = vm.take_learned(&asked).into_iter().map(|(k, t)| (k, zip(&t))).collect();
    if !new.is_empty() {
        lock(&shelf::mine().tables.waiting).entry(path).or_default().extend(new);
    }
}

/// A table takes about a third less packed.
fn zip(b: &[u8]) -> Vec<u8> {
    let mut w = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    w.write_all(b).and_then(|_| w.finish()).expect("memory takes everything")
}
fn unzip(b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::DeflateDecoder::new(b).take(MOST).read_to_end(&mut out).ok()?;
    Some(out)
}

/// Runs a script of the page.
pub(crate) fn run(vm: &mut Vm, src: &str, name: &str) -> R {
    let known = known(vm, src, false);
    let s = vm.compile_known(src, name, known)?;
    vm.run(&s)
}

// --- The disk ---

/// Tables that wait to be written, by their files.
#[derive(Default)]
pub(crate) struct Waiting {
    pub dir: std::sync::Mutex<Option<PathBuf>>,
    pub waiting: std::sync::Mutex<HashMap<PathBuf, Vec<Table>>>,
}

impl Waiting {
    fn path(&self, place: &str) -> Option<PathBuf> {
        let name: String = sha(&[place.as_bytes()])[..16].iter().map(|b| format!("{b:02x}")).collect();
        Some(lock(&self.dir).as_ref()?.join(name))
    }
    pub fn forget(&self, place: &str) {
        if let Some(path) = self.path(place) {
            lock(&self.waiting).remove(&path);
            _ = fs::remove_file(path);
        }
    }
}

/// The folder for the tables. Set before the first page.
pub fn keep_tables(dir: PathBuf) {
    *lock(&shelf::mine().tables.dir) = Some(dir);
}

pub fn tables_changed() -> bool {
    !lock(&shelf::mine().tables.waiting).is_empty()
}

/// Takes the tables that wait to be written.
pub fn table_changes() -> Vec<(PathBuf, Vec<Table>)> {
    lock(&shelf::mine().tables.waiting).drain().collect()
}

/// All complete tables of a file, the newest first.
fn read(path: &Path) -> Vec<Table> {
    let Ok(all) = fs::read(path) else { return Vec::new() };
    let Some((_, mut b)) = all.split_first_chunk::<32>().filter(|(h, b)| **h == sha(&[b])) else { return Vec::new() };
    let mut out = Vec::new();
    while let Some((key, rest)) = b.split_first_chunk::<32>()
        && let Some((len, rest)) = rest.split_first_chunk::<4>()
        && let Some((table, rest)) = rest.split_at_checked(u32::from_le_bytes(*len) as usize)
    {
        out.push((*key, table.to_vec()));
        b = rest;
    }
    out
}

/// Puts new tables in front of those that the file has, and drops the oldest when there are too many.
pub fn write_tables(path: &Path, new: &[Table], open: impl Fn(&Path) -> io::Result<fs::File>) -> io::Result<()> {
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![0; 32];
    // The last of the new ones with the same key knows the most.
    let old = read(path);
    for (key, table) in new.iter().rev().chain(&old) {
        if out.len() + 36 + table.len() <= SITE && seen.insert(key) {
            out.extend(key);
            out.extend((table.len() as u32).to_le_bytes());
            out.extend(table);
        }
    }
    let hash = sha(&[&out[32..]]);
    out[..32].copy_from_slice(&hash);
    let temp = path.with_extension("new");
    open(&temp)?.write_all(&out)?;
    fs::rename(&temp, path)?;
    path.parent().map_or(Ok(()), trim)
}

/// Deletes the files written the longest ago when all of them take too much.
fn trim(dir: &Path) -> io::Result<()> {
    let mut files: Vec<(SystemTime, u64, PathBuf)> = fs::read_dir(dir)?
        .flatten()
        .filter_map(|f| {
            let m = f.metadata().ok()?;
            Some((m.modified().ok()?, m.len().next_multiple_of(BLOCK), f.path()))
        })
        .collect();
    let mut all: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, size, path) in files {
        if all <= ALL {
            break;
        }
        fs::remove_file(path)?;
        all -= size;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_tables() {
        let dir = std::env::temp_dir().join(format!("rf-tables-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a");
        let write = |path: &Path, new: Vec<Table>| write_tables(path, &new, |p| fs::File::create(p)).unwrap();
        assert!(read(&path).is_empty());
        write(&path, vec![([1; 32], vec![1; 10]), ([2; 32], vec![])]);
        write(&path, vec![([1; 32], vec![0]), ([1; 32], vec![7; 3]), ([3; 32], vec![5])]);
        let want = vec![([3; 32], vec![5]), ([1; 32], vec![7; 3]), ([2; 32], vec![])];
        assert_eq!(read(&path), want);
        // Any change of any byte, and any cut, makes the file worth nothing.
        let good = fs::read(&path).unwrap();
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 1 << (i % 8);
            fs::write(&path, bad).unwrap();
            assert!(read(&path).is_empty());
            fs::write(&path, &good[..i]).unwrap();
            assert!(read(&path).is_empty());
        }
        // The next visit writes it anew.
        write(&path, vec![([4; 32], vec![4])]);
        assert_eq!(read(&path), [([4; 32], vec![4])]);
        // A site has its limit, and so have all of them.
        write(&path, (0..5).map(|i| ([i; 32], vec![i; SITE / 3])).collect());
        assert_eq!(read(&path).iter().map(|t| t.0[0]).collect::<Vec<_>>(), [4, 3]);
        for i in 0..40 {
            write(&dir.join(format!("b{i}")), vec![([0; 32], vec![0; SITE - 100])]);
        }
        let left: u64 = fs::read_dir(&dir).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).sum();
        assert!(left <= ALL && left > ALL / 2 && dir.join("b39").exists() && !path.exists());
        fs::remove_dir_all(&dir).unwrap();
        let table = b"function ".repeat(99);
        assert!(zip(&table).len() < 40 && unzip(&zip(&table)) == Some(table));
    }
}
