//! The heap: tables of places with 32-bit numbers, hidden classes and garbage collection.
//!
//! There are indices instead of pointers. Thanks to that cycles of objects need no `unsafe`, and the collector (mark
//! and sweep) simply walks over the tables.
//!
//! It works in steps between which scripts run. What scripts change in the meantime is noted by the tables themselves:
//! the only way to change an entry is a `&mut` from [`Arena::index_mut`], so no place in the engine can forget about
//! it. Marking ends when the roots and everything changed since can be looked through in one step.
//!
//! No single thing may make a step long. Big arrays, dictionaries and maps are looked through in parts, and
//! [`Heap::store`] puts a value into an object without having the rest of it looked through again. Entries of weak maps
//! with dead keys are removed in steps too, before the places of these keys can be used again.
//!
//! Rooting: every new value goes to the journal `temp`. A native function can therefore hold values in ordinary Rust
//! variables; the journal is cut only by its return or by a safepoint of the interpreter (when everything lies in
//! registers).

use crate::atoms;
use crate::bigint::BigInt;
use crate::code::{Ic, Template};
use crate::object::{ArgsData, Kind, Obj, Slots};
use crate::string::{INLINE, JsStr, StrBuf, View};
use crate::value::{ObjId, PropKey, StrId, Value};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
};
use std::time::{Duration, Instant};

#[derive(Default, Clone, Copy)]
pub struct Fx(u64);
impl Hasher for Fx {
    fn finish(&self) -> u64 {
        // The table chooses the place by the lowest bits, and multiplying leaves them zero when those of the key are:
        // so it is with the bits of every number with a short fraction.
        self.0 ^ (self.0 >> 32)
    }
    fn write(&mut self, b: &[u8]) {
        b.iter().for_each(|&c| self.write_u64(c as u64));
    }
    fn write_u32(&mut self, i: u32) {
        self.write_u64(i as u64);
    }
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517C_C1B7_2722_0A95);
    }
    fn write_u8(&mut self, i: u8) {
        self.write_u64(i as u64);
    }
    fn write_usize(&mut self, i: usize) {
        self.write_u64(i as u64);
    }
}
pub type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

pub const NONE: u32 = u32::MAX;

/// An entry of an arena that can become an empty place.
pub trait Entry {
    fn dead() -> Self;
}

pub struct Arena<T> {
    items: Vec<T>,
    used: Vec<u64>,
    /// As long as the words of `used` while a collection lasts, otherwise empty.
    marks: Vec<u64>,
    /// New entries take the lowest free places: this is the word of `used` being filled and its free bits.
    /// Everything before it is taken, so no list of free places is needed.
    word: usize,
    avail: u64,
    /// The next word to look for free places in.
    next: usize,
    /// Words that still have dead entries of the last collection.
    unswept: Range<usize>,
    /// Whether the empty tail may be too long after a sweep.
    roomy: bool,
    /// While marking lasts: entries already marked and changed later. They lose the mark and get looked at again.
    watch: bool,
    touched: Vec<u32>,
}

impl<T: Entry> Arena<T> {
    fn new() -> Self {
        Arena {
            items: Vec::new(),
            used: Vec::new(),
            marks: Vec::new(),
            word: 0,
            avail: 0,
            next: 0,
            unswept: 0..0,
            roomy: false,
            watch: false,
            touched: Vec::new(),
        }
    }
    #[inline]
    pub fn alloc(&mut self, v: T) -> u32 {
        while self.avail == 0 {
            self.next_word();
        }
        let bit = self.avail & self.avail.wrapping_neg();
        let i = self.word * 64 + self.avail.trailing_zeros() as usize;
        self.avail ^= bit;
        self.used[self.word] |= bit;
        match self.items.get_mut(i) {
            Some(x) => *x = v,
            // Places are taken in order, so this one is right behind the last.
            None => self.items.push(v),
        }
        i as u32
    }
    #[inline(never)]
    fn next_word(&mut self) {
        self.word = self.next;
        while self.word < self.used.len() {
            if self.unswept.contains(&self.word) {
                self.sweep(self.word + 1 - self.unswept.start);
            }
            if self.used.get(self.word).is_none_or(|&u| u != !0) {
                break;
            }
            self.word += 1;
        }
        if self.word >= self.used.len() {
            self.used.push(0);
            if self.watch {
                self.marks.push(0);
            }
        }
        self.avail = !self.used[self.word];
        self.next = self.word + 1;
    }
    /// Marks the entry; `true` when that is the first time in this run.
    #[inline]
    fn mark(&mut self, i: u32) -> bool {
        set(&mut self.marks, i)
    }
    pub fn is_marked(&self, i: u32) -> bool {
        has(&self.marks, i)
    }
    fn start_marks(&mut self, watch: bool) {
        self.sweep(usize::MAX);
        self.touched.clear();
        self.marks.clear();
        self.marks.resize(self.used.len(), 0);
        self.watch = watch;
    }
    /// Marking is over: what has no mark is dead, and its places can be used as soon as they are swept. Until
    /// [`Arena::reuse`] new entries go only behind all the others.
    fn start_sweep(&mut self) {
        self.watch = false;
        self.touched = Vec::new();
        self.unswept = 0..self.used.len();
        // Places are taken in order, so the last word has to be full.
        self.items.resize_with(self.used.len() * 64, T::dead);
        (self.avail, self.next) = (0, self.used.len());
    }
    /// The search for free places starts again from the beginning.
    fn reuse(&mut self) {
        (self.word, self.avail, self.next) = (0, 0, 0);
    }
    /// Whether the entry died in the last collection and waits for being swept.
    fn is_dead(&self, i: u32) -> bool {
        self.unswept.contains(&(i as usize / 64)) && !self.is_marked(i)
    }
    /// Frees dead entries in the next `words` words.
    fn sweep(&mut self, words: usize) {
        if self.unswept.is_empty() {
            return;
        }
        let end = self.unswept.end.min(self.unswept.start.saturating_add(words));
        for w in self.unswept.start..end {
            let mut dead = self.used[w] & !self.marks[w];
            self.used[w] &= self.marks[w];
            while dead != 0 {
                self.items[w * 64 + dead.trailing_zeros() as usize] = T::dead();
                dead &= dead - 1;
            }
        }
        self.unswept.start = end;
        if !self.unswept.is_empty() {
            return;
        }
        self.marks = Vec::new();
        self.roomy = true;
    }
    /// Gives a part of the empty tail back to the system: a lot of memory at once would take milliseconds.
    fn trim(&mut self) {
        const WORDS: usize = 1024;
        let before = self.used.len();
        while self.used.len() > self.next.max(self.word + 1).max(before.saturating_sub(WORDS)) && self.used.last() == Some(&0) {
            self.used.pop();
        }
        self.items.truncate(self.used.len() * 64);
        let (len, room) = (self.items.len(), self.items.capacity());
        self.roomy = room > 2 * len + 1024;
        if self.roomy {
            self.items.shrink_to((len * 3 / 2).max(room.saturating_sub(WORDS * 64)));
        }
        self.roomy |= self.used.len() < before;
    }
    /// Whether marking has already met this entry, so that changes in it would be missed.
    #[inline]
    fn is_watched(&self, i: u32) -> bool {
        self.watch && self.is_marked(i)
    }
    /// Notes that a marked entry changes.
    #[cold]
    #[inline(never)]
    fn touch(&mut self, i: u32) {
        let (w, bit) = (i as usize / 64, 1 << (i % 64));
        if self.marks[w] & bit != 0 {
            self.marks[w] ^= bit;
            self.touched.push(i);
        }
    }
    /// An entry reached through a table that doesn't keep it alive stays, even if it was about to be swept. Only for
    /// entries that point at nothing.
    fn revive(&mut self, i: u32) {
        if !self.unswept.is_empty() {
            self.mark(i);
        }
    }
    pub fn live(&self) -> usize {
        self.used.iter().map(|w| w.count_ones() as usize).sum()
    }
    fn iter_used(&self) -> impl Iterator<Item = (u32, &T)> {
        self.items.iter().enumerate().filter(|(i, _)| self.used[i / 64] & 1 << (i % 64) != 0).map(|(i, t)| (i as u32, t))
    }
}

fn set(bits: &mut [u64], i: u32) -> bool {
    let Some(w) = bits.get_mut(i as usize / 64) else { return false };
    let new = *w & 1 << (i % 64) == 0;
    *w |= 1 << (i % 64);
    new
}
fn has(bits: &[u64], i: u32) -> bool {
    bits.get(i as usize / 64).is_some_and(|w| w & 1 << (i % 64) != 0)
}

impl<T> std::ops::Index<u32> for Arena<T> {
    type Output = T;
    #[inline(always)]
    fn index(&self, i: u32) -> &T {
        &self.items[i as usize]
    }
}
impl<T: Entry> std::ops::IndexMut<u32> for Arena<T> {
    #[inline(always)]
    fn index_mut(&mut self, i: u32) -> &mut T {
        if self.watch {
            self.touch(i);
        }
        &mut self.items[i as usize]
    }
}

pub enum StrData {
    Flat(JsStr),
    /// Joining put off: a loop with `s += x` costs linearly.
    Rope { l: StrId, r: StrId, len: u32 },
    Symbol { desc: Option<StrId>, private: bool, registered: bool },
}

pub struct StrEntry {
    pub data: StrData,
    hash: u32,
    /// The interned string with this text; its own number means that this is the one.
    atom: u32,
}

impl Entry for StrEntry {
    fn dead() -> Self {
        StrEntry { data: StrData::Flat(JsStr::empty()), hash: 0, atom: NONE }
    }
}
impl Entry for BigInt {
    fn dead() -> Self {
        BigInt::zero()
    }
}

/// Variables captured by closures.
pub struct Env {
    pub parent: u32,
    pub vars: Slots,
}
impl Entry for Env {
    fn dead() -> Self {
        Env { parent: NONE, vars: Slots::None }
    }
}

pub const W: u8 = 1;
pub const E: u8 = 2;
pub const C: u8 = 4;
/// The field holds a pair of a getter and a setter.
pub const ACC: u8 = 8;
pub const WEC: u8 = W | E | C;
pub const WC: u8 = W | C;

/// A list of properties shared by a whole chain of hidden classes: a class sees the first `len` entries.
pub struct PropTable {
    pub props: Vec<(PropKey, u8)>,
    index: Option<Box<FxMap<PropKey, u32>>>,
}
impl Entry for PropTable {
    fn dead() -> Self {
        PropTable { props: Vec::new(), index: None }
    }
}

const LINEAR: usize = 8;

impl PropTable {
    #[inline]
    fn find(&self, key: PropKey, len: u32) -> Option<u32> {
        let i = match &self.index {
            Some(m) => *m.get(&key)?,
            None => self.props.iter().position(|p| p.0 == key)? as u32,
        };
        (i < len).then_some(i)
    }
    fn push(&mut self, key: PropKey, flags: u8) {
        let i = self.props.len() as u32;
        self.props.push((key, flags));
        if let Some(m) = &mut self.index {
            m.insert(key, i);
        } else if self.props.len() > LINEAR {
            self.reindex();
        }
    }
    fn reindex(&mut self) {
        self.index = (self.props.len() > LINEAR).then(|| {
            Box::new(
                self.props.iter().enumerate().filter(|(_, p)| p.0 != PropKey::NONE).map(|(i, p)| (p.0, i as u32)).collect(),
            )
        });
    }
}

enum Trans {
    None,
    One(PropKey, u8, u32),
    Many(Box<FxMap<(PropKey, u8), u32>>),
}

/// A hidden class: the prototype and the layout of fields.
pub struct Shape {
    pub proto: ObjId,
    table: u32,
    len: u32,
    /// A class of one object, changed in place (an object used as a dictionary).
    pub dict: bool,
    /// Whether the dictionary class is remembered in some cache.
    cached: bool,
    holes: u32,
    trans: Trans,
}
impl Entry for Shape {
    fn dead() -> Self {
        Shape { proto: ObjId::NONE, table: 0, len: 0, dict: true, cached: false, holes: 0, trans: Trans::None }
    }
}

/// Above that many fields an object gets a dictionary class of its own.
const DICT_AT: u32 = 128;

/// Memory that several engines have together.
pub struct Pool {
    limit: usize,
    used: AtomicUsize,
    engines: AtomicUsize,
}

impl Pool {
    pub fn new(limit: usize) -> Arc<Pool> {
        Arc::new(Pool { limit, used: AtomicUsize::new(0), engines: AtomicUsize::new(0) })
    }
    pub fn used(&self) -> usize {
        self.used.load(Relaxed)
    }
}

/// The part of a [`Pool`] that belongs to one engine.
pub(crate) struct Member {
    pool: Arc<Pool>,
    own: usize,
}

impl Member {
    pub fn new(pool: Arc<Pool>) -> Member {
        pool.engines.fetch_add(1, Relaxed);
        Member { pool, own: 0 }
    }
    /// Says how much the engine has now. `true`: there is too much of everything, and this engine has at least an even share.
    fn tell(&mut self, own: usize, spare: usize) -> bool {
        self.pool.used.fetch_add(own.wrapping_sub(self.own), Relaxed);
        self.own = own;
        self.pool.used() > self.pool.limit - self.pool.limit / 16 * spare && own >= self.pool.limit / self.pool.engines.load(Relaxed).max(1)
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        self.pool.used.fetch_sub(self.own, Relaxed);
        self.pool.engines.fetch_sub(1, Relaxed);
    }
}

/// An object about whose change the collector knows already.
pub struct Known(ObjId);

impl Arena<Obj> {
    #[inline(always)]
    pub fn open(&mut self, o: Known) -> &mut Obj {
        &mut self.items[o.0.0 as usize]
    }
}

pub struct Heap {
    pub objs: Arena<Obj>,
    pub strs: Arena<StrEntry>,
    pub bigs: Arena<BigInt>,
    pub envs: Arena<Env>,
    pub shapes: Arena<Shape>,
    tables: Arena<PropTable>,
    roots_by_proto: FxMap<ObjId, u32>,
    intern: Vec<u32>,
    interned: usize,
    chars: Vec<u32>,
    /// Texts of whole numbers made lately, at the place that the lowest bits of the number point at. They keep nothing
    /// alive: the end of every marking empties the table.
    digits: Box<[(i32, u32); DIGITS]>,
    /// Names of up to 7 letters that the parser met lately, as one number, and their unique strings. On the same terms.
    words: Box<[(u64, u32); WORDS]>,
    /// Two strings and the short text they gave together, on the same terms. A callback given to `find` that compares with
    /// `id + ":true"` joins the same two for every element.
    joins: [(StrId, StrId, StrId); JOINS],
    /// The journal of fresh values, see the description of the module.
    pub temp: Vec<Value>,
    /// Bytes allocated since the last collection, and the amount at which the next one should have finished.
    pub debt: usize,
    threshold: usize,
    /// The debt at which the collector wants to do its next step, and the debt at its last one.
    pub next_step: usize,
    last_step: usize,
    /// The collection in progress.
    marker: Option<Box<Marker>>,
    /// When the step of the collector has to end, even if it did less than it wanted.
    pub until: Option<Instant>,
    /// Weak maps in which entries with dead keys are still to be removed.
    stale: Vec<Part>,
    /// The number of the last marking. A collection in progress has one that nobody has seen yet.
    cycle: u32,
    pub longest_pause: Duration,
    /// The time the steps have taken since the end of the last collection, the same for the collection before, and when it ended.
    pub spent: Duration,
    cost: Duration,
    ended: Instant,
    /// Every marking in steps gets compared with one done at once.
    pub verify: bool,
    pub live_bytes: usize,
    pub limit: usize,
    /// Bytes outside the heap that the engine answers for, like messages nobody has received yet.
    pub outside: Arc<AtomicUsize>,
    pub(crate) pool: Option<Member>,
    /// The countdown to a check of time and memory. When the collector has something to do, it becomes zero.
    pub fuel: i32,
    /// What the host wants to do during long work, see `Vm::set_pause`.
    pub pause: Option<fn() -> bool>,
    /// Changes when an object that is a prototype changes the layout of its fields.
    pub proto_epoch: u32,
    pub gc_count: u32,
}

/// Places for texts of whole numbers.
const DIGITS: usize = 256;
const JOINS: usize = 16;
const WORDS: usize = 512;
const NO_JOIN: (StrId, StrId, StrId) = (StrId(NONE), StrId(NONE), StrId(NONE));
/// The heap grows by at least that much between collections.
const GC_MIN: usize = 4 << 20;
/// A script that allocates slowly gets a collection before the heap has doubled, if collections take no more than this
/// part of the time. A page left open would otherwise keep as much garbage as it has living data, for minutes.
const SHARE: u32 = 50;
/// A step of the collector comes after so many bytes allocated.
const STEP: usize = 64 << 10;
/// Bytes of live data to look through for every byte allocated.
const PACE: usize = 8;
/// The most that one step looks through.
const SLICE: usize = 2 << 20;
/// The longest step. What a byte costs depends on where it lies, so the clock is the one that decides.
const SLICE_TIME: Duration = Duration::from_millis(2);
/// Longer lists of values are looked through in parts of that many.
const PART: usize = 1024;

fn join_place(a: StrId, b: StrId) -> usize {
    (a.0 ^ b.0) as usize % JOINS
}

impl Heap {
    pub fn new() -> Heap {
        let mut h = Heap {
            objs: Arena::new(),
            strs: Arena::new(),
            bigs: Arena::new(),
            envs: Arena::new(),
            shapes: Arena::new(),
            tables: Arena::new(),
            roots_by_proto: FxMap::default(),
            intern: vec![NONE; 4096],
            interned: 0,
            chars: vec![NONE; 256],
            digits: Box::new([(0, NONE); DIGITS]),
            words: Box::new([(0, NONE); WORDS]),
            joins: [NO_JOIN; JOINS],
            temp: Vec::new(),
            debt: 0,
            threshold: GC_MIN,
            next_step: GC_MIN - GC_MIN / PACE,
            last_step: 0,
            marker: None,
            until: None,
            stale: Vec::new(),
            cycle: 0,
            longest_pause: Duration::ZERO,
            spent: Duration::ZERO,
            cost: Duration::ZERO,
            ended: Instant::now(),
            verify: false,
            live_bytes: 0,
            limit: 1 << 30,
            outside: Arc::default(),
            pool: None,
            fuel: 0,
            pause: None,
            proto_epoch: 1,
            gc_count: 0,
        };
        for (i, name) in atoms::NAMES.iter().enumerate() {
            let id = h.intern(View::L(name.as_bytes()));
            debug_assert_eq!(id.0 as usize, i, "powtórzony atom {name}");
        }
        for (i, name) in atoms::SYMBOLS.iter().enumerate() {
            let desc = h.intern(View::L(name.as_bytes()));
            // Descriptions could add new unique strings; symbols have the numbers right after the names only because
            // their descriptions stand at the end of the list of names.
            let id = h.strs.alloc(StrEntry {
                data: StrData::Symbol { desc: Some(desc), private: false, registered: false },
                hash: 0,
                atom: NONE,
            });
            debug_assert_eq!(id as usize, atoms::NAMES.len() + i);
        }
        h
    }

    #[inline(always)]
    pub fn charge(&mut self, bytes: usize) {
        self.debt += bytes;
        if self.debt > self.next_step {
            self.fuel = 0;
        }
    }

    // ----- napisy -----

    fn new_str_entry(&mut self, data: StrData) -> StrId {
        self.charge(32);
        let id = StrId(self.strs.alloc(StrEntry { data, hash: 0, atom: NONE }));
        self.temp.push(Value::str(id));
        id
    }
    pub fn str_from(&mut self, s: impl Into<JsStr>) -> StrId {
        let s = s.into();
        match s.len() {
            0 => return atoms::empty.str(),
            1 => return self.char_str(s.at(0)),
            _ => {}
        }
        self.charge(s.heap_bytes());
        self.new_str_entry(StrData::Flat(s))
    }
    /// The text of a whole number. The same few numbers tend to become keys and parts of texts over and over.
    pub fn int_str(&mut self, i: i32) -> StrId {
        if (0..10).contains(&i) {
            return self.char_str(48 + i as u16);
        }
        if let Some(s) = self.int_str_made(i) {
            self.temp.push(s.into());
            return s;
        }
        let s = self.str_from(crate::number::to_js(i as f64));
        self.digits[i as usize % DIGITS] = (i, s.0);
        s
    }
    /// The same, if it was made lately.
    pub fn int_str_made(&self, i: i32) -> Option<StrId> {
        let (n, s) = self.digits[i as usize % DIGITS];
        (n == i && s != NONE).then_some(StrId(s))
    }
    pub fn char_str(&mut self, c: u16) -> StrId {
        if c >= 256 {
            return self.new_str_entry(StrData::Flat(JsStr::wide(&[c])));
        }
        if self.chars[c as usize] == NONE {
            self.chars[c as usize] = self.intern(View::L(&[c as u8])).0;
        }
        StrId(self.chars[c as usize])
    }
    /// Whether two strings are equal, if that is known without reading them: interned strings differ when their
    /// numbers do.
    #[inline(always)]
    pub fn same_str_quick(&self, a: StrId, b: StrId) -> Option<bool> {
        if a == b {
            return Some(true);
        }
        let (x, y) = (self.strs[a.0].atom, self.strs[b.0].atom);
        if x != NONE && y != NONE { Some(x == y) } else { None }
    }
    #[inline]
    pub fn str_len(&self, s: StrId) -> usize {
        match &self.strs[s.0].data {
            StrData::Flat(s) => s.len(),
            StrData::Rope { len, .. } => *len as usize,
            StrData::Symbol { .. } => 0,
        }
    }
    /// The content of a string; joined ones get flattened on the way.
    #[inline]
    pub fn str(&mut self, s: StrId) -> JsStr {
        if let StrData::Flat(s) = &self.strs[s.0].data {
            return s.clone();
        }
        self.flatten(s)
    }
    /// The content of an already flat string without copying.
    #[inline]
    pub fn flat(&mut self, s: StrId) -> View<'_> {
        if matches!(self.strs[s.0].data, StrData::Rope { .. }) {
            self.flatten(s);
        }
        match &self.strs[s.0].data {
            StrData::Flat(s) => s.view(),
            _ => View::L(&[]),
        }
    }
    /// Like [`Heap::flat`], when it is known that the string is not a joined one (such as a unique one).
    #[inline]
    pub fn peek(&self, s: StrId) -> View<'_> {
        match &self.strs[s.0].data {
            StrData::Flat(s) => s.view(),
            _ => View::L(&[]),
        }
    }
    fn flatten(&mut self, s: StrId) -> JsStr {
        let mut out = StrBuf::new();
        if let StrData::Rope { len, .. } = self.strs[s.0].data {
            out = StrBuf::L(Vec::with_capacity(len as usize));
        }
        let mut todo = vec![s];
        while let Some(s) = todo.pop() {
            match &self.strs[s.0].data {
                StrData::Flat(s) => out.push_view(s.view()),
                StrData::Rope { l, r, .. } => {
                    todo.push(*r);
                    todo.push(*l);
                }
                StrData::Symbol { .. } => {}
            }
        }
        let flat = out.finish();
        self.charge(flat.heap_bytes());
        self.strs[s.0].data = StrData::Flat(flat.clone());
        flat
    }
    /// Whether the engine has more memory than it may, less `spare` sixteenths of that.
    pub fn over(&mut self, spare: usize) -> bool {
        let own = self.live_bytes + self.debt + self.outside.load(Relaxed);
        self.pool.as_mut().is_some_and(|p| p.tell(own, spare)) || own > self.limit - self.limit / 16 * spare
    }
    /// Joins strings. The caller checks the limit of length.
    pub fn concat(&mut self, a: StrId, b: StrId) -> StrId {
        if let Some(s) = self.joined(a, b) {
            self.temp.push(s.into());
            return s;
        }
        let s = self.join(a, b);
        if self.str_len(s) <= INLINE {
            self.joins[join_place(a, b)] = (a, b, s);
        }
        s
    }
    /// The same two strings, joined lately.
    #[inline(always)]
    pub(crate) fn joined(&self, a: StrId, b: StrId) -> Option<StrId> {
        let (x, y, s) = self.joins[join_place(a, b)];
        (x == a && y == b).then_some(s)
    }
    fn join(&mut self, a: StrId, b: StrId) -> StrId {
        let (la, lb) = (self.str_len(a), self.str_len(b));
        if la == 0 {
            return b;
        }
        if lb == 0 {
            return a;
        }
        if la + lb <= INLINE {
            if let (StrData::Flat(JsStr::Inline { len: x, buf: p }), StrData::Flat(JsStr::Inline { len: y, buf: q })) =
                (&self.strs[a.0].data, &self.strs[b.0].data)
            {
                let mut buf = *p;
                let (x, y) = (*x as usize, *y as usize);
                buf[x..x + y].copy_from_slice(&q[..y]);
                return self.new_str_entry(StrData::Flat(JsStr::Inline { len: (x + y) as u8, buf }));
            }
            let mut out = StrBuf::new();
            out.push_view(self.flat(a));
            out.push_view(self.flat(b));
            return self.new_str_entry(StrData::Flat(out.finish()));
        }
        self.new_str_entry(StrData::Rope { l: a, r: b, len: (la + lb) as u32 })
    }

    pub fn intern(&mut self, v: View) -> StrId {
        self.intern_hashed(v, v.hash())
    }
    fn probe(&self, v: View, hash: u32) -> Result<StrId, usize> {
        let mask = self.intern.len() - 1;
        let mut i = hash as usize & mask;
        loop {
            let id = self.intern[i];
            if id == NONE {
                return Err(i);
            }
            // An atom that died leaves its number here. The place can be free now or belong to another string.
            if let Some(e) = self.strs.items.get(id as usize)
                && e.hash == hash
                && e.atom == id
                && let StrData::Flat(s) = &e.data
                && s.view().eq(v)
            {
                return Ok(StrId(id));
            }
            i = (i + 1) & mask;
        }
    }
    /// The unique string of the name `s`, whose letters are also the bytes of `word`. The same few names make up most of
    /// a script, and one number is quicker to compare than a text.
    #[inline]
    pub fn intern_short(&mut self, word: u64, s: &[u8]) -> StrId {
        let place = (word.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize % WORDS;
        let (w, id) = self.words[place];
        if w == word {
            return StrId(id);
        }
        let id = self.intern(View::L(s));
        self.words[place] = (word, id.0);
        id
    }
    pub fn intern_hashed(&mut self, v: View, hash: u32) -> StrId {
        let slot = match self.probe(v, hash) {
            Ok(id) => {
                self.strs.revive(id.0);
                return id;
            }
            Err(slot) => slot,
        };
        let s = JsStr::from_view(v);
        self.charge(32 + s.heap_bytes());
        let id = self.strs.alloc(StrEntry { data: StrData::Flat(s), hash, atom: NONE });
        self.temp.push(Value::str(StrId(id)));
        self.add_atom(id, slot);
        StrId(id)
    }
    fn add_atom(&mut self, id: u32, slot: usize) {
        self.strs[id].atom = id;
        self.intern[slot] = id;
        self.interned += 1;
        if self.interned * 2 > self.intern.len() {
            self.rebuild_intern();
        }
    }
    /// Leaves out the atoms that died and makes the table as big as the others need.
    fn rebuild_intern(&mut self) {
        let live = self.strs.iter_used().filter(|(id, e)| e.atom == *id).count();
        let size = (live * 4).next_power_of_two().max(4096);
        let mut t = vec![NONE; size];
        self.interned = 0;
        for (id, e) in self.strs.iter_used() {
            if e.atom == id {
                let mut i = e.hash as usize & (size - 1);
                while t[i] != NONE {
                    i = (i + 1) & (size - 1);
                }
                t[i] = id;
                self.interned += 1;
            }
        }
        self.intern = t;
    }
    /// The unique string with the content of `s`.
    pub fn atom_of(&mut self, s: StrId) -> StrId {
        let e = &self.strs[s.0];
        if e.atom != NONE {
            return StrId(e.atom);
        }
        let js = self.str(s);
        let hash = js.view().hash();
        match self.probe(js.view(), hash) {
            Ok(id) => {
                self.strs.revive(id.0);
                self.strs[s.0].atom = id.0;
                self.temp.push(Value::str(id));
                id
            }
            Err(slot) => {
                self.strs[s.0].hash = hash;
                self.add_atom(s.0, slot);
                s
            }
        }
    }
    /// The key of a string that has already served as one, so it is interned and not a number.
    pub fn known_key(&self, s: StrId) -> Option<PropKey> {
        let (a, text) = (self.strs[s.0].atom, self.peek(s));
        // Numbers are keys of their own, and an interned string may still look like one.
        if a == NONE || text.len() > 0 && (48..58).contains(&text.at(0)) { None } else { Some(PropKey(a)) }
    }
    /// A property key from a string: an index when it is the canonical form of a number.
    pub fn key_of(&mut self, s: StrId) -> PropKey {
        let n = self.str_len(s);
        if (1..=10).contains(&n)
            && let Some(i) = parse_index(self.flat(s))
            && i <= PropKey::MAX_INDEX
        {
            return PropKey::index(i);
        }
        PropKey(self.atom_of(s).0)
    }
    pub fn key(&mut self, s: &str) -> PropKey {
        let js = JsStr::from(s);
        if let Some(i) = parse_index(js.view())
            && i <= PropKey::MAX_INDEX
        {
            return PropKey::index(i);
        }
        PropKey(self.intern(js.view()).0)
    }
    /// A key as the value that code sees: a string or a symbol.
    pub fn key_value(&mut self, k: PropKey) -> Value {
        match k.as_index() {
            Some(i) => Value::str(self.str_from(i.to_string())),
            None if self.is_symbol_key(k) => Value::sym(k.0),
            None => Value::str(StrId(k.0)),
        }
    }
    pub fn is_symbol_key(&self, k: PropKey) -> bool {
        k.as_atom().is_some_and(|a| matches!(self.strs[a].data, StrData::Symbol { .. }))
    }
    pub fn is_private_key(&self, k: PropKey) -> bool {
        k.as_atom().is_some_and(|a| matches!(self.strs[a].data, StrData::Symbol { private: true, .. }))
    }
    pub fn new_symbol(&mut self, desc: Option<StrId>, private: bool, registered: bool) -> Value {
        self.charge(32);
        let id = self.strs.alloc(StrEntry { data: StrData::Symbol { desc, private, registered }, hash: 0, atom: NONE });
        self.temp.push(Value::sym(id));
        Value::sym(id)
    }

    // ----- BigInt and environments -----

    pub fn new_big(&mut self, b: BigInt) -> Value {
        self.charge(32 + b.bytes());
        let v = Value::big(self.bigs.alloc(b));
        self.temp.push(v);
        v
    }
    pub fn new_env(&mut self, parent: u32, vars: Slots) -> u32 {
        self.charge(size_of::<Env>() + vars.heap_bytes());
        // An environment goes straight to a frame, so it needs no entry in the journal.
        self.envs.alloc(Env { parent, vars })
    }

    // ----- ukryte klasy -----

    /// The empty class of objects with the given prototype.
    pub fn root_shape(&mut self, proto: ObjId) -> u32 {
        if let Some(&s) = self.roots_by_proto.get(&proto) {
            return s;
        }
        if !proto.is_none() {
            self.objs[proto.0].flags |= Obj::IS_PROTO;
        }
        let table = self.tables.alloc(PropTable::dead());
        let s = self.shapes.alloc(Shape { proto, table, len: 0, dict: false, cached: false, holes: 0, trans: Trans::None });
        self.roots_by_proto.insert(proto, s);
        s
    }
    #[inline]
    pub fn find(&self, shape: u32, key: PropKey) -> Option<(u32, u8)> {
        let s = &self.shapes[shape];
        let t = &self.tables[s.table];
        let i = t.find(key, s.len)?;
        Some((i, t.props[i as usize].1))
    }
    /// The class after adding a property (only for classes that are not dictionaries).
    pub fn shape_add(&mut self, shape: u32, key: PropKey, flags: u8) -> u32 {
        let s = &self.shapes[shape];
        match &s.trans {
            Trans::One(k, f, to) if *k == key && *f == flags => return *to,
            Trans::Many(m) => {
                if let Some(&to) = m.get(&(key, flags)) {
                    return to;
                }
            }
            _ => {}
        }
        let (proto, mut table, len) = (s.proto, s.table, s.len);
        let t = &self.tables[table];
        if t.props.len() as u32 != len {
            // The chain branches: the new branch gets a copy of the beginning of the list.
            let mut nt = PropTable { props: t.props[..len as usize].to_vec(), index: None };
            nt.reindex();
            self.charge(64 + len as usize * 8);
            table = self.tables.alloc(nt);
        }
        self.tables[table].push(key, flags);
        self.charge(64);
        let to = self.shapes.alloc(Shape {
            proto,
            table,
            len: len + 1,
            dict: false,
            cached: false,
            holes: 0,
            trans: Trans::None,
        });
        let tr = &mut self.shapes[shape].trans;
        match tr {
            Trans::None => *tr = Trans::One(key, flags, to),
            Trans::One(k, f, s) => {
                let m = [((*k, *f), *s), ((key, flags), to)].into_iter().collect();
                *tr = Trans::Many(Box::new(m));
            }
            Trans::Many(m) => {
                m.insert((key, flags), to);
            }
        }
        to
    }
    /// The only field ever added to objects of this class, with the class it leads to.
    #[inline]
    pub fn next_field(&self, shape: u32) -> Option<(PropKey, u32)> {
        match self.shapes[shape].trans {
            Trans::One(k, WEC, to) if k.as_index().is_none() => Some((k, to)),
            _ => None,
        }
    }
    /// The class after adding an ordinary field, if the class can have it and does not have it yet.
    pub fn new_field(&mut self, shape: u32, key: PropKey) -> Option<u32> {
        let s = &self.shapes[shape];
        if key.as_index().is_some() || s.dict || s.len >= DICT_AT || self.find(shape, key).is_some() {
            return None;
        }
        Some(self.shape_add(shape, key, WEC))
    }
    /// The object's own dictionary class, ready for changes in place.
    pub fn make_dict(&mut self, o: ObjId) -> u32 {
        let shape = self.objs[o.0].shape;
        let s = &self.shapes[shape];
        if s.dict {
            return shape;
        }
        let mut t = PropTable { props: self.tables[s.table].props[..s.len as usize].to_vec(), index: None };
        t.reindex();
        let (proto, len) = (s.proto, s.len);
        self.charge(128 + len as usize * 8);
        let table = self.tables.alloc(t);
        let d = self.shapes.alloc(Shape { proto, table, len, dict: true, cached: false, holes: 0, trans: Trans::None });
        self.objs[o.0].shape = d;
        d
    }
    /// A change that makes the remembered places of fields invalid: the class gets a new number.
    fn dict_changed(&mut self, o: ObjId) -> u32 {
        let shape = self.make_dict(o);
        if !self.shapes[shape].cached {
            return shape;
        }
        let s = &mut self.shapes[shape];
        let fresh = Shape { cached: false, trans: Trans::None, ..*s };
        s.table = 0;
        s.len = 0;
        let d = self.shapes.alloc(fresh);
        self.objs[o.0].shape = d;
        d
    }
    /// Notes that the place of a field in this class went to a cache.
    #[inline]
    pub fn note_cached(&mut self, shape: u32) {
        if !self.shapes[shape].cached {
            self.shapes[shape].cached = true;
        }
    }
    #[inline]
    fn touch_proto(&mut self, o: ObjId) {
        if self.objs[o.0].flags & Obj::IS_PROTO != 0 {
            self.proto_epoch = self.proto_epoch.wrapping_add(1);
        }
    }
    /// Whether objects of this class have no properties and have this prototype.
    pub fn is_bare(&self, shape: u32, proto: ObjId) -> bool {
        let s = &self.shapes[shape];
        s.len == 0 && s.proto == proto
    }
    pub fn proto_of(&self, o: ObjId) -> ObjId {
        self.shapes[self.objs[o.0].shape].proto
    }
    /// Swaps the content of two objects. That one of them is a prototype follows from its number, not from the
    /// content.
    pub fn swap_objects(&mut self, a: ObjId, b: ObjId) {
        self.touch_proto(a);
        self.touch_proto(b);
        let [x, y] = [a, b].map(|o| std::mem::replace(&mut self.objs[o.0], Obj::dead()));
        let proto = (x.flags | y.flags) & Obj::IS_PROTO;
        self.objs[a.0] = Obj { flags: y.flags | proto, ..y };
        self.objs[b.0] = Obj { flags: x.flags | proto, ..x };
    }
    pub fn set_proto(&mut self, o: ObjId, proto: ObjId) {
        self.touch_proto(o);
        if !proto.is_none() {
            self.objs[proto.0].flags |= Obj::IS_PROTO;
        }
        let old = self.objs[o.0].shape;
        if self.shapes[old].dict {
            let d = self.dict_changed(o);
            self.shapes[d].proto = proto;
            return;
        }
        let mut s = self.root_shape(proto);
        let props = self.tables[self.shapes[old].table].props[..self.shapes[old].len as usize].to_vec();
        for (k, f) in props {
            s = self.shape_add(s, k, f);
        }
        self.objs[o.0].shape = s;
    }

    // ----- properties held in fields of the object -----

    /// Adds a property that the object does not have yet.
    pub fn add_prop(&mut self, o: ObjId, key: PropKey, v: Value, flags: u8) {
        self.touch_proto(o);
        let shape = self.objs[o.0].shape;
        let s = &self.shapes[shape];
        if s.dict || s.len >= DICT_AT {
            let d = self.make_dict(o);
            let table = self.shapes[d].table;
            self.tables[table].push(key, flags);
            // The class only gets one name more, so the others need no second look.
            if self.shapes.is_watched(d) {
                self.keep_key(key);
            }
            self.shapes.items[d as usize].len += 1;
            self.charge(24);
        } else {
            self.objs[o.0].shape = self.shape_add(shape, key, flags);
        }
        self.charge(8);
        self.store(o, v).slots.push(v);
    }
    pub fn set_prop_flags(&mut self, o: ObjId, slot: u32, flags: u8) {
        let shape = self.objs[o.0].shape;
        let s = &self.shapes[shape];
        if self.tables[s.table].props[slot as usize].1 == flags {
            return;
        }
        self.touch_proto(o);
        let d = self.dict_changed(o);
        let t = self.shapes[d].table;
        self.tables[t].props[slot as usize].1 = flags;
    }
    pub fn remove_prop(&mut self, o: ObjId, slot: u32) {
        self.touch_proto(o);
        let d = self.dict_changed(o);
        let table = self.shapes[d].table;
        let t = &mut self.tables[table];
        let slot = slot as usize;
        let key = std::mem::replace(&mut t.props[slot], (PropKey::NONE, 0)).0;
        if let Some(m) = &mut t.index {
            m.remove(&key);
        }
        self.objs[o.0].slots[slot] = Value::UNDEFINED;
        let s = &mut self.shapes[d];
        s.holes += 1;
        if s.holes > 8 && s.holes * 2 > s.len {
            // We make it dense: removed entries disappear together with their fields.
            let t = &mut self.tables[table];
            let slots = &mut self.objs[o.0].slots;
            let kept = t.props.iter().zip(slots.iter()).filter(|(p, _)| p.0 != PropKey::NONE);
            *slots = Slots::Many(kept.map(|(_, &v)| v).collect());
            t.props.retain(|p| p.0 != PropKey::NONE);
            t.reindex();
            s.len = t.props.len() as u32;
            s.holes = 0;
        }
    }
    /// Properties in the order of adding, with the number of the field.
    pub fn props(&self, o: ObjId) -> impl Iterator<Item = (u32, PropKey, u8)> + '_ {
        let s = &self.shapes[self.objs[o.0].shape];
        self.tables[s.table].props[..s.len as usize]
            .iter()
            .enumerate()
            .filter(|(_, p)| p.0 != PropKey::NONE)
            .map(|(i, p)| (i as u32, p.0, p.1))
    }

    /// The fields of an ordinary object whose own names are all enumerable strings that don't look like numbers, so
    /// they are already in the order in which scripts see them.
    /// An element of the object `arguments`, perhaps tied to a parameter.
    pub fn arg_value(&self, a: &ArgsData, i: usize) -> Value {
        match a.slots.get(i) {
            Some(&s) if s != u16::MAX => self.envs[a.env].vars[s as usize],
            _ => a.elems[i],
        }
    }
    /// The fields of an ordinary object, unless some were deleted or it serves as a dictionary.
    pub fn fields(&self, o: ObjId) -> Option<&[(PropKey, u8)]> {
        let ob = &self.objs[o.0];
        let s = &self.shapes[ob.shape];
        let known = matches!(ob.kind, Kind::Ordinary) && s.holes == 0 && !s.dict;
        known.then(|| &self.tables[s.table].props[..s.len as usize])
    }
    pub fn plain_fields(&self, o: ObjId) -> Option<&[(PropKey, u8)]> {
        let ob = &self.objs[o.0];
        let s = &self.shapes[ob.shape];
        if !matches!(ob.kind, Kind::Ordinary) || s.holes > 0 {
            return None;
        }
        let props = &self.tables[s.table].props[..s.len as usize];
        let plain = |&(k, flags): &(PropKey, u8)| {
            k.as_atom().is_some_and(|a| match &self.strs[a].data {
                StrData::Flat(s) => flags & E != 0 && (s.is_empty() || !(48..58).contains(&s.at(0))),
                _ => false,
            })
        };
        props.iter().all(plain).then_some(props)
    }

    // ----- obiekty -----

    #[inline]
    pub fn new_obj(&mut self, proto: ObjId, kind: Kind) -> ObjId {
        let shape = self.root_shape(proto);
        self.new_obj_shaped(shape, Slots::None, kind)
    }
    #[inline]
    pub fn new_obj_shaped(&mut self, shape: u32, slots: Slots, kind: Kind) -> ObjId {
        self.charge(64 + slots.heap_bytes() + kind.heap_bytes());
        let o = ObjId(self.objs.alloc(Obj { shape, flags: Obj::EXTENSIBLE, slots, kind }));
        self.temp.push(Value::obj(o));
        o
    }

    /// Adds an element at the end of an ordinary array, without asking its prototypes.
    #[inline]
    pub fn array_push(&mut self, o: ObjId, v: Value) {
        if let Kind::Array(a) = &mut self.store(o, v).kind {
            let cap = a.capacity();
            a.push(v);
            let grown = a.capacity() - cap;
            if grown > 0 {
                self.charge(grown * 8);
            }
        }
    }

    // ----- garbage collection -----

    pub fn is_marking(&self) -> bool {
        self.marker.is_some()
    }
    /// Access to an object for storing `v` in it. Everything else in it stays where it was or goes away. If the collector
    /// has already looked at the object, it only has to know about `v`, and not to look through the whole object again.
    #[inline(always)]
    pub fn store(&mut self, o: ObjId, v: Value) -> &mut Obj {
        let known = self.stored(o, v);
        self.objs.open(known)
    }
    /// The same in two parts, for places that need other parts of the heap at the same time.
    #[inline(always)]
    pub fn stored(&mut self, o: ObjId, v: Value) -> Known {
        if self.objs.watch {
            self.note_stored(o, v);
        }
        Known(o)
    }
    #[cold]
    #[inline(never)]
    fn note_stored(&mut self, o: ObjId, v: Value) {
        if self.objs.is_marked(o.0) {
            self.keep(v);
        }
    }
    /// Access to an object for moving things inside of it. It has to be looked at again only when the collector has seen
    /// a part of it: what moves from the rest to that part would be missed.
    pub fn shuffle(&mut self, o: ObjId) -> &mut Obj {
        if self.marker.as_ref().is_some_and(|m| m.parts.iter().any(|p| p.id == o.0)) {
            return &mut self.objs[o.0];
        }
        &mut self.objs.items[o.0 as usize]
    }
    /// Access to a weak map for removing entries and for adding this one.
    pub fn store_weak(&mut self, o: ObjId, entry: Option<(Value, Value)>) -> Known {
        if let Some(e) = entry
            && self.objs.is_watched(o.0)
            && let Some(m) = &mut self.marker
        {
            m.pending.push(e);
            self.charge(size_of_val(&e));
        }
        Known(o)
    }

    /// What a step has to do for the bytes allocated since the last one. It also gets its time.
    pub fn step_size(&mut self) -> usize {
        let new = self.debt.saturating_sub(self.last_step);
        self.last_step = self.debt;
        // A script that allocates faster than we mark must not take all the memory.
        let late = self.debt.saturating_sub(self.threshold);
        let (size, time) = if late > self.threshold * 2 + 16 * GC_MIN {
            (usize::MAX, None)
        } else if late > (self.threshold / 2).max(4 * GC_MIN) {
            (usize::MAX, Some(SLICE_TIME * 2))
        } else {
            ((new.max(STEP) * PACE).min(SLICE), Some(SLICE_TIME))
        };
        self.until = time.map(|t| Instant::now() + t);
        size
    }
    /// Frees a part of what the last collection found dead. `false`: there is nothing left.
    pub fn sweep_step(&mut self, size: usize) -> bool {
        const BATCH: usize = 64;
        let mut left = (size / 64 / size_of::<Obj>()).max(1);
        let mut any = false;
        while left > 0 {
            let words = left.min(BATCH);
            if !self.stale.is_empty() {
                self.clean_step();
            } else if !self.objs.unswept.is_empty() {
                self.objs.sweep(words);
            } else if !self.strs.unswept.is_empty() {
                self.strs.sweep(words);
            } else if !self.envs.unswept.is_empty() {
                self.envs.sweep(words);
            } else if !self.bigs.unswept.is_empty() {
                self.bigs.sweep(words);
            } else if self.roomy() {
                self.trim();
            } else {
                break;
            }
            any = true;
            left -= words;
            if self.until.is_some_and(|t| Instant::now() >= t) {
                break;
            }
        }
        if any {
            self.plan();
        }
        any
    }
    /// Whether the last collection has made memory free that can go back to the system.
    fn roomy(&self) -> bool {
        self.objs.roomy
            || self.strs.roomy
            || self.envs.roomy
            || self.bigs.roomy
            || self.shapes.roomy
            || self.tables.roomy
    }
    fn trim(&mut self) {
        if self.objs.roomy {
            self.objs.trim();
        } else if self.strs.roomy {
            self.strs.trim();
        } else if self.envs.roomy {
            self.envs.trim();
        } else if self.bigs.roomy {
            self.bigs.trim();
        } else if self.shapes.roomy {
            self.shapes.trim();
        } else {
            self.tables.trim();
        }
    }
    /// Removes entries with dead keys from a part of a weak map.
    fn clean_step(&mut self) {
        if let Some(part) = self.stale.last_mut() {
            let mut dead = Vec::new();
            let mut next = None;
            if let Kind::WeakMap(d) = &self.objs.items[part.id as usize].kind {
                next = d.part(part.at, PART, |k, _| {
                    if k.as_obj().is_some_and(|o| self.objs.is_dead(o.0)) || k.as_sym().is_some_and(|s| self.strs.is_dead(s)) {
                        dead.push(k);
                    }
                });
            }
            if let Kind::WeakMap(d) = &mut self.objs.items[part.id as usize].kind {
                for k in dead {
                    d.remove(&self.bigs, k);
                }
            }
            match next {
                Some(at) => part.at = at,
                None => drop(self.stale.pop()),
            }
        }
        if self.stale.is_empty() {
            self.objs.reuse();
            self.strs.reuse();
        }
    }
    /// Whether the last collection still has something to free.
    fn sweeping(&self) -> bool {
        !(self.objs.unswept.is_empty() && self.strs.unswept.is_empty() && self.envs.unswept.is_empty() && self.bigs.unswept.is_empty()) || self.roomy()
    }
    /// Whether it is time for the next step.
    pub fn is_due(&self) -> bool {
        let pays = || self.debt > GC_MIN.max(self.live_bytes / 4) && !self.is_marking() && !self.sweeping() && self.ended.elapsed() > self.cost * SHARE;
        self.debt > self.next_step || pays()
    }
    fn plan(&mut self) {
        self.next_step = if self.sweeping() || self.is_marking() {
            self.debt + STEP
        } else {
            self.threshold - self.threshold / PACE
        };
    }
    /// Abandons the marking in progress.
    pub fn forget_marking(&mut self) {
        self.marker = None;
    }

    /// Marks a part of everything reachable, `size` bytes of it, and begins a collection if there is none. `roots` adds
    /// the roots, and `more` what follows from the things already marked. Returns what is left to do after a finished
    /// collection. From then on places of dead entries can be used again.
    pub fn mark_step(&mut self, size: usize, roots: &Roots, more: &Roots) -> Option<Collected> {
        let mut m = match self.marker.take() {
            Some(m) => m,
            None => {
                self.start_marks(size != usize::MAX || self.until.is_some());
                Box::new(Marker::new(self.cycle, self.gc_count))
            }
        };
        m.limit = m.work().saturating_add(size);
        m.until = self.until;
        self.lend_marks(&mut m);
        let done = m.drain(self) && {
            // Everything known so far is marked. If looking again at the roots and at what has changed fits in this
            // step, then nothing can have changed in the meantime.
            for (list, new) in m.changed.iter_mut().zip([
                &mut self.objs.touched,
                &mut self.shapes.touched,
                &mut self.envs.touched,
                &mut self.strs.touched,
            ]) {
                list.append(new);
            }
            m.run(self, roots, more)
        };
        let all = (done && self.verify).then(|| self.mark_again(&m, roots, more));
        self.lend_marks(&mut m);
        if !done {
            self.marker = Some(m);
            self.plan();
            return None;
        }
        Some(self.finish(*m, all))
    }
    fn start_marks(&mut self, watch: bool) {
        while !self.stale.is_empty() {
            self.clean_step();
        }
        self.cycle += 1;
        self.objs.start_marks(watch);
        self.strs.start_marks(watch);
        self.bigs.start_marks(watch);
        self.envs.start_marks(watch);
        self.shapes.start_marks(watch);
    }
    /// Gives the bitmaps to the marker for the time of a step, so that the heap can be read while they are written,
    /// and takes them back.
    fn lend_marks(&mut self, m: &mut Marker) {
        std::mem::swap(&mut self.objs.marks, &mut m.objs);
        std::mem::swap(&mut self.strs.marks, &mut m.strs);
        std::mem::swap(&mut self.bigs.marks, &mut m.bigs);
        std::mem::swap(&mut self.envs.marks, &mut m.envs);
        std::mem::swap(&mut self.shapes.marks, &mut m.shapes);
    }
    /// Marks everything from the beginning in one go, to compare it with what the steps marked.
    fn mark_again(&mut self, m: &Marker, roots: &Roots, more: &Roots) -> Marker {
        self.cycle += 1;
        let mut all = Marker::new(self.cycle, self.gc_count);
        all.objs = vec![0; m.objs.len()];
        all.strs = vec![0; m.strs.len()];
        all.bigs = vec![0; m.bigs.len()];
        all.envs = vec![0; m.envs.len()];
        all.shapes = vec![0; m.shapes.len()];
        all.limit = usize::MAX;
        all.run(self, roots, more);
        all
    }
    fn check_marks(&self, all: &Marker) {
        for (name, all, some) in [
            ("object", &all.objs, &self.objs.marks),
            ("string", &all.strs, &self.strs.marks),
            ("bigint", &all.bigs, &self.bigs.marks),
            ("environment", &all.envs, &self.envs.marks),
            ("hidden class", &all.shapes, &self.shapes.marks),
        ] {
            let lost = all.iter().zip(some).position(|(a, b)| a & !b != 0);
            assert_eq!(lost.map(|w| w * 64), None, "a living {name} was not marked");
        }
    }

    /// Notes that compiled code remembers a place of a property. Code is looked through once in a collection. The object
    /// holding the value needs no mark: as long as the entry is valid, it is among the prototypes of the class.
    #[inline]
    pub(crate) fn remember(&mut self, ic: &std::cell::Cell<Ic>, to: Ic) {
        ic.set(to);
        if let Some(m) = &mut self.marker {
            m.late_shapes.extend([to.shape, to.next]);
        }
    }
    /// The same for the hidden class of an object literal.
    pub(crate) fn keep_shape(&mut self, s: u32) {
        if let Some(m) = &mut self.marker {
            m.late_shapes.push(s);
        }
    }
    /// The same for a value.
    pub(crate) fn keep(&mut self, v: Value) {
        let Some(m) = &mut self.marker else { return };
        if let Some(o) = v.as_obj().or(v.as_accessor()) {
            if self.objs.mark(o.0) {
                m.todo.push(o);
            }
        } else if let Some(s) = v.as_str().map(|s| s.0).or(v.as_sym()) {
            if self.strs.mark(s) {
                m.bytes += 32;
                m.todo.push(ObjId(s | STR_TAG));
            }
        } else if let Some(b) = v.as_big()
            && self.bigs.mark(b)
        {
            m.bytes += 32;
        }
    }
    pub(crate) fn keep_key(&mut self, k: PropKey) {
        if let Some(a) = k.as_atom() {
            self.keep(Value::str(StrId(a)));
        }
    }
    /// The same for a function that has just been compiled.
    pub(crate) fn keep_code(&mut self, t: &Rc<Template>) {
        if let Some(m) = &mut self.marker {
            m.templates.push(t.clone());
        }
    }

    /// What is left when everything alive has its mark.
    /// `all`: a second marking to compare with, right before anything gets freed.
    fn finish(&mut self, m: Marker, all: Option<Marker>) -> Collected {
        let Marker { bytes, weak_maps, weak_refs, realms, .. } = m;
        self.gc_count += 1;
        self.live_bytes = bytes;
        self.digits.fill((0, NONE));
        self.words.fill((0, NONE));
        self.joins.fill(NO_JOIN);
        // Marks have served; what the collector itself changes from here on is no news to it.
        self.objs.watch = false;
        let mut registries = Vec::new();
        for r in weak_refs {
            let live = |v: Value| self.is_marked(v);
            match &self.objs[r.0].kind {
                Kind::WeakRef(v) if !live(*v) => self.objs[r.0].kind = Kind::WeakRef(Value::UNDEFINED),
                Kind::Registry(d) if d.cells.iter().any(|c| !c.dead && !live(c.target)) => {
                    let dead: Vec<bool> = d.cells.iter().map(|c| c.dead || !live(c.target)).collect();
                    let tokens: Vec<bool> = d.cells.iter().map(|c| !live(c.token)).collect();
                    if let Kind::Registry(d) = &mut self.objs[r.0].kind {
                        for (i, c) in d.cells.iter_mut().enumerate() {
                            c.dead = dead[i];
                            if dead[i] {
                                c.target = Value::UNDEFINED;
                            }
                            if tokens[i] {
                                c.token = Value::UNDEFINED;
                            }
                        }
                    }
                    registries.push(r);
                }
                Kind::Registry(d) if d.cells.iter().any(|c| !live(c.token)) => {
                    let tokens: Vec<bool> = d.cells.iter().map(|c| !live(c.token)).collect();
                    if let Kind::Registry(d) = &mut self.objs[r.0].kind {
                        for (c, dead) in d.cells.iter_mut().zip(tokens) {
                            if dead {
                                c.token = Value::UNDEFINED;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(all) = all {
            self.check_marks(&all);
        }
        self.sweep_shapes();
        self.objs.start_sweep();
        self.strs.start_sweep();
        self.bigs.start_sweep();
        self.envs.start_sweep();
        self.bigs.reuse();
        self.envs.reuse();
        self.stale = weak_maps.into_iter().map(|o| Part { what: What::Weak, id: o.0, at: 0 }).collect();
        // As long as this lasts, new entries go to the end of the tables and make them grow. So all but the biggest maps
        // are done at once, except in tests of the engine.
        let now = Instant::now();
        let end = if self.verify { Some(now) } else { self.until.map(|t| t.max(now) + SLICE_TIME / 2) };
        loop {
            self.clean_step();
            if self.stale.is_empty() || end.is_some_and(|t| Instant::now() >= t) {
                break;
            }
        }
        self.debt = 0;
        self.last_step = 0;
        self.threshold = GC_MIN.max(self.live_bytes);
        self.cost = std::mem::take(&mut self.spent);
        self.ended = Instant::now();
        self.plan();
        Collected { registries, realms }
    }

    /// Whether the value stands for something in the heap, dead or alive. Numbers that were never values may be asked about.
    pub fn holds(&self, v: Value) -> bool {
        match (v.as_obj(), v.as_str(), v.as_sym(), v.as_big()) {
            (Some(o), ..) => has(&self.objs.used, o.0),
            (_, Some(s), ..) => has(&self.strs.used, s.0),
            (_, _, Some(s), _) => has(&self.strs.used, s),
            (_, _, _, Some(b)) => has(&self.bigs.used, b),
            _ => false,
        }
    }
    /// How much more memory there may be before scripts are stopped for it.
    pub fn room(&self) -> usize {
        (self.limit - self.limit / 16).saturating_sub(self.live_bytes + self.debt + self.outside.load(Relaxed))
    }
    pub fn is_marked(&self, v: Value) -> bool {
        match (v.as_obj(), v.as_sym()) {
            (Some(o), _) => self.objs.is_marked(o.0),
            (_, Some(s)) => self.strs.is_marked(s),
            _ => true,
        }
    }

    fn sweep_shapes(&mut self) {
        self.tables.start_marks(false);
        // Classes: dead ones disappear from the transitions of their parents, and tables live as long as a live class
        // has them.
        let shapes = &mut self.shapes;
        for i in 0..shapes.items.len() {
            if !shapes.is_marked(i as u32) {
                continue;
            }
            self.tables.mark(shapes.items[i].table);
            let marks = &shapes.marks;
            let live = |s: u32| marks[s as usize / 64] & 1 << (s % 64) != 0;
            let tr = &mut shapes.items[i].trans;
            match tr {
                Trans::One(_, _, s) if !live(*s) => *tr = Trans::None,
                Trans::Many(m) => m.retain(|_, s| live(*s)),
                _ => {}
            }
        }
        self.roots_by_proto.retain(|_, s| self.shapes.is_marked(*s));
        self.shapes.start_sweep();
        self.tables.start_sweep();
        self.shapes.reuse();
        self.tables.reuse();
        self.shapes.sweep(usize::MAX);
        self.tables.sweep(usize::MAX);
    }

    pub fn stats(&self) -> HeapStats {
        HeapStats {
            objects: self.objs.live(),
            strings: self.strs.live(),
            shapes: self.shapes.live(),
            envs: self.envs.live(),
            bytes: self.live_bytes + self.debt,
            collections: self.gc_count,
        }
    }
}

/// The state of the heap for measurements.
#[derive(Debug, Clone, Copy)]
pub struct HeapStats {
    pub objects: usize,
    pub strings: usize,
    pub shapes: usize,
    pub envs: usize,
    /// Estimated memory of live data and fresh allocations.
    pub bytes: usize,
    pub collections: u32,
}

/// Reports roots to a marker.
pub type Roots<'a> = dyn Fn(&mut Marker, &Heap) + 'a;

/// What a finished collection leaves to the engine.
pub struct Collected {
    /// Registries with a dead target.
    pub registries: Vec<ObjId>,
    /// Which realms are alive.
    pub realms: Vec<bool>,
}

/// The state of marking. It holds the bitmaps for the time of a step, so that the heap can be read while marks are
/// written. The host gets it in `trace` and reports its values with it.
pub struct Marker {
    /// The number of this marking, for things outside of the tables, which hold the mark themselves.
    pub(crate) gc_id: u32,
    /// The number of collections finished before.
    pub(crate) gc_count: u32,
    todo: Vec<ObjId>,
    pub(crate) templates: Vec<Rc<Template>>,
    /// Long lists looked through in parts.
    parts: Vec<Part>,
    /// Weak maps that have not been looked through yet.
    weak: Vec<Part>,
    /// Entries of weak maps whose keys had no mark. A key that gets one keeps its value alive.
    pending: Vec<(Value, Value)>,
    /// Objects, classes, environments and strings that changed after they had been looked through. They go last,
    /// because they can change again.
    changed: [Vec<u32>; 4],
    /// Classes that compiled code remembered since the last look at the roots.
    late_shapes: Vec<u32>,
    weak_maps: Vec<ObjId>,
    weak_refs: Vec<ObjId>,
    objs: Vec<u64>,
    strs: Vec<u64>,
    bigs: Vec<u64>,
    envs: Vec<u64>,
    shapes: Vec<u64>,
    /// How many names of each property table are marked. Classes of one chain share a table.
    names: Vec<u32>,
    /// Realms of marked functions and host objects.
    realms: Vec<bool>,
    pub(crate) bytes: usize,
    /// Bytes looked through that `bytes` doesn't count: once more, or in parts.
    repeated: usize,
    /// Bytes that `bytes` counts and that have not been looked through, because they wait among `parts`.
    put_off: usize,
    /// The work and the time at which the step ends, and how many things it has looked at.
    limit: usize,
    until: Option<Instant>,
    looked: u32,
}

/// A long list and the place where the next look at it begins.
struct Part {
    what: What,
    /// The number of the object or class.
    id: u32,
    at: u32,
}
#[derive(Clone, Copy, PartialEq)]
enum What {
    Fields,
    Elements,
    /// A map or a set. The place is the number of an entry, which stays the same when the table becomes dense.
    Table,
    Weak,
    /// The names of a dictionary class.
    Names,
}

/// Numbers put off for looking through, shared by strings and environments.
const STR_TAG: u32 = 1 << 31;

impl Marker {
    fn new(gc_id: u32, gc_count: u32) -> Marker {
        Marker {
            gc_id,
            gc_count,
            todo: Vec::new(),
            templates: Vec::new(),
            parts: Vec::new(),
            weak: Vec::new(),
            pending: Vec::new(),
            changed: Default::default(),
            late_shapes: Vec::new(),
            weak_maps: Vec::new(),
            weak_refs: Vec::new(),
            objs: Vec::new(),
            strs: Vec::new(),
            bigs: Vec::new(),
            envs: Vec::new(),
            shapes: Vec::new(),
            names: Vec::new(),
            realms: Vec::new(),
            bytes: 0,
            repeated: 0,
            put_off: 0,
            limit: 0,
            until: None,
            looked: 0,
        }
    }
    fn work(&self) -> usize {
        self.bytes + self.repeated - self.put_off
    }
    /// Whether the step may look at one more thing.
    #[inline]
    fn may_go_on(&mut self) -> bool {
        self.looked = self.looked.wrapping_add(1);
        if self.looked % 64 == 0 && self.until.is_some_and(|t| Instant::now() >= t) {
            self.limit = 0;
        }
        self.work() < self.limit
    }
    /// Marks everything reachable at this moment. `false`: it is more than fits in this step.
    fn run(&mut self, h: &Heap, roots: &Roots, more: &Roots) -> bool {
        (0..(atoms::NAMES.len() + atoms::SYMBOLS.len()) as u32).for_each(|i| self.str(i));
        h.temp.iter().for_each(|&v| self.value(v));
        h.chars.iter().filter(|&&c| c != NONE).for_each(|&c| self.str(c));
        std::mem::take(&mut self.late_shapes).into_iter().for_each(|s| self.shape(s, h));
        // The stack is work, but it takes no memory of the heap.
        let before = self.bytes;
        roots(self, h);
        self.repeated += self.bytes - before;
        self.bytes = before;
        loop {
            if !self.drain(h) {
                return false;
            }
            // Weak maps: a value lives when the map and the key do. We repeat until nothing changes.
            let mut pending = std::mem::take(&mut self.pending);
            pending.retain(|e| {
                let live = self.is_live(e.0);
                if live {
                    self.value(e.1);
                }
                !live
            });
            self.pending = pending;
            more(self, h);
            if !self.has_new() {
                return true;
            }
        }
    }
    /// Looks at an entry that changed after it had been marked. `false`: there is none.
    fn look_again(&mut self, h: &Heap) -> bool {
        let Some(what) = self.changed.iter().position(|l| !l.is_empty()) else { return false };
        let Some(i) = self.changed[what].pop() else { return false };
        let before = self.bytes;
        match what {
            0 if set(&mut self.objs, i) => self.look_at(ObjId(i), h, false),
            0 => {}
            1 => self.shape(i, h),
            2 => self.env(i, h),
            _ => self.str(i),
        }
        self.repeated += self.bytes - before;
        self.bytes = before;
        true
    }
    /// Marks what is in a list of an object, at once or in parts.
    fn list(&mut self, what: What, o: ObjId, vs: &[Value]) {
        if vs.len() > PART { self.put_off(what, o.0, vs.len() * 8) } else { self.values(vs) }
    }
    /// Leaves something long for later. Its size is already in `bytes`.
    #[cold]
    fn put_off(&mut self, what: What, id: u32, bytes: usize) {
        // After a change it has to be looked through from the beginning.
        self.parts.retain(|p| p.id != id || p.what != what);
        self.parts.push(Part { what, id, at: 0 });
        self.put_off += bytes;
    }
    /// Looks through a part of something long. Returns where the next one begins.
    fn look_at_part(&mut self, p: &Part, h: &Heap) -> Option<u32> {
        let from = p.at as usize;
        let part = |vs: &'_ [Value]| -> std::ops::Range<usize> { from.min(vs.len())..(from + PART).min(vs.len()) };
        let len = match p.what {
            What::Fields => {
                let vs = &h.objs[p.id].slots;
                self.values(&vs[part(vs)]);
                vs.len()
            }
            What::Elements => {
                let Kind::Array(vs) = &h.objs[p.id].kind else { return None };
                self.values(&vs[part(vs)]);
                vs.len()
            }
            What::Names => {
                let s = &h.shapes[p.id];
                let props = &h.tables[s.table].props[..s.len as usize];
                props.iter().skip(from).take(PART).for_each(|p| self.key(p.0));
                self.repeated += PART * 16;
                props.len()
            }
            What::Table => {
                let (Kind::Map(t) | Kind::Set(t)) = &h.objs[p.id].kind else { return None };
                self.repeated += PART * 24;
                return t.part(p.at, PART, |k, v| {
                    self.value(k);
                    self.value(v);
                });
            }
            What::Weak => {
                let Kind::WeakMap(t) = &h.objs[p.id].kind else { return None };
                self.repeated += PART.min(t.len()) * 24;
                return t.part(p.at, PART, |k, v| {
                    if self.is_live(k) {
                        self.value(v);
                    } else if !self.is_live(v) {
                        self.pending.push((k, v));
                    }
                });
            }
        };
        self.repeated += PART * 8;
        (from + PART < len).then_some(p.at + PART as u32)
    }
    #[inline]
    pub(crate) fn realm(&mut self, r: usize) {
        if r >= self.realms.len() {
            self.realms.resize(r + 1, false);
        }
        self.realms[r] = true;
    }
    pub(crate) fn has_realm(&self, r: usize) -> bool {
        self.realms.get(r) == Some(&true)
    }
    pub fn value(&mut self, v: Value) {
        if let Some(o) = v.as_obj().or(v.as_accessor()) {
            self.obj(o);
        } else if let Some(s) = v.as_str() {
            self.str(s.0);
        } else if let Some(s) = v.as_sym() {
            self.str(s);
        } else if let Some(b) = v.as_big()
            && set(&mut self.bigs, b)
        {
            self.bytes += 32;
        }
    }
    /// Marks what is in the list. Its memory is counted with the object that has it, see `heap_bytes`.
    pub fn values(&mut self, vs: &[Value]) {
        vs.iter().for_each(|&v| self.value(v));
    }
    pub fn obj(&mut self, o: ObjId) {
        if !o.is_none() && set(&mut self.objs, o.0) {
            self.todo.push(o);
        }
    }
    pub fn str(&mut self, s: u32) {
        if set(&mut self.strs, s) {
            self.bytes += 32;
            // Joined strings, descriptions of symbols and links to unique strings are looked through by `drain`.
            self.todo.push(ObjId(s | STR_TAG));
        }
    }
    pub fn key(&mut self, k: PropKey) {
        if let Some(a) = k.as_atom()
            && k != PropKey::NONE
        {
            self.str(a);
        }
    }
    pub fn shape(&mut self, s: u32, h: &Heap) {
        if s != NONE && set(&mut self.shapes, s) {
            let sh = &h.shapes[s];
            self.obj(sh.proto);
            self.bytes += 48;
            let props = &h.tables[sh.table].props;
            let len = sh.len as usize;
            if sh.dict {
                // Names of a dictionary can change places, so all are looked at.
                self.bytes += len * 24;
                if len > PART {
                    return self.put_off(What::Names, s, len * 24);
                }
                return props[..len].iter().for_each(|p| self.key(p.0));
            }
            let t = sh.table as usize;
            if t >= self.names.len() {
                self.names.resize(t + 1, 0);
            }
            let known = self.names[t] as usize;
            if len > known {
                self.names[t] = sh.len;
                props[known..len].iter().for_each(|p| self.key(p.0));
            }
        }
    }
    pub fn env(&mut self, mut e: u32, h: &Heap) {
        while e != NONE && set(&mut self.envs, e) {
            let env = &h.envs[e];
            self.bytes += 48;
            self.bytes += env.vars.heap_bytes();
            env.vars.iter().for_each(|&v| self.value(v));
            e = env.parent;
        }
    }
    /// Whether there is something marked and not looked through yet.
    fn has_new(&self) -> bool {
        !self.todo.is_empty() || !self.templates.is_empty()
    }
    pub fn is_live(&self, v: Value) -> bool {
        match (v.as_obj(), v.as_sym(), v.as_str(), v.as_big()) {
            (Some(o), ..) => has(&self.objs, o.0),
            (_, Some(s), ..) => has(&self.strs, s),
            (_, _, Some(s), _) => has(&self.strs, s.0),
            (_, _, _, Some(b)) => has(&self.bigs, b),
            _ => true,
        }
    }
    /// Looks through what is marked and what follows from it. `false`: the step ended before that.
    fn drain(&mut self, h: &Heap) -> bool {
        loop {
            if let Some(o) = self.todo.pop() {
                if o.0 & STR_TAG != 0 {
                    self.look_at_str(&h.strs[o.0 & !STR_TAG]);
                } else {
                    self.look_at(o, h, true);
                }
            } else if let Some(t) = self.templates.pop() {
                t.look_inside(self, h);
            } else if let Some(mut p) = self.parts.pop() {
                if let Some(at) = self.look_at_part(&p, h) {
                    p.at = at;
                    self.parts.push(p);
                }
            } else if let Some(mut p) = self.weak.pop() {
                if let Some(at) = self.look_at_part(&p, h) {
                    p.at = at;
                    self.weak.push(p);
                }
            } else if !self.look_again(h) {
                return true;
            }
            if !self.may_go_on() {
                return self.is_done();
            }
        }
    }
    fn is_done(&self) -> bool {
        !self.has_new() && self.parts.is_empty() && self.weak.is_empty() && self.changed.iter().all(|l| l.is_empty())
    }
    fn look_at_str(&mut self, e: &StrEntry) {
        match &e.data {
            StrData::Flat(s) => self.bytes += s.heap_bytes(),
            StrData::Rope { l, r, .. } => {
                self.str(l.0);
                self.str(r.0);
            }
            StrData::Symbol { desc, .. } => {
                if let Some(d) = desc {
                    self.str(d.0);
                }
            }
        }
        if e.atom != NONE {
            self.str(e.atom);
        }
    }
    fn look_at(&mut self, o: ObjId, h: &Heap, first: bool) {
        let obj = &h.objs[o.0];
        self.bytes += 64 + obj.slots.heap_bytes();
        self.shape(obj.shape, h);
        self.list(What::Fields, o, &obj.slots);
        match &obj.kind {
            Kind::Array(v) => {
                self.bytes += v.capacity() * 8;
                self.list(What::Elements, o, v);
            }
            Kind::Map(t) | Kind::Set(t) if t.len() > PART => {
                self.bytes += t.bytes();
                self.put_off(What::Table, o.0, t.bytes());
            }
            Kind::WeakMap(d) => {
                self.bytes += d.bytes();
                if first {
                    self.weak_maps.push(o);
                    self.weak.push(Part { what: What::Weak, id: o.0, at: 0 });
                }
            }
            Kind::WeakRef(_) if first => self.weak_refs.push(o),
            Kind::Registry(d) => {
                if first {
                    self.weak_refs.push(o);
                }
                self.value(d.callback);
                for c in &d.cells {
                    self.value(c.held);
                }
            }
            k => {
                self.bytes += k.heap_bytes();
                k.trace(self, h);
            }
        }
    }
}

/// The canonical form of an index 0..=2^32-2 (without leading zeros).
pub fn parse_index(v: View) -> Option<u32> {
    let n = v.len();
    if n == 0 || n > 10 || (n > 1 && v.at(0) == b'0' as u16) {
        return None;
    }
    let mut r = 0u64;
    for c in v.iter() {
        if !(48..58).contains(&c) {
            return None;
        }
        r = r * 10 + (c - 48) as u64;
    }
    (r < u32::MAX as u64).then_some(r as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page that allocates little by little gets a collection before its heap doubles, but only when that is cheap.
    #[test]
    fn a_collection_starts_early_when_it_pays() {
        let mut h = Heap::new();
        (h.live_bytes, h.threshold, h.cost) = (100 << 20, 100 << 20, Duration::from_millis(100));
        h.plan();
        let mut due = |debt: usize, seconds: u64| {
            (h.debt, h.ended) = (debt << 20, Instant::now() - Duration::from_secs(seconds));
            h.is_due()
        };
        assert!(due(30, 10), "a hundredth of the time for a quarter of the heap");
        assert!(!due(30, 2), "a twentieth of the time is too much");
        assert!(!due(20, 60), "too little to free");
        assert!(due(95, 0), "the heap has almost doubled");
    }
}
