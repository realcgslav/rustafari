//! Everything that lives: instances, memories, tables, global variables, and the stack of calls.

use crate::code::{Catch, slow};
use crate::exec::{Context, Exit, NOBODY, Packed, Place, WINDOW};
use crate::module::{Init, Item, Items, Mode, Module, Step};
use crate::types::*;
use crate::{NULL, Trap};
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::{Index, IndexMut};
use std::sync::Arc;

/// Things named with numbers, whose places are used again.
#[derive(Debug)]
pub(crate) struct Slab<T> {
    pub items: Vec<T>,
    free: Vec<u32>,
    /// Which places are taken.
    used: Vec<bool>,
}
impl<T> Default for Slab<T> {
    fn default() -> Self {
        Slab { items: Vec::new(), free: Vec::new(), used: Vec::new() }
    }
}
impl<T> Slab<T> {
    fn add(&mut self, v: T) -> u32 {
        match self.free.pop() {
            Some(i) => {
                self.items[i as usize] = v;
                self.used[i as usize] = true;
                i
            }
            None => {
                self.items.push(v);
                self.used.push(true);
                self.items.len() as u32 - 1
            }
        }
    }
}
impl<T> Slab<T> {
    fn has(&self, i: u32) -> bool {
        self.used.get(i as usize) == Some(&true)
    }
    /// Frees what isn't marked. `end` turns it into something that takes no memory.
    fn sweep(&mut self, marks: &[bool], mut end: impl FnMut(&mut T)) {
        for (i, v) in self.items.iter_mut().enumerate() {
            if self.used[i] && marks.get(i) != Some(&true) {
                end(v);
                self.used[i] = false;
                self.free.push(i as u32);
            }
        }
    }
}
impl<T> Index<u32> for Slab<T> {
    type Output = T;
    #[inline]
    fn index(&self, i: u32) -> &T {
        &self.items[i as usize]
    }
}
impl<T> IndexMut<u32> for Slab<T> {
    #[inline]
    fn index_mut(&mut self, i: u32) -> &mut T {
        &mut self.items[i as usize]
    }
}

pub(crate) struct Instance {
    pub module: Arc<Module>,
    /// What the imported functions really are.
    funcs: Box<[Function]>,
    /// The number that each type of the module has in the store. Equal types have equal numbers.
    pub types: Box<[u32]>,
    tables: Box<[u32]>,
    memory: Option<u32>,
    pub globals: Box<[u32]>,
    tags: Box<[u32]>,
    dropped_datas: Box<[bool]>,
    dropped_elems: Box<[bool]>,
}
#[derive(Clone, Copy, Debug)]
enum Function {
    /// A function of an instance, as a reference.
    Wasm(u64),
    /// Something of the embedder.
    Host(u64),
}

#[derive(Default)]
struct Memory {
    /// Empty while the embedder has the bytes.
    data: Vec<u8>,
    away: bool,
    /// The pages added since the embedder had the bytes. Adding none is something else than not adding.
    grown: Option<u32>,
    pages: u32,
    /// The most pages it may have.
    most: Option<u32>,
}
struct Table {
    items: Vec<u64>,
    ty: TableType,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Global {
    pub value: [u64; 2],
    ty: GlobalType,
}
/// A tag is the number of its type. Two tags of one type are still two.
struct Tag(u32);
struct Exn {
    tag: u32,
    values: Box<[u64]>,
}

/// Something that an instance imports or exports.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Extern {
    /// A reference to a function of an instance.
    Func(u64),
    /// A function of the embedder; the number means something only to it.
    Host(u64),
    Table(u32),
    Memory(u32),
    Global(u32),
    Tag(u32),
}

/// Something in a store that lives as long as somebody needs it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Thing {
    Instance(u32),
    Table(u32),
    Memory(u32),
    Global(u32),
    Tag(u32),
    Exn(u32),
}
/// What is needed, as far as it is known. The embedder adds what it needs, and [`Store::trace`] what follows from that.
#[derive(Default)]
pub struct Marks {
    marked: [Vec<bool>; 6],
    todo: Vec<Thing>,
}
impl Marks {
    fn place(t: Thing) -> (usize, usize) {
        match t {
            Thing::Instance(i) => (0, i as usize),
            Thing::Table(i) => (1, i as usize),
            Thing::Memory(i) => (2, i as usize),
            Thing::Global(i) => (3, i as usize),
            Thing::Tag(i) => (4, i as usize),
            Thing::Exn(i) => (5, i as usize),
        }
    }
    pub fn has(&self, t: Thing) -> bool {
        let (kind, i) = Marks::place(t);
        self.marked[kind].get(i) == Some(&true)
    }
    pub fn add(&mut self, t: Thing) {
        let (kind, i) = Marks::place(t);
        let list = &mut self.marked[kind];
        if i >= list.len() {
            list.resize(i + 1, false);
        }
        if !std::mem::replace(&mut list[i], true) {
            self.todo.push(t);
        }
    }
}

/// An import that doesn't fit: which one, and why.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LinkError {
    pub import: usize,
    pub message: String,
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum NewError {
    Link(LinkError),
    /// A segment doesn't fit in its table or memory. What came before it was written.
    Trap(Trap),
    /// There is no memory for it.
    Memory(&'static str),
}

/// A call from outside. Calls end in the opposite order of their beginning.
#[must_use]
#[derive(Debug)]
pub struct Call {
    base: u32,
    before: Place,
    depth: usize,
    top: u32,
    /// The number of registers with results.
    results: u32,
}

/// Why [`Store::resume`] came back.
#[derive(Debug)]
pub enum Outcome {
    /// The function returned.
    Done,
    /// The fuel is used up. Calling again goes on.
    Pause,
    /// The bytes of this memory are needed, which the embedder has. After [`Store::put_memory`], calling again goes on.
    Memory(u32),
    /// A function of the embedder is called. Then [`Store::give`] or [`Store::throw`], and `resume`.
    Host(HostCall),
    Trap(Trap),
    /// An exception nobody caught, as a reference.
    Throw(u64),
}
#[derive(Clone, Copy, Debug)]
pub struct HostCall {
    /// The number from [`Extern::Host`].
    pub host: u64,
    /// The number of the type, for [`Store::func_type`].
    pub ty: u32,
    at: u32,
}

const NOWHERE: Place = Place { inst: NOBODY, func: 0, pc: 0, base: 0 };
/// Registers of all functions together, 8 MB. The system gives the memory only when it is used.
const STACK: usize = 1 << 20;
/// How deep calls go.
const DEPTH: usize = 1 << 15;

pub struct Store {
    instances: Slab<Option<Box<Instance>>>,
    memories: Slab<Memory>,
    tables: Slab<Table>,
    globals: Slab<Global>,
    tags: Slab<Tag>,
    exns: Slab<Exn>,
    types: Vec<FuncType>,
    type_numbers: HashMap<FuncType, u32>,
    stack: Vec<u64>,
    frames: Vec<Packed>,
    depth: usize,
    at: Place,
    /// The first register free for a call from outside.
    top: u32,
    /// The most bytes that all memories and tables may take together.
    pub memory_limit: usize,
    used: usize,
    /// How much of it is in tables.
    in_tables: usize,
    /// Whether something was refused because of the limit.
    short: bool,
    /// Bytes of exceptions made since [`Store::take_debt`].
    debt: usize,
}

impl Default for Store {
    fn default() -> Store {
        Store {
            instances: Slab::default(),
            memories: Slab::default(),
            tables: Slab::default(),
            globals: Slab::default(),
            tags: Slab::default(),
            exns: Slab::default(),
            types: Vec::new(),
            type_numbers: HashMap::new(),
            stack: Vec::new(),
            frames: Vec::new(),
            depth: 0,
            at: NOWHERE,
            top: 0,
            memory_limit: 1 << 32,
            used: 0,
            in_tables: 0,
            short: false,
            debt: 0,
        }
    }
}

// References are numbers with marks that no number of a program has by accident, so that whoever looks for them on the
// stack finds few that aren't any.
const FUNC: u64 = 0x7FF5 << 48;
const EXN: u64 = 0x7FF6 << 48;

fn func_ref(inst: u32, f: u32) -> u64 {
    FUNC | (inst as u64) << 20 | f as u64
}
/// The instance that a function belongs to.
pub fn instance_of(func: u64) -> u32 {
    func_of(func).0
}
/// The number of a function in its module.
pub fn number_of(func: u64) -> u32 {
    func_of(func).1
}
/// The instance and the number of a function. For anything else an instance that doesn't exist.
#[inline(always)]
pub(crate) fn func_of(r: u64) -> (u32, u32) {
    ((r >> 20) as u32 & 0xFFF_FFFF, r as u32 & 0xF_FFFF)
}

impl Store {
    fn inst(&self, i: u32) -> &Instance {
        self.instances[i].as_deref().expect("a living instance")
    }

    // ----- things that JavaScript makes and changes too -----

    pub fn intern(&mut self, ty: &FuncType) -> u32 {
        if let Some(&n) = self.type_numbers.get(ty) {
            return n;
        }
        let n = self.types.len() as u32;
        self.types.push(ty.clone());
        self.type_numbers.insert(ty.clone(), n);
        n
    }
    pub fn func_type(&self, n: u32) -> &FuncType {
        &self.types[n as usize]
    }
    /// The reference to a function of an instance.
    pub fn func(&self, inst: u32, f: u32) -> u64 {
        match self.inst(inst).funcs.get(f as usize) {
            Some(Function::Wasm(r)) => *r,
            _ => func_ref(inst, f),
        }
    }
    /// The type of the function behind a reference.
    pub fn type_of(&self, func: u64) -> u32 {
        let (i, f) = func_of(func);
        let inst = self.inst(i);
        inst.types[inst.module.funcs[f as usize].ty as usize]
    }
    /// What the embedder gave for the function behind a reference, if it comes from there.
    pub fn host_of(&self, func: u64) -> Option<u64> {
        let (i, f) = func_of(func);
        match self.inst(i).funcs.get(f as usize) {
            Some(Function::Host(h)) => Some(*h),
            _ => None,
        }
    }
    pub fn module(&self, inst: u32) -> &Arc<Module> {
        &self.inst(inst).module
    }
    /// What an instance exports.
    pub fn export(&self, inst: u32, kind: ExternKind, index: u32) -> Extern {
        let i = self.inst(inst);
        let at = index as usize;
        match kind {
            ExternKind::Func => Extern::Func(self.func(inst, index)),
            ExternKind::Table => Extern::Table(i.tables[at]),
            ExternKind::Memory => Extern::Memory(i.memory.expect("checked with the module")),
            ExternKind::Global => Extern::Global(i.globals[at]),
            ExternKind::Tag => Extern::Tag(i.tags[at]),
        }
    }

    /// Notes that `n` more bytes are used, if there is room for them.
    fn charge(&mut self, n: usize) -> Option<()> {
        let used = self.used.checked_add(n)?;
        if used > self.memory_limit {
            self.short = true;
            return None;
        }
        self.used = used;
        Some(())
    }
    /// Whether anything was refused because of [`Store::memory_limit`] since the last question.
    pub fn was_short(&mut self) -> bool {
        std::mem::take(&mut self.short)
    }
    pub fn tables_used(&self) -> usize {
        self.in_tables
    }
    /// The bytes of all memories and tables.
    pub fn memory_used(&self) -> usize {
        self.used
    }
    /// `None` when there is no memory for it.
    pub fn new_memory(&mut self, limits: Limits) -> Option<u32> {
        let n = limits.min as usize * PAGE;
        self.charge(n)?;
        Some(self.memories.add(Memory { data: zeros(n)?, pages: limits.min, most: limits.max, away: false, grown: Some(limits.min) }))
    }
    /// Gives the bytes of a memory to the embedder, and by how many pages it has grown since it had them. Whoever needs
    /// them, as a call or a new instance, needs them back: see [`Outcome::Memory`].
    pub fn take_memory(&mut self, m: u32) -> (Vec<u8>, Option<u32>) {
        let m = &mut self.memories[m];
        m.away = true;
        (std::mem::take(&mut m.data), std::mem::take(&mut m.grown))
    }
    pub fn put_memory(&mut self, m: u32, data: Vec<u8>) {
        let m = &mut self.memories[m];
        (m.data, m.away) = (data, false);
    }
    /// The memory of an instance, its own or an imported one.
    pub fn memory_of(&self, inst: u32) -> Option<u32> {
        self.inst(inst).memory
    }
    pub fn memory_limits(&self, m: u32) -> Limits {
        let m = &self.memories[m];
        Limits { min: m.pages, max: m.most }
    }
    /// Makes a memory `by` pages larger. Gives its size before, or `None` when that can't be.
    pub fn grow_memory(&mut self, m: u32, by: u32) -> Option<u32> {
        let (pages, most) = (self.memories[m].pages, self.memories[m].most);
        let new = pages.checked_add(by)?;
        if new > most.unwrap_or(MAX_PAGES).min(MAX_PAGES) {
            return None;
        }
        if by > 0 {
            self.charge(by as usize * PAGE)?;
            let mem = &mut self.memories[m];
            enlarge(&mut mem.data, new as usize * PAGE)?;
            mem.pages = new;
        }
        let m = &mut self.memories[m];
        m.grown = Some(m.grown.unwrap_or(0) + by);
        Some(pages)
    }

    pub fn new_table(&mut self, ty: TableType, init: u64) -> Option<u32> {
        if ty.limits.min > MAX_TABLE {
            return None;
        }
        self.charge(ty.limits.min as usize * 8)?;
        self.in_tables += ty.limits.min as usize * 8;
        Some(self.tables.add(Table { items: vec![init; ty.limits.min as usize], ty }))
    }
    pub fn table(&self, t: u32) -> &[u64] {
        &self.tables[t].items
    }
    pub fn table_type(&self, t: u32) -> TableType {
        self.tables[t].ty
    }
    /// `None`: there is no such place.
    pub fn set_table(&mut self, t: u32, i: u32, v: u64) -> Option<()> {
        *self.tables[t].items.get_mut(i as usize)? = v;
        Some(())
    }
    pub fn grow_table(&mut self, t: u32, by: u32, v: u64) -> Option<u32> {
        let old = self.tables[t].items.len() as u32;
        let new = old.checked_add(by)?;
        if new > self.tables[t].ty.limits.max.unwrap_or(MAX_TABLE).min(MAX_TABLE) {
            return None;
        }
        self.charge(by as usize * 8)?;
        self.in_tables += by as usize * 8;
        let t = &mut self.tables[t];
        t.items.resize(new as usize, v);
        Some(old)
    }

    pub fn new_global(&mut self, ty: GlobalType, value: [u64; 2]) -> u32 {
        self.globals.add(Global { value, ty })
    }
    pub fn global(&self, g: u32) -> (GlobalType, [u64; 2]) {
        (self.globals[g].ty, self.globals[g].value)
    }
    pub fn set_global(&mut self, g: u32, value: [u64; 2]) {
        self.globals[g].value = value;
    }

    /// A new tag for exceptions; `ty` comes from [`Store::intern`].
    pub fn new_tag(&mut self, ty: u32) -> u32 {
        self.tags.add(Tag(ty))
    }
    pub fn tag_type(&self, t: u32) -> &FuncType {
        &self.types[self.tags[t].0 as usize]
    }
    /// A reference to a new exception.
    pub fn new_exn(&mut self, tag: u32, values: Box<[u64]>) -> u64 {
        self.debt += size_of::<Exn>() + values.len() * 8;
        EXN | self.exns.add(Exn { tag, values }) as u64
    }
    /// How much new exceptions take. Only [`Store::sweep`] frees them, so whoever calls it has to know.
    pub fn take_debt(&mut self) -> usize {
        std::mem::take(&mut self.debt)
    }
    /// The reference to an exception with this number.
    pub fn exn_ref(e: u32) -> u64 {
        EXN | e as u64
    }
    /// The tag of an exception and its values.
    pub fn exn(&self, exn: u64) -> (u32, &[u64]) {
        let e = &self.exns[exn as u32];
        (e.tag, &e.values)
    }

    // ----- what is still needed -----

    /// Marks what a reference to a function or an exception needs. Other numbers may look like one by accident, so it is
    /// checked first. `false`: this is neither.
    pub fn trace_ref(&self, r: u64, marks: &mut Marks) -> bool {
        match r & 0xFFFF << 48 {
            FUNC if self.instances.has(func_of(r).0) => marks.add(Thing::Instance(func_of(r).0)),
            EXN if self.exns.has(r as u32) => marks.add(Thing::Exn(r as u32)),
            FUNC | EXN => {}
            _ => return false,
        }
        true
    }
    /// Marks what the calls going on need. `see` gets every number in their registers, dead ones too.
    pub fn trace_calls(&self, marks: &mut Marks, see: &mut dyn FnMut(u64)) {
        self.trace().for_each(|(i, _)| marks.add(Thing::Instance(i)));
        for &v in self.stack.iter().take(self.top as usize) {
            if !self.trace_ref(v, marks) {
                see(v);
            }
        }
    }
    /// Marks everything that marked things need. `see` gets the values of the embedder in them: what it gave as
    /// functions and as references.
    pub fn trace_marked(&self, marks: &mut Marks, see: &mut dyn FnMut(u64)) {
        while let Some(t) = marks.todo.pop() {
            match t {
                Thing::Instance(i) => {
                    let i = self.inst(i);
                    for f in &i.funcs {
                        match *f {
                            Function::Wasm(r) => marks.add(Thing::Instance(func_of(r).0)),
                            Function::Host(h) => see(h),
                        }
                    }
                    i.tables.iter().for_each(|&t| marks.add(Thing::Table(t)));
                    i.memory.iter().for_each(|&m| marks.add(Thing::Memory(m)));
                    i.globals.iter().for_each(|&g| marks.add(Thing::Global(g)));
                    i.tags.iter().for_each(|&t| marks.add(Thing::Tag(t)));
                }
                Thing::Table(t) => {
                    for &v in &self.tables[t].items {
                        if !self.trace_ref(v, marks) {
                            see(v);
                        }
                    }
                }
                Thing::Global(g) => {
                    let g = &self.globals[g];
                    if g.ty.ty.is_ref() && !self.trace_ref(g.value[0], marks) {
                        see(g.value[0]);
                    }
                }
                Thing::Exn(e) => {
                    let e = &self.exns[e];
                    marks.add(Thing::Tag(e.tag));
                    // Its types say which are references, but numbers do no harm.
                    for &v in &e.values {
                        if !self.trace_ref(v, marks) {
                            see(v);
                        }
                    }
                }
                Thing::Memory(_) | Thing::Tag(_) => {}
            }
        }
    }
    /// Frees everything that isn't marked.
    pub fn sweep(&mut self, marks: &Marks) {
        let m = &marks.marked;
        let mut freed = 0;
        self.instances.sweep(&m[0], |i| *i = None);
        self.tables.sweep(&m[1], |t| freed += std::mem::take(&mut t.items).len() * 8);
        self.memories.sweep(&m[2], |t| freed += std::mem::take(t).pages as usize * PAGE);
        self.globals.sweep(&m[3], |_| {});
        self.tags.sweep(&m[4], |_| {});
        self.exns.sweep(&m[5], |e| e.values = Box::default());
        self.used -= freed;
        self.in_tables = self.tables.items.iter().map(|t| t.items.len() * 8).sum();
    }

    // ----- instances -----

    /// Makes an instance. The start function, if there is one, is up to the caller: see [`Store::start`].
    pub fn instantiate(&mut self, module: Arc<Module>, imports: &[Extern]) -> Result<u32, NewError> {
        let types: Box<[u32]> = module.types.iter().map(|t| self.intern(t)).collect();
        let (mut funcs, mut tables, mut memory, mut globals, mut tags) = (Vec::new(), Vec::new(), None, Vec::new(), Vec::new());
        for (n, i) in module.imports.iter().enumerate() {
            let wrong = |message: &str| Err(NewError::Link(LinkError { import: n, message: message.into() }));
            match (i.item, imports.get(n)) {
                (Item::Func(ty), Some(&Extern::Func(f))) => {
                    if self.type_of(f) != types[ty as usize] {
                        return wrong("imported function does not match the expected type");
                    }
                    funcs.push(Function::Wasm(f));
                }
                (Item::Func(_), Some(&Extern::Host(h))) => funcs.push(Function::Host(h)),
                (Item::Func(_), _) => return wrong("function import requires a callable"),
                (Item::Table(want), Some(&Extern::Table(t))) => {
                    let have = &self.tables[t];
                    if have.ty.elem != want.elem {
                        return wrong("imported table does not match the expected type");
                    }
                    if !have.ty.limits.fits(have.items.len() as u32, &want.limits) {
                        return wrong("table import has incompatible limits");
                    }
                    tables.push(t);
                }
                (Item::Table(_), _) => return wrong("table import requires a WebAssembly.Table"),
                (Item::Memory(want), Some(&Extern::Memory(m))) => {
                    let have = self.memory_limits(m);
                    if !have.fits(have.min, &want) {
                        return wrong("memory import has incompatible size or maximum");
                    }
                    memory = Some(m);
                }
                (Item::Memory(_), _) => return wrong("memory import must be a WebAssembly.Memory object"),
                (Item::Global(want), Some(&Extern::Global(g))) => {
                    let have = self.globals[g].ty;
                    if have.mutable != want.mutable {
                        return wrong("imported global does not match the expected mutability");
                    }
                    if have.ty != want.ty {
                        return wrong("imported global does not match the expected type");
                    }
                    globals.push(g);
                }
                (Item::Global(_), _) => return wrong("global import must be a number, valid Wasm reference, or WebAssembly.Global object"),
                (Item::Tag(ty), Some(&Extern::Tag(t))) => {
                    if self.tags[t].0 != types[ty as usize] {
                        return wrong("imported tag does not match the expected type");
                    }
                    tags.push(t);
                }
                (Item::Tag(_), _) => return wrong("tag import requires a WebAssembly.Tag"),
            }
        }
        let table_imports = tables.len();
        let global_imports = globals.len();
        for &ty in &module.tags[tags.len()..] {
            tags.push(self.new_tag(types[ty as usize]));
        }
        if memory.is_none()
            && let Some(&m) = module.memories.first()
        {
            memory = Some(self.new_memory(m).ok_or(NewError::Memory("Out of memory: Cannot allocate Wasm memory for new instance"))?);
        }
        for g in &module.globals[global_imports..] {
            globals.push(self.new_global(g.0, [0, 0]));
        }
        for t in &module.tables[table_imports..] {
            tables.push(self.new_table(t.ty, NULL).ok_or(NewError::Memory("initial table size is larger than implementation limit"))?);
        }
        let id = self.instances.add(Some(Box::new(Instance {
            funcs: funcs.into(),
            types,
            tables: tables.into(),
            memory,
            globals: globals.into(),
            tags: tags.into(),
            dropped_datas: vec![false; module.datas.len()].into(),
            dropped_elems: vec![false; module.elems.len()].into(),
            module: module.clone(),
        })));
        for (i, g) in module.globals.iter().enumerate().skip(global_imports) {
            if let Some(init) = &g.1 {
                let v = self.eval(id, init);
                let g = self.inst(id).globals[i];
                self.globals[g].value = v;
            }
        }
        for (i, t) in module.tables.iter().enumerate().skip(table_imports) {
            if let Some(init) = &t.init {
                let v = self.eval(id, init)[0];
                let t = self.inst(id).tables[i];
                self.tables[t].items.fill(v);
            }
        }
        for (i, e) in module.elems.iter().enumerate() {
            match &e.mode {
                Mode::Passive => continue,
                Mode::Active(t, at) => {
                    let at = self.eval(id, at)[0] as u32;
                    self.table_init(id, *t, i as u32, [at, 0, e.items.len() as u32]).map_err(NewError::Trap)?;
                }
                Mode::Declared => {}
            }
            self.drop_segment(id, i as u32, true);
        }
        for (i, d) in module.datas.iter().enumerate() {
            if let Mode::Active(_, at) = &d.mode {
                let at = self.eval(id, at)[0] as u32;
                self.memory_init(id, i as u32, [at, 0, d.bytes.len() as u32]).map_err(NewError::Trap)?;
                self.drop_segment(id, i as u32, false);
            }
        }
        Ok(id)
    }
    /// The function to call before anything else in a new instance.
    pub fn start(&self, inst: u32) -> Option<u64> {
        self.inst(inst).module.start.map(|f| self.func(inst, f))
    }
    fn eval(&self, id: u32, init: &Init) -> [u64; 2] {
        match init {
            Init::Value(v) => [*v, 0],
            Init::Wide(v) => *v,
            Init::Global(g) => self.globals[self.inst(id).globals[*g as usize]].value,
            Init::Func(f) => [self.func(id, *f), 0],
            Init::Sum(steps) => {
                let mut stack = Vec::new();
                for s in steps {
                    match s {
                        Step::Push(v) => stack.push(self.eval(id, v)[0]),
                        Step::Do(op) => {
                            let (y, x) = (stack.pop().unwrap_or(0), stack.pop().unwrap_or(0));
                            stack.push(match op {
                                0x6A | 0x7C => x.wrapping_add(y),
                                0x6B | 0x7D => x.wrapping_sub(y),
                                _ => x.wrapping_mul(y),
                            });
                        }
                    }
                }
                [stack.pop().unwrap_or(0), 0]
            }
        }
    }
    fn drop_segment(&mut self, id: u32, i: u32, elem: bool) {
        if let Some(inst) = &mut self.instances[id] {
            (if elem { &mut inst.dropped_elems } else { &mut inst.dropped_datas })[i as usize] = true;
        }
    }
    fn table_init(&mut self, id: u32, table: u32, seg: u32, [to, from, n]: [u32; 3]) -> Result<(), Trap> {
        let inst = self.inst(id);
        let module = inst.module.clone();
        let t = inst.tables[table as usize];
        let e = &module.elems[seg as usize];
        let len = if inst.dropped_elems[seg as usize] { 0 } else { e.items.len() };
        if range(from, n).end > len || range(to, n).end > self.tables[t].items.len() {
            return Err(Trap::TableOutOfBounds);
        }
        for k in 0..n as usize {
            let v = match &e.items {
                Items::Funcs(f) => self.func(id, f[from as usize + k]),
                Items::Exprs(x) => self.eval(id, &x[from as usize + k])[0],
            };
            self.tables[t].items[to as usize + k] = v;
        }
        Ok(())
    }
    fn memory_init(&mut self, id: u32, seg: u32, [to, from, n]: [u32; 3]) -> Result<(), Trap> {
        let inst = self.instances[id].as_deref().expect("a living instance");
        let bytes = if inst.dropped_datas[seg as usize] { &[][..] } else { &inst.module.bytes[inst.module.datas[seg as usize].bytes.clone()] };
        let mem = &mut self.memories[inst.memory.ok_or(Trap::MemoryOutOfBounds)?].data;
        match (mem.get_mut(range(to, n)), bytes.get(range(from, n))) {
            (Some(to), Some(from)) => to.copy_from_slice(from),
            _ => return Err(Trap::MemoryOutOfBounds),
        }
        Ok(())
    }
    /// Room for so many registers and calls.
    pub(crate) fn make_stack(&mut self, registers: usize, calls: usize) {
        self.stack = vec![0; registers + WINDOW];
        self.frames = vec![[0; 4]; calls];
    }

    // ----- calls -----

    /// Begins a call of a function of an instance. The arguments take as many registers as their types say.
    pub fn begin(&mut self, func: u64, args: &[u64]) -> Result<Call, Trap> {
        if self.stack.is_empty() {
            self.make_stack(STACK, DEPTH);
        }
        let call = Call { base: self.top, before: self.at, depth: self.depth, top: self.top, results: slots(&self.types[self.type_of(func) as usize].results) };
        if self.depth >= DEPTH || self.top as usize >= STACK {
            return Err(Trap::StackOverflow);
        }
        self.stack[self.top as usize..][..args.len()].copy_from_slice(args);
        self.at = Place { base: self.top, ..NOWHERE };
        self.enter(func, self.top);
        Ok(call)
    }
    /// The results of a call that is done, by registers. The upper half of those with 32 bits is undefined.
    pub fn results(&self, call: &Call) -> &[u64] {
        &self.stack[call.base as usize..][..call.results as usize]
    }
    /// Ends a call, whatever became of it.
    pub fn finish(&mut self, call: Call) {
        (self.at, self.depth, self.top) = (call.before, call.depth, call.top);
    }
    /// The functions running now, the innermost first: their instances and numbers.
    pub fn trace(&self) -> impl Iterator<Item = (u32, u32)> {
        [self.at].into_iter().chain(self.frames[..self.depth].iter().rev().map(|p| Place::unpack(*p))).filter(|p| p.inst != NOBODY).map(|p| (p.inst, p.func))
    }

    /// Goes on in the function `func`, whose window begins at `base`. The caller is noted.
    fn enter(&mut self, func: u64, base: u32) {
        self.frames[self.depth] = self.at.pack();
        self.depth += 1;
        let (inst, f) = func_of(func);
        self.at = Place { inst, func: f, pc: 0, base };
    }
    /// Returns to the caller.
    fn leave(&mut self) {
        self.depth -= 1;
        self.at = Place::unpack(self.frames[self.depth]);
    }
    /// Calls the function behind a reference with the arguments from the register `at` on. `None`: it goes on here.
    fn invoke(&mut self, func: u64, at: u32) -> Result<Option<Outcome>, Trap> {
        if let Some(host) = self.host_of(func) {
            let ty = self.type_of(func);
            let t = &self.types[ty as usize];
            self.top = at + slots(&t.params).max(slots(&t.results));
            return Ok(Some(Outcome::Host(HostCall { host, ty, at })));
        }
        if self.depth >= DEPTH {
            return Err(Trap::StackOverflow);
        }
        self.enter(func, at);
        Ok(None)
    }
    /// Runs functions of one instance until something else has to be done.
    pub(crate) fn step(&mut self, fuel: &mut i32) -> Exit {
        let inst = self.instances[self.at.inst].as_deref().expect("a living instance");
        let mem = match inst.memory {
            Some(m) => &mut self.memories[m].data[..],
            None => &mut [],
        };
        let table = inst.tables.first().map_or(&[][..], |&t| &self.tables[t].items);
        let stack = Cell::from_mut(&mut self.stack[..]).as_slice_of_cells();
        let mut c = Context::new(self.at, *fuel, self.depth, stack, &mut self.frames, &inst.module, inst, table, &mut self.globals.items);
        let exit = c.run(mem);
        (self.at, *fuel, self.depth) = (c.at, c.fuel, c.depth);
        exit
    }
    /// Runs until something is needed from outside. `fuel` is the number of jumps and calls until the next pause.
    pub fn resume(&mut self, mut fuel: i32) -> Outcome {
        loop {
            if self.at.inst == NOBODY {
                return Outcome::Done;
            }
            if let Some(m) = self.memory_of(self.at.inst).filter(|&m| self.memories[m].away) {
                return Outcome::Memory(m);
            }
            if fuel < 0 {
                let module = &self.inst(self.at.inst).module;
                let args = module.func_type(self.at.func).map_or(0, |t| slots(&t.params));
                self.top = self.at.base + module.code(self.at.func).map_or(args, |c| c.regs.max(args));
                return Outcome::Pause;
            }
            let exit = self.step(&mut fuel);
            let step = match exit {
                Exit::Return | Exit::Mark(_) => Ok(None),
                Exit::Fuel => Ok(None),
                // Only a call from outside leads here: an import has no code of its own.
                Exit::Write(f) if (f as usize) < self.inst(self.at.inst).module.func_imports => {
                    let (func, base) = (self.func(self.at.inst, f), self.at.base);
                    self.leave();
                    self.invoke(func, base)
                }
                Exit::Write(f) => {
                    if self.inst(self.at.inst).module.write_code(f) { Ok(None) } else { Err(Trap::TooLarge) }
                }
                Exit::Import(a, f) => {
                    let func = self.func(self.at.inst, f);
                    self.invoke(func, self.at.base + a as u32)
                }
                Exit::Invoke(a, func, want) => {
                    self.checked(func, want).and_then(|_| self.invoke(func, self.at.base + a as u32))
                }
                Exit::Slow(op) => {
                    // Work on long ranges takes as much time as many jumps.
                    if matches!(op.x(), slow::MEM_FILL | slow::MEM_COPY | slow::MEM_INIT | slow::TABLE_FILL | slow::TABLE_COPY | slow::TABLE_INIT) {
                        fuel -= (*self.reg(op.c()) as u32 >> 8) as i32;
                    }
                    let words = [self.word(2), self.word(1)];
                    self.slow(op.x(), [op.a, op.b, op.c()], words)
                }
                Exit::Trap(t) => Err(t),
            };
            match step {
                Ok(None) => {}
                Ok(Some(o)) => return o,
                Err(t) => return Outcome::Trap(t),
            }
        }
    }
    /// The word `back` places before the one that runs next.
    fn word(&self, back: usize) -> u32 {
        let code = self.inst(self.at.inst).module.code(self.at.func);
        code.map_or(0, |c| c.ops[self.at.pc as usize - back].imm)
    }
    /// Checks a reference before a call through a table; `want` is the number of a type in the running module.
    fn checked(&self, func: u64, want: u32) -> Result<(), Trap> {
        if func == NULL {
            return Err(Trap::NullFunction);
        }
        if self.type_of(func) != self.inst(self.at.inst).types[want as usize] {
            return Err(Trap::WrongType);
        }
        Ok(())
    }
    fn reg(&mut self, r: u16) -> &mut u64 {
        &mut self.stack[self.at.base as usize + r as usize]
    }

    /// The arguments of a function of the embedder, by registers.
    pub fn args(&self, h: &HostCall) -> &[u64] {
        &self.stack[h.at as usize..][..slots(&self.types[h.ty as usize].params) as usize]
    }
    /// The results of a function of the embedder.
    pub fn give(&mut self, h: &HostCall, results: &[u64]) {
        self.stack[h.at as usize..][..results.len()].copy_from_slice(results);
    }
    /// The function of the embedder throws. `false`: nobody in this call catches the exception, and the call is over.
    pub fn throw(&mut self, exn: u64) -> bool {
        let e = &self.exns[exn as u32];
        while self.at.inst != NOBODY {
            let inst = self.instances[self.at.inst].as_deref().expect("a living instance");
            let catches = inst.module.code(self.at.func).map_or(&[][..], |c| &c.catches);
            // The place is behind the operation that threw or called.
            let mut pc = self.at.pc.wrapping_sub(1);
            for c in catches {
                if !(c.from..c.to).contains(&pc) {
                    continue;
                }
                if c.tag == Catch::DELEGATE {
                    pc = c.target;
                    continue;
                }
                if c.tag != Catch::ALL && inst.tags[c.tag as usize] != e.tag {
                    continue;
                }
                let base = self.at.base as usize;
                if c.tag != Catch::ALL {
                    self.stack[base + c.dst as usize..][..e.values.len()].copy_from_slice(&e.values);
                }
                if let Some(r) = c.exn {
                    self.stack[base + r as usize] = exn;
                }
                self.at.pc = c.target;
                return true;
            }
            self.depth -= 1;
            self.at = Place::unpack(self.frames[self.depth]);
        }
        false
    }

    // ----- operations that need more than registers -----

    fn slow(&mut self, x: u8, [a, b, c]: [u16; 3], [i, j]: [u32; 2]) -> Result<Option<Outcome>, Trap> {
        let id = self.at.inst;
        let table = |s: &Store, t: u32| s.inst(id).tables[t as usize];
        match x {
            slow::MEM_GROW => {
                let by = *self.reg(b) as u32;
                let m = self.inst(id).memory.unwrap_or(0);
                *self.reg(a) = self.grow_memory(m, by).unwrap_or(u32::MAX) as u64;
            }
            slow::MEM_FILL | slow::MEM_COPY => {
                let (to, v, n) = (*self.reg(a) as u32, *self.reg(b) as u32, *self.reg(c) as u32);
                let m = self.inst(id).memory.unwrap_or(0);
                let mem = &mut self.memories[m].data;
                if range(to, n).end > mem.len() || x == slow::MEM_COPY && range(v, n).end > mem.len() {
                    return Err(Trap::MemoryOutOfBounds);
                }
                if x == slow::MEM_FILL {
                    mem[range(to, n)].fill(v as u8);
                } else {
                    mem.copy_within(range(v, n), to as usize);
                }
            }
            slow::MEM_INIT => {
                let r = [*self.reg(a) as u32, *self.reg(b) as u32, *self.reg(c) as u32];
                self.memory_init(id, i, r)?;
            }
            slow::DATA_DROP => self.drop_segment(id, i, false),
            slow::ELEM_DROP => self.drop_segment(id, i, true),
            slow::TABLE_INIT => {
                let r = [*self.reg(a) as u32, *self.reg(b) as u32, *self.reg(c) as u32];
                self.table_init(id, j, i, r)?;
            }
            slow::TABLE_GET => {
                let at = *self.reg(b) as u32;
                let v = self.tables[table(self, i)].items.get(at as usize).copied();
                *self.reg(a) = v.ok_or(Trap::TableOutOfBounds)?;
            }
            slow::TABLE_SET => {
                let (at, v) = (*self.reg(b) as u32, *self.reg(c));
                self.set_table(table(self, i), at, v).ok_or(Trap::TableOutOfBounds)?;
            }
            slow::TABLE_SIZE => *self.reg(a) = self.tables[table(self, i)].items.len() as u64,
            slow::TABLE_GROW => {
                let (by, v) = (*self.reg(b) as u32, *self.reg(c));
                *self.reg(a) = self.grow_table(table(self, i), by, v).unwrap_or(u32::MAX) as u64;
            }
            slow::TABLE_FILL => {
                let (at, v, n) = (*self.reg(a) as u32, *self.reg(b), *self.reg(c) as u32);
                let t = table(self, i);
                self.tables[t].items.get_mut(range(at, n)).ok_or(Trap::TableOutOfBounds)?.fill(v);
            }
            slow::TABLE_COPY => {
                let (to, from, n) = (*self.reg(a) as u32, *self.reg(b) as u32, *self.reg(c) as u32);
                let (dst, src) = (table(self, i), table(self, j));
                if range(to, n).end > self.tables[dst].items.len() || range(from, n).end > self.tables[src].items.len() {
                    return Err(Trap::TableOutOfBounds);
                }
                if dst == src {
                    self.tables[dst].items.copy_within(range(from, n), to as usize);
                } else {
                    let part = self.tables[src].items[range(from, n)].to_vec();
                    self.tables[dst].items[range(to, n)].copy_from_slice(&part);
                }
            }
            slow::REF_FUNC => *self.reg(a) = self.func(id, i),
            slow::CALL_INDIRECT | slow::TAIL_INDIRECT => {
                let at = *self.reg(b) as u32;
                let t = table(self, j);
                let func = *self.tables[t].items.get(at as usize).ok_or(Trap::TableOutOfBounds)?;
                self.checked(func, i)?;
                if x == slow::CALL_INDIRECT {
                    return self.invoke(func, self.at.base + a as u32);
                }
                return self.tail(func, a, c);
            }
            slow::TAIL_IMPORT => {
                let func = self.func(id, i);
                return self.tail(func, a, c);
            }
            slow::THROW => {
                let tag = self.inst(id).tags[i as usize];
                let n = slots(&self.tag_type(tag).params) as usize;
                let values = self.stack[self.at.base as usize + a as usize..][..n].into();
                let exn = self.new_exn(tag, values);
                return Ok(self.thrown(exn));
            }
            slow::THROW_REF | slow::RETHROW => {
                let exn = *self.reg(a);
                if exn == NULL {
                    return Err(Trap::NullException);
                }
                return Ok(self.thrown(exn));
            }
            slow::GLOBAL_GET2 => {
                let v = self.globals[self.inst(id).globals[i as usize]].value;
                *self.reg(a) = v[0];
                *self.reg(a + 1) = v[1];
            }
            _ => {
                let v = [*self.reg(a), *self.reg(a + 1)];
                let g = self.inst(id).globals[i as usize];
                self.globals[g].value = v;
            }
        }
        Ok(None)
    }
    fn thrown(&mut self, exn: u64) -> Option<Outcome> {
        if self.throw(exn) { None } else { Some(Outcome::Throw(exn)) }
    }
    /// Calls a function in place of the running one, with `n` registers of arguments from `a` on.
    fn tail(&mut self, func: u64, a: u16, n: u16) -> Result<Option<Outcome>, Trap> {
        let base = self.at.base;
        let from = base as usize + a as usize;
        self.stack.copy_within(from..from + n as usize, base as usize);
        self.leave();
        self.invoke(func, base)
    }
}

fn range(from: u32, n: u32) -> std::ops::Range<usize> {
    from as usize..from as usize + n as usize
}

/// Memory full of zeros, which the system gives only when it is used.
fn zeros(n: usize) -> Option<Vec<u8>> {
    // `vec!` would end the program when there is no memory, so somebody else asks first.
    Vec::<u8>::new().try_reserve_exact(n).ok()?;
    Some(vec![0; n])
}
/// Makes a memory larger. A small part is added in place, which copies nothing where the system can move pages. A large one that
/// nobody has used yet should not take memory, and only new vectors come from the system empty, so then the old content moves
/// there, without its empty pages.
fn enlarge(data: &mut Vec<u8>, n: usize) -> Option<()> {
    const PART: usize = 4096;
    if n - data.len() <= (data.len() / 4).max(1 << 20) {
        data.try_reserve_exact(n - data.len()).ok()?;
        data.resize(n, 0);
        return Some(());
    }
    let mut new = zeros(n)?;
    for (to, from) in new.chunks_mut(PART).zip(data.chunks(PART)) {
        if from.iter().any(|&b| b != 0) {
            to[..from.len()].copy_from_slice(from);
        }
    }
    *data = new;
    Some(())
}
