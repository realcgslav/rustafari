//! Which parts of a file its first page needs, while the rest is still on its way.
//!
//! Others let the parser stop at missing data and go on later, which every function of it then has to survive. Here the file is
//! opened from the start on what is there, with zeros for the rest. A walk over everything that the page leads to then says what
//! is missing, all of it at once, so that a round to the server brings as much as it can.
//!
//! The parser refuses a file without a root and pages. So for the walk the file gets an addition at its end, as any program may
//! make one, with a root and a page of its own. Then it always opens, and every other object can be had by its number.
//!
//! The file that is painted gets an addition as well: its root knows only the first page. Once the parser looks for an object in a
//! gap it takes the tables for damaged and guesses, and a guess had once lost a letter. This way it never looks into one.

use hayro_interpret::hayro_syntax::{
    Pdf,
    object::{Array, Dict, MaybeRef, Name, Object, ObjectIdentifier, Stream},
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt::Write,
    ops::Range,
    sync::Arc,
};

/// Things a page or a note on it leads to that it isn't painted with, among them all other pages. Elsewhere the same keys may be the
/// names of letters or pictures: a font lost its `A` that way.
const ELSEWHERE: [&[u8]; 13] = [b"Parent", b"P", b"Dest", b"A", b"AA", b"B", b"D", b"Popup", b"IRT", b"Metadata", b"PieceInfo", b"Thumb", b"Next"];
/// More objects than this and it is quicker to wait.
const MOST: usize = 20_000;
/// How much of a table to ask for when its end isn't known.
const TABLE: usize = 64 << 10;

/// The parts of a file that are missing. None of them means that nobody knows what is, and only the whole file will do.
pub type Missing = Vec<Range<usize>>;

/// A file with zeros where nothing has come yet.
pub struct Early {
    file: Arc<Vec<u8>>,
    /// What has come, in order and joined.
    parts: Vec<Range<usize>>,
}

/// The number of the root in the addition. Its pages come after it.
const OWN: usize = 8_000_000;

impl Early {
    pub fn new(len: usize) -> Early {
        Early { file: Arc::new(vec![0; len]), parts: vec![] }
    }

    /// Takes a part that has come.
    pub fn put(&mut self, at: usize, d: &[u8]) {
        let end = self.file.len().min(at.saturating_add(d.len()));
        if at >= end {
            return;
        }
        Arc::make_mut(&mut self.file)[at..end].copy_from_slice(&d[..end - at]);
        self.parts.push(at..end);
        self.parts = join(std::mem::take(&mut self.parts), 0);
    }

    /// The file as far as it is here, once its first page can be painted, and how many pages it says it has.
    pub fn open(&mut self) -> Result<(Pdf, usize), Missing> {
        let len = self.file.len();
        let end = self.from(len.saturating_sub(1024))?;
        let at = end.windows(9).rposition(|w| w == b"startxref").ok_or(vec![])? + 9;
        let start = number(&mut &end[at..]).filter(|&s| s < len).ok_or(vec![])?;
        self.add(start, ["/Type/Page/MediaBox[0 0 9 9]"], &format!("/Kids[{} 0 R]", OWN + 2), "", "");
        let walked = Pdf::new(self.file.clone()).map_err(|_| vec![]).and_then(|p| self.walk(&p, start, len));
        Arc::make_mut(&mut self.file).truncate(len);
        let first = walked?;
        self.add(start, [], &first.pages, &first.root, &first.trailer);
        let pdf = Pdf::new(self.file.clone()).ok().filter(|p| !p.pages().is_empty());
        if pdf.is_none() {
            Arc::make_mut(&mut self.file).truncate(len);
        }
        Ok((pdf.ok_or(vec![])?, first.count))
    }

    /// Adds a root and pages of our own to the end of the file, and what else they need.
    fn add<const N: usize>(&mut self, start: usize, more: [&str; N], pages: &str, root: &str, trailer: &str) {
        let file = Arc::make_mut(&mut self.file);
        let own = [format!("/Type/Catalog/Pages {} 0 R{root}", OWN + 1), format!("/Type/Pages/Count 1{pages}")];
        let mut table = String::new();
        for (i, o) in own.iter().map(String::as_str).chain(more).enumerate() {
            _ = write!(table, "{:010} 00000 n \n", file.len() + 1);
            file.extend(format!("\n{} 0 obj\n<<{o}>>\nendobj", OWN + i).bytes());
        }
        let (at, n) = (file.len() + 1, 2 + N);
        file.extend(format!("\nxref\n{OWN} {n}\n{table}trailer\n<</Size {}/Root {OWN} 0 R/Prev {start}{trailer}>>\nstartxref\n{at}\n%%EOF\n", OWN + n).bytes());
    }

    fn covers(&self, r: &Range<usize>) -> bool {
        r.is_empty() || self.parts.iter().any(|p| p.start <= r.start && r.end <= p.end)
    }

    /// The bytes from `at` on, as far as they go.
    fn from(&self, at: usize) -> Result<&[u8], Missing> {
        let part = self.parts.iter().find(|p| p.contains(&at));
        let len = self.file.len();
        part.map(|p| &self.file[at..p.end]).ok_or_else(|| if at < len { vec![at..len.min(at + TABLE)] } else { vec![] })
    }

    /// The first page, once it is here with all it needs, and how many the file says it has.
    fn walk(&self, pdf: &Pdf, start: usize, len: usize) -> Result<First, Missing> {
        let places = Places::read(pdf, self, start, len)?;
        let root = ObjectIdentifier::new(places.root.ok_or(vec![])?, 0);
        let xref = pdf.xref();
        let (mut gaps, mut missing): (Missing, Missing) = (vec![], vec![]);
        // Whether an object is here. One that isn't in any table is nowhere, and the parser knows what to do then.
        let mut here_is = |id: ObjectIdentifier| match places.of(id.obj_number as u32) {
            Some(r) if !self.covers(&r) => {
                gaps.push(r);
                false
            }
            _ => true,
        };
        let mut first = First::default();
        if let Some(info) = places.info {
            here_is(ObjectIdentifier::new(info, 0));
            first.trailer = format!("/Info {info} 0 R");
        }
        let mut seen = HashSet::<ObjectIdentifier>::new();
        let mut waiting = vec![];
        let mut count = None;
        // Down to the first page.
        let mut at = Some(root).filter(|r| here_is(*r)).and_then(|r| xref.get::<Dict>(r));
        if let Some(o) = at.as_ref().and_then(|r| r.get_raw::<Object>("OCProperties")) {
            first.root = format!("/OCProperties{}", written(&o).ok_or(vec![])?);
            waiting.push(o);
        }
        let mut above = vec![];
        let mut next = at.take().and_then(|r| r.get_raw::<Dict>("Pages"));
        let mut depth = 0;
        while let Some(n) = next.take() {
            depth += 1;
            let d = match n {
                MaybeRef::NotRef(d) => Some(d),
                MaybeRef::Ref(r) => Some(ObjectIdentifier::from(r)).filter(|r| depth < 32 && here_is(*r)).and_then(|r| xref.get::<Dict>(r)),
            };
            let Some(d) = d else { break };
            count = count.or_else(|| d.get::<u32>("Count"));
            // The page itself, or what it may inherit.
            match d.get::<Array>("Kids") {
                None => at = Some(d),
                Some(kids) => {
                    // What stands nearer to the page counts.
                    for key in ["Resources", "MediaBox", "CropBox", "Rotate"] {
                        if let Some(o) = d.get_raw::<Object>(key) {
                            above.retain(|(k, _)| *k != key);
                            above.push((key, written(&o).ok_or(vec![])?));
                            waiting.push(o);
                        }
                    }
                    next = kids.raw_iter().next().map(|k| match k {
                        MaybeRef::Ref(r) => MaybeRef::Ref(r),
                        MaybeRef::NotRef(o) => MaybeRef::NotRef(o.into_dict().unwrap_or_else(Dict::empty)),
                    });
                }
            }
        }
        first.pages = above.into_iter().map(|(k, v)| format!("/{k}{v}")).collect();
        if let Some(d) = &at {
            let id = d.obj_id().ok_or(vec![])?;
            _ = write!(first.pages, "/Kids[{} {} R]", id.obj_number, id.gen_number);
        }
        waiting.extend(at.map(|d| MaybeRef::NotRef(Object::Dict(d))));
        let mut steps = 0;
        while let Some(o) = waiting.pop() {
            steps += 1;
            if steps > MOST {
                return Err(vec![]);
            }
            let o = match o {
                MaybeRef::NotRef(o) => o,
                MaybeRef::Ref(r) => {
                    let id = ObjectIdentifier::from(r);
                    if !seen.insert(id) || !here_is(id) {
                        continue;
                    }
                    let Some(o) = xref.get::<Object>(id) else { continue };
                    o
                }
            };
            match &o {
                Object::Array(a) => waiting.extend(a.raw_iter()),
                Object::Stream(s) => {
                    // A table may be wrong about where the next object starts. The stream itself knows how long it is.
                    if let Cow::Borrowed(d) = s.raw_data()
                        && let Some(from) = (d.as_ptr() as usize).checked_sub(self.file.as_ptr() as usize).filter(|&f| f < len)
                        && !self.covers(&(from..len.min(from + d.len())))
                    {
                        missing.push(from..len.min(from + d.len()));
                    }
                    waiting.extend(s.dict().entries().map(|e| e.1));
                }
                Object::Dict(d) => {
                    let page = d.contains_key("Rect") || d.contains_key("MediaBox") || d.get::<Name>("Type").is_some_and(|t| t.as_str() == "Page");
                    waiting.extend(d.entries().filter(|e| !page || !ELSEWHERE.contains(&e.0.as_ref())).map(|e| e.1));
                }
                _ => {}
            }
        }
        missing.append(&mut gaps);
        if !missing.is_empty() {
            return Err(missing);
        }
        first.count = count.filter(|_| first.pages.contains("/Kids")).ok_or(vec![])? as usize;
        Ok(first)
    }
}

/// What the first page needs from the root, from the nodes above it and from the trailer, as it stands in a file.
#[derive(Default)]
struct First {
    root: String,
    pages: String,
    trailer: String,
    count: usize,
}

/// A value as it stands in a file.
fn written(o: &MaybeRef<Object>) -> Option<String> {
    let text = |d: &[u8]| String::from_utf8(d.to_vec()).ok();
    Some(match o {
        MaybeRef::Ref(r) => format!(" {} {} R", r.obj_number, r.gen_number),
        MaybeRef::NotRef(Object::Dict(d)) => text(d.data())?,
        MaybeRef::NotRef(Object::Array(a)) => format!("[{}]", text(a.data())?),
        MaybeRef::NotRef(Object::Number(n)) => format!(" {n}"),
        _ => return None,
    })
}

/// Puts parts in order and joins those with less than `near` between them.
pub fn join(mut parts: Vec<Range<usize>>, near: usize) -> Vec<Range<usize>> {
    parts.sort_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = vec![];
    for r in parts {
        match out.last_mut() {
            Some(l) if l.end + near >= r.start => l.end = l.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

/// Where the objects are.
#[derive(Default)]
struct Places {
    /// The start of an object, or the object that it is packed in.
    all: HashMap<u32, Result<usize, u32>>,
    starts: Vec<usize>,
    len: usize,
    root: Option<u32>,
    /// The title is there.
    info: Option<u32>,
}

/// Skips blanks and takes a number.
fn number(d: &mut &[u8]) -> Option<usize> {
    *d = d.trim_ascii_start();
    let n = d.iter().take_while(|b| b.is_ascii_digit()).count();
    let v = std::str::from_utf8(&d[..n]).ok()?.parse().ok()?;
    *d = &d[n..];
    Some(v)
}

fn word(d: &mut &[u8], w: &[u8]) -> bool {
    let rest = d.trim_ascii_start().strip_prefix(w);
    *d = rest.unwrap_or(d);
    rest.is_some()
}

/// The number after a key of a trailer, which the parser doesn't hand out.
fn value(d: &[u8], key: &[u8]) -> Option<usize> {
    let at = d.windows(key.len()).position(|w| w == key)?;
    number(&mut &d[at + key.len()..])
}

impl Places {
    fn read(pdf: &Pdf, here: &Early, start: usize, len: usize) -> Result<Places, Missing> {
        let mut p = Places { len, ..Places::default() };
        let mut next = vec![start];
        let mut seen = HashSet::new();
        while let Some(at) = next.pop() {
            if !seen.insert(at) {
                continue;
            }
            let table = here.from(at)?;
            // Newer tables come first, and what they say stands.
            let more = if table.trim_ascii_start().starts_with(b"xref") { p.plain(table) } else { p.packed(pdf, table) };
            // Its end may be missing.
            let end = at + table.len();
            next.extend(more.ok_or_else(|| if end < p.len { vec![end..p.len.min(end + 4 * TABLE)] } else { vec![] })?);
        }
        p.starts.extend(p.all.values().filter_map(|v| v.ok()).chain(seen));
        p.starts.sort_unstable();
        Ok(p)
    }

    /// A table in plain text. Returns where the next ones are.
    fn plain(&mut self, mut d: &[u8]) -> Option<Vec<usize>> {
        word(&mut d, b"xref");
        while !word(&mut d, b"trailer") {
            let (first, n) = (number(&mut d)?, number(&mut d)?);
            for i in 0..n {
                let (at, _) = (number(&mut d)?, number(&mut d)?);
                let used = word(&mut d, b"n");
                if !used && !word(&mut d, b"f") {
                    return None;
                }
                if used {
                    self.all.entry((first + i) as u32).or_insert(Ok(at));
                }
            }
        }
        let trailer = &d[..d.windows(9).position(|w| w == b"startxref")?];
        // Without the key nothing in an encrypted file can be followed.
        if trailer.windows(8).any(|w| w == b"/Encrypt") {
            return Some(vec![]);
        }
        self.root = self.root.or(value(trailer, b"/Root").map(|r| r as u32));
        self.info = self.info.or(value(trailer, b"/Info").map(|r| r as u32));
        // The last one is taken first.
        Some([b"/Prev".as_slice(), b"/XRefStm"].iter().filter_map(|k| value(trailer, k)).collect())
    }

    /// A table in a stream.
    fn packed(&mut self, pdf: &Pdf, mut d: &[u8]) -> Option<Vec<usize>> {
        let whole = d;
        let id = ObjectIdentifier::new(number(&mut d)? as u32, number(&mut d)? as i32);
        whole.windows(9).position(|w| w == b"endstream")?;
        let s = pdf.xref().get::<Stream>(id)?;
        let (dict, data) = (s.dict(), s.decoded().ok()?);
        if dict.contains_key("Encrypt") {
            return Some(vec![]);
        }
        self.root = self.root.or(dict.get_ref("Root").map(|r| r.obj_number as u32));
        self.info = self.info.or(dict.get_ref("Info").map(|r| r.obj_number as u32));
        let w: Vec<usize> = dict.get::<Array>("W")?.iter::<u32>().map(|v| v as usize).collect();
        let [a, b, c] = w[..] else { return None };
        let len = Some(a + b + c).filter(|&l| l > 0 && l <= 24)?;
        let index: Vec<u32> = dict.get::<Array>("Index").map_or_else(|| Some(vec![0, dict.get::<u32>("Size")?]), |i| Some(i.iter::<u32>().collect()))?;
        let ids = index.chunks_exact(2).flat_map(|r| r[0]..r[0].saturating_add(r[1]));
        for (id, e) in ids.zip(data.chunks_exact(len)) {
            let n = |d: &[u8]| d.iter().fold(0usize, |n, b| n << 8 | *b as usize);
            let place = match if a == 0 { 1 } else { n(&e[..a]) } {
                1 => Ok(n(&e[a..a + b])),
                2 => Err(n(&e[a..a + b]) as u32),
                _ => continue,
            };
            self.all.entry(id).or_insert(place);
        }
        Some(dict.get::<u32>("Prev").map(|p| p as usize).into_iter().collect())
    }

    /// The part of the file with this object. It ends at the latest where another one starts.
    fn of(&self, id: u32) -> Option<Range<usize>> {
        let at = match self.all.get(&id)? {
            Ok(at) => *at,
            Err(outer) => self.all.get(outer)?.ok()?,
        };
        let end = self.starts.get(self.starts.partition_point(|&s| s <= at)).map_or(self.len, |&s| s.min(self.len));
        (at < end).then_some(at..end)
    }
}
