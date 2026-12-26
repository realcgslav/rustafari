//! What the first parse of a script learned about its functions, and the same for the next visit.
//!
//! With a table the parser skips a function without reading it. Once a page is at rest, whatever sits inside functions
//! that never ran is left out: nobody will ask about it, and if they do, that one function is read as if for the first
//! time. The bytes may come from a damaged file, so [`FnTable::unpack`] believes nothing that could lead out of the
//! source. Whether the table belongs to the source is for the host to know.

use crate::heap::{FxMap, Heap};
use crate::string::JsStr;
use crate::value::PropKey;

#[derive(Clone, Copy, Debug)]
pub struct FnInfo {
    pub head: u32,
    pub end: u32,
    pub free: u32,
    pub nfree: u32,
    pub length: u32,
    pub flags: u16,
}
pub const F_ASYNC: u16 = 1;
pub const F_GEN: u16 = 2;
pub const F_STRICT: u16 = 4;
pub const F_ARROW: u16 = 8;
pub const F_EVAL: u16 = 16;
/// Read together with the function around it, so never skipped.
pub const F_EAGER: u16 = 32;
/// Compiled at its first call.
pub const F_RAN: u16 = 64;
/// Came from an earlier visit.
const F_OLD: u16 = 128;
/// What describes the function itself.
const F_KEPT: u16 = F_ASYNC | F_GEN | F_STRICT | F_ARROW | F_EVAL;

/// Functions in the order of their beginnings, with the names each takes from outside.
#[derive(Default, Debug)]
pub struct FnTable {
    pub infos: Vec<FnInfo>,
    pub free: Vec<PropKey>,
}

impl FnTable {
    fn at(&self, head: u32) -> Result<usize, usize> {
        self.infos.binary_search_by_key(&head, |i| i.head)
    }
    pub fn get(&self, head: u32) -> Option<&FnInfo> {
        self.at(head).ok().map(|i| &self.infos[i])
    }
    pub fn names(&self, i: &FnInfo) -> &[PropKey] {
        &self.free[i.free as usize..(i.free + i.nfree) as usize]
    }
    pub fn bytes(&self) -> usize {
        self.infos.len() * size_of::<FnInfo>() + self.free.len() * size_of::<PropKey>()
    }
    /// Sorts what the parser left in the order in which functions end, and closes the gaps in the lists of names.
    pub fn settle(&mut self) {
        self.infos.sort_unstable_by_key(|i| i.head);
        self.infos.shrink_to_fit();
        let mut free = Vec::with_capacity(self.infos.iter().map(|i| i.nfree as usize).sum());
        for i in &mut self.infos {
            let at = free.len() as u32;
            free.extend_from_slice(&self.free[i.free as usize..(i.free + i.nfree) as usize]);
            i.free = at;
        }
        self.free = free;
    }
    /// The function at `head` was compiled, and `more` is what was found inside of it for the first time.
    pub fn ran(&mut self, head: u32, more: FnTable) {
        if let Ok(i) = self.at(head) {
            self.infos[i].flags |= F_RAN;
        }
        if !more.infos.is_empty() {
            self.join(more);
        }
    }
    pub fn join(&mut self, more: FnTable) {
        let from = self.free.len() as u32;
        self.free.extend(more.free);
        self.infos.extend(more.infos.into_iter().map(|i| FnInfo { free: i.free + from, ..i }));
        // Two sorted runs, which the stable sort only merges.
        self.infos.sort_by_key(|i| i.head);
    }

    /// Forgets what sits inside functions that never ran. If one of them does, it is read as if for the first time.
    pub fn trim(&mut self) {
        // Ends of the functions around, and whether what sits right inside of them is needed.
        let mut around: Vec<(u32, bool)> = Vec::new();
        self.infos.retain(|i| {
            while around.last().is_some_and(|a| a.0 <= i.head) {
                around.pop();
            }
            let needed = around.last().is_none_or(|a| a.1) || i.flags & F_OLD != 0;
            around.push((i.end, i.flags & F_RAN != 0 || needed && i.flags & F_EAGER != 0));
            needed
        });
        self.settle();
    }

    /// The table for the next visit, or `None` when it would say hardly more than the one this visit began with.
    /// Without what [`FnTable::trim`] drops it is many times smaller.
    pub fn pack(&self, heap: &Heap) -> Option<Vec<u8>> {
        // Functions read together with those around them are never looked up.
        let kept: Vec<&FnInfo> = self.infos.iter().filter(|i| i.flags & F_EAGER == 0).collect();
        if kept.iter().filter(|i| i.flags & F_OLD == 0).count() * 16 <= kept.len() {
            return None;
        }
        let mut numbers: FxMap<PropKey, u32> = FxMap::default();
        let mut names: Vec<(PropKey, u32)> = Vec::new();
        for &k in kept.iter().flat_map(|i| self.names(i)) {
            let n = *numbers.entry(k).or_insert_with(|| {
                names.push((k, 0));
                names.len() as u32 - 1
            });
            names[n as usize].1 += 1;
        }
        // The most frequent names get the shortest numbers.
        names.sort_by_key(|n| std::cmp::Reverse(n.1));
        let mut out = Vec::new();
        put(&mut out, names.len() as u32);
        for (n, (k, _)) in names.iter().enumerate() {
            numbers.insert(*k, n as u32);
            let text = heap.peek(k.as_atom().map(crate::value::StrId)?).to_utf8();
            put(&mut out, text.len() as u32);
            out.extend(text.as_bytes());
        }
        let mut last = 0;
        for i in kept {
            put(&mut out, i.head - last);
            last = i.head;
            put(&mut out, i.end - i.head);
            put(&mut out, (i.flags & F_KEPT) as u32);
            put(&mut out, i.length);
            put(&mut out, i.nfree);
            self.names(i).iter().for_each(|k| put(&mut out, numbers[k]));
        }
        Some(out)
    }

    /// Reads what [`FnTable::pack`] wrote. `None`: this is no table of the source `src`.
    pub fn unpack(mut b: &[u8], src: &[u8], heap: &mut Heap) -> Option<FnTable> {
        let n = take(&mut b)?;
        let mut names = Vec::new();
        for _ in 0..n {
            let len = take(&mut b)? as usize;
            let (text, rest) = b.split_at_checked(len)?;
            b = rest;
            let id = heap.intern(JsStr::from(std::str::from_utf8(text).ok()?).view());
            names.push(PropKey(id.0));
        }
        let inside = |at: u32| src.get(at as usize).is_none_or(|c| c & 0xc0 != 0x80);
        let mut t = FnTable::default();
        let mut around: Vec<u32> = Vec::new();
        let mut head = 0u32;
        while !b.is_empty() {
            let step = take(&mut b)?;
            head = head.checked_add(step)?;
            let end = head.checked_add(take(&mut b)?)?;
            while around.last().is_some_and(|&a| a <= head) {
                around.pop();
            }
            if step == 0 && !t.infos.is_empty() || end <= head || end as usize > src.len() || !inside(head) || !inside(end) || around.last().is_some_and(|&a| end > a) {
                return None;
            }
            around.push(end);
            let flags = u16::try_from(take(&mut b)?).ok().filter(|f| f & !F_KEPT == 0)? | F_OLD;
            let length = take(&mut b)?;
            let nfree = take(&mut b)?;
            let free = t.free.len() as u32;
            for _ in 0..nfree {
                t.free.push(*names.get(take(&mut b)? as usize)?);
            }
            t.infos.push(FnInfo { head, end, free, nfree, length, flags });
        }
        t.infos.shrink_to_fit();
        t.free.shrink_to_fit();
        Some(t)
    }
}

/// Seven bits in a byte, the lowest first.
fn put(out: &mut Vec<u8>, mut n: u32) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn take(b: &mut &[u8]) -> Option<u32> {
    let mut n = 0u64;
    for shift in (0..35).step_by(7) {
        let (&c, rest) = b.split_first()?;
        *b = rest;
        n |= ((c & 127) as u64) << shift;
        if c < 128 {
            return u32::try_from(n).ok();
        }
    }
    None
}
