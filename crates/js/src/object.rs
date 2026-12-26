//! Objects: a common header with fields, and data that depend on the kind.

use crate::code::{Code, Script, Template};
use crate::heap::{Arena, Entry, Heap, Marker, NONE};
use crate::interp::{Args, Vm};
use crate::value::{ObjId, PropKey, StrId, Value};
use std::any::Any;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

pub struct Obj {
    pub shape: u32,
    pub flags: u8,
    pub slots: Slots,
    pub kind: Kind,
}

/// Values of the fields. One or two of them, the most common numbers, live in the object itself. That takes no more
/// room than the vector would, and saves an allocation.
#[derive(Clone)]
pub enum Slots {
    None,
    One([Value; 1]),
    Two([Value; 2]),
    Many(Vec<Value>),
}
const _: () = assert!(size_of::<Slots>() == size_of::<Vec<Value>>() && size_of::<Obj>() == 64);

impl From<Vec<Value>> for Slots {
    fn from(v: Vec<Value>) -> Slots {
        match v[..] {
            [] => Slots::None,
            [a] => Slots::One([a]),
            [a, b] => Slots::Two([a, b]),
            _ => Slots::Many(v),
        }
    }
}
impl From<[Value; 2]> for Slots {
    fn from(v: [Value; 2]) -> Slots {
        Slots::Two(v)
    }
}
impl Slots {
    pub fn heap_bytes(&self) -> usize {
        if let Slots::Many(v) = self { v.capacity() * 8 } else { 0 }
    }
    /// `n` places for variables, the first `undef` of them undefined and the others not initialised yet.
    #[inline]
    pub fn vars(n: usize, undef: usize) -> Slots {
        let v = |i| if i < undef { Value::UNDEFINED } else { Value::EMPTY };
        match n {
            0 => Slots::None,
            1 => Slots::One([v(0)]),
            2 => Slots::Two([v(0), v(1)]),
            _ => Slots::Many((0..n).map(v).collect()),
        }
    }
    #[inline]
    pub fn push(&mut self, v: Value) {
        *self = match self {
            Slots::Many(x) => return x.push(v),
            Slots::None => Slots::One([v]),
            Slots::One([a]) => Slots::Two([*a, v]),
            Slots::Two([a, b]) => {
                let mut x = Vec::with_capacity(4);
                x.extend([*a, *b, v]);
                Slots::Many(x)
            }
        }
    }
}
impl From<&[Value]> for Slots {
    #[inline]
    fn from(v: &[Value]) -> Slots {
        match *v {
            [] => Slots::None,
            [a] => Slots::One([a]),
            [a, b] => Slots::Two([a, b]),
            _ => Slots::Many(v.to_vec()),
        }
    }
}
impl std::ops::Deref for Slots {
    type Target = [Value];
    #[inline(always)]
    fn deref(&self) -> &[Value] {
        // Two branches, which the processor predicts better than one jump through a table.
        if let Slots::Many(v) = self {
            v
        } else if let Slots::Two(v) = self {
            v
        } else if let Slots::One(v) = self {
            v
        } else {
            &[]
        }
    }
}
impl std::ops::DerefMut for Slots {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut [Value] {
        match self {
            Slots::Many(v) => v,
            Slots::Two(v) => v,
            Slots::One(v) => v,
            Slots::None => &mut [],
        }
    }
}

impl Obj {
    pub const EXTENSIBLE: u8 = 1;
    /// It is a prototype of another object, so a change of its fields makes caches invalid.
    pub const IS_PROTO: u8 = 2;
    /// A function whose `length`, `name` and `prototype` were not created yet.
    pub const LAZY: u8 = 4;
    /// An array with a locked length.
    pub const LEN_RO: u8 = 8;
    /// The global object. The host creates its properties only on demand.
    pub const GLOBAL: u8 = 16;
}

impl Entry for Obj {
    fn dead() -> Self {
        Obj { shape: 0, flags: 0, slots: Slots::None, kind: Kind::Ordinary }
    }
}

pub type NativeFn = fn(&mut Vm, Args) -> Result<Value, Throw>;

/// An exception on its way to the nearest `catch`. `EMPTY` means an interruption of the script, which the code of a
/// page can't catch.
#[derive(Clone, Copy, Debug)]
pub struct Throw(pub(crate) Value);

pub type JsResult<T = Value> = Result<T, Throw>;

pub enum Kind {
    Ordinary,
    /// A dense array: `EMPTY` is a hole, the length is the length of the vector.
    Array(Vec<Value>),
    /// A sparse array: elements are ordinary properties with numbers as keys.
    SlowArray(u32),
    Function(Closure),
    Native(Native),
    /// A function of the host as a Rust closure.
    HostFn(Box<HostFn>),
    Bound(Box<Bound>),
    Proxy(Box<ProxyData>),
    Primitive(Value),
    Error(Box<Trace>),
    Date(f64),
    RegExp(Box<RegExpData>),
    Map(Box<Table>),
    Set(Box<Table>),
    /// A weak map or, with `Table::is_set`, a weak set.
    WeakMap(Box<Table>),
    WeakRef(Value),
    Registry(Box<Registry>),
    Arguments(Box<ArgsData>),
    Promise(PromiseData),
    Generator(Box<GenData>),
    Iter(Box<IterState>),
    Buffer(Box<BufferData>),
    Typed(Box<TypedData>),
    DataView(Box<TypedData>),
    ModuleNs(u32),
    ForIn(Box<ForInState>),
    ImportCell { env: u32, slot: u16 },
    Accessor(Value, Value),
    /// The environment of `eval`: an object that code does not see.
    VarObj,
    RawJson,
    Host(Box<HostData>),
    /// A thing of the host described with a kind and a number, such as a DOM node. It allocates nothing. The upper
    /// bits of the kind are the number of the realm.
    Foreign(u32, u32),
    Intl(Box<crate::builtins::intl::IntlData>),
    DisposeStack(DisposeStack),
    /// `WebAssembly.Module`.
    WasmModule(Arc<rf_wasm::Module>),
    /// The object of something in the store of WebAssembly.
    Wasm(rf_wasm::Thing),
}

pub struct Closure {
    pub tpl: Rc<Template>,
    pub env: u32,
    pub home: ObjId,
    /// A function that initialises the fields of a class.
    pub fields: ObjId,
    pub realm: u16,
}

/// The usual case of a small built-in function: `this`, the arguments and the result. The interpreter's fast loop calls
/// it without preparing a call, so it can neither throw nor run scripts nor collect memory. `None`: the case is not
/// the usual one, nothing has changed and [`Native::f`] has to do the work.
pub type Quick = fn(&mut Heap, Value, &[Value]) -> Option<Value>;

#[derive(Clone, Copy)]
pub struct Native {
    pub f: NativeFn,
    pub quick: Option<Quick>,
    pub name: PropKey,
    pub len: u8,
    pub ctor: bool,
    /// Przedrostek nazwy: 0 brak, 1 `get`, 2 `set`.
    pub prefix: u8,
    pub realm: u16,
    /// A function of the host: works in the realm of the object that it was called on.
    pub host: bool,
}

pub type HostCall = dyn Fn(&mut Vm, Args) -> JsResult;
pub struct HostFn {
    pub f: Rc<HostCall>,
    pub n: Native,
}

pub struct Bound {
    pub target: ObjId,
    pub this: Value,
    pub args: Vec<Value>,
}

pub struct ProxyData {
    /// None after `revoke()`.
    pub target: ObjId,
    pub handler: ObjId,
    pub callable: bool,
    pub ctor: bool,
}

#[derive(Clone)]
pub struct TraceFrame {
    pub script: Rc<Script>,
    pub pos: u32,
    pub func: PropKey,
}
pub type Trace = Vec<TraceFrame>;

pub struct RegExpData {
    pub source: StrId,
    pub flags: u16,
    pub prog: Rc<crate::regexp::Program>,
    /// Created directly by `%RegExp%`, not by a derived class.
    pub plain: bool,
    pub realm: u16,
}

pub struct Registry {
    pub callback: Value,
    pub cells: Vec<Cell>,
    pub queued: bool,
}
pub struct Cell {
    pub target: Value,
    pub token: Value,
    pub held: Value,
    pub dead: bool,
}

pub struct ArgsData {
    pub elems: Vec<Value>,
    /// The tie to parameters: the environment and the field for each index.
    pub env: u32,
    pub slots: Vec<u16>,
    /// Attributes of elements; empty as long as all are ordinary.
    pub attrs: Vec<u8>,
}
impl ArgsData {
    pub fn attr(&self, i: usize) -> u8 {
        self.attrs.get(i).copied().unwrap_or(crate::heap::WEC)
    }
}

/// A promise and the functions that settle it. `resolve` equal to `EMPTY` means an ordinary promise, which the engine
/// settles directly.
#[derive(Clone, Copy)]
pub struct Cap {
    pub promise: Value,
    pub resolve: Value,
    pub reject: Value,
}
#[derive(Clone, Copy)]
pub enum Reaction {
    Then { ok: Value, err: Value, cap: Option<Cap> },
    /// Resumes a function that waits at `await`.
    Await(ObjId),
}
/// It lives in the object itself: most promises are settled before anybody waits for them.
pub struct PromiseData {
    pub state: PState,
    pub handled: bool,
}
pub enum PState {
    Pending,
    /// Pending, and one function waits for it at `await`: so common that it gets by without an allocation.
    Awaited(ObjId),
    Waited(Box<Reactions>),
    Fulfilled(Value),
    Rejected(Value),
}
/// What waits for a promise. Almost always that is one thing.
pub struct Reactions {
    pub first: Reaction,
    pub rest: Vec<Reaction>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GenState {
    Start,
    Suspended,
    Running,
    /// An async generator waits for the value of `return()` after its end.
    Draining,
    Done,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GenKind {
    Sync,
    AsyncFn,
    AsyncGen,
}
/// A suspended frame of a function.
pub struct GenData {
    pub kind: GenKind,
    pub state: GenState,
    pub code: Option<Rc<Code>>,
    pub func: ObjId,
    pub pc: u32,
    pub env: u32,
    pub envs: u16,
    pub realm: u16,
    pub new_target: Value,
    /// Funkcja, `this` i rejestry.
    pub window: Vec<Value>,
    /// The promise of the result of an async function.
    pub promise: Value,
    pub queue: VecDeque<GenRequest>,
}
#[derive(Clone, Copy)]
pub struct GenRequest {
    pub mode: Mode,
    pub value: Value,
    pub cap: Cap,
}
/// The way of resuming a generator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Next,
    Return,
    Throw,
}

pub enum IterState {
    /// `kind`: 0 keys, 1 values, 2 pairs.
    Array { target: Value, pos: f64, kind: u8 },
    Map { map: ObjId, seq: u32, kind: u8 },
    Set { set: ObjId, seq: u32, kind: u8 },
    Str { s: StrId, pos: u32 },
    RegExp { rx: ObjId, s: StrId, global: bool, unicode: bool },
    Helper(Helper),
    /// The wrapper from `Iterator.from`.
    Wrap { it: Value, next: Value },
    /// Iterator synchroniczny widziany jako asynchroniczny.
    FromSync { it: Value, next: Value },
    /// Finished; the number of the kind that it belonged to.
    Done(u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HelperKind {
    Map,
    Filter,
    Take,
    Drop,
    FlatMap,
    Concat,
    Zip,
    ZipKeyed,
    Chunks,
    /// Sliding windows; `mode` 1 gives incomplete ones too.
    Windows,
}
pub struct Helper {
    pub kind: HelperKind,
    pub it: Value,
    pub next: Value,
    pub func: Value,
    pub count: f64,
    /// The current inner iterator (`flatMap`, `concat`).
    pub inner: Option<(Value, Value)>,
    /// Data of `concat` and `zip`: iterators, methods, paddings and keys.
    pub list: Vec<Value>,
    pub list2: Vec<Value>,
    pub pads: Vec<Value>,
    pub keys: Vec<PropKey>,
    /// Tryb `zip`: 0 shortest, 1 longest, 2 strict.
    pub mode: u8,
    pub started: bool,
    pub running: bool,
}

pub struct BufferData {
    pub data: Vec<u8>,
    pub max: Option<usize>,
    pub detached: bool,
    pub shared: bool,
    /// The bytes belong to a memory of WebAssembly, and only that can take them away.
    pub fixed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Elem {
    I8,
    U8,
    U8C,
    I16,
    U16,
    I32,
    U32,
    F16,
    F32,
    F64,
    I64,
    U64,
}
impl Elem {
    pub fn size(self) -> usize {
        use Elem::*;
        match self {
            I8 | U8 | U8C => 1,
            I16 | U16 | F16 => 2,
            I32 | U32 | F32 => 4,
            F64 | I64 | U64 => 8,
        }
    }
    pub fn is_big(self) -> bool {
        matches!(self, Elem::I64 | Elem::U64)
    }
}
pub struct TypedData {
    pub buf: ObjId,
    pub elem: Elem,
    pub offset: usize,
    /// The length in elements; none means following the length of the buffer.
    pub len: Option<usize>,
}

pub struct ForInState {
    pub obj: ObjId,
    pub keys: Vec<PropKey>,
    pub pos: usize,
    /// Keys already visited or hidden.
    pub seen: Option<Box<crate::heap::FxMap<PropKey, ()>>>,
    /// An ordinary object unchanged since the beginning: keys need no checking.
    pub shape: u32,
}

/// `DisposableStack`: an array of resources as in `using`, undefined after releasing.
#[derive(Clone, Copy)]
pub struct DisposeStack {
    pub is_async: bool,
    pub list: Value,
}

/// A host object: Rust data and behaviour common for the class.
pub struct HostData {
    pub class: Rc<dyn HostClass>,
    pub data: Box<dyn Any>,
    /// The realm in which the object was made. Only there do the numbers in `data` mean anything.
    pub realm: u16,
}

/// Behaviour of host objects that can't be described with ordinary properties: access by name or index (`NodeList`,
/// `dataset`). The default methods mean an object without such access.
///
/// The key comes as a [`PropKey`]: [`PropKey::as_index`] gives an index, and [`Vm::key_text`] the text of a name.
#[allow(unused_variables)]
pub trait HostClass {
    /// Whether the object has access by name or index at all. When not, the engine does not ask for the other methods
    /// and can use caches.
    fn exotic(&self) -> bool {
        false
    }
    /// Whether names of the object hide properties of the prototype (as in `dataset`).
    fn overrides(&self) -> bool {
        false
    }
    /// The value under a name or an index, or `None` when there is none.
    fn get(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> JsResult<Option<Value>> {
        Ok(None)
    }
    /// Writing; `false` means that the object does not handle it and an ordinary property should be created.
    fn set(&self, vm: &mut Vm, this: ObjId, key: PropKey, value: Value) -> JsResult<bool> {
        Ok(false)
    }
    /// Deleting; `None` means that the object has no such name.
    fn delete(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> JsResult<Option<bool>> {
        Ok(None)
    }
    /// Nazwy wyliczalne: najpierw indeksy, potem napisy.
    fn keys(&self, vm: &mut Vm, this: ObjId) -> JsResult<Vec<PropKey>> {
        Ok(Vec::new())
    }
    /// Whether names (not indices) show up in `for-in` and `Object.keys`.
    fn names_enumerable(&self) -> bool {
        true
    }
    /// Whether [`HostClass::set`] handles writing of the name; otherwise it is read-only.
    fn writable(&self) -> bool {
        false
    }
    /// Shows the collector the JS values held in the data of the object. Such data may change only through
    /// [`Vm::host_data_mut`], otherwise a collection in progress would not learn about it.
    fn trace(&self, data: &dyn Any, m: &mut Marker) {}
}

/// A host that knows by itself that some objects keep others alive, such as nodes of one tree.
#[allow(unused_variables)]
pub trait Embedder {
    /// Marks what follows from the objects already marked. The engine asks again as long as there is something new.
    fn trace(&self, m: &mut Marker);
    /// The end of a collection. `live` tells which objects survived; numbers of the others will go to new objects.
    fn swept(&self, live: &dyn Fn(ObjId) -> bool);
    /// A property that neither an object [`Vm::new_foreign`] nor its prototypes have, such as `document.nameOfForm`.
    fn missing(&self, vm: &mut Vm, o: ObjId, key: PropKey) -> Option<Value> {
        None
    }
}

// ----- mapy i zbiory -----

/// A hash table with the order of adding. An iterator remembers the serial number of an entry, so it survives removing
/// and making the table dense.
#[derive(Default)]
pub struct Table {
    list: Vec<TEntry>,
    index: Vec<u32>,
    live: u32,
    seq: u32,
    pub is_set: bool,
}
struct TEntry {
    key: Value,
    val: Value,
    seq: u32,
}

/// The hash and equality of a BigInt key need its value.
type Bigs = Arena<crate::bigint::BigInt>;
fn hash_value(h: &Bigs, k: Value) -> usize {
    let bits = match k.as_big() {
        Some(b) => h[b].to_u64_wrap(),
        None => k.bits(),
    };
    let x = bits.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (x ^ x >> 32) as usize
}

impl Table {
    /// The key in a form in which equal means the same bits (except for BigInt).
    pub fn normalize(h: &mut Heap, k: Value) -> Value {
        if let Some(s) = k.as_str() {
            return Value::str(h.atom_of(s));
        }
        match k.as_num() {
            Some(0.0) => Value::ZERO,
            // Arithmetic leaves whole numbers as floating point.
            Some(f) if !k.is_int() => Value::num(f),
            _ => k,
        }
    }
    fn same(h: &Bigs, a: Value, b: Value) -> bool {
        a == b
            || matches!((a.as_big(), b.as_big()), (Some(x), Some(y)) if h[x].cmp(&h[y]).is_eq())
    }
    fn find(&self, h: &Bigs, k: Value) -> Option<usize> {
        if self.index.is_empty() {
            return self.list.iter().position(|e| Self::same(h, e.key, k));
        }
        let mask = self.index.len() - 1;
        let mut i = hash_value(h, k) & mask;
        loop {
            let e = self.index[i];
            if e == NONE {
                return None;
            }
            if Self::same(h, self.list[e as usize].key, k) {
                return Some(e as usize);
            }
            i = (i + 1) & mask;
        }
    }
    pub fn len(&self) -> usize {
        self.live as usize
    }
    pub fn get(&self, h: &Bigs, k: Value) -> Option<Value> {
        self.find(h, k).map(|i| self.list[i].val)
    }
    /// The key has to be normalised.
    pub fn set(&mut self, h: &Bigs, k: Value, v: Value) {
        if let Some(i) = self.find(h, k) {
            self.list[i].val = v;
            return;
        }
        if self.list.len() > 8 && self.list.len() > self.live as usize * 2 {
            self.compact(h);
        }
        self.list.push(TEntry { key: k, val: v, seq: self.seq });
        self.seq += 1;
        self.live += 1;
        if self.list.len() * 4 > self.index.len() * 3 {
            self.reindex(h);
        } else if !self.index.is_empty() {
            self.link(h, self.list.len() - 1);
        }
    }
    fn link(&mut self, h: &Bigs, e: usize) {
        let mask = self.index.len() - 1;
        let mut i = hash_value(h, self.list[e].key) & mask;
        while self.index[i] != NONE {
            i = (i + 1) & mask;
        }
        self.index[i] = e as u32;
    }
    fn reindex(&mut self, h: &Bigs) {
        self.index.clear();
        if self.list.len() <= 8 {
            return;
        }
        self.index.resize((self.list.len() * 2).next_power_of_two(), NONE);
        for e in 0..self.list.len() {
            // Removed entries stay on the list, but not in the index.
            if !self.list[e].key.is_empty() {
                self.link(h, e);
            }
        }
    }
    fn compact(&mut self, h: &Bigs) {
        self.list.retain(|e| !e.key.is_empty());
        if self.list.capacity() > self.list.len() * 4 {
            self.list.shrink_to(self.list.len() * 2);
        }
        self.reindex(h);
    }
    pub fn remove(&mut self, h: &Bigs, k: Value) -> bool {
        let Some(i) = self.find(h, k) else { return false };
        if !self.index.is_empty() {
            // Removing with a shift of the following ones, without tombstones.
            let mask = self.index.len() - 1;
            let mut hole = hash_value(h, k) & mask;
            while self.index[hole] != i as u32 {
                hole = (hole + 1) & mask;
            }
            let mut j = hole;
            loop {
                j = (j + 1) & mask;
                let e = self.index[j];
                if e == NONE {
                    break;
                }
                let home = hash_value(h, self.list[e as usize].key) & mask;
                if (j.wrapping_sub(home) & mask) >= (j.wrapping_sub(hole) & mask) {
                    self.index[hole] = e;
                    hole = j;
                }
            }
            self.index[hole] = NONE;
        }
        self.list[i].key = Value::EMPTY;
        self.list[i].val = Value::UNDEFINED;
        self.live -= 1;
        if self.live == 0 {
            self.clear();
        }
        true
    }
    pub fn clear(&mut self) {
        self.list = Vec::new();
        self.index = Vec::new();
        self.live = 0;
    }
    /// The first live entry with a number of at least `seq`: key, value, next number.
    pub fn next(&self, seq: u32) -> Option<(Value, Value, u32)> {
        // Without removals the number minus the first number is simply the position on the list.
        let first = self.list.first()?.seq;
        let guess = seq.saturating_sub(first) as usize;
        let i = match self.list.get(guess) {
            Some(e) if e.seq == seq => guess,
            _ => self.list.partition_point(|e| e.seq < seq),
        };
        self.list[i..].iter().find(|e| !e.key.is_empty()).map(|e| (e.key, e.val, e.seq + 1))
    }
    /// Shows up to `n` entries beginning with the number `at`. Returns the number at which the next part begins.
    pub fn part(&self, at: u32, n: usize, mut f: impl FnMut(Value, Value)) -> Option<u32> {
        let from = self.list.partition_point(|e| e.seq < at);
        let part = &self.list[from..(from + n).min(self.list.len())];
        part.iter().filter(|e| !e.key.is_empty()).for_each(|e| f(e.key, e.val));
        (from + n < self.list.len()).then(|| self.list[from + n].seq)
    }
    pub fn entries(&self) -> impl Iterator<Item = (Value, Value)> + '_ {
        self.list.iter().filter(|e| !e.key.is_empty()).map(|e| (e.key, e.val))
    }
    pub fn bytes(&self) -> usize {
        self.list.capacity() * size_of::<TEntry>() + self.index.len() * 4 + size_of::<Table>()
    }
}

// ----- garbage collection -----

impl Kind {
    pub fn heap_bytes(&self) -> usize {
        match self {
            Kind::Array(v) => v.capacity() * 8,
            Kind::Arguments(a) => a.elems.capacity() * 8 + size_of::<ArgsData>(),
            Kind::Map(t) | Kind::Set(t) | Kind::WeakMap(t) => t.bytes(),
            Kind::Buffer(b) => b.data.capacity() + size_of::<BufferData>(),
            Kind::Generator(g) => g.window.capacity() * 8 + size_of::<GenData>(),
            Kind::Promise(PromiseData { state: PState::Waited(r), .. }) => {
                size_of::<Reactions>() + r.rest.capacity() * size_of::<Reaction>()
            }
            Kind::Iter(_) => size_of::<IterState>(),
            Kind::Error(t) => t.capacity() * size_of::<TraceFrame>(),
            Kind::ForIn(f) => f.keys.capacity() * 4 + size_of::<ForInState>(),
            Kind::Typed(_) | Kind::DataView(_) => size_of::<TypedData>(),
            Kind::RegExp(_) => size_of::<RegExpData>(),
            Kind::Bound(b) => b.args.capacity() * 8 + size_of::<Bound>(),
            Kind::WasmModule(m) => m.memory_used(),
            _ => 0,
        }
    }
    /// The realm without which the object does not work.
    fn realm(&self) -> Option<u16> {
        Some(match self {
            Kind::Function(c) => c.realm,
            Kind::Native(n) => n.realm,
            Kind::HostFn(n) => n.n.realm,
            Kind::Foreign(tag, _) => (tag >> 8) as u16,
            Kind::Host(h) => h.realm,
            Kind::RegExp(r) => r.realm,
            Kind::Generator(g) => g.realm,
            _ => return None,
        })
    }
    pub fn trace(&self, m: &mut Marker, h: &Heap) {
        if let Some(r) = self.realm() {
            m.realm(r as usize);
        }
        match self {
            Kind::Function(c) => {
                c.tpl.trace(m);
                m.env(c.env, h);
                m.obj(c.home);
                m.obj(c.fields);
            }
            Kind::Native(n) => m.key(n.name),
            Kind::HostFn(f) => m.key(f.n.name),
            Kind::Bound(b) => {
                m.obj(b.target);
                m.value(b.this);
                m.values(&b.args);
            }
            Kind::Proxy(p) => {
                m.obj(p.target);
                m.obj(p.handler);
            }
            Kind::Primitive(v) => m.value(*v),
            Kind::Error(t) => {
                for f in t.iter() {
                    f.script.trace(m);
                    m.key(f.func);
                }
            }
            Kind::RegExp(r) => m.str(r.source.0),
            Kind::Host(h) => h.class.trace(&*h.data, m),
            Kind::Map(t) | Kind::Set(t) => {
                for (k, v) in t.entries() {
                    m.value(k);
                    m.value(v);
                }
            }
            Kind::Arguments(a) => {
                m.values(&a.elems);
                m.env(a.env, h);
            }
            Kind::Promise(p) => match &p.state {
                PState::Pending => {}
                PState::Awaited(g) => m.obj(*g),
                PState::Waited(r) => {
                    r.first.trace(m);
                    r.rest.iter().for_each(|r| r.trace(m));
                }
                PState::Fulfilled(v) | PState::Rejected(v) => m.value(*v),
            },
            Kind::Generator(g) => {
                m.obj(g.func);
                m.env(g.env, h);
                m.value(g.new_target);
                m.values(&g.window);
                m.value(g.promise);
                if let Some(c) = &g.code {
                    c.trace(m, h);
                }
                for q in &g.queue {
                    m.value(q.value);
                    q.cap.trace(m);
                }
            }
            Kind::Iter(i) => i.trace(m),
            Kind::Typed(t) | Kind::DataView(t) => m.obj(t.buf),
            Kind::ForIn(f) => {
                m.obj(f.obj);
                f.keys.iter().for_each(|&k| m.key(k));
                if let Some(s) = &f.seen {
                    s.keys().for_each(|&k| m.key(k));
                }
            }
            Kind::ImportCell { env, .. } => m.env(*env, h),
            Kind::Accessor(g, s) => {
                m.value(*g);
                m.value(*s);
            }
            Kind::DisposeStack(d) => m.value(d.list),
            Kind::Intl(i) => i.trace(m),
            _ => {}
        }
    }
}

impl Cap {
    pub fn trace(&self, m: &mut Marker) {
        m.value(self.promise);
        m.value(self.resolve);
        m.value(self.reject);
    }
}
impl Reaction {
    pub fn trace(&self, m: &mut Marker) {
        match self {
            Reaction::Then { ok, err, cap } => {
                m.value(*ok);
                m.value(*err);
                if let Some(c) = cap {
                    c.trace(m);
                }
            }
            Reaction::Await(g) => m.obj(*g),
        }
    }
}
impl IterState {
    fn trace(&self, m: &mut Marker) {
        match self {
            IterState::Array { target, .. } => m.value(*target),
            IterState::Map { map: o, .. } | IterState::Set { set: o, .. } => m.obj(*o),
            IterState::Str { s, .. } => m.str(s.0),
            IterState::RegExp { rx, s, .. } => {
                m.obj(*rx);
                m.str(s.0);
            }
            IterState::Helper(h) => {
                for v in [h.it, h.next, h.func] {
                    m.value(v);
                }
                if let Some((a, b)) = h.inner {
                    m.value(a);
                    m.value(b);
                }
                m.values(&h.list);
                m.values(&h.list2);
                m.values(&h.pads);
                h.keys.iter().for_each(|&k| m.key(k));
            }
            IterState::Wrap { it, next } | IterState::FromSync { it, next } => {
                m.value(*it);
                m.value(*next);
            }
            IterState::Done(_) => {}
        }
    }
}
