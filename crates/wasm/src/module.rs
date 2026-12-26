//! Reading a module: its sections, and everything about it that can be wrong.

use crate::code::FuncCode;
use crate::translate;
use crate::types::*;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// A checked module. It never changes, so threads can share it, together with the code of its functions.
#[derive(Debug)]
pub struct Module {
    pub(crate) bytes: Box<[u8]>,
    pub types: Box<[FuncType]>,
    pub imports: Box<[Import]>,
    pub exports: Box<[Export]>,
    /// All functions, the imported ones first. The same goes for the lists below.
    pub(crate) funcs: Box<[Func]>,
    pub(crate) func_imports: usize,
    pub(crate) tables: Box<[Table]>,
    pub(crate) memories: Box<[Limits]>,
    /// Those of the module itself have a value to begin with.
    pub(crate) globals: Box<[(GlobalType, Option<Init>)]>,
    /// The numbers of their types.
    pub(crate) tags: Box<[u32]>,
    pub(crate) start: Option<u32>,
    pub(crate) elems: Box<[Elems]>,
    pub(crate) datas: Box<[Data]>,
    pub(crate) data_count: Option<u32>,
    /// Functions that the module mentions outside of their bodies. Only those can become references.
    declared: Box<[u64]>,
    customs: Box<[(Range<usize>, Range<usize>)]>,
}

#[derive(Debug)]
pub struct Import {
    pub module: Box<str>,
    pub name: Box<str>,
    pub item: Item,
}
/// What is imported; functions and tags with the number of their type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    Func(u32),
    Table(TableType),
    Memory(Limits),
    Global(GlobalType),
    Tag(u32),
}
impl Item {
    pub fn kind(&self) -> ExternKind {
        match self {
            Item::Func(_) => ExternKind::Func,
            Item::Table(_) => ExternKind::Table,
            Item::Memory(_) => ExternKind::Memory,
            Item::Global(_) => ExternKind::Global,
            Item::Tag(_) => ExternKind::Tag,
        }
    }
}
#[derive(Debug)]
pub struct Export {
    pub name: Box<str>,
    pub kind: ExternKind,
    pub index: u32,
}

#[derive(Debug)]
pub(crate) struct Func {
    pub ty: u32,
    start: u32,
    end: u32,
    /// Written at the first call. An empty one stands for a function that can't be run.
    pub(crate) code: OnceLock<Option<Box<FuncCode>>>,
}
impl Func {
    pub fn body(&self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}
#[derive(Debug)]
pub(crate) struct Table {
    pub ty: TableType,
    pub init: Option<Init>,
}
impl std::ops::Deref for Table {
    type Target = TableType;
    fn deref(&self) -> &TableType {
        &self.ty
    }
}

/// An expression whose value is known when the module gets its instance.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Init {
    Value(u64),
    Wide([u64; 2]),
    Global(u32),
    Func(u32),
    /// Arithmetic, as the bytes of the module.
    Sum(Box<[Step]>),
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Step {
    Push(Init),
    /// The number that the standard gives the operation.
    Do(u8),
}

#[derive(Debug, PartialEq)]
pub(crate) enum Mode {
    Passive,
    /// Copied to the table or memory with this number, from the place on.
    Active(u32, Init),
    /// Only declares functions.
    Declared,
}
#[derive(Debug)]
pub(crate) struct Elems {
    pub ty: ValType,
    pub mode: Mode,
    pub items: Items,
}
#[derive(Debug)]
pub(crate) enum Items {
    Funcs(Box<[u32]>),
    Exprs(Box<[Init]>),
}
impl Items {
    pub fn len(&self) -> usize {
        match self {
            Items::Funcs(f) => f.len(),
            Items::Exprs(e) => e.len(),
        }
    }
}
#[derive(Debug)]
pub(crate) struct Data {
    pub mode: Mode,
    pub bytes: Range<usize>,
}

/// Lists that become a module.
#[derive(Default)]
struct Parts {
    types: Vec<FuncType>,
    imports: Vec<Import>,
    exports: Vec<Export>,
    funcs: Vec<Func>,
    tables: Vec<Table>,
    memories: Vec<Limits>,
    globals: Vec<(GlobalType, Option<Init>)>,
    tags: Vec<u32>,
    start: Option<u32>,
    elems: Vec<Elems>,
    datas: Vec<Data>,
    data_count: Option<u32>,
    declared: Vec<u64>,
    customs: Vec<(Range<usize>, Range<usize>)>,
}

impl Module {
    /// Reads and checks a whole module.
    pub fn new(bytes: impl Into<Box<[u8]>>) -> Result<Module, Error> {
        let bytes = bytes.into();
        let mut p = Parts::default();
        p.read(&bytes)?;
        let m = Module {
            bytes,
            types: p.types.into(),
            func_imports: p.imports.iter().filter(|i| i.item.kind() == ExternKind::Func).count(),
            imports: p.imports.into(),
            exports: p.exports.into(),
            funcs: p.funcs.into(),
            tables: p.tables.into(),
            memories: p.memories.into(),
            globals: p.globals.into(),
            tags: p.tags.into(),
            start: p.start,
            elems: p.elems.into(),
            datas: p.datas.into(),
            data_count: p.data_count,
            declared: p.declared.into(),
            customs: p.customs.into(),
        };
        m.check()?;
        Ok(m)
    }
    /// Checks all functions, on several threads when there is much to check. The first error of all counts.
    fn check(&self) -> Res<()> {
        // Starting a thread takes about as long as checking some kilobytes.
        const SHARE: usize = 128 << 10;
        let all = self.func_imports..self.funcs.len();
        let size: usize = self.funcs[all.clone()].iter().map(|f| f.body().len()).sum();
        // Asking the system takes longer than checking a small module.
        let threads = if size < 2 * SHARE { 1 } else { (size / SHARE).min(std::thread::available_parallelism().map_or(1, |n| n.get())).min(8) };
        let next = AtomicUsize::new(all.start);
        let failed = Mutex::new((usize::MAX, None));
        let work = || {
            let mut room = translate::Room::default();
            loop {
                let from = next.fetch_add(32, Ordering::Relaxed);
                for f in from..(from + 32).min(all.end) {
                    if let Err(e) = translate::check(self, f as u32, &mut room) {
                        let mut first = failed.lock().unwrap();
                        if f < first.0 {
                            *first = (f, Some(e));
                        }
                        // What comes later doesn't matter any more.
                        next.store(all.end, Ordering::Relaxed);
                        return;
                    }
                }
                if from >= all.end {
                    return;
                }
            }
        };
        std::thread::scope(|s| {
            for _ in 1..threads {
                // Where no thread can be had, the others do its work.
                let _ = std::thread::Builder::new().spawn_scoped(s, work);
            }
            work();
        });
        match failed.into_inner().unwrap() {
            (f, Some(e)) => Err(Error { message: format!("Compiling function #{f} failed: {}", e.message), ..e }),
            _ => Ok(()),
        }
    }
    /// How many functions there are, with the imported ones.
    pub fn func_count(&self) -> usize {
        self.funcs.len()
    }
    pub fn func_type(&self, f: u32) -> Option<&FuncType> {
        Some(&self.types[self.funcs.get(f as usize)?.ty as usize])
    }
    /// The type of something exported.
    pub fn item(&self, kind: ExternKind, index: u32) -> Item {
        let i = index as usize;
        match kind {
            ExternKind::Func => Item::Func(self.funcs[i].ty),
            ExternKind::Table => Item::Table(self.tables[i].ty),
            ExternKind::Memory => Item::Memory(self.memories[i]),
            ExternKind::Global => Item::Global(self.globals[i].0),
            ExternKind::Tag => Item::Tag(self.tags[i]),
        }
    }
    pub(crate) fn is_declared(&self, f: u32) -> bool {
        self.declared.get(f as usize / 64).is_some_and(|w| w >> (f % 64) & 1 != 0)
    }
    /// The contents of the custom sections with this name.
    pub fn custom_sections<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a [u8]> {
        self.customs.iter().filter(|c| self.bytes[c.0.clone()] == *name.as_bytes()).map(|c| &self.bytes[c.1.clone()])
    }
    /// The code of a function, written now if it hasn't run yet. `None`: imported, or too large to be run.
    #[inline]
    pub(crate) fn code(&self, f: u32) -> Option<&FuncCode> {
        self.funcs[f as usize].code.get()?.as_deref()
    }
    #[cold]
    pub(crate) fn write_code(&self, f: u32) -> bool {
        self.funcs[f as usize].code.get_or_init(|| translate::translate(self, f).map(Box::new)).is_some()
    }
    /// Memory that the module takes, with the code written so far.
    pub fn memory_used(&self) -> usize {
        let code: usize = self.funcs.iter().filter_map(|f| f.code.get()?.as_ref()).map(|c| c.bytes()).sum();
        self.bytes.len() + size_of_val(&*self.funcs) + code
    }
}

impl Parts {
    fn read(&mut self, bytes: &[u8]) -> Res<()> {
        let mut r = Reader::new(bytes, 0, bytes.len());
        if bytes.is_empty() {
            return r.fail("BufferSource argument is empty");
        }
        if bytes.get(..4) != Some(b"\0asm") {
            return r.fail("expected magic word 00 61 73 6d");
        }
        r.at = 4;
        if bytes.get(4..8) != Some(&[1, 0, 0, 0]) {
            return r.fail("expected version 01 00 00 00");
        }
        r.at = 8;
        let (mut last, mut bodies) = (0, None);
        while !r.is_done() {
            let id = r.byte()?;
            let len = r.u32()? as usize;
            if len > r.end - r.at {
                return r.fail(format!("section (code {id}) extends past end of the module"));
            }
            let mut s = Reader::new(bytes, r.at, r.at + len);
            r.at += len;
            if id == 0 {
                let name = s.name()?;
                self.customs.push((s.at - name.len()..s.at, s.at..s.end));
                continue;
            }
            // Tags stand between memories and globals, and the number of data segments before the code.
            let order = match id {
                1..=5 => id * 2,
                13 => 11,
                6..=9 => id * 2,
                12 => 19,
                10 | 11 => id * 2,
                _ => return s.fail(format!("unknown section code #0x{id:02x}")),
            };
            if order <= last {
                return s.fail(format!("unexpected section (code {id})"));
            }
            last = order;
            match id {
                1 => self.read_types(&mut s)?,
                2 => self.read_imports(&mut s)?,
                3 => {
                    for _ in 0..s.count(MAX_FUNCS, "functions")? {
                        let ty = self.type_index(&mut s)?;
                        self.funcs.push(Func { ty, start: 0, end: 0, code: OnceLock::new() });
                    }
                }
                4 => {
                    for _ in 0..s.count(MAX_TABLES, "tables")? {
                        let at = s.at;
                        let with_init = s.byte()? == 0x40;
                        if with_init {
                            if s.byte()? != 0 {
                                return s.fail("malformed table type");
                            }
                        } else {
                            s.at = at;
                        }
                        let ty = table_type(&mut s)?;
                        let init = if with_init { Some(self.init(&mut s, ty.elem)?) } else { None };
                        self.tables.push(Table { ty, init });
                    }
                }
                5 => {
                    for _ in 0..s.count(MAX_TABLES, "memories")? {
                        let m = memory_type(&mut s)?;
                        self.add_memory(&s, m)?;
                    }
                }
                13 => {
                    for _ in 0..s.count(MAX_TYPES, "tags")? {
                        let ty = self.tag_type(&mut s)?;
                        self.tags.push(ty);
                    }
                }
                6 => {
                    for _ in 0..s.count(MAX_GLOBALS, "globals")? {
                        let g = global_type(&mut s)?;
                        let init = self.init(&mut s, g.ty)?;
                        self.globals.push((g, Some(init)));
                    }
                }
                7 => self.read_exports(&mut s)?,
                8 => {
                    let f = s.u32()?;
                    let Some(ty) = self.funcs.get(f as usize) else { return s.fail(format!("function index {f} out of bounds")) };
                    let ty = &self.types[ty.ty as usize];
                    if !ty.params.is_empty() || !ty.results.is_empty() {
                        return s.fail("invalid start function: non-zero parameter or return count");
                    }
                    self.start = Some(f);
                }
                9 => {
                    for _ in 0..s.count(MAX_SEGMENTS * 100, "element segments")? {
                        let e = self.read_elems(&mut s)?;
                        self.elems.push(e);
                    }
                }
                12 => self.data_count = Some(s.count(MAX_SEGMENTS, "data segments")?),
                10 => {
                    let n = s.count(MAX_FUNCS, "function bodies")?;
                    bodies = Some(n);
                    let imported = self.imports.iter().filter(|i| i.item.kind() == ExternKind::Func).count();
                    if n as usize != self.funcs.len() - imported {
                        return s.fail(format!("function and code section have inconsistent lengths: {n} bodies"));
                    }
                    for f in &mut self.funcs[imported..] {
                        let len = s.u32()? as usize;
                        if len > MAX_BODY {
                            return s.fail(format!("size {len} > maximum function size {MAX_BODY}"));
                        }
                        f.start = s.at as u32;
                        s.take(len)?;
                        f.end = s.at as u32;
                    }
                }
                _ => {
                    let n = s.count(MAX_SEGMENTS, "data segments")?;
                    if self.data_count.is_some_and(|c| c != n) {
                        return s.fail("data segments count does not match the data count section");
                    }
                    for _ in 0..n {
                        let mode = match s.u32()? {
                            1 => Mode::Passive,
                            flag @ (0 | 2) => {
                                let m = if flag == 2 { s.u32()? } else { 0 };
                                if m as usize >= self.memories.len() {
                                    return s.fail(format!("invalid memory index {m} for data segment"));
                                }
                                Mode::Active(m, self.init(&mut s, ValType::I32)?)
                            }
                            flag => return s.fail(format!("invalid data segment flag {flag}")),
                        };
                        let len = s.u32()? as usize;
                        let at = s.at;
                        s.take(len)?;
                        self.datas.push(Data { mode, bytes: at..at + len });
                    }
                }
            }
            if !s.is_done() {
                return s.fail(format!("section (code {id}) was shorter than expected size"));
            }
        }
        let own = self.funcs.iter().filter(|f| f.end == 0).count();
        let imported = self.imports.iter().filter(|i| i.item.kind() == ExternKind::Func).count();
        if bodies.is_none() && own > imported {
            return r.fail("function count is not zero, but the code section is absent");
        }
        if self.data_count.is_some_and(|c| c as usize != self.datas.len()) {
            return r.fail("data segments count does not match the data count section");
        }
        Ok(())
    }

    fn type_index(&self, r: &mut Reader) -> Res<u32> {
        let t = r.u32()?;
        if t as usize >= self.types.len() {
            return r.fail(format!("type index {t} out of bounds ({} types)", self.types.len()));
        }
        Ok(t)
    }
    fn read_types(&mut self, r: &mut Reader) -> Res<()> {
        for _ in 0..r.count(MAX_TYPES, "types")? {
            let form = r.byte()?;
            if form != 0x60 {
                r.at -= 1;
                return r.fail(format!("unknown type form: {form}, expected 0x60"));
            }
            let mut lists = [Box::default(), Box::default()];
            for l in &mut lists {
                let n = r.count(MAX_PARAMS, "param or return")?;
                *l = (0..n).map(|_| r.val_type()).collect::<Res<Box<[ValType]>>>()?;
            }
            let [params, results] = lists;
            self.types.push(FuncType { params, results });
        }
        Ok(())
    }
    fn tag_type(&self, r: &mut Reader) -> Res<u32> {
        if r.byte()? != 0 {
            return r.fail("exception attribute 0 expected");
        }
        let t = self.type_index(r)?;
        if !self.types[t as usize].results.is_empty() {
            return r.fail("tag signature has non-void return");
        }
        Ok(t)
    }
    fn add_memory(&mut self, r: &Reader, m: Limits) -> Res<()> {
        if !self.memories.is_empty() {
            return r.fail("multiple memories are not allowed");
        }
        self.memories.push(m);
        Ok(())
    }
    fn read_imports(&mut self, r: &mut Reader) -> Res<()> {
        for _ in 0..r.count(MAX_IMPORTS, "imports")? {
            let module = r.name()?.into();
            let name = r.name()?.into();
            let item = match r.byte()? {
                0 => {
                    let ty = self.type_index(r)?;
                    self.funcs.push(Func { ty, start: 0, end: 0, code: OnceLock::new() });
                    Item::Func(ty)
                }
                1 => {
                    let ty = table_type(r)?;
                    self.tables.push(Table { ty, init: None });
                    Item::Table(ty)
                }
                2 => {
                    let m = memory_type(r)?;
                    self.add_memory(r, m)?;
                    Item::Memory(m)
                }
                3 => {
                    let g = global_type(r)?;
                    self.globals.push((g, None));
                    Item::Global(g)
                }
                4 => {
                    let t = self.tag_type(r)?;
                    self.tags.push(t);
                    Item::Tag(t)
                }
                k => return r.fail(format!("unknown import desc 0x{k:02x}")),
            };
            self.imports.push(Import { module, name, item });
        }
        Ok(())
    }
    fn read_exports(&mut self, r: &mut Reader) -> Res<()> {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..r.count(MAX_EXPORTS, "exports")? {
            let at = r.at;
            let name = r.name()?;
            let kind = r.byte()?;
            let index = r.u32()?;
            let (kind, n) = match kind {
                0 => (ExternKind::Func, self.funcs.len()),
                1 => (ExternKind::Table, self.tables.len()),
                2 => (ExternKind::Memory, self.memories.len()),
                3 => (ExternKind::Global, self.globals.len()),
                4 => (ExternKind::Tag, self.tags.len()),
                k => return r.fail(format!("invalid export kind 0x{k:02x}")),
            };
            if index as usize >= n {
                return r.fail(format!("export index {index} out of bounds ({n} entries)"));
            }
            if kind == ExternKind::Func {
                self.declare(index);
            }
            if !seen.insert(name) {
                r.at = at;
                return r.fail(format!("Duplicate export name '{name}'"));
            }
            self.exports.push(Export { name: name.into(), kind, index });
        }
        Ok(())
    }
    fn declare(&mut self, f: u32) {
        let w = f as usize / 64;
        if w >= self.declared.len() {
            self.declared.resize(w + 1, 0);
        }
        self.declared[w] |= 1 << (f % 64);
    }
    fn func_index(&mut self, r: &mut Reader) -> Res<u32> {
        let f = r.u32()?;
        if f as usize >= self.funcs.len() {
            return r.fail(format!("function index {f} out of bounds ({} entries)", self.funcs.len()));
        }
        self.declare(f);
        Ok(f)
    }
    fn read_elems(&mut self, r: &mut Reader) -> Res<Elems> {
        let flag = r.u32()?;
        if flag > 7 {
            return r.fail(format!("illegal flag value {flag}"));
        }
        let (passive, explicit, exprs) = (flag & 1 != 0, flag & 2 != 0, flag & 4 != 0);
        let mut table = None;
        let mode = if passive {
            if explicit { Mode::Declared } else { Mode::Passive }
        } else {
            let t = if explicit { r.u32()? } else { 0 };
            if t as usize >= self.tables.len() {
                return r.fail(format!("out of bounds table index {t}"));
            }
            table = Some(t);
            Mode::Active(t, self.init(r, ValType::I32)?)
        };
        let mut ty = ValType::Func;
        if passive || explicit {
            if exprs {
                ty = r.ref_type()?;
            } else if r.byte()? != 0 {
                return r.fail("illegal element kind, must be 0x00");
            }
        }
        if table.is_some_and(|t| self.tables[t as usize].elem != ty) {
            return r.fail("type mismatch: element segment and table");
        }
        let n = r.count(MAX_TABLE, "elements")?;
        let items = if exprs {
            Items::Exprs((0..n).map(|_| self.init(r, ty)).collect::<Res<_>>()?)
        } else {
            Items::Funcs((0..n).map(|_| self.func_index(r)).collect::<Res<_>>()?)
        };
        Ok(Elems { ty, mode, items })
    }
    /// An expression that gives a value of the type `ty`.
    fn init(&mut self, r: &mut Reader, ty: ValType) -> Res<Init> {
        let mut steps = Vec::new();
        let mut stack = Vec::new();
        loop {
            let op = r.byte()?;
            let (t, v) = match op {
                0x0B => break,
                0x41 => (ValType::I32, Init::Value(r.i32()? as i64 as u64)),
                0x42 => (ValType::I64, Init::Value(r.i64()? as u64)),
                0x43 => (ValType::F32, Init::Value(u32::from_le_bytes(r.array()?) as u64)),
                0x44 => (ValType::F64, Init::Value(u64::from_le_bytes(r.array()?))),
                0x23 => {
                    let i = r.u32()?;
                    match self.globals.get(i as usize) {
                        Some((g, _)) if !g.mutable => (g.ty, Init::Global(i)),
                        Some(_) => return r.fail("non-constant global in constant expression"),
                        None => return r.fail(format!("invalid global index: {i}")),
                    }
                }
                0xD0 => (r.ref_type()?, Init::Value(crate::NULL)),
                0xD2 => (ValType::Func, Init::Func(self.func_index(r)?)),
                0xFD => {
                    if r.u32()? != 12 {
                        return r.fail("opcode is not allowed in constant expressions");
                    }
                    let b: [u8; 16] = r.array()?;
                    let v = u128::from_le_bytes(b);
                    (ValType::V128, Init::Wide([v as u64, (v >> 64) as u64]))
                }
                0x6A..=0x6C | 0x7C..=0x7E => {
                    let t = if op < 0x70 { ValType::I32 } else { ValType::I64 };
                    if stack.pop() != Some(t) || stack.pop() != Some(t) {
                        return r.fail("type mismatch in constant expression");
                    }
                    stack.push(t);
                    steps.push(Step::Do(op));
                    continue;
                }
                _ => {
                    r.at -= 1;
                    return r.fail(format!("opcode 0x{op:02x} is not allowed in constant expressions"));
                }
            };
            stack.push(t);
            steps.push(Step::Push(v));
        }
        if stack != [ty] {
            return r.fail(format!("type mismatch in constant expression, expected {}", ty.name()));
        }
        Ok(match (steps.len(), steps.pop()) {
            (1, Some(Step::Push(v))) => v,
            (_, last) => {
                steps.extend(last);
                Init::Sum(steps.into())
            }
        })
    }
}

fn limits(r: &mut Reader, most: u32, what: &str) -> Res<Limits> {
    let flag = r.byte()?;
    if flag > 1 {
        r.at -= 1;
        return r.fail(format!("invalid {what} limits flags 0x{flag:x}"));
    }
    let min = r.u32()?;
    let max = if flag == 1 { Some(r.u32()?) } else { None };
    if max.is_some_and(|m| m < min) {
        return r.fail(format!("maximum {what} size is lower than the initial one: size minimum must not be greater than maximum"));
    }
    if min > most {
        return r.fail(format!("initial {what} size ({min}) is larger than implementation limit ({most})"));
    }
    Ok(Limits { min, max })
}
fn memory_type(r: &mut Reader) -> Res<Limits> {
    let l = limits(r, MAX_PAGES, "memory")?;
    if l.max.is_some_and(|m| m > MAX_PAGES) {
        return r.fail("memory size must be at most 65536 pages (4GiB)");
    }
    Ok(l)
}
fn table_type(r: &mut Reader) -> Res<TableType> {
    let elem = r.ref_type()?;
    Ok(TableType { elem, limits: limits(r, u32::MAX, "table")? })
}
fn global_type(r: &mut Reader) -> Res<GlobalType> {
    let ty = r.val_type()?;
    let m = r.byte()?;
    if m > 1 {
        r.at -= 1;
        return r.fail("malformed mutability");
    }
    Ok(GlobalType { ty, mutable: m == 1 })
}
