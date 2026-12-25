//! Locks shared by all pages and workers of a site: those of `navigator.locks`, and those under the transactions and
//! connections of `IndexedDB`.
//!
//! There is one list for a site, in the order of asking. An ask is granted when nothing before it, held or waiting, stands
//! in its way. Answers come as mail, so it doesn't matter on which thread the asking page or worker lives. When it goes away,
//! its locks go too, and what an unfinished transaction has written is taken back.

use crate::{
    messages::{Inbox, Mail, lock},
    shelf::{self, Place},
    world::{R, World, world},
};
use rf_js::{Args, ObjId, Value, Vm};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

/// What happened with a lock.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum News {
    Granted,
    /// Somebody has taken it by force.
    Broken,
    /// Somebody waits for it and knocks.
    Wanted,
    /// The holder heard the knocking and stays.
    Refused,
}

struct Ask {
    id: u32,
    /// The page or worker.
    who: u32,
    names: Vec<String>,
    shared: bool,
    held: bool,
    home: Arc<Inbox>,
}

impl Ask {
    fn meets(&self, other: &Ask) -> bool {
        !(self.shared && other.shared) && self.names.iter().any(|n| other.names.contains(n))
    }
    fn tell(&self, news: News, note: &str) {
        self.home.put(Mail::Lock(self.id, news, note.into()));
    }
}

/// The locks of one site.
#[derive(Default)]
pub(crate) struct Table(Mutex<Vec<Ask>>);

impl Table {
    fn blocked(list: &[Ask], i: usize) -> bool {
        list.iter().enumerate().any(|(j, a)| j != i && (a.held || j < i) && a.meets(&list[i]))
    }
    /// Lets in those that waited only for `gone`.
    fn grant(list: &mut [Ask], gone: &[Ask]) {
        for i in 0..list.len() {
            if !list[i].held && gone.iter().any(|g| g.names.iter().any(|n| list[i].names.contains(n))) && !Table::blocked(list, i) {
                list[i].held = true;
                list[i].tell(News::Granted, "");
            }
        }
    }
    fn remove(&self, test: impl Fn(&Ask) -> bool) {
        let mut list = lock(&self.0);
        let gone: Vec<Ask> = list.extract_if(.., |a| test(a)).collect();
        Table::grant(&mut list, &gone);
    }
}

/// A lock in the hands of its page.
struct Mine {
    callback: ObjId,
    /// What the transaction under this lock has changed, with the old values.
    undo: Vec<(Vec<u8>, Option<Vec<u8>>)>,
}

/// All locks that a page or a worker holds or waits for.
pub(crate) struct Holder {
    who: u32,
    table: Arc<Table>,
    records: Option<Place>,
    mine: HashMap<u32, Mine>,
}

impl Holder {
    fn undo(&mut self, id: u32, to: usize) {
        let (Some(place), Some(m)) = (&self.records, self.mine.get_mut(&id)) else { return };
        let mut place = lock(place);
        for (k, old) in m.undo.drain(to.min(m.undo.len())..).rev() {
            place.put(&k, old);
        }
    }
    pub fn trace(&self, mut f: impl FnMut(ObjId)) {
        self.mine.values().for_each(|m| f(m.callback));
    }
    /// Notes what was under a key before the transaction changed it.
    pub fn note(&mut self, id: u32, k: Vec<u8>, old: Option<Vec<u8>>) {
        if let Some(m) = self.mine.get_mut(&id) {
            m.undo.push((k, old));
        }
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let ids: Vec<u32> = self.mine.keys().copied().collect();
        ids.iter().for_each(|&id| self.undo(id, 0));
        if !ids.is_empty() {
            self.table.remove(|a| a.who == self.who);
        }
    }
}

fn next() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Does something with the locks of the current page.
fn with<T>(vm: &mut Vm, f: impl FnOnce(&Rc<World>, &mut Holder) -> T) -> T {
    let w = world(vm);
    let mut all = w.locks.borrow_mut();
    let h = all.get_or_insert_with(|| {
        let site = w.host.borrow().place();
        let (table, records) = match site {
            Some(s) => (shelf::locks(&s), Some(shelf::records(s))),
            // A page without a place of its own shares locks with nobody.
            None => (Arc::default(), None),
        };
        Holder { who: next(), table, records, mine: HashMap::new() }
    });
    f(&w, h)
}

fn id(vm: &mut Vm, a: &Args) -> R<u32> {
    let v = a.at(vm, 0);
    Ok(vm.to_number(v)? as u32)
}

/// `$.lockAsk(names, shared, how, callback)`: a positive number when the lock is granted at once, a negative one when it has
/// to be waited for. `how` 1 doesn't wait and gives 0 instead, `how` 2 breaks other locks, and a text knocks at the holders,
/// who receive it. The callback is told what happens later: `callback(news, note)`.
fn ask(vm: &mut Vm, a: Args) -> R {
    let list = a.at(vm, 0);
    let names = vm.elements(list).to_vec().into_iter().map(|v| vm.to_text(v)).collect::<R<HashSet<String>>>()?;
    let (shared, how, callback) = (a.at(vm, 1), a.at(vm, 2), a.at(vm, 3).as_obj().expect("a callback"));
    let shared = vm.truthy(shared);
    let knock = if how.is_string() { Some(vm.to_text(how)?) } else { None };
    let (now, steal) = (how == Value::int(1), how == Value::int(2));
    Ok(with(vm, |w, h| {
        let id = next();
        let mut list = lock(&h.table.0);
        let mut mine = Ask { id, who: h.who, names: names.into_iter().collect(), shared, held: false, home: w.inbox() };
        if steal {
            for old in list.extract_if(.., |x| x.held && x.meets(&mine)) {
                old.tell(News::Broken, "");
            }
            mine.held = true;
        } else {
            mine.held = !list.iter().any(|x| x.meets(&mine));
        }
        if now && !mine.held {
            return Value::int(0);
        }
        if let Some(note) = knock.filter(|_| !mine.held) {
            list.iter().filter(|x| x.held && x.meets(&mine)).for_each(|x| x.tell(News::Wanted, &note));
        }
        let held = mine.held;
        list.push(mine);
        h.mine.insert(id, Mine { callback, undo: vec![] });
        Value::num(if held { id as f64 } else { -(id as f64) })
    }))
}

/// `$.lockFree(id)`: also gives up waiting.
fn free(vm: &mut Vm, a: Args) -> R {
    let id = id(vm, &a)?;
    with(vm, |_, h| if h.mine.remove(&id).is_some() { h.table.remove(|x| x.id == id) });
    Ok(Value::UNDEFINED)
}

/// `$.lockKeep(id)`: the holder of this lock has heard that somebody wants it, and stays.
fn keep(vm: &mut Vm, a: Args) -> R {
    let id = id(vm, &a)?;
    with(vm, |_, h| {
        let list = lock(&h.table.0);
        if let Some(me) = list.iter().find(|x| x.id == id) {
            list.iter().filter(|x| !x.held && x.meets(me)).for_each(|x| x.tell(News::Refused, ""));
        }
    });
    Ok(Value::UNDEFINED)
}

/// `$.lockUndo(id, to)` takes back the changes under a lock, but for the first `to` of them. Without `to` it only counts them.
fn undo(vm: &mut Vm, a: Args) -> R {
    let (id, to) = (id(vm, &a)?, a.at(vm, 1));
    let to = if to.is_undefined() { None } else { Some(vm.to_number(to)? as usize) };
    Ok(with(vm, |_, h| {
        if let Some(to) = to {
            h.undo(id, to);
        }
        Value::num(h.mine.get(&id).map_or(0, |m| m.undo.len()) as f64)
    }))
}

/// `$.lockList()`: `[name, shared, held, client]` of every lock of the site.
fn all(vm: &mut Vm, _: Args) -> R {
    let all: Vec<(String, bool, bool, u32)> = with(vm, |_, h| lock(&h.table.0).iter().filter_map(|x| Some((x.names.first()?.clone(), x.shared, x.held, x.who))).collect());
    let mut out = vec![];
    for (name, shared, held, who) in all {
        let entry = vec![vm.string(name), shared.into(), held.into(), vm.string(who.to_string())];
        out.push(vm.array(entry).into());
    }
    Ok(vm.array(out).into())
}

/// Gives the news to the page, unless it has let the lock go in the meantime.
pub(crate) fn heard(vm: &mut Vm, id: u32, news: News, note: &str) -> R<()> {
    let callback = world(vm).locks.borrow().as_ref().and_then(|h| h.mine.get(&id)).map(|m| m.callback);
    let Some(callback) = callback else { return Ok(()) };
    let args = [Value::int(news as i32), vm.string(note)];
    vm.call(callback.into(), Value::UNDEFINED, &args).map(drop)
}

/// Remembers the old value of a record for the transaction under lock `id`.
pub(crate) fn note(vm: &mut Vm, id: u32, k: Vec<u8>, old: Option<Vec<u8>>) {
    with(vm, |_, h| h.note(id, k, old));
}

pub(crate) const PRIMITIVES: &[crate::iface::Method] = &[("lockAsk", 0, ask), ("lockFree", 0, free), ("lockKeep", 0, keep), ("lockUndo", 0, undo), ("lockList", 0, all)];
