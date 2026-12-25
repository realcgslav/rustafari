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
    depth: u32,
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
        self.depth += 1;
        if self.depth > 2000 {
            return Err(vm.range_error("Maximum call stack size exceeded"));
        }
        let i = self.parts.len();
        self.seen.insert(o, i);
        // Miejsce zajmujemy od razu, bo obiekt może zawierać sam siebie.
        self.parts.push(Part::Object(vec![]));
        let p = self.part(vm, o)?;
        self.parts[i] = p;
        self.depth -= 1;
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
        let mut p = Packer { parts: vec![], texts: vec![], bigs: vec![], known: FxMap::default(), seen: FxMap::default(), moved: moved.to_vec(), host, depth: 0 };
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
                    self.heap.new_obj(p, Kind::Buffer(Box::new(BufferData { data: std::mem::take(data), max: *max, detached: false, shared: false }))).into()
                }
                // The buffer of a view always comes after it, because that is how a value is taken apart.
                Part::View { .. } => Value::UNDEFINED,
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

