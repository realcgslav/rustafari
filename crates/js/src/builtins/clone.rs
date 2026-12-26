//! Copying of structures (`structuredClone`, `postMessage`). A value is taken apart into [`Packed`] in the realm of the
//! sender and put together in the realm of the receiver, so no page gets objects or functions of another. A packed value
//! refers to nothing in the heap, so it can go to an engine in another thread.

use super::{I, typed::KINDS};
use crate::{
    atoms,
    bigint::BigInt,
    code::ErrKind,
    heap::{E, FxMap},
    interp::Vm,
    object::{BufferData, Elem, JsResult, Kind, Obj, TypedData},
    string::{JsStr, View},
    value::{ObjId, PropKey, StrId, Value},
};
use std::sync::Arc;

/// A value that needs no memory, or the number of a part, a text or a big integer.
#[derive(Clone, Copy)]
enum Item {
    Plain(Value),
    Part(usize),
    Text(usize),
    Big(usize),
}

/// A name of a property: an index or the number of a text.
#[derive(Clone, Copy)]
enum Name {
    Index(u32),
    Text(usize),
}

type Fields = Vec<(Name, Item)>;

enum Part {
    Object(Fields),
    Array(u32, Fields),
    Boxed(Item),
    Date(f64),
    RegExp(usize, u16),
    Map(Vec<(Item, Item)>),
    Set(Vec<Item>),
    Error { kind: ErrKind, message: Option<Item>, stack: Option<Item>, cause: Option<Item> },
    Buffer { data: Vec<u8>, max: Option<usize> },
    View { buf: usize, elem: Option<Elem>, offset: usize, len: Option<usize> },
    /// `WebAssembly.Module`. Both sides share it, because nothing changes in it.
    Module(Arc<rf_wasm::Module>),
    /// An object that only the host knows.
    Host(usize),
}

/// Characters of a string. The strings of an engine are counted by it alone, so they can't leave its thread.
enum Text {
    Latin1(Box<[u8]>),
    Wide(Box<[u16]>),
}

/// A copy of a value that depends on no realm and no engine.
pub struct Packed {
    parts: Vec<Part>,
    /// Strings and names of properties, each of them once.
    texts: Vec<Text>,
    bigs: Vec<BigInt>,
    root: Item,
}

impl Packed {
    /// About how much memory it takes.
    pub fn bytes(&self) -> usize {
        let fields = |f: &Fields| f.len() * size_of::<(Name, Item)>();
        let part = |p: &Part| match p {
            Part::Object(f) | Part::Array(_, f) => fields(f),
            Part::Map(l) => l.len() * size_of::<(Item, Item)>(),
            Part::Set(l) => l.len() * size_of::<Item>(),
            Part::Buffer { data, .. } => data.len(),
            Part::Module(m) => m.memory_used(),
            _ => 0,
        };
        let text = |t: &Text| match t {
            Text::Latin1(b) => b.len(),
            Text::Wide(b) => b.len() * 2,
        };
        let parts: usize = self.parts.iter().map(|p| size_of::<Part>() + part(p)).sum();
        let texts: usize = self.texts.iter().map(|t| size_of::<Text>() + text(t)).sum();
        size_of::<Packed>() + parts + texts + self.bigs.iter().map(BigInt::bytes).sum::<usize>()
    }
}

/// What the host does with an object the engine can't copy: its number in a list of the host, or `None` when it can't
/// be copied.
pub type HostPack<'a> = &'a mut dyn FnMut(&mut Vm, ObjId) -> JsResult<Option<usize>>;

struct Packer<'a> {
    parts: Vec<Part>,
    texts: Vec<Text>,
    bigs: Vec<BigInt>,
    /// Numbers of the strings met so far.
    known: FxMap<StrId, usize>,
    seen: FxMap<ObjId, usize>,
    /// Buffers that change their owner instead of being copied.
    moved: Vec<ObjId>,
    host: HostPack<'a>,
}

impl Packer<'_> {
    fn item(&mut self, vm: &mut Vm, v: Value) -> JsResult<Item> {
        let Some(o) = v.as_obj() else {
            if v.is_symbol() {
                return Err(refuse(vm));
            }
            if let Some(b) = v.as_big() {
                self.bigs.push(vm.heap.bigs[b].clone());
                return Ok(Item::Big(self.bigs.len() - 1));
            }
            return Ok(v.as_str().map_or(Item::Plain(v), |s| Item::Text(self.text(vm, s))));
        };
        if let Some(&i) = self.seen.get(&o) {
            return Ok(Item::Part(i));
        }
        vm.guard()?;
        let i = self.parts.len();
        self.seen.insert(o, i);
        // The place is taken at once, because an object can contain itself.
        self.parts.push(Part::Object(vec![]));
        let p = self.part(vm, o)?;
        self.parts[i] = p;
        Ok(Item::Part(i))
    }

    fn text(&mut self, vm: &mut Vm, s: StrId) -> usize {
        *self.known.entry(s).or_insert_with(|| {
            self.texts.push(match vm.heap.flat(s) {
                View::L(b) => Text::Latin1(b.into()),
                View::W(u) => Text::Wide(u.into()),
            });
            self.texts.len() - 1
        })
    }

    fn part(&mut self, vm: &mut Vm, o: ObjId) -> JsResult<Part> {
        // Klasy z plików JS gospodarza, np. `Blob`, są dla silnika zwykłymi obiektami.
        if matches!(vm.heap.objs[o.0].kind, Kind::Ordinary) {
            if let Some(i) = (self.host)(vm, o)? {
                return Ok(Part::Host(i));
            }
            if vm.heap.objs[o.0].flags & Obj::GLOBAL != 0 {
                return Err(refuse(vm));
            }
            return Ok(Part::Object(self.fields(vm, o)?));
        }
        Ok(match &vm.heap.objs[o.0].kind {
            Kind::Array(a) => {
                let n = a.len() as u32;
                Part::Array(n, self.fields(vm, o)?)
            }
            Kind::SlowArray(n) => {
                let n = *n;
                Part::Array(n, self.fields(vm, o)?)
            }
            Kind::Primitive(v) if v.is_symbol() => return Err(refuse(vm)),
            Kind::Primitive(v) => {
                let v = *v;
                Part::Boxed(self.item(vm, v)?)
            }
            Kind::Date(t) => Part::Date(*t),
            Kind::RegExp(r) => {
                let (source, flags) = (r.source, r.flags);
                Part::RegExp(self.text(vm, source), flags)
            }
            Kind::Map(t) => {
                let list: Vec<(Value, Value)> = t.entries().collect();
                Part::Map(list.into_iter().map(|(k, v)| Ok((self.item(vm, k)?, self.item(vm, v)?))).collect::<JsResult<_>>()?)
            }
            Kind::Set(t) => {
                let list: Vec<Value> = t.entries().map(|e| e.0).collect();
                Part::Set(list.into_iter().map(|k| self.item(vm, k)).collect::<JsResult<_>>()?)
            }
            Kind::Error(_) => self.error(vm, o)?,
            Kind::Buffer(b) if b.shared => return Err(refuse(vm)),
            Kind::Buffer(b) => {
                if b.detached {
                    return Err(refuse(vm));
                }
                // A buffer that moves is emptied only when everything has been taken apart.
                let data = if self.moved.contains(&o) { vec![] } else { b.data.clone() };
                Part::Buffer { data, max: b.max }
            }
            Kind::Typed(t) => {
                let (buf, elem, offset, len) = (t.buf, Some(t.elem), t.offset, t.len);
                self.view(vm, buf, elem, offset, len)?
            }
            Kind::DataView(t) => {
                let (buf, offset, len) = (t.buf, t.offset, t.len);
                self.view(vm, buf, None, offset, len)?
            }
            Kind::Arguments(_) => Part::Object(self.fields(vm, o)?),
            Kind::WasmModule(m) => {
                let m = m.clone();
                // The host may refuse it, because a module can't be kept on the disk.
                (self.host)(vm, o)?;
                Part::Module(m)
            }
            Kind::Wasm(_) => return Err(refuse(vm)),
            _ => match (self.host)(vm, o)? {
                Some(i) => Part::Host(i),
                None => return Err(refuse(vm)),
            },
        })
    }

    fn view(&mut self, vm: &mut Vm, buf: ObjId, elem: Option<Elem>, offset: usize, len: Option<usize>) -> JsResult<Part> {
        let Item::Part(buf) = self.item(vm, buf.into())? else { unreachable!() };
        Ok(Part::View { buf, elem, offset, len })
    }

    fn fields(&mut self, vm: &mut Vm, o: ObjId) -> JsResult<Fields> {
        let keys = vm.own_keys(o)?;
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            // An earlier getter could remove a later property.
            if !vm.is_symbol(k)
                && let Some(p) = vm.own(o, k).filter(|p| p.flags & E != 0)
            {
                let v = if p.v.is_accessor() { vm.get(o, k)? } else { p.v };
                let name = k.as_index().map_or_else(|| Name::Text(self.text(vm, k.str())), Name::Index);
                out.push((name, self.item(vm, v)?));
            }
        }
        Ok(out)
    }

    fn error(&mut self, vm: &mut Vm, o: ObjId) -> JsResult<Part> {
        let name = vm.get(o, atoms::name)?;
        let name = if name.is_undefined() { String::new() } else { vm.to_text(name)? };
        let kind = match &*name {
            "TypeError" => ErrKind::Type,
            "RangeError" => ErrKind::Range,
            "ReferenceError" => ErrKind::Reference,
            "SyntaxError" => ErrKind::Syntax,
            "EvalError" => ErrKind::Eval,
            "URIError" => ErrKind::Uri,
            _ => ErrKind::Error,
        };
        let own = |vm: &mut Vm, k: PropKey| -> JsResult<Option<Value>> { if vm.owns(o, k) { vm.get(o, k).map(Some) } else { Ok(None) } };
        let message = own(vm, atoms::message)?.map(|v| vm.to_str(v)).transpose()?.map(|s| Item::Text(self.text(vm, s)));
        let k = vm.key("stack");
        let stack = vm.get(o, k)?;
        let cause = own(vm, atoms::cause)?.map(|v| self.item(vm, v)).transpose()?;
        let stack = stack.as_str().map(|s| Item::Text(self.text(vm, s)));
        Ok(Part::Error { kind, message, stack, cause })
    }
}

/// The host makes a `DataCloneError`; without one it is a plain exception.
fn refuse(vm: &mut Vm) -> crate::Throw {
    match vm.refuse_clone {
        Some(f) => f(vm),
        None => vm.type_error("The object could not be cloned."),
    }
}

impl Vm {
    /// The exception thrown when a value can't be copied.
    pub fn set_clone_error(&mut self, f: fn(&mut Vm) -> crate::Throw) {
        self.refuse_clone = Some(f);
    }

    /// Takes a value apart. Buffers from `moved` become property of the copy.
    pub fn pack(&mut self, v: Value, moved: &[ObjId], host: HostPack) -> JsResult<Packed> {
        let mut p = Packer { parts: vec![], texts: vec![], bigs: vec![], known: FxMap::default(), seen: FxMap::default(), moved: moved.to_vec(), host };
        let root = p.item(self, v)?;
        for &o in moved {
            let data = self.detach(o);
            if let Some(&i) = p.seen.get(&o)
                && let Part::Buffer { data: d, .. } = &mut p.parts[i]
            {
                *d = data;
            }
        }
        let p = Packed { parts: p.parts, texts: p.texts, bigs: p.bigs, root };
        // A loop that only sends messages also has to come to a safepoint.
        self.heap.charge(p.bytes());
        Ok(p)
    }

    /// Puts a value together from objects of the current realm.
    pub fn unpack(&mut self, p: Packed, host: &mut dyn FnMut(&mut Vm, usize) -> JsResult) -> JsResult {
        // Whatever is made here lives until the end of the native function that asked.
        let texts: Vec<StrId> = p.texts.into_iter().map(|t| self.heap.str_from(match t {
            Text::Latin1(b) => JsStr::latin1(&b),
            Text::Wide(u) => JsStr::wide(&u),
        })).collect();
        let bigs: Vec<Value> = p.bigs.into_iter().map(|b| self.heap.new_big(b)).collect();
        let simple = |i: &Item| match *i {
            Item::Plain(v) => v,
            Item::Text(i) => Value::str(texts[i]),
            Item::Big(i) => bigs[i],
            Item::Part(_) => unreachable!(),
        };
        let mut made: Vec<Value> = Vec::with_capacity(p.parts.len());
        // First empty objects, then what is in them, because parts can point at each other.
        let mut parts = p.parts;
        for part in &mut parts {
            let v = match part {
                Part::Object(_) => self.object().into(),
                // Without many holes, an array is as quick as the one it was copied from.
                Part::Array(n, l) if *n as usize <= 2 * l.len() + 8 => self.array(vec![Value::EMPTY; *n as usize]).into(),
                Part::Array(n, _) => {
                    let a = self.array(vec![]);
                    let k = atoms::length;
                    self.set(a, k, Value::num(*n as f64))?;
                    a.into()
                }
                Part::Boxed(v) => self.to_object(simple(v))?.into(),
                Part::Date(t) => {
                    let p = self.intr(I::DateProto);
                    self.heap.new_obj(p, Kind::Date(*t)).into()
                }
                Part::RegExp(s, f) => self.regexp_copy(texts[*s], *f)?.into(),
                Part::Map(_) => {
                    let p = self.intr(I::MapProto);
                    self.heap.new_obj(p, Kind::Map(Box::default())).into()
                }
                Part::Set(_) => {
                    let p = self.intr(I::SetProto);
                    self.heap.new_obj(p, Kind::Set(Box::default())).into()
                }
                Part::Error { kind, message, .. } => self.bare_error(*kind, message.as_ref().map(simple)).into(),
                Part::Buffer { data, max } => {
                    let p = self.intr(I::ArrayBufferProto);
                    self.heap.charge(data.len());
                    self.heap.new_obj(p, Kind::Buffer(Box::new(BufferData { data: std::mem::take(data), max: *max, detached: false, shared: false, fixed: false }))).into()
                }
                // The buffer of a view always comes after it, because that is how a value is taken apart.
                Part::View { .. } => Value::UNDEFINED,
                Part::Module(m) => self.wasm_module(m.clone()).into(),
                Part::Host(i) => host(self, *i)?,
            };
            self.root(v);
            made.push(v);
        }
        for (i, part) in parts.iter().enumerate() {
            if let Part::View { buf, elem, offset, len } = part {
                let d = Box::new(TypedData { buf: made[*buf].as_obj().unwrap(), elem: elem.unwrap_or(Elem::U8), offset: *offset, len: *len });
                let (proto, kind) = match elem {
                    Some(e) => (KINDS[*e as usize].1, Kind::Typed(d)),
                    None => (I::DataViewProto, Kind::DataView(d)),
                };
                let proto = self.intr(proto);
                made[i] = self.heap.new_obj(proto, kind).into();
                self.root(made[i]);
            }
        }
        let value = |i: &Item| if let Item::Part(i) = i { made[*i] } else { simple(i) };
        // Objects of a list have the same names, so each of them is looked up once.
        let mut names: Vec<Option<PropKey>> = vec![None; texts.len()];
        for (i, part) in parts.iter().enumerate() {
            let o = made[i].as_obj();
            match part {
                Part::Object(l) | Part::Array(_, l) => l.iter().for_each(|(k, v)| {
                    let k = match *k {
                        Name::Index(i) => {
                            if let Kind::Array(a) = &mut self.heap.objs[o.unwrap().0].kind
                                && let Some(e) = a.get_mut(i as usize)
                            {
                                *e = value(v);
                                return;
                            }
                            PropKey::index(i)
                        }
                        Name::Text(i) => *names[i].get_or_insert_with(|| self.heap.key_of(texts[i])),
                    };
                    self.put_own(o.unwrap(), k, value(v))
                }),
                Part::Map(l) => {
                    for (k, v) in l {
                        self.table_set(o.unwrap(), value(k), value(v));
                    }
                }
                Part::Set(l) => l.iter().for_each(|k| self.table_set(o.unwrap(), value(k), Value::UNDEFINED)),
                Part::Error { stack, cause, .. } => {
                    if let Some(s) = stack {
                        let k = self.key("stack");
                        self.add_value(o.unwrap(), k, value(s), false);
                    }
                    if let Some(c) = cause {
                        self.add_value(o.unwrap(), atoms::cause, value(c), false);
                    }
                }
                _ => {}
            }
        }
        Ok(value(&p.root))
    }

    fn bare_error(&mut self, kind: ErrKind, message: Option<Value>) -> ObjId {
        let proto = self.intr(crate::ops::error_proto(kind));
        let o = self.heap.new_obj(proto, Kind::Error(Box::default()));
        if let Some(m) = message {
            self.add_value(o, atoms::message, m, false);
        }
        o
    }
}


/// Bytes of a packed value, which outlive the program: `IndexedDB` keeps them on disk.
/// Numbers of parts and lengths are written seven bits at a time.
#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn num(&mut self, mut n: usize) {
        while n > 127 {
            self.0.push(n as u8 | 128);
            n >>= 7;
        }
        self.0.push(n as u8);
    }
    /// A letter that says what follows, and a number.
    fn tag(&mut self, t: u8, n: usize) {
        self.0.push(t);
        self.num(n);
    }
    fn bytes(&mut self, b: &[u8]) {
        self.num(b.len());
        self.0.extend(b);
    }
    fn list<T>(&mut self, l: &[T], mut f: impl FnMut(&mut Out, &T)) {
        self.num(l.len());
        l.iter().for_each(|x| f(self, x));
    }
    fn text(&mut self, t: &Text) {
        match t {
            Text::Latin1(b) => {
                self.0.push(b's');
                self.bytes(b);
            }
            Text::Wide(u) => {
                self.0.push(b'w');
                self.bytes(&u.iter().flat_map(|u| u.to_le_bytes()).collect::<Vec<_>>());
            }
        }
    }
    fn item(&mut self, i: &Item) {
        match *i {
            Item::Part(i) => self.tag(b'p', i),
            Item::Text(i) => self.tag(b's', i),
            Item::Big(i) => self.tag(b'b', i),
            Item::Plain(v) if v.is_number() => {
                self.0.push(b'n');
                self.0.extend(v.as_num().unwrap_or(f64::NAN).to_le_bytes());
            }
            Item::Plain(v) => self.0.push(if v == Value::TRUE { b't' } else if v == Value::FALSE { b'f' } else if v.is_null() { b'0' } else { b'u' }),
        }
    }
    fn maybe(&mut self, v: &Option<Item>) {
        self.item(&v.unwrap_or(Item::Plain(Value::UNDEFINED)));
    }
    fn fields(&mut self, l: &Fields) {
        self.list(l, |out, (k, v)| {
            match *k {
                Name::Index(i) => out.tag(b'i', i as usize),
                Name::Text(i) => out.tag(b's', i),
            }
            out.item(v);
        });
    }
    fn part(&mut self, p: &Part) {
        match p {
            Part::Object(l) => {
                self.0.push(b'O');
                self.fields(l);
            }
            Part::Array(n, l) => {
                self.tag(b'A', *n as usize);
                self.fields(l);
            }
            Part::Boxed(v) => {
                self.0.push(b'B');
                self.item(v);
            }
            Part::Date(t) => {
                self.0.push(b'D');
                self.0.extend(t.to_le_bytes());
            }
            Part::RegExp(s, flags) => {
                self.tag(b'R', *s);
                self.num(*flags as usize);
            }
            Part::Map(l) => {
                self.0.push(b'M');
                self.list(l, |out, (k, v)| {
                    out.item(k);
                    out.item(v);
                });
            }
            Part::Set(l) => {
                self.0.push(b'S');
                self.list(l, Out::item);
            }
            Part::Error { kind, message, stack, cause } => {
                self.tag(b'E', ERRORS.iter().position(|k| k == kind).unwrap_or(0));
                [message, stack, cause].into_iter().for_each(|i| self.maybe(i));
            }
            Part::Buffer { data, max } => {
                self.0.push(b'F');
                self.bytes(data);
                self.num(max.map_or(0, |m| m + 1));
            }
            Part::View { buf, elem, offset, len } => {
                self.tag(b'V', *buf);
                self.num(elem.map_or(0, |e| e as usize + 1));
                self.num(*offset);
                self.num(len.map_or(0, |l| l + 1));
            }
            Part::Host(i) => self.tag(b'H', *i),
            // `written` has refused it.
            Part::Module(_) => {}
        }
    }
}

const ERRORS: [ErrKind; 7] = [ErrKind::Error, ErrKind::Type, ErrKind::Range, ErrKind::Reference, ErrKind::Syntax, ErrKind::Eval, ErrKind::Uri];
const ELEMS: [Elem; 12] = [Elem::I8, Elem::U8, Elem::U8C, Elem::I16, Elem::U16, Elem::I32, Elem::U32, Elem::F16, Elem::F32, Elem::F64, Elem::I64, Elem::U64];

/// Reads what [`Out`] wrote. The file may be damaged, so everything in it is checked.
struct In<'a> {
    rest: &'a [u8],
    /// How many texts, big integers and parts there are.
    texts: usize,
    bigs: usize,
    parts: usize,
}

impl In<'_> {
    fn byte(&mut self) -> Option<u8> {
        let (&b, rest) = self.rest.split_first()?;
        self.rest = rest;
        Some(b)
    }
    fn num(&mut self) -> Option<usize> {
        let mut out = 0;
        for shift in (0..63).step_by(7) {
            let b = self.byte()?;
            out |= ((b & 127) as usize) << shift;
            if b < 128 {
                return Some(out);
            }
        }
        None
    }
    fn below(&mut self, end: usize) -> Option<usize> {
        self.num().filter(|&n| n < end)
    }
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (a, rest) = self.rest.split_at_checked(n)?;
        self.rest = rest;
        Some(a)
    }
    fn bytes(&mut self) -> Option<&[u8]> {
        let n = self.num()?;
        self.take(n)
    }
    /// Each thing on a list is at least a byte long, so a damaged length asks for no memory.
    fn list<T>(&mut self, mut f: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let n = self.num().filter(|&n| n <= self.rest.len())?;
        (0..n).map(|_| f(self)).collect()
    }
    fn float(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn text(&mut self) -> Option<Text> {
        Some(match self.byte()? {
            b's' => Text::Latin1(self.bytes()?.into()),
            b'w' => Text::Wide(self.bytes()?.as_chunks().0.iter().map(|&c| u16::from_le_bytes(c)).collect()),
            _ => return None,
        })
    }
    fn big(&mut self) -> Option<BigInt> {
        let b = self.bytes()?;
        let (minus, digits) = b.strip_prefix(b"-").map_or((false, b), |d| (true, d));
        let n = BigInt::parse(digits, 16)?;
        Some(if minus { n.negate() } else { n })
    }
    fn item(&mut self) -> Option<Item> {
        Some(match self.byte()? {
            b'p' => Item::Part(self.below(self.parts)?),
            b's' => Item::Text(self.below(self.texts)?),
            b'b' => Item::Big(self.below(self.bigs)?),
            b'n' => Item::Plain(Value::num(self.float()?)),
            b't' => Item::Plain(Value::TRUE),
            b'f' => Item::Plain(Value::FALSE),
            b'0' => Item::Plain(Value::NULL),
            b'u' => Item::Plain(Value::UNDEFINED),
            _ => return None,
        })
    }
    /// An item that may be missing.
    fn maybe(&mut self) -> Option<Option<Item>> {
        self.item().map(|i| Some(i).filter(|i| !matches!(i, Item::Plain(v) if v.is_undefined())))
    }
    fn fields(&mut self) -> Option<Fields> {
        self.list(|all| {
            let k = match all.byte()? {
                b'i' => Name::Index(all.below(PropKey::MAX_INDEX as usize + 1)? as u32),
                b's' => Name::Text(all.below(all.texts)?),
                _ => return None,
            };
            Some((k, all.item()?))
        })
    }
    fn part(&mut self) -> Option<Part> {
        Some(match self.byte()? {
            b'O' => Part::Object(self.fields()?),
            b'A' => Part::Array(self.num()?.try_into().ok()?, self.fields()?),
            b'B' => Part::Boxed(self.maybe()?.filter(|i| !matches!(i, Item::Part(_)) && !matches!(i, Item::Plain(v) if v.is_null()))?),
            b'D' => Part::Date(self.float()?),
            b'R' => Part::RegExp(self.below(self.texts)?, self.num()?.try_into().ok()?),
            b'M' => Part::Map(self.list(|all| Some((all.item()?, all.item()?)))?),
            b'S' => Part::Set(self.list(In::item)?),
            b'E' => {
                let kind = *ERRORS.get(self.num()?)?;
                let text = |i: Option<Item>| i.filter(|i| matches!(i, Item::Text(_)));
                Part::Error { kind, message: text(self.maybe()?), stack: text(self.maybe()?), cause: self.maybe()? }
            }
            b'F' => Part::Buffer { data: self.bytes()?.to_vec(), max: self.num()?.checked_sub(1) },
            b'V' => {
                let buf = self.below(self.parts)?;
                let elem = match self.num()? {
                    0 => None,
                    e => Some(*ELEMS.get(e - 1)?),
                };
                Part::View { buf, elem, offset: self.num()?, len: self.num()?.checked_sub(1) }
            }
            b'H' => Part::Host(self.num()?),
            _ => return None,
        })
    }
}

impl Packed {
    /// The value as bytes, readable by [`Packed::read`]. `None`: something in it can only go to other engines, as in other
    /// browsers modules of WebAssembly do.
    pub fn written(&self) -> Option<Vec<u8>> {
        if self.parts.iter().any(|p| matches!(p, Part::Module(_))) {
            return None;
        }
        let mut out = Out::default();
        out.list(&self.texts, Out::text);
        out.list(&self.bigs, |out, b| out.bytes(b.to_string_radix(16).as_bytes()));
        out.list(&self.parts, Out::part);
        out.item(&self.root);
        Some(out.0)
    }

    /// Reads what [`Packed::written`] wrote.
    pub fn read(bytes: &[u8]) -> Option<Packed> {
        let mut all = In { rest: bytes, texts: 0, bigs: 0, parts: 0 };
        let texts = all.list(In::text)?;
        let bigs = all.list(In::big)?;
        (all.texts, all.bigs) = (texts.len(), bigs.len());
        // Parts point at each other, also forwards.
        let mut ahead = In { ..all };
        all.parts = ahead.num()?;
        let parts = all.list(In::part)?;
        let root = all.item()?;
        // A view leads to a buffer that is long enough, or the file is damaged.
        let fits = parts.iter().all(|p| match p {
            Part::View { buf, elem, offset, len } => {
                let size = elem.map_or(1, |e| e.size());
                matches!(&parts[*buf], Part::Buffer { data, .. } if len.unwrap_or(0).checked_mul(size).and_then(|n| n.checked_add(*offset)).is_some_and(|end| end <= data.len()) && offset % size == 0)
            }
            _ => true,
        });
        fits.then_some(Packed { parts, texts, bigs, root })
    }
}
