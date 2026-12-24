//! Kopiowanie struktur (`structuredClone`, `postMessage`). Rozkłada wartość na [`Packed`] w realmie nadawcy i składa
//! ją w realmie odbiorcy, więc żadna strona nie dostaje obiektów ani funkcji drugiej.

use super::{I, typed::KINDS};
use crate::{
    atoms,
    bigint::BigInt,
    code::ErrKind,
    heap::{E, FxMap, Marker},
    interp::Vm,
    object::{BufferData, Elem, JsResult, Kind, Obj, TypedData},
    string::JsStr,
    value::{ObjId, PropKey, StrId, Value},
};

/// Wartość prosta albo numer części.
#[derive(Clone, Copy)]
enum Item {
    Plain(Value),
    Part(usize),
}

enum Part {
    Object(Vec<(PropKey, Item)>),
    Array(u32, Vec<(PropKey, Item)>),
    Boxed(Value),
    Date(f64),
    RegExp(StrId, u16),
    Map(Vec<(Item, Item)>),
    Set(Vec<Item>),
    Error { kind: ErrKind, message: Option<Value>, stack: Option<Value>, cause: Option<Item> },
    Buffer { data: Vec<u8>, max: Option<usize>, detached: bool },
    View { buf: usize, elem: Option<Elem>, offset: usize, len: Option<usize> },
    /// Obiekt, który zna tylko gospodarz.
    Host(usize),
}

/// Kopia wartości niezależna od realmu. Napisy i symbole zostają w stercie, więc trzeba je pokazać odśmiecaczowi.
pub struct Packed {
    parts: Vec<Part>,
    root: Item,
}

/// Co gospodarz robi z obiektem, którego silnik nie umie skopiować: numer z jego własnej tablicy albo `None`,
/// gdy kopiować się nie da.
pub type HostPack<'a> = &'a mut dyn FnMut(&mut Vm, ObjId) -> JsResult<Option<usize>>;

impl Packed {
    /// Wartość bez obiektów.
    pub fn plain(v: Value) -> Packed {
        Packed { parts: vec![], root: Item::Plain(v) }
    }
    pub fn trace(&self, m: &mut Marker) {
        let mut item = |i: &Item| if let Item::Plain(v) = i { m.value(*v) };
        item(&self.root);
        for p in &self.parts {
            match p {
                Part::Object(l) | Part::Array(_, l) => l.iter().for_each(|(_, v)| item(v)),
                Part::Boxed(v) => item(&Item::Plain(*v)),
                Part::RegExp(s, _) => item(&Item::Plain(Value::str(*s))),
                Part::Map(l) => l.iter().for_each(|(k, v)| {
                    item(k);
                    item(v);
                }),
                Part::Set(l) => l.iter().for_each(&mut item),
                Part::Error { message, stack, cause, .. } => {
                    message.iter().chain(stack).for_each(|v| item(&Item::Plain(*v)));
                    cause.iter().for_each(&mut item);
                }
                _ => {}
            }
        }
        for p in &self.parts {
            if let Part::Object(l) | Part::Array(_, l) = p {
                l.iter().for_each(|(k, _)| m.key(*k));
            }
        }
    }
}

struct Packer<'a> {
    parts: Vec<Part>,
    seen: FxMap<ObjId, usize>,
    /// Bufory, które zmieniają właściciela zamiast się kopiować.
    moved: Vec<ObjId>,
    host: HostPack<'a>,
    depth: u32,
}

impl Packer<'_> {
    fn item(&mut self, vm: &mut Vm, v: Value) -> JsResult<Item> {
        let Some(o) = v.as_obj() else {
            return if v.is_symbol() { Err(refuse(vm)) } else { Ok(Item::Plain(v)) };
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
            Kind::Primitive(v) => Part::Boxed(*v),
            Kind::Date(t) => Part::Date(*t),
            Kind::RegExp(r) => Part::RegExp(r.source, r.flags),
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
                let (max, detached) = (b.max, b.detached);
                if detached {
                    return Err(refuse(vm));
                }
                // Przenoszony bufor opróżniamy dopiero po udanym rozłożeniu całości.
                let data = if self.moved.contains(&o) { vec![] } else { b.data.clone() };
                Part::Buffer { data, max, detached }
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

    fn fields(&mut self, vm: &mut Vm, o: ObjId) -> JsResult<Vec<(PropKey, Item)>> {
        let mut out = Vec::new();
        for k in vm.own_keys(o)? {
            // Wcześniejszy getter mógł usunąć późniejszą właściwość.
            if !vm.is_symbol(k) && vm.own(o, k).is_some_and(|p| p.flags & E != 0) {
                let v = vm.get(o, k)?;
                out.push((k, self.item(vm, v)?));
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
        let text = |vm: &mut Vm, v: Option<Value>| -> JsResult<Option<Value>> { v.map(|v| vm.to_str(v).map(Value::str)).transpose() };
        let message = own(vm, atoms::message)?;
        let message = text(vm, message)?;
        let k = vm.key("stack");
        let stack = vm.get(o, k)?;
        let cause = own(vm, atoms::cause)?.map(|v| self.item(vm, v)).transpose()?;
        Ok(Part::Error { kind, message, stack: Some(stack).filter(|s| s.as_str().is_some()), cause })
    }
}

/// `DataCloneError` powstaje u gospodarza, a tu tylko pusty wyjątek w jego imieniu.
fn refuse(vm: &mut Vm) -> crate::Throw {
    match vm.refuse_clone {
        Some(f) => f(vm),
        None => vm.type_error("The object could not be cloned."),
    }
}

impl Vm {
    /// Wyjątek zgłaszany, gdy wartości nie da się skopiować.
    pub fn set_clone_error(&mut self, f: fn(&mut Vm) -> crate::Throw) {
        self.refuse_clone = Some(f);
    }

    /// Rozkłada wartość na części. Bufory z `moved` przechodzą na własność kopii.
    pub fn pack(&mut self, v: Value, moved: &[ObjId], host: HostPack) -> JsResult<Packed> {
        if v.as_obj().is_none() && !v.is_symbol() && moved.is_empty() {
            return Ok(Packed::plain(v));
        }
        let mut p = Packer { parts: vec![], seen: FxMap::default(), moved: moved.to_vec(), host, depth: 0 };
        let root = p.item(self, v)?;
        for &o in moved {
            let data = self.detach(o);
            if let Some(&i) = p.seen.get(&o)
                && let Part::Buffer { data: d, .. } = &mut p.parts[i]
            {
                *d = data;
            }
        }
        Ok(Packed { parts: p.parts, root })
    }

    /// Składa wartość z obiektów bieżącego realmu.
    pub fn unpack(&mut self, p: Packed, host: &mut dyn FnMut(&mut Vm, usize) -> JsResult) -> JsResult {
        let mut made: Vec<Value> = Vec::with_capacity(p.parts.len());
        // Najpierw puste obiekty, potem ich zawartość, bo części mogą wskazywać na siebie nawzajem.
        for part in &p.parts {
            let v = match part {
                Part::Object(_) => self.object().into(),
                Part::Array(n, _) => {
                    let a = self.array(vec![]);
                    let k = atoms::length;
                    self.set(a, k, Value::num(*n as f64))?;
                    a.into()
                }
                Part::Boxed(v) => self.to_object(*v)?.into(),
                Part::Date(t) => {
                    let p = self.intr(I::DateProto);
                    self.heap.new_obj(p, Kind::Date(*t)).into()
                }
                Part::RegExp(s, f) => self.regexp_copy(*s, *f)?.into(),
                Part::Map(_) => {
                    let p = self.intr(I::MapProto);
                    self.heap.new_obj(p, Kind::Map(Box::default())).into()
                }
                Part::Set(_) => {
                    let p = self.intr(I::SetProto);
                    self.heap.new_obj(p, Kind::Set(Box::default())).into()
                }
                Part::Error { kind, message, .. } => self.bare_error(*kind, *message).into(),
                Part::Buffer { data, max, detached } => {
                    let p = self.intr(I::ArrayBufferProto);
                    self.heap.charge(data.len());
                    self.heap.new_obj(p, Kind::Buffer(Box::new(BufferData { data: data.clone(), max: *max, detached: *detached, shared: false }))).into()
                }
                // Bufor widoku zawsze powstaje po nim, bo tak idzie rozkładanie.
                Part::View { .. } => Value::UNDEFINED,
                Part::Host(i) => host(self, *i)?,
            };
            self.root(v);
            made.push(v);
        }
        for (i, part) in p.parts.iter().enumerate() {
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
        let value = |i: &Item| match i {
            Item::Plain(v) => *v,
            Item::Part(i) => made[*i],
        };
        for (i, part) in p.parts.iter().enumerate() {
            let o = made[i].as_obj();
            match part {
                Part::Object(l) | Part::Array(_, l) => l.iter().for_each(|(k, v)| self.put_own(o.unwrap(), *k, value(v))),
                Part::Map(l) => {
                    for (k, v) in l {
                        self.table_set(o.unwrap(), value(k), value(v));
                    }
                }
                Part::Set(l) => l.iter().for_each(|k| self.table_set(o.unwrap(), value(k), Value::UNDEFINED)),
                Part::Error { stack, cause, .. } => {
                    if let Some(s) = stack {
                        let k = self.key("stack");
                        self.add_value(o.unwrap(), k, *s, false);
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
struct Out<'a>(Vec<u8>, &'a mut Vm);

impl Out<'_> {
    fn num(&mut self, mut n: usize) {
        while n > 127 {
            self.0.push(n as u8 | 128);
            n >>= 7;
        }
        self.0.push(n as u8);
    }
    fn bytes(&mut self, b: &[u8]) {
        self.num(b.len());
        self.0.extend(b);
    }
    fn float(&mut self, f: f64) {
        self.0.extend(f.to_le_bytes());
    }
    fn value(&mut self, v: Value) {
        if let Some(s) = v.as_str() {
            // One byte per character where that is enough.
            let units = self.1.heap.flat(s).iter().collect::<Vec<u16>>();
            if units.iter().all(|&u| u < 256) {
                self.0.push(b's');
                self.bytes(&units.iter().map(|&u| u as u8).collect::<Vec<_>>());
            } else {
                self.0.push(b'w');
                self.bytes(&units.iter().flat_map(|u| u.to_le_bytes()).collect::<Vec<_>>());
            }
        } else if v.is_number() {
            self.0.push(b'n');
            self.float(v.as_num().unwrap_or(f64::NAN));
        } else if v.is_bigint() {
            self.0.push(b'b');
            let text = self.1.to_big(v).map(|b| b.to_string_radix(16)).unwrap_or_default();
            self.bytes(text.as_bytes());
        } else {
            self.0.push(if v == Value::TRUE { b't' } else if v == Value::FALSE { b'f' } else if v.is_null() { b'0' } else { b'u' });
        }
    }
    fn item(&mut self, i: &Item) {
        match i {
            Item::Plain(v) => self.value(*v),
            Item::Part(i) => {
                self.0.push(b'p');
                self.num(*i);
            }
        }
    }
    fn maybe(&mut self, v: Option<Item>) {
        self.item(&v.unwrap_or(Item::Plain(Value::UNDEFINED)));
    }
    fn fields(&mut self, l: &[(PropKey, Item)]) {
        self.num(l.len());
        for (k, v) in l {
            match k.as_index() {
                Some(i) => {
                    self.0.push(b'i');
                    self.num(i as usize);
                }
                None => self.value(Value::str(k.str())),
            }
            self.item(v);
        }
    }
    fn part(&mut self, p: &Part) {
        match p {
            Part::Object(l) => {
                self.0.push(b'O');
                self.fields(l);
            }
            Part::Array(n, l) => {
                self.0.push(b'A');
                self.num(*n as usize);
                self.fields(l);
            }
            Part::Boxed(v) => {
                self.0.push(b'B');
                self.value(*v);
            }
            Part::Date(t) => {
                self.0.push(b'D');
                self.float(*t);
            }
            Part::RegExp(s, flags) => {
                self.0.push(b'R');
                self.value(Value::str(*s));
                self.num(*flags as usize);
            }
            Part::Map(l) => {
                self.0.push(b'M');
                self.num(l.len());
                l.iter().for_each(|(k, v)| {
                    self.item(k);
                    self.item(v);
                });
            }
            Part::Set(l) => {
                self.0.push(b'S');
                self.num(l.len());
                l.iter().for_each(|k| self.item(k));
            }
            Part::Error { kind, message, stack, cause } => {
                self.0.push(b'E');
                self.0.push(ERRORS.iter().position(|k| k == kind).unwrap_or(0) as u8);
                self.maybe(message.map(Item::Plain));
                self.maybe(stack.map(Item::Plain));
                self.maybe(*cause);
            }
            Part::Buffer { data, max, .. } => {
                self.0.push(b'F');
                self.bytes(data);
                self.num(max.map_or(0, |m| m + 1));
            }
            Part::View { buf, elem, offset, len } => {
                self.0.push(b'V');
                self.num(*buf);
                self.num(elem.map_or(0, |e| e as usize + 1));
                self.num(*offset);
                self.num(len.map_or(0, |l| l + 1));
            }
            Part::Host(i) => {
                self.0.push(b'H');
                self.num(*i);
            }
        }
    }
}

const ERRORS: [ErrKind; 7] = [ErrKind::Error, ErrKind::Type, ErrKind::Range, ErrKind::Reference, ErrKind::Syntax, ErrKind::Eval, ErrKind::Uri];
const ELEMS: [Elem; 12] = [Elem::I8, Elem::U8, Elem::U8C, Elem::I16, Elem::U16, Elem::I32, Elem::U32, Elem::F16, Elem::F32, Elem::F64, Elem::I64, Elem::U64];

/// Reads what [`Out`] wrote. The file may be damaged, so everything in it is checked.
struct In<'a>(&'a [u8], usize, &'a mut Vm);

impl In<'_> {
    fn byte(&mut self) -> Option<u8> {
        let (&b, rest) = self.0.split_first()?;
        self.0 = rest;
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
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (a, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(a)
    }
    fn bytes(&mut self) -> Option<&[u8]> {
        let n = self.num()?;
        self.take(n)
    }
    /// The number of things that follow, each of them at least a byte long.
    fn count(&mut self) -> Option<usize> {
        self.num().filter(|&n| n <= self.0.len())
    }
    fn part_no(&mut self) -> Option<usize> {
        self.num().filter(|&n| n < self.1)
    }
    fn float(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn item(&mut self) -> Option<Item> {
        let v = match self.byte()? {
            b'p' => return self.part_no().map(Item::Part),
            b's' => {
                let s = JsStr::latin1(self.bytes()?);
                self.2.string(s)
            }
            b'w' => {
                let s: Vec<u16> = self.bytes()?.as_chunks().0.iter().map(|&c| u16::from_le_bytes(c)).collect();
                self.2.string(JsStr::wide(&s))
            }
            b'n' => Value::num(self.float()?),
            b'b' => {
                let b = self.bytes()?;
                let (minus, digits) = b.strip_prefix(b"-").map_or((false, b), |d| (true, d));
                let n = BigInt::parse(digits, 16)?;
                self.2.heap.new_big(if minus { n.negate() } else { n })
            }
            b't' => Value::TRUE,
            b'f' => Value::FALSE,
            b'0' => Value::NULL,
            b'u' => Value::UNDEFINED,
            _ => return None,
        };
        self.2.root(v);
        Some(Item::Plain(v))
    }
    fn value(&mut self) -> Option<Value> {
        self.item().and_then(|i| if let Item::Plain(v) = i { Some(v) } else { None })
    }
    fn fields(&mut self) -> Option<Vec<(PropKey, Item)>> {
        let n = self.count()?;
        (0..n)
            .map(|_| {
                let k = if self.0.first() == Some(&b'i') {
                    self.byte();
                    PropKey::index(self.num().filter(|&i| i <= PropKey::MAX_INDEX as usize)? as u32)
                } else {
                    let s = self.value()?.as_str()?;
                    let k = self.2.heap.key_of(s);
                    if k.as_index().is_none() {
                        self.2.root(Value::str(k.str()));
                    }
                    k
                };
                Some((k, self.item()?))
            })
            .collect()
    }
    fn part(&mut self) -> Option<Part> {
        Some(match self.byte()? {
            b'O' => Part::Object(self.fields()?),
            b'A' => Part::Array(self.num()?.try_into().ok()?, self.fields()?),
            b'B' => Part::Boxed(self.value().filter(|v| !v.is_nullish())?),
            b'D' => Part::Date(self.float()?),
            b'R' => Part::RegExp(self.value()?.as_str()?, self.num()?.try_into().ok()?),
            b'M' => {
                let n = self.count()?;
                Part::Map((0..n).map(|_| Some((self.item()?, self.item()?))).collect::<Option<_>>()?)
            }
            b'S' => {
                let n = self.count()?;
                Part::Set((0..n).map(|_| self.item()).collect::<Option<_>>()?)
            }
            b'E' => {
                let kind = *ERRORS.get(self.byte()? as usize)?;
                let some = |v: Value| Some(v).filter(|v| v.is_string());
                let (message, stack) = (some(self.value()?), some(self.value()?));
                Part::Error { kind, message, stack, cause: self.item().map(|c| Some(c).filter(|c| !matches!(c, Item::Plain(v) if v.is_undefined())))? }
            }
            b'F' => Part::Buffer { data: self.bytes()?.to_vec(), max: self.num()?.checked_sub(1), detached: false },
            b'V' => {
                let buf = self.part_no()?;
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
    /// The value as bytes, readable by [`Vm::packed`].
    pub fn bytes(&self, vm: &mut Vm) -> Vec<u8> {
        let mut out = Out(vec![], vm);
        out.num(self.parts.len());
        self.parts.iter().for_each(|p| out.part(p));
        out.item(&self.root);
        out.0
    }
}

impl Vm {
    /// Reads what [`Packed::bytes`] wrote. The value has to be unpacked in the same scope.
    pub fn packed(&mut self, bytes: &[u8]) -> Option<Packed> {
        let mut all = In(bytes, 0, self);
        all.1 = all.count()?;
        let parts: Vec<Part> = (0..all.1).map(|_| all.part()).collect::<Option<_>>()?;
        // A view leads to a buffer that is long enough, or the file is damaged.
        let fits = parts.iter().all(|p| match p {
            Part::View { buf, elem, offset, len } => {
                let size = elem.map_or(1, |e| e.size());
                matches!(&parts[*buf], Part::Buffer { data, .. } if len.unwrap_or(0).checked_mul(size).and_then(|n| n.checked_add(*offset)).is_some_and(|end| end <= data.len()) && offset % size == 0)
            }
            _ => true,
        });
        let root = all.item()?;
        fits.then_some(Packed { parts, root })
    }
}
