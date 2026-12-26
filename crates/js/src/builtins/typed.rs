//! Bufory, tablice typowane, `DataView` i `Atomics`.

use super::*;
use crate::bigint::BigInt;
use crate::code::ErrKind;
use crate::heap::{Heap, WEC};
use crate::string::StrBuf;

pub(super) const KINDS: [(Elem, I, I, &str); 12] = [
    (Elem::I8, I::I8Proto, I::I8, "Int8Array"),
    (Elem::U8, I::U8Proto, I::U8, "Uint8Array"),
    (Elem::U8C, I::U8CProto, I::U8C, "Uint8ClampedArray"),
    (Elem::I16, I::I16Proto, I::I16, "Int16Array"),
    (Elem::U16, I::U16Proto, I::U16, "Uint16Array"),
    (Elem::I32, I::I32Proto, I::I32, "Int32Array"),
    (Elem::U32, I::U32Proto, I::U32, "Uint32Array"),
    (Elem::F16, I::F16Proto, I::F16, "Float16Array"),
    (Elem::F32, I::F32Proto, I::F32, "Float32Array"),
    (Elem::F64, I::F64Proto, I::F64, "Float64Array"),
    (Elem::I64, I::I64Proto, I::I64, "BigInt64Array"),
    (Elem::U64, I::U64Proto, I::U64, "BigUint64Array"),
];

pub(crate) fn init(vm: &mut Vm) {
    buffers(vm);
    arrays(vm);
    base64_methods(vm);
    data_view(vm);
    atomics(vm);
}

// ----- liczby w pamięci -----

pub(crate) fn f64_to_f16(x: f64) -> u16 {
    let b = x.to_bits();
    let sign = (b >> 48 & 0x8000) as u16;
    let a = x.abs();
    if a.is_nan() {
        return 0x7E00;
    }
    // 65520 to pierwsza liczba, która zaokrągla się do nieskończoności.
    if a >= 65520.0 {
        return sign | 0x7C00;
    }
    if a < 6.103515625e-05 {
        // Liczby zdenormalizowane: wielokrotności 2^-24.
        return sign | round_even(a * 16777216.0) as u16;
    }
    let e = (b >> 52 & 0x7FF) as i32 - 1023;
    let m = round_even(a * 2f64.powi(10 - e)) as u32;
    sign | ((((e + 15) as u32) << 10) + (m - 1024)) as u16
}
fn round_even(x: f64) -> f64 {
    x.round_ties_even()
}
pub(crate) fn f16_to_f64(h: u16) -> f64 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let (e, m) = ((h >> 10 & 31) as i32, (h & 1023) as f64);
    sign * match e {
        0 => m * 2f64.powi(-24),
        31 if m == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        _ => (1024.0 + m) * 2f64.powi(e - 25),
    }
}
/// Zapis liczby w porządku little-endian.
fn encode(e: Elem, f: f64) -> [u8; 8] {
    let mut out = [0; 8];
    let i = || crate::number::to_int32(f);
    let n = e.size();
    let bits: u64 = match e {
        Elem::U8C => round_even(f.clamp(0.0, 255.0)) as u8 as u64,
        Elem::F16 => f64_to_f16(f) as u64,
        Elem::F32 => (f as f32).to_bits() as u64,
        Elem::F64 => f.to_bits(),
        _ => i() as u32 as u64,
    };
    out[..n].copy_from_slice(&bits.to_le_bytes()[..n]);
    out
}
/// Wartość liczbowa elementu; dla BigInt surowe bity.
fn decode(e: Elem, b: &[u8]) -> Result<f64, u64> {
    let mut raw = [0; 8];
    raw[..b.len()].copy_from_slice(b);
    let x = u64::from_le_bytes(raw);
    Ok(match e {
        Elem::I8 => x as i8 as f64,
        Elem::U8 | Elem::U8C => x as f64,
        Elem::I16 => x as i16 as f64,
        Elem::U16 | Elem::U32 => x as f64,
        Elem::I32 => x as i32 as f64,
        Elem::F16 => f16_to_f64(x as u16),
        Elem::F32 => f32::from_bits(x as u32) as f64,
        Elem::F64 => f64::from_bits(x),
        Elem::I64 | Elem::U64 => return Err(x),
    })
}
impl Heap {
    fn buf(&self, o: ObjId) -> Option<&BufferData> {
        match &self.objs[o.0].kind {
            Kind::Buffer(b) => Some(b),
            _ => None,
        }
    }
    /// A buffer, if there is one: `o` may also be no object.
    pub(crate) fn buffer(&mut self, o: ObjId) -> Option<&mut BufferData> {
        self.buf_mut(o.some()?)
    }
    fn buf_mut(&mut self, o: ObjId) -> Option<&mut BufferData> {
        match &mut self.objs[o.0].kind {
            Kind::Buffer(b) => Some(b),
            _ => None,
        }
    }
    fn view(&self, o: ObjId) -> Option<&TypedData> {
        match &self.objs[o.0].kind {
            Kind::Typed(t) | Kind::DataView(t) => Some(t),
            _ => None,
        }
    }
    /// The length of a view in elements. `None` when its buffer was detached or shrunk.
    #[inline]
    fn view_len(&self, t: &TypedData) -> Option<usize> {
        let b = self.buf(t.buf)?;
        if b.detached {
            return None;
        }
        let n = b.data.len();
        match t.len {
            Some(l) => (t.offset + l * t.elem.size() <= n).then_some(l),
            None => Some(n.checked_sub(t.offset)? / t.elem.size()),
        }
    }
    pub(crate) fn typed_len(&self, o: ObjId) -> Option<usize> {
        self.view_len(self.view(o)?)
    }
    /// An element of a typed array, when reading it creates nothing (a BigInt does).
    pub(crate) fn typed_fast(&self, t: &TypedData, i: usize) -> Option<Value> {
        if t.elem.is_big() || i >= self.view_len(t)? {
            return None;
        }
        let n = t.elem.size();
        let at = t.offset + i * n;
        decode(t.elem, &self.buf(t.buf)?.data[at..at + n]).ok().map(Value::num)
    }
    fn put_raw(&mut self, o: ObjId, i: usize, raw: [u8; 8]) {
        let Some(t) = self.view(o) else { return };
        if self.view_len(t).is_none_or(|n| i >= n) {
            return;
        }
        let (n, buf) = (t.elem.size(), t.buf);
        let at = t.offset + i * n;
        if let Some(b) = self.buf_mut(buf) {
            b.data[at..at + n].copy_from_slice(&raw[..n]);
        }
    }
    /// Stores a number. `false` when the object isn't an array of numbers or the value isn't one.
    pub(crate) fn typed_put(&mut self, o: ObjId, i: usize, v: Value) -> bool {
        match (self.view(o).map(|t| t.elem), v.as_num()) {
            (Some(e), Some(f)) if !e.is_big() => {
                self.put_raw(o, i, encode(e, f));
                true
            }
            _ => false,
        }
    }
}
impl Vm {
    fn load(&mut self, e: Elem, b: [u8; 8]) -> Value {
        match decode(e, &b[..e.size()]) {
            Ok(f) => Value::num(f),
            Err(x) if e == Elem::I64 => self.heap.new_big(BigInt::from_i64(x as i64)),
            Err(x) => self.heap.new_big(BigInt::from_u64(x)),
        }
    }
    fn to_raw(&mut self, e: Elem, v: Value) -> JsResult<[u8; 8]> {
        if e.is_big() {
            return Ok(self.to_big(v)?.to_u64_wrap().to_le_bytes());
        }
        Ok(encode(e, self.to_number(v)?))
    }
    fn raw_at(&self, o: ObjId, i: usize) -> Option<(Elem, [u8; 8])> {
        let t = self.heap.view(o)?;
        if i >= self.heap.view_len(t)? {
            return None;
        }
        let n = t.elem.size();
        let at = t.offset + i * n;
        let mut raw = [0; 8];
        raw[..n].copy_from_slice(&self.heap.buf(t.buf)?.data[at..at + n]);
        Some((t.elem, raw))
    }
    pub(crate) fn typed_get(&mut self, o: ObjId, i: usize) -> Option<Value> {
        let (e, raw) = self.raw_at(o, i)?;
        Some(self.load(e, raw))
    }
    /// Zapis elementu; konwersja wartości następuje zawsze, nawet poza zakresem.
    pub(crate) fn typed_set(&mut self, o: ObjId, i: Option<usize>, v: Value) -> JsResult<()> {
        let Some(e) = self.heap.view(o).map(|t| t.elem) else { return Ok(()) };
        let raw = self.to_raw(e, v)?;
        if let Some(i) = i {
            self.heap.put_raw(o, i, raw);
        }
        Ok(())
    }
    /// Nowy `ArrayBuffer` z gotowymi danymi.
    pub fn array_buffer(&mut self, data: Vec<u8>) -> ObjId {
        let p = self.intr(I::ArrayBufferProto);
        self.new_buffer(p, data, None, false)
    }
    /// Dane bufora lub tablicy typowanej.
    pub fn bytes(&self, o: ObjId) -> Option<&[u8]> {
        if let Some(b) = self.heap.buf(o) {
            return Some(&b.data);
        }
        let t = self.heap.view(o)?;
        let n = self.heap.view_len(t)? * t.elem.size();
        self.heap.buf(t.buf)?.data.get(t.offset..t.offset + n)
    }
    /// The same bytes for writing.
    pub fn bytes_mut(&mut self, o: ObjId) -> Option<&mut [u8]> {
        let (buf, at) = match self.heap.view(o) {
            Some(t) => (t.buf, t.offset..t.offset + self.heap.view_len(t)? * t.elem.size()),
            None => (o, 0..self.heap.buf(o)?.data.len()),
        };
        self.heap.buf_mut(buf)?.data.get_mut(at)
    }
    /// A new `Uint8Array`.
    pub fn uint8_array(&mut self, data: Vec<u8>) -> ObjId {
        let n = data.len();
        let buf = self.array_buffer(data);
        let p = self.intr(I::U8Proto);
        self.heap.new_obj(p, Kind::Typed(Box::new(TypedData { buf, elem: Elem::U8, offset: 0, len: Some(n) })))
    }
    fn new_buffer(&mut self, proto: ObjId, data: Vec<u8>, max: Option<usize>, shared: bool) -> ObjId {
        self.heap.new_obj(proto, Kind::Buffer(Box::new(BufferData { data, max, detached: false, shared, fixed: false })))
    }
    fn alloc_bytes(&mut self, n: usize) -> JsResult<Vec<u8>> {
        if n > self.heap.limit.min(1 << 31) {
            return Err(self.range_error("Array buffer allocation failed"));
        }
        self.heap.charge(n);
        self.tick()?;
        Ok(vec![0; n])
    }
}

// ----- bufory -----

fn buffers(vm: &mut Vm) {
    let p = vm.proto(I::ArrayBufferProto, I::ObjectProto);
    let c = vm.ctor("ArrayBuffer", 1, |vm, a| new_buffer(vm, a, false), p);
    vm.set_intr(I::ArrayBuffer, c);
    vm.species_getter(c);
    vm.method(c, &("isView", 1, |vm, a| Ok(a.at(vm, 0).as_obj().is_some_and(|o| vm.heap.view(o).is_some()).into())));
    vm.getters(
        p,
        &[
            ("byteLength", |vm, a| {
                let o = this_buf(vm, a, false)?;
                Ok(Value::num(vm.heap.buf(o).map_or(0, |b| b.data.len()) as f64))
            }),
            ("detached", |vm, a| {
                let o = this_buf(vm, a, false)?;
                Ok(vm.heap.buf(o).is_some_and(|b| b.detached).into())
            }),
            ("maxByteLength", |vm, a| max_len(vm, a, false)),
            ("resizable", |vm, a| {
                let o = this_buf(vm, a, false)?;
                Ok(vm.heap.buf(o).is_some_and(|b| b.max.is_some()).into())
            }),
        ],
    );
    vm.methods(
        p,
        &[
            ("resize", 1, |vm, a| {
                let o = this_buf(vm, a, false)?;
                let Some(max) = vm.heap.buf(o).and_then(|b| b.max) else {
                    return Err(vm.incompatible("ArrayBuffer.prototype.resize", a.this));
                };
                let n = vm.to_index(a.at(vm, 0))?;
                not_detached(vm, o)?;
                if n > max {
                    return Err(vm.range_error("ArrayBuffer.prototype.resize: Invalid length parameter"));
                }
                if vm.heap.buf(o).is_some_and(|b| b.fixed) {
                    let fits = vm.resize_memory(o, n);
                    return if fits { Ok(Value::UNDEFINED) } else { Err(vm.range_error("ArrayBuffer.prototype.resize: Invalid length parameter")) };
                }
                vm.heap.charge(n);
                if let Some(b) = vm.heap.buf_mut(o) {
                    b.data.resize(n, 0);
                }
                Ok(Value::UNDEFINED)
            }),
            ("slice", 2, |vm, a| slice_buf(vm, a, false)),
            ("transfer", 0, |vm, a| transfer(vm, a, true)),
            ("transferToFixedLength", 0, |vm, a| transfer(vm, a, false)),
        ],
    );
    vm.tag(p, "ArrayBuffer");

    let p = vm.proto(I::SharedArrayBufferProto, I::ObjectProto);
    let c = vm.ctor("SharedArrayBuffer", 1, |vm, a| new_buffer(vm, a, true), p);
    vm.set_intr(I::SharedArrayBuffer, c);
    vm.species_getter(c);
    vm.getters(
        p,
        &[
            ("byteLength", |vm, a| {
                let o = this_buf(vm, a, true)?;
                Ok(Value::num(vm.heap.buf(o).map_or(0, |b| b.data.len()) as f64))
            }),
            ("growable", |vm, a| {
                let o = this_buf(vm, a, true)?;
                Ok(vm.heap.buf(o).is_some_and(|b| b.max.is_some()).into())
            }),
            ("maxByteLength", |vm, a| max_len(vm, a, true)),
        ],
    );
    vm.methods(
        p,
        &[
            ("grow", 1, |vm, a| {
                let o = this_buf(vm, a, true)?;
                let Some(max) = vm.heap.buf(o).and_then(|b| b.max) else {
                    return Err(vm.incompatible("SharedArrayBuffer.prototype.grow", a.this));
                };
                let n = vm.to_index(a.at(vm, 0))?;
                if n > max || n < vm.heap.buf(o).map_or(0, |b| b.data.len()) {
                    return Err(vm.range_error("SharedArrayBuffer.prototype.grow: Invalid length parameter"));
                }
                vm.heap.charge(n);
                if let Some(b) = vm.heap.buf_mut(o) {
                    b.data.resize(n, 0);
                }
                Ok(Value::UNDEFINED)
            }),
            ("slice", 2, |vm, a| slice_buf(vm, a, true)),
        ],
    );
    vm.tag(p, "SharedArrayBuffer");
}
fn this_buf(vm: &mut Vm, a: Args, shared: bool) -> JsResult<ObjId> {
    match a.this.as_obj() {
        Some(o) if vm.heap.buf(o).is_some_and(|b| b.shared == shared) => Ok(o),
        _ => Err(vm.incompatible(if shared { "SharedArrayBuffer method" } else { "ArrayBuffer method" }, a.this)),
    }
}
fn not_detached(vm: &mut Vm, o: ObjId) -> JsResult<()> {
    if vm.heap.buf(o).is_none_or(|b| b.detached) {
        return Err(vm.type_error("Cannot perform the operation on a detached ArrayBuffer"));
    }
    Ok(())
}
fn max_len(vm: &mut Vm, a: Args, shared: bool) -> JsResult {
    let o = this_buf(vm, a, shared)?;
    let n = vm.heap.buf(o).map_or(0, |b| if b.detached { 0 } else { b.max.unwrap_or(b.data.len()) });
    Ok(Value::num(n as f64))
}
fn new_buffer(vm: &mut Vm, a: Args, shared: bool) -> JsResult {
    let name = if shared { "SharedArrayBuffer" } else { "ArrayBuffer" };
    vm.need_new(&a, name)?;
    let n = vm.to_index(a.at(vm, 0))?;
    let mut max = None;
    if let Some(o) = a.at(vm, 1).as_obj() {
        let m = vm.get(o, atoms::max_byte_length)?;
        if !m.is_undefined() {
            max = Some(vm.to_index(m)?);
        }
    }
    let too_big = |vm: &mut Vm| Err(vm.range_error(&format!("Invalid {name} max length")));
    if max.is_some_and(|m| n > m) {
        return too_big(vm);
    }
    let p = vm.proto_from_ctor(a.new_target, if shared { I::SharedArrayBufferProto } else { I::ArrayBufferProto })?;
    if max.is_some_and(|m| m > 1 << 40) {
        return too_big(vm);
    }
    let data = vm.alloc_bytes(n)?;
    Ok(vm.new_buffer(p, data, max, shared).into())
}
fn slice_buf(vm: &mut Vm, a: Args, shared: bool) -> JsResult {
    let o = this_buf(vm, a, shared)?;
    not_detached(vm, o)?;
    let n = vm.heap.buf(o).map_or(0, |b| b.data.len()) as f64;
    let from = vm.relative(a.at(vm, 0), n, 0.0)?;
    let to = vm.relative(a.at(vm, 1), n, n)?;
    let count = (to - from).max(0.0) as usize;
    let c = vm.species(o, if shared { I::SharedArrayBuffer } else { I::ArrayBuffer })?;
    let r = vm.construct(c, &[Value::num(count as f64)], c)?;
    if vm.heap.buf(r).is_none_or(|b| b.shared != shared) {
        return Err(vm.incompatible("slice", r.into()));
    }
    not_detached(vm, r)?;
    if r == o {
        return Err(vm.type_error("ArrayBuffer subclass returned this from species constructor"));
    }
    if vm.heap.buf(r).is_some_and(|b| b.data.len() < count) {
        return Err(vm.type_error("Species constructor returned a too small ArrayBuffer"));
    }
    not_detached(vm, o)?;
    // Konstruktor strony mógł w międzyczasie skrócić źródło.
    let from = from as usize;
    let part = vm.heap.buf(o).map(|b| b.data[from.min(b.data.len())..(from + count).min(b.data.len())].to_vec());
    if let (Some(part), Some(b)) = (part, vm.heap.buf_mut(r)) {
        b.data[..part.len()].copy_from_slice(&part);
    }
    Ok(r.into())
}
fn transfer(vm: &mut Vm, a: Args, keep: bool) -> JsResult {
    let o = this_buf(vm, a, false)?;
    let v = a.at(vm, 0);
    let n = if v.is_undefined() { vm.heap.buf(o).map_or(0, |b| b.data.len()) } else { vm.to_index(v)? };
    not_detached(vm, o)?;
    if vm.heap.buf(o).is_some_and(|b| b.fixed) {
        return Err(vm.type_error("Cannot perform ArrayBuffer.prototype.transfer on a buffer of a WebAssembly.Memory"));
    }
    let max = vm.heap.buf(o).and_then(|b| b.max).filter(|_| keep);
    if max.is_some_and(|m| n > m) || n > vm.heap.limit {
        return Err(vm.range_error("Array buffer allocation failed"));
    }
    let mut data = vm.detach(o);
    data.resize(n, 0);
    vm.heap.charge(n);
    let p = vm.intr(I::ArrayBufferProto);
    Ok(vm.new_buffer(p, data, max, false).into())
}
impl Vm {
    /// Odłącza `ArrayBuffer` i oddaje jego dane (np. dla `postMessage`).
    pub fn detach(&mut self, o: ObjId) -> Vec<u8> {
        match self.heap.buf_mut(o) {
            Some(b) if !b.shared && !b.fixed => {
                b.detached = true;
                std::mem::take(&mut b.data)
            }
            _ => Vec::new(),
        }
    }
}

// ----- tablice typowane -----

/// Sprawdza, że to tablica typowana w granicach bufora; zwraca jej długość.
fn valid(vm: &mut Vm, v: Value, name: &str) -> JsResult<(ObjId, usize)> {
    let Some(o) = v.as_obj().filter(|o| matches!(vm.heap.objs[o.0].kind, Kind::Typed(_))) else {
        return Err(vm.type_error("this is not a typed array."));
    };
    match vm.heap.typed_len(o) {
        Some(n) => Ok((o, n)),
        None => Err(vm.type_error(&format!("Cannot perform {name} on a detached ArrayBuffer"))),
    }
}
fn this(vm: &mut Vm, a: Args, name: &str) -> JsResult<(ObjId, usize)> {
    valid(vm, a.this, &format!("%TypedArray%.prototype.{name}"))
}
fn elem(vm: &Vm, o: ObjId) -> Elem {
    vm.heap.view(o).map_or(Elem::U8, |t| t.elem)
}
fn get(vm: &mut Vm, o: ObjId, i: usize) -> Value {
    vm.typed_get(o, i).unwrap_or(Value::UNDEFINED)
}
fn new_typed(vm: &mut Vm, e: Elem, proto: ObjId, n: usize) -> JsResult<ObjId> {
    let Some(bytes) = n.checked_mul(e.size()).filter(|&b| b < 1 << 32) else {
        return Err(vm.range_error(&format!("Invalid typed array length: {n}")));
    };
    let data = vm.alloc_bytes(bytes)?;
    let buf = vm.array_buffer(data);
    Ok(vm.heap.new_obj(proto, Kind::Typed(Box::new(TypedData { buf, elem: e, offset: 0, len: Some(n) }))))
}
/// Nowa tablica tego samego rodzaju z domyślnym prototypem.
fn same_kind(vm: &mut Vm, o: ObjId, n: usize) -> JsResult<ObjId> {
    let e = elem(vm, o);
    let p = vm.intr(KINDS[e as usize].1);
    new_typed(vm, e, p, n)
}
fn create(vm: &mut Vm, c: ObjId, args: &[Value]) -> JsResult<ObjId> {
    let r = vm.construct(c, args, c)?;
    let (r, n) = valid(vm, r.into(), "%TypedArray% constructor")?;
    if let [v] = args
        && let Some(want) = v.as_num()
        && (n as f64) < want
    {
        return Err(vm.type_error("Derived TypedArray constructor created an array which was too small"));
    }
    Ok(r)
}
fn species(vm: &mut Vm, o: ObjId, args: &[Value]) -> JsResult<ObjId> {
    let e = elem(vm, o);
    let c = vm.species(o, KINDS[e as usize].2)?;
    let r = create(vm, c, args)?;
    if elem(vm, r).is_big() != e.is_big() {
        return Err(vm.type_error("Content type of source and derived typed arrays differ"));
    }
    Ok(r)
}
fn construct(vm: &mut Vm, a: Args, e: Elem) -> JsResult {
    let (_, proto, _, name) = KINDS[e as usize];
    vm.need_new(&a, name)?;
    let v = a.at(vm, 0);
    let Some(src) = v.as_obj() else {
        let n = vm.to_index(v)?;
        let p = vm.proto_from_ctor(a.new_target, proto)?;
        return Ok(new_typed(vm, e, p, n)?.into());
    };
    let p = vm.proto_from_ctor(a.new_target, proto)?;
    match &vm.heap.objs[src.0].kind {
        Kind::Typed(_) => {
            let (_, n) = valid(vm, v, "Construct")?;
            if elem(vm, src).is_big() != e.is_big() {
                return Err(vm.type_error("Cannot mix BigInt and other types, use explicit conversions"));
            }
            let o = new_typed(vm, e, p, n)?;
            copy(vm, src, 0, o, 0, n);
            Ok(o.into())
        }
        Kind::Buffer(_) => {
            let size = e.size();
            let off = vm.to_index(a.at(vm, 1))?;
            if off % size != 0 {
                return Err(vm.range_error(&format!("start offset of {name} should be a multiple of {size}")));
            }
            let l = a.at(vm, 2);
            let mut len = if l.is_undefined() { None } else { Some(vm.to_index(l)?) };
            not_detached(vm, src)?;
            let (n, moving) = vm.heap.buf(src).map_or((0, false), |b| (b.data.len(), b.max.is_some()));
            match len {
                Some(l) => {
                    if l.checked_mul(size).and_then(|b| b.checked_add(off)).is_none_or(|b| b > n) {
                        return Err(vm.range_error(&format!("Invalid typed array length: {l}")));
                    }
                }
                None if off > n => {
                    return Err(vm.range_error(&format!("Start offset {off} is outside the bounds of the buffer")));
                }
                None if moving => {}
                None => {
                    if n % size != 0 {
                        return Err(vm.range_error(&format!("byte length of {name} should be a multiple of {size}")));
                    }
                    len = Some((n - off) / size);
                }
            }
            let t = TypedData { buf: src, elem: e, offset: off, len };
            Ok(vm.heap.new_obj(p, Kind::Typed(Box::new(t))).into())
        }
        _ => {
            let list = match vm.get_method(src, atoms::sym_iterator)? {
                Some(m) if m == Value::obj(vm.intr(I::ArrayValues)) => vm.collect_iter(v)?,
                Some(m) => collect_with(vm, v, m)?,
                None => array_like(vm, src)?,
            };
            let o = new_typed(vm, e, p, list.len())?;
            for (i, v) in list.into_iter().enumerate() {
                vm.typed_set(o, Some(i), v)?;
                vm.tick()?;
            }
            Ok(o.into())
        }
    }
}
fn collect_with(vm: &mut Vm, v: Value, m: Value) -> JsResult<Vec<Value>> {
    let mut it = vm.iter_from(v, m)?;
    let mut out = Vec::new();
    while let Some(x) = vm.iter_next(&mut it)? {
        out.push(x);
        vm.tick()?;
    }
    Ok(out)
}
fn array_like(vm: &mut Vm, o: ObjId) -> JsResult<Vec<Value>> {
    let n = vm.length_of(o)?;
    if n > (1u64 << 32) as f64 {
        return Err(vm.range_error("Invalid typed array length"));
    }
    let mut out = Vec::new();
    let mut i = 0.0;
    while i < n {
        let k = vm.num_key(i);
        out.push(vm.get(o, k)?);
        i += 1.0;
        vm.tick()?;
    }
    Ok(out)
}
/// Kopiuje `n` elementów, także między nakładającymi się częściami bufora.
fn copy(vm: &mut Vm, from: ObjId, i: usize, to: ObjId, j: usize, n: usize) {
    let (Some(s), Some(d)) = (vm.heap.view(from), vm.heap.view(to)) else { return };
    let (es, ed) = (s.elem, d.elem);
    let n = n
        .min(vm.heap.view_len(s).unwrap_or(0).saturating_sub(i))
        .min(vm.heap.view_len(d).unwrap_or(0).saturating_sub(j));
    if n == 0 {
        return;
    }
    let a = s.offset + i * es.size();
    let b = d.offset + j * ed.size();
    let (sb, db) = (s.buf, d.buf);
    let same = es == ed || es.size() == 1 && ed.size() == 1 && ed != Elem::U8C || es.is_big() && ed.is_big();
    if sb == db && same {
        if let Some(x) = vm.heap.buf_mut(sb) {
            x.data.copy_within(a..a + n * es.size(), b);
        }
        return;
    }
    let Some(src) = vm.heap.buf(sb).map(|x| x.data[a..a + n * es.size()].to_vec()) else { return };
    let Some(dst) = vm.heap.buf_mut(db) else { return };
    let dst = &mut dst.data[b..b + n * ed.size()];
    if same {
        dst.copy_from_slice(&src);
        return;
    }
    for (x, y) in src.chunks_exact(es.size()).zip(dst.chunks_exact_mut(ed.size())) {
        if let Ok(f) = decode(es, x) {
            y.copy_from_slice(&encode(ed, f)[..ed.size()]);
        }
    }
}

type Step<'a> = &'a mut dyn FnMut(&mut Vm, usize, Value, bool, Value) -> Option<Value>;
/// Wywołuje funkcję dla elementów; `Some` z `then` kończy pętlę.
fn each(vm: &mut Vm, a: Args, name: &str, back: bool, then: Step) -> JsResult<Option<Value>> {
    let (o, n) = this(vm, a, name)?;
    let (f, t) = (a.at(vm, 0), a.at(vm, 1));
    vm.need_callable(f)?;
    for i in 0..n {
        let i = if back { n - 1 - i } else { i };
        let mark = vm.heap.temp.len();
        let v = get(vm, o, i);
        let r = vm.call(f, t, &[v, Value::num(i as f64), o.into()])?;
        let yes = vm.truthy(r);
        if let Some(out) = then(vm, i, v, yes, r) {
            return Ok(Some(out));
        }
        vm.heap.temp.truncate(mark);
        vm.tick()?;
    }
    Ok(None)
}
fn find(vm: &mut Vm, a: Args, name: &str, back: bool, index: bool) -> JsResult {
    let r = each(vm, a, name, back, &mut |_, i, v, yes, _| {
        yes.then_some(if index { Value::num(i as f64) } else { v })
    })?;
    Ok(r.unwrap_or(if index { Value::int(-1) } else { Value::UNDEFINED }))
}
fn iter(vm: &mut Vm, a: Args, name: &str, kind: u8) -> JsResult {
    this(vm, a, name)?;
    let p = vm.intr(I::ArrayIteratorProto);
    Ok(vm.heap.new_obj(p, Kind::Iter(Box::new(IterState::Array { target: a.this, pos: 0.0, kind }))).into())
}
fn index_of(vm: &mut Vm, a: Args, what: u8) -> JsResult {
    let (o, n) = this(vm, a, ["indexOf", "lastIndexOf", "includes"][what as usize])?;
    let miss = if what == 2 { Value::FALSE } else { Value::int(-1) };
    if n == 0 {
        return Ok(miss);
    }
    let x = a.at(vm, 0);
    let len = n as f64;
    let mut range: Box<dyn Iterator<Item = usize>> = if what == 1 {
        let i = if a.len() > 1 { vm.to_integer(a.at(vm, 1))? } else { len - 1.0 };
        let i = if i >= 0.0 { i.min(len - 1.0) } else { len + i };
        if i < 0.0 { Box::new(0..0) } else { Box::new((0..=i as usize).rev()) }
    } else {
        Box::new(vm.relative(a.at(vm, 1), len, 0.0)? as usize..n)
    };
    let found = range.find(|&i| {
        let mark = vm.heap.temp.len();
        let v = vm.typed_get(o, i);
        let hit = match v {
            Some(v) if what == 2 => vm.same_value_zero(v, x),
            Some(v) => vm.strict_eq(v, x),
            None => what == 2 && x.is_undefined(),
        };
        vm.heap.temp.truncate(mark);
        hit
    });
    Ok(match found {
        Some(_) if what == 2 => Value::TRUE,
        Some(i) => Value::num(i as f64),
        None => miss,
    })
}
fn reduce(vm: &mut Vm, a: Args, back: bool) -> JsResult {
    let (o, n) = this(vm, a, "reduce")?;
    let f = a.at(vm, 0);
    vm.need_callable(f)?;
    let mut acc = (a.len() > 1).then(|| a.at(vm, 1));
    for i in 0..n {
        let i = if back { n - 1 - i } else { i };
        let v = get(vm, o, i);
        acc = Some(match acc {
            Some(x) => vm.call(f, Value::UNDEFINED, &[x, v, Value::num(i as f64), o.into()])?,
            None => v,
        });
        vm.tick()?;
    }
    acc.ok_or_else(|| vm.type_error("Reduce of empty array with no initial value"))
}
fn sorted(vm: &mut Vm, o: ObjId, n: usize, cmp: Value) -> JsResult<Vec<[u8; 8]>> {
    let e = elem(vm, o);
    let mut raw: Vec<[u8; 8]> = (0..n).filter_map(|i| vm.raw_at(o, i)).map(|x| x.1).collect();
    if cmp.is_undefined() {
        raw.sort_by(|a, b| match (decode(e, &a[..e.size()]), decode(e, &b[..e.size()])) {
            // Porządek całkowity: -0 przed +0, NaN na końcu.
            (Ok(x), Ok(y)) => x.is_nan().cmp(&y.is_nan()).then(x.total_cmp(&y)),
            (Err(x), Err(y)) if e == Elem::I64 => (x as i64).cmp(&(y as i64)),
            (Err(x), Err(y)) => x.cmp(&y),
            _ => std::cmp::Ordering::Equal,
        });
        return Ok(raw);
    }
    let mut vals = Vec::with_capacity(n);
    for r in raw {
        let v = vm.load(e, r);
        vals.push(v);
    }
    let vals = array::merge_sort(vm, vals, cmp)?;
    vals.into_iter().map(|v| vm.to_raw(e, v)).collect()
}
fn set(vm: &mut Vm, a: Args) -> JsResult {
    let Some(o) = a.this.as_obj().filter(|o| matches!(vm.heap.objs[o.0].kind, Kind::Typed(_))) else {
        return Err(vm.type_error("this is not a typed array."));
    };
    let off = vm.to_integer(a.at(vm, 1))?;
    if off < 0.0 {
        return Err(vm.range_error("offset is out of bounds"));
    }
    let v = a.at(vm, 0);
    let (o, n) = match v.as_obj() {
        Some(s) if matches!(vm.heap.objs[s.0].kind, Kind::Typed(_)) => {
            let (_, n) = this(vm, a, "set")?;
            let (_, k) = valid(vm, v, "%TypedArray%.prototype.set")?;
            if elem(vm, s).is_big() != elem(vm, o).is_big() {
                return Err(vm.type_error("Cannot mix BigInt and other types, use explicit conversions"));
            }
            if k as f64 + off > n as f64 {
                return Err(vm.range_error("offset is out of bounds"));
            }
            copy(vm, s, 0, o, off as usize, k);
            return Ok(Value::UNDEFINED);
        }
        _ => this(vm, a, "set")?,
    };
    let src = vm.to_object(v)?;
    let k = vm.length_of(src)?;
    if k + off > n as f64 {
        return Err(vm.range_error("offset is out of bounds"));
    }
    for i in 0..k as usize {
        let key = vm.num_key(i as f64);
        let v = vm.get(src, key)?;
        vm.typed_set(o, Some(off as usize + i), v)?;
        vm.tick()?;
    }
    Ok(Value::UNDEFINED)
}
fn typed_getter(vm: &mut Vm, a: Args, f: fn(&Vm, ObjId, &TypedData) -> Value) -> JsResult {
    match a.this.as_obj() {
        Some(o) => match &vm.heap.objs[o.0].kind {
            Kind::Typed(t) => Ok(f(vm, o, t)),
            _ => Err(vm.type_error("this is not a typed array.")),
        },
        None => Err(vm.type_error("this is not a typed array.")),
    }
}
fn offset_value(vm: &Vm, t: &TypedData) -> Value {
    Value::num(if vm.heap.view_len(t).is_some() { t.offset as f64 } else { 0.0 })
}

fn arrays(vm: &mut Vm) {
    let p = vm.proto(I::TypedArrayProto, I::ObjectProto);
    let c = vm.ctor_hidden("TypedArray", 0, |vm, _| Err(vm.type_error("Abstract class TypedArray not directly constructable")), p, WC);
    vm.set_intr(I::TypedArray, c);
    vm.species_getter(c);
    vm.methods(
        c,
        &[
            ("from", 1, |vm, a| {
                let Some(c) = a.this.as_obj().filter(|_| vm.is_constructor(a.this)) else {
                    return Err(vm.not_callable(a.this, true));
                };
                let (src, f, t) = (a.at(vm, 0), a.at(vm, 1), a.at(vm, 2));
                if !f.is_undefined() {
                    vm.need_callable(f)?;
                }
                let list = match vm.get_method_v(src, atoms::sym_iterator)? {
                    Some(m) => collect_with(vm, src, m)?,
                    None => {
                        // Długość czytamy raz, a elementy dopiero przy zapisie.
                        let so = vm.to_object(src)?;
                        let n = vm.length_of(so)?;
                        let o = create(vm, c, &[Value::num(n)])?;
                        for i in 0..n as usize {
                            let k = vm.num_key(i as f64);
                            let v = vm.get(so, k)?;
                            from_put(vm, o, i, v, f, t)?;
                        }
                        return Ok(o.into());
                    }
                };
                let o = create(vm, c, &[Value::num(list.len() as f64)])?;
                for (i, v) in list.into_iter().enumerate() {
                    from_put(vm, o, i, v, f, t)?;
                }
                Ok(o.into())
            }),
            ("of", 0, |vm, a| {
                let Some(c) = a.this.as_obj().filter(|_| vm.is_constructor(a.this)) else {
                    return Err(vm.not_callable(a.this, true));
                };
                let o = create(vm, c, &[Value::num(a.len() as f64)])?;
                for i in 0..a.len() {
                    vm.set(o, PropKey::index(i as u32), a.at(vm, i))?;
                }
                Ok(o.into())
            }),
        ],
    );
    vm.getters(
        p,
        &[
            ("buffer", |vm, a| typed_getter(vm, a, |_, _, t| t.buf.into())),
            ("byteLength", |vm, a| {
                typed_getter(vm, a, |vm, _, t| Value::num((vm.heap.view_len(t).unwrap_or(0) * t.elem.size()) as f64))
            }),
            ("byteOffset", |vm, a| typed_getter(vm, a, |vm, _, t| offset_value(vm, t))),
            ("length", |vm, a| typed_getter(vm, a, |vm, _, t| Value::num(vm.heap.view_len(t).unwrap_or(0) as f64))),
            ("@@toStringTag", |vm, a| {
                let e = match a.this.as_obj().map(|o| &vm.heap.objs[o.0].kind) {
                    Some(Kind::Typed(t)) => t.elem,
                    _ => return Ok(Value::UNDEFINED),
                };
                Ok(Value::str(vm.heap.key(KINDS[e as usize].3).str()))
            }),
        ],
    );
    vm.methods(
        p,
        &[
            ("at", 1, |vm, a| {
                let (o, n) = this(vm, a, "at")?;
                let i = vm.to_integer(a.at(vm, 0))?;
                let i = if i < 0.0 { n as f64 + i } else { i };
                Ok(if i < 0.0 || i >= n as f64 { Value::UNDEFINED } else { get(vm, o, i as usize) })
            }),
            ("copyWithin", 2, |vm, a| {
                let (o, n) = this(vm, a, "copyWithin")?;
                let len = n as f64;
                let to = vm.relative(a.at(vm, 0), len, 0.0)?;
                let from = vm.relative(a.at(vm, 1), len, 0.0)?;
                let end = vm.relative(a.at(vm, 2), len, len)?;
                let count = (end - from).min(len - to);
                if count > 0.0 {
                    this(vm, a, "copyWithin")?;
                    copy(vm, o, from as usize, o, to as usize, count as usize);
                }
                Ok(a.this)
            }),
            ("every", 1, |vm, a| {
                Ok(each(vm, a, "every", false, &mut |_, _, _, y, _| (!y).then_some(Value::FALSE))?.unwrap_or(Value::TRUE))
            }),
            ("fill", 1, |vm, a| {
                let (o, n) = this(vm, a, "fill")?;
                let e = elem(vm, o);
                let raw = vm.to_raw(e, a.at(vm, 0))?;
                let from = vm.relative(a.at(vm, 1), n as f64, 0.0)? as usize;
                let to = vm.relative(a.at(vm, 2), n as f64, n as f64)? as usize;
                let (_, n) = this(vm, a, "fill")?;
                for i in from..to.min(n) {
                    vm.heap.put_raw(o, i, raw);
                }
                Ok(a.this)
            }),
            ("filter", 1, |vm, a| {
                let mut keep = Vec::new();
                each(vm, a, "filter", false, &mut |vm, _, v, y, _| {
                    if y {
                        // Surowe bajty nie wymagają trzymania liczb BigInt przy życiu.
                        let e = a.this.as_obj().map(|o| elem(vm, o));
                        keep.push(e.filter(|_| !v.is_undefined()).and_then(|e| vm.to_raw(e, v).ok()));
                    }
                    None
                })?;
                let (Some(o), n) = (a.this.as_obj(), keep.len()) else { return Ok(Value::UNDEFINED) };
                let e = elem(vm, o);
                let r = species(vm, o, &[Value::num(n as f64)])?;
                for (i, raw) in keep.into_iter().enumerate() {
                    let v = raw.map_or(Value::UNDEFINED, |raw| vm.load(e, raw));
                    vm.typed_set(r, Some(i), v)?;
                }
                Ok(r.into())
            }),
            ("find", 1, |vm, a| find(vm, a, "find", false, false)),
            ("findIndex", 1, |vm, a| find(vm, a, "findIndex", false, true)),
            ("findLast", 1, |vm, a| find(vm, a, "findLast", true, false)),
            ("findLastIndex", 1, |vm, a| find(vm, a, "findLastIndex", true, true)),
            ("forEach", 1, |vm, a| {
                each(vm, a, "forEach", false, &mut |_, _, _, _, _| None)?;
                Ok(Value::UNDEFINED)
            }),
            ("includes", 1, |vm, a| index_of(vm, a, 2)),
            ("indexOf", 1, |vm, a| index_of(vm, a, 0)),
            ("join", 1, |vm, a| {
                let (o, n) = this(vm, a, "join")?;
                let sep = a.at(vm, 0);
                let sep = if sep.is_undefined() { vm.heap.str_from(",") } else { vm.to_str(sep)? };
                array::join(vm, o, n as f64, sep, None)
            }),
            ("entries", 0, |vm, a| iter(vm, a, "entries", 2)),
            ("keys", 0, |vm, a| iter(vm, a, "keys", 0)),
            ("lastIndexOf", 1, |vm, a| index_of(vm, a, 1)),
            ("map", 1, |vm, a| {
                let (o, n) = this(vm, a, "map")?;
                let (f, t) = (a.at(vm, 0), a.at(vm, 1));
                vm.need_callable(f)?;
                let r = species(vm, o, &[Value::num(n as f64)])?;
                for i in 0..n {
                    let v = get(vm, o, i);
                    let x = vm.call(f, t, &[v, Value::num(i as f64), o.into()])?;
                    vm.typed_set(r, Some(i), x)?;
                    vm.tick()?;
                }
                Ok(r.into())
            }),
            ("reduce", 1, |vm, a| reduce(vm, a, false)),
            ("reduceRight", 1, |vm, a| reduce(vm, a, true)),
            ("reverse", 0, |vm, a| {
                let (o, n) = this(vm, a, "reverse")?;
                for i in 0..n / 2 {
                    if let (Some(x), Some(y)) = (vm.raw_at(o, i), vm.raw_at(o, n - 1 - i)) {
                        vm.heap.put_raw(o, i, y.1);
                        vm.heap.put_raw(o, n - 1 - i, x.1);
                    }
                }
                Ok(a.this)
            }),
            ("set", 1, set),
            ("slice", 2, |vm, a| {
                let (o, n) = this(vm, a, "slice")?;
                let from = vm.relative(a.at(vm, 0), n as f64, 0.0)?;
                let to = vm.relative(a.at(vm, 1), n as f64, n as f64)?;
                let count = (to - from).max(0.0) as usize;
                let r = species(vm, o, &[Value::num(count as f64)])?;
                if count > 0 {
                    let (_, now) = this(vm, a, "slice")?;
                    let from = from as usize;
                    let count = count.min(now.saturating_sub(from));
                    if elem(vm, o) != elem(vm, r) || vm.heap.view(o).map(|t| t.buf) != vm.heap.view(r).map(|t| t.buf) {
                        copy(vm, o, from, r, 0, count);
                    } else {
                        // Ten sam bufor: kopia bajt po bajcie od początku.
                        for i in 0..count {
                            if let Some(x) = vm.raw_at(o, from + i) {
                                vm.heap.put_raw(r, i, x.1);
                            }
                        }
                    }
                }
                Ok(r.into())
            }),
            ("some", 1, |vm, a| {
                Ok(each(vm, a, "some", false, &mut |_, _, _, y, _| y.then_some(Value::TRUE))?.unwrap_or(Value::FALSE))
            }),
            ("sort", 1, |vm, a| {
                let cmp = array::comparator(vm, a)?;
                let (o, n) = this(vm, a, "sort")?;
                for (i, r) in sorted(vm, o, n, cmp)?.into_iter().enumerate() {
                    vm.heap.put_raw(o, i, r);
                }
                Ok(a.this)
            }),
            ("subarray", 2, |vm, a| {
                let Some(o) = a.this.as_obj().filter(|o| matches!(vm.heap.objs[o.0].kind, Kind::Typed(_))) else {
                    return Err(vm.type_error("this is not a typed array."));
                };
                let n = vm.heap.typed_len(o).unwrap_or(0) as f64;
                let from = vm.relative(a.at(vm, 0), n, 0.0)?;
                let end = a.at(vm, 1);
                let to = vm.relative(end, n, n)?;
                let Some(t) = vm.heap.view(o) else { return Ok(Value::UNDEFINED) };
                let (buf, off, tracking) = (t.buf, t.offset as f64 + from * t.elem.size() as f64, t.len.is_none());
                let mut args = vec![buf.into(), Value::num(off)];
                if !(tracking && end.is_undefined()) {
                    args.push(Value::num((to - from).max(0.0)));
                }
                Ok(species(vm, o, &args)?.into())
            }),
            ("toLocaleString", 0, |vm, a| {
                let (o, n) = this(vm, a, "toLocaleString")?;
                let sep = vm.heap.str_from(",");
                array::join(vm, o, n as f64, sep, Some([a.at(vm, 0), a.at(vm, 1)]))
            }),
            ("toReversed", 0, |vm, a| {
                let (o, n) = this(vm, a, "toReversed")?;
                let r = same_kind(vm, o, n)?;
                for i in 0..n {
                    if let Some(x) = vm.raw_at(o, n - 1 - i) {
                        vm.heap.put_raw(r, i, x.1);
                    }
                }
                Ok(r.into())
            }),
            ("toSorted", 1, |vm, a| {
                let cmp = array::comparator(vm, a)?;
                let (o, n) = this(vm, a, "toSorted")?;
                let r = same_kind(vm, o, n)?;
                for (i, x) in sorted(vm, o, n, cmp)?.into_iter().enumerate() {
                    vm.heap.put_raw(r, i, x);
                }
                Ok(r.into())
            }),
            ("with", 2, |vm, a| {
                let (o, n) = this(vm, a, "with")?;
                let i = vm.to_integer(a.at(vm, 0))?;
                let i = if i < 0.0 { n as f64 + i } else { i };
                let e = elem(vm, o);
                let raw = vm.to_raw(e, a.at(vm, 1))?;
                if i < 0.0 || i >= vm.heap.typed_len(o).unwrap_or(0) as f64 {
                    return Err(vm.range_error("Invalid typed array index"));
                }
                let r = same_kind(vm, o, n)?;
                copy(vm, o, 0, r, 0, n);
                // Konwersje mogły skrócić bufor, a brakujące elementy to undefined.
                for j in vm.heap.typed_len(o).unwrap_or(0)..n {
                    if j != i as usize {
                        let none = vm.to_raw(e, Value::UNDEFINED)?;
                        vm.heap.put_raw(r, j, none);
                    }
                }
                vm.heap.put_raw(r, i as usize, raw);
                Ok(r.into())
            }),
        ],
    );
    let values = vm.method(p, &("values", 0, |vm, a| iter(vm, a, "values", 1)));
    vm.heap.add_prop(p, atoms::sym_iterator, values.into(), WC);
    // Ta sama funkcja co w `Array.prototype`.
    let ap = vm.intr(I::ArrayProto);
    if let Some((slot, _)) = vm.heap.find(vm.heap.objs[ap.0].shape, atoms::to_string) {
        let f = vm.heap.objs[ap.0].slots[slot as usize];
        vm.heap.add_prop(p, atoms::to_string, f, WC);
    }

    let ctors: [NativeFn; 12] = [
        |vm, a| construct(vm, a, Elem::I8),
        |vm, a| construct(vm, a, Elem::U8),
        |vm, a| construct(vm, a, Elem::U8C),
        |vm, a| construct(vm, a, Elem::I16),
        |vm, a| construct(vm, a, Elem::U16),
        |vm, a| construct(vm, a, Elem::I32),
        |vm, a| construct(vm, a, Elem::U32),
        |vm, a| construct(vm, a, Elem::F16),
        |vm, a| construct(vm, a, Elem::F32),
        |vm, a| construct(vm, a, Elem::F64),
        |vm, a| construct(vm, a, Elem::I64),
        |vm, a| construct(vm, a, Elem::U64),
    ];
    for ((e, pi, ci, name), f) in KINDS.into_iter().zip(ctors) {
        let p = vm.proto(pi, I::TypedArrayProto);
        let k = vm.ctor(name, 3, f, p);
        vm.set_intr(ci, k);
        vm.heap.set_proto(k, c);
        let size = Value::int(e.size() as i32);
        vm.constant_prop(k, "BYTES_PER_ELEMENT", size);
        vm.constant_prop(p, "BYTES_PER_ELEMENT", size);
    }
}
fn from_put(vm: &mut Vm, o: ObjId, i: usize, mut v: Value, f: Value, t: Value) -> JsResult<()> {
    vm.tick()?;
    let i = Value::num(i as f64);
    if !f.is_undefined() {
        v = vm.call(f, t, &[v, i])?;
    }
    let k = vm.to_key(i)?;
    vm.set(o, k, v)
}

// ----- base64 i zapis szesnastkowy -----

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_methods(vm: &mut Vm) {
    let (p, c) = (vm.intr(I::U8Proto), vm.intr(I::U8));
    vm.methods(
        c,
        &[
            ("fromBase64", 1, |vm, a| {
                let (s, url, last) = base64_args(vm, a)?;
                let (data, _, err) = from_base64(&s, url, last, usize::MAX);
                match err {
                    Some(e) => Err(vm.error(ErrKind::Syntax, e)),
                    None => Ok(vm.uint8_array(data).into()),
                }
            }),
            ("fromHex", 1, |vm, a| {
                let s = text_arg(vm, a)?;
                let (data, _, err) = from_hex(&s, usize::MAX);
                match err {
                    Some(e) => Err(vm.error(ErrKind::Syntax, e)),
                    None => Ok(vm.uint8_array(data).into()),
                }
            }),
        ],
    );
    vm.methods(
        p,
        &[
            ("setFromBase64", 1, |vm, a| {
                let o = this_u8(vm, a)?;
                let (s, url, last) = base64_args(vm, a)?;
                let (_, n) = valid(vm, o.into(), "Uint8Array.prototype.setFromBase64")?;
                let r = from_base64(&s, url, last, n);
                write_back(vm, o, r)
            }),
            ("setFromHex", 1, |vm, a| {
                let o = this_u8(vm, a)?;
                let s = text_arg(vm, a)?;
                let (_, n) = valid(vm, o.into(), "Uint8Array.prototype.setFromHex")?;
                let r = from_hex(&s, n);
                write_back(vm, o, r)
            }),
            ("toBase64", 0, |vm, a| {
                let o = this_u8(vm, a)?;
                let (url, _) = alphabet(vm, a.at(vm, 0), false)?;
                let omit = match a.at(vm, 0).as_obj() {
                    Some(x) => {
                        let v = vm.get(x, atoms::omit_padding)?;
                        vm.truthy(v)
                    }
                    None => false,
                };
                valid(vm, o.into(), "Uint8Array.prototype.toBase64")?;
                let mut out = Vec::new();
                for ch in vm.bytes(o).unwrap_or(&[]).chunks(3) {
                    let x = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32;
                    for i in 0..4 {
                        if i <= ch.len() {
                            let c = B64[(x >> (18 - 6 * i) & 63) as usize];
                            out.push(match c {
                                b'+' if url => b'-',
                                b'/' if url => b'_',
                                c => c,
                            });
                        } else if !omit {
                            out.push(b'=');
                        }
                    }
                }
                vm.string_buf(StrBuf::L(out))
            }),
            ("toHex", 0, |vm, a| {
                let o = this_u8(vm, a)?;
                valid(vm, o.into(), "Uint8Array.prototype.toHex")?;
                let s: String = vm.bytes(o).unwrap_or(&[]).iter().map(|b| format!("{b:02x}")).collect();
                Ok(vm.string(s))
            }),
        ],
    );
}
fn this_u8(vm: &mut Vm, a: Args) -> JsResult<ObjId> {
    match a.this.as_obj() {
        Some(o) if matches!(&vm.heap.objs[o.0].kind, Kind::Typed(t) if t.elem == Elem::U8) => Ok(o),
        _ => Err(vm.incompatible("Uint8Array method", a.this)),
    }
}
fn text_arg(vm: &mut Vm, a: Args) -> JsResult<Vec<u16>> {
    match a.at(vm, 0).as_str() {
        Some(s) => Ok(vm.heap.str(s).to_vec16()),
        None => Err(vm.type_error("argument must be a string")),
    }
}
/// Alfabet i sposób traktowania końcówki (0 loose, 1 strict, 2 stop-before-partial).
fn alphabet(vm: &mut Vm, opts: Value, last: bool) -> JsResult<(bool, u8)> {
    let Some(o) = opts.as_obj() else {
        if opts.is_undefined() {
            return Ok((false, 0));
        }
        return Err(vm.type_error("options must be an object"));
    };
    let read = |vm: &mut Vm, k: PropKey, names: &[&str]| -> JsResult<u8> {
        let v = vm.get(o, k)?;
        if v.is_undefined() {
            return Ok(0);
        }
        let t = v.as_str().map(|s| vm.text(s)).unwrap_or_default();
        match names.iter().position(|n| *n == t) {
            Some(i) => Ok(i as u8),
            None => {
                let k = vm.key_text(k);
                Err(vm.type_error(&format!("Invalid {k} option")))
            }
        }
    };
    let url = read(vm, atoms::alphabet, &["base64", "base64url"])? == 1;
    let l = if last { read(vm, atoms::last_chunk_handling, &["loose", "strict", "stop-before-partial"])? } else { 0 };
    Ok((url, l))
}
fn base64_args(vm: &mut Vm, a: Args) -> JsResult<(Vec<u16>, bool, u8)> {
    let s = text_arg(vm, a)?;
    let (url, last) = alphabet(vm, a.at(vm, 1), true)?;
    Ok((s, url, last))
}
type Decoded = (Vec<u8>, usize, Option<&'static str>);
fn from_hex(s: &[u16], max: usize) -> Decoded {
    let mut out = Vec::new();
    if !s.len().is_multiple_of(2) {
        return (out, 0, Some("Hex string must have an even number of characters"));
    }
    let digit = |c: u16| char::from_u32(c as u32).and_then(|c| c.to_digit(16));
    for p in s.chunks(2) {
        if out.len() == max {
            break;
        }
        let (Some(a), Some(b)) = (digit(p[0]), digit(p[1])) else {
            let n = out.len() * 2;
            return (out, n, Some("Invalid hex string"));
        };
        out.push((a * 16 + b) as u8);
    }
    let n = out.len() * 2;
    (out, n, None)
}
fn from_base64(s: &[u16], url: bool, last: u8, max: usize) -> Decoded {
    let mut out: Vec<u8> = Vec::new();
    let (mut read, mut chunk, mut n) = (0, 0u32, 0);
    if max == 0 {
        return (out, 0, None);
    }
    let space = |i: usize| i < s.len() && matches!(s[i], 9 | 10 | 12 | 13 | 32);
    const BAD: &str = "The string contains invalid base64 characters";
    // Niepełna końcówka: 2 znaki dają bajt, 3 znaki dwa; strict wymaga zer w reszcie.
    let tail = |out: &mut Vec<u8>, chunk: u32, n: usize| -> bool {
        let extra = if n == 2 { chunk & 15 } else { chunk & 3 };
        if last == 1 && extra != 0 {
            return false;
        }
        if n == 2 {
            out.push((chunk >> 4) as u8);
        } else {
            out.extend([(chunk >> 10) as u8, (chunk >> 2) as u8]);
        }
        true
    };
    let mut i = 0;
    loop {
        while space(i) {
            i += 1;
        }
        if i == s.len() {
            if n > 0 {
                if last == 2 {
                    return (out, read, None);
                }
                if last == 1 || n == 1 || !tail(&mut out, chunk, n) {
                    return (out, read, Some(BAD));
                }
            }
            return (out, s.len(), None);
        }
        let c = u8::try_from(s[i]).unwrap_or(0);
        i += 1;
        if c == b'=' {
            if n < 2 {
                return (out, read, Some(BAD));
            }
            while space(i) {
                i += 1;
            }
            if n == 2 {
                if i == s.len() {
                    if last == 2 {
                        return (out, read, None);
                    }
                    return (out, read, Some(BAD));
                }
                if s[i] == b'=' as u16 {
                    i += 1;
                    while space(i) {
                        i += 1;
                    }
                } else {
                    return (out, read, Some(BAD));
                }
            }
            if i < s.len() || !tail(&mut out, chunk, n) {
                return (out, read, Some(BAD));
            }
            return (out, s.len(), None);
        }
        let c = match c {
            b'-' if url => b'+',
            b'_' if url => b'/',
            b'+' | b'/' if url => 0,
            c => c,
        };
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return (out, read, Some(BAD)),
        };
        let left = max - out.len();
        if left == 1 && n == 2 || left == 2 && n == 3 {
            return (out, read, None);
        }
        chunk = chunk << 6 | v as u32;
        n += 1;
        if n == 4 {
            out.extend([(chunk >> 16) as u8, (chunk >> 8) as u8, chunk as u8]);
            (chunk, n, read) = (0, 0, i);
            if out.len() == max {
                return (out, read, None);
            }
        }
    }
}
fn write_back(vm: &mut Vm, o: ObjId, (data, read, err): Decoded) -> JsResult {
    for (i, b) in data.iter().enumerate() {
        vm.heap.put_raw(o, i, [*b, 0, 0, 0, 0, 0, 0, 0]);
    }
    if let Some(e) = err {
        return Err(vm.error(ErrKind::Syntax, e));
    }
    let r = vm.new_object();
    vm.heap.add_prop(r, atoms::read, Value::num(read as f64), WEC);
    vm.heap.add_prop(r, atoms::written, Value::num(data.len() as f64), WEC);
    Ok(r.into())
}

// ----- DataView -----

macro_rules! view_methods {
    ($($get:literal $set:literal $e:expr),*) => {
        [$(
            ($get, 1, (|vm, a| view_get(vm, a, $e)) as NativeFn),
            ($set, 2, (|vm, a| view_set(vm, a, $e)) as NativeFn),
        )*]
    };
}
fn data_view(vm: &mut Vm) {
    let p = vm.proto(I::DataViewProto, I::ObjectProto);
    vm.ctor(
        "DataView",
        1,
        |vm, a| {
            vm.need_new(&a, "DataView")?;
            let Some(buf) = a.at(vm, 0).as_obj().filter(|&o| vm.heap.buf(o).is_some()) else {
                return Err(vm.type_error("First argument to DataView constructor must be an ArrayBuffer"));
            };
            let off = vm.to_index(a.at(vm, 1))?;
            not_detached(vm, buf)?;
            let size = |vm: &Vm| vm.heap.buf(buf).map_or((0, false), |b| (b.data.len(), b.max.is_some()));
            let out = format!("Start offset {off} is outside the bounds of the buffer");
            if off > size(vm).0 {
                return Err(vm.range_error(&out));
            }
            let l = a.at(vm, 2);
            let mut len = None;
            if !l.is_undefined() {
                let l = vm.to_index(l)?;
                if l > size(vm).0 - off.min(size(vm).0) {
                    return Err(vm.range_error(&format!("Invalid DataView length {l}")));
                }
                len = Some(l);
            } else if !size(vm).1 {
                len = Some(size(vm).0 - off);
            }
            let p = vm.proto_from_ctor(a.new_target, I::DataViewProto)?;
            not_detached(vm, buf)?;
            if off + len.unwrap_or(0) > size(vm).0 {
                return Err(vm.range_error(&out));
            }
            let t = TypedData { buf, elem: Elem::U8, offset: off, len };
            Ok(vm.heap.new_obj(p, Kind::DataView(Box::new(t))).into())
        },
        p,
    );
    vm.getters(
        p,
        &[
            ("buffer", |vm, a| {
                let o = this_view(vm, a)?;
                Ok(vm.heap.view(o).map_or(Value::UNDEFINED, |t| t.buf.into()))
            }),
            ("byteLength", |vm, a| {
                let o = this_view(vm, a)?;
                Ok(Value::num(vm.heap.typed_len(o).unwrap_or(0) as f64))
            }),
            ("byteOffset", |vm, a| {
                let o = this_view(vm, a)?;
                let gone = vm.heap.typed_len(o).is_none();
                Ok(vm.heap.view(o).filter(|_| !gone).map_or(Value::ZERO, |t| Value::num(t.offset as f64)))
            }),
        ],
    );
    vm.methods(
        p,
        &view_methods![
            "getBigInt64" "setBigInt64" Elem::I64, "getBigUint64" "setBigUint64" Elem::U64,
            "getFloat16" "setFloat16" Elem::F16, "getFloat32" "setFloat32" Elem::F32,
            "getFloat64" "setFloat64" Elem::F64, "getInt8" "setInt8" Elem::I8, "getInt16" "setInt16" Elem::I16,
            "getInt32" "setInt32" Elem::I32, "getUint8" "setUint8" Elem::U8, "getUint16" "setUint16" Elem::U16,
            "getUint32" "setUint32" Elem::U32
        ],
    );
    vm.tag(p, "DataView");
}
fn this_view(vm: &mut Vm, a: Args) -> JsResult<ObjId> {
    match a.this.as_obj() {
        Some(o) if matches!(vm.heap.objs[o.0].kind, Kind::DataView(_)) => Ok(o),
        _ => Err(vm.incompatible("DataView method", a.this)),
    }
}
fn view_bytes(vm: &mut Vm, o: ObjId) -> JsResult<usize> {
    match vm.heap.typed_len(o) {
        Some(n) => Ok(n),
        None => Err(vm.type_error("Cannot perform DataView method on a detached or out-of-bounds ArrayBuffer")),
    }
}
/// Pozycja w buforze po sprawdzeniu zakresu.
fn view_at(vm: &mut Vm, o: ObjId, i: usize, e: Elem) -> JsResult<(ObjId, usize)> {
    let n = view_bytes(vm, o)?;
    if i.checked_add(e.size()).is_none_or(|x| x > n) {
        return Err(vm.range_error("Offset is outside the bounds of the DataView"));
    }
    Ok(vm.heap.view(o).map_or((o, 0), |t| (t.buf, t.offset + i)))
}
fn view_get(vm: &mut Vm, a: Args, e: Elem) -> JsResult {
    let o = this_view(vm, a)?;
    let i = vm.to_index(a.at(vm, 0))?;
    let little = vm.truthy(a.at(vm, 1));
    let (buf, at) = view_at(vm, o, i, e)?;
    let n = e.size();
    let mut raw = [0; 8];
    if let Some(b) = vm.heap.buf(buf) {
        raw[..n].copy_from_slice(&b.data[at..at + n]);
    }
    if !little {
        raw[..n].reverse();
    }
    Ok(vm.load(e, raw))
}
fn view_set(vm: &mut Vm, a: Args, e: Elem) -> JsResult {
    let o = this_view(vm, a)?;
    let i = vm.to_index(a.at(vm, 0))?;
    let mut raw = vm.to_raw(e, a.at(vm, 1))?;
    let little = vm.truthy(a.at(vm, 2));
    let (buf, at) = view_at(vm, o, i, e)?;
    let n = e.size();
    if !little {
        raw[..n].reverse();
    }
    if let Some(b) = vm.heap.buf_mut(buf) {
        b.data[at..at + n].copy_from_slice(&raw[..n]);
    }
    Ok(Value::UNDEFINED)
}

// ----- Atomics -----

/// Realm działa w jednym wątku, a bufory współdzielone nie opuszczają silnika,
/// więc zwykły odczyt i zapis są niepodzielne.
fn atomics(vm: &mut Vm) {
    let m = vm.namespace_obj("Atomics");
    vm.methods(
        m,
        &[
            ("add", 3, |vm, a| modify(vm, a, |x, y| x.wrapping_add(y))),
            ("and", 3, |vm, a| modify(vm, a, |x, y| x & y)),
            ("compareExchange", 4, |vm, a| {
                let (o, i) = atomic_at(vm, a, false)?;
                let e = elem(vm, o);
                let want = integer_raw(vm, e, a.at(vm, 2))?;
                let new = integer_raw(vm, e, a.at(vm, 3))?;
                let old = atomic_raw(vm, o, i)?;
                if old[..e.size()] == want[..e.size()] {
                    vm.heap.put_raw(o, i, new);
                }
                Ok(vm.load(e, old))
            }),
            ("exchange", 3, |vm, a| modify(vm, a, |_, y| y)),
            ("isLockFree", 1, |vm, a| {
                let n = vm.to_integer(a.at(vm, 0))?;
                Ok([1.0, 2.0, 4.0, 8.0].contains(&n).into())
            }),
            ("load", 2, |vm, a| {
                let (o, i) = atomic_at(vm, a, false)?;
                let raw = atomic_raw(vm, o, i)?;
                let e = elem(vm, o);
                Ok(vm.load(e, raw))
            }),
            ("notify", 3, |vm, a| {
                let (_, _) = atomic_at(vm, a, true)?;
                let n = a.at(vm, 2);
                if !n.is_undefined() {
                    vm.to_integer(n)?;
                }
                Ok(Value::ZERO)
            }),
            ("or", 3, |vm, a| modify(vm, a, |x, y| x | y)),
            ("pause", 0, |vm, a| {
                let n = a.at(vm, 0);
                if !n.is_undefined() && n.as_num().is_none_or(|f| f != f.trunc() || !f.is_finite()) {
                    return Err(vm.type_error("Atomics.pause: argument must be an integer"));
                }
                Ok(Value::UNDEFINED)
            }),
            ("store", 3, |vm, a| {
                let (o, i) = atomic_at(vm, a, false)?;
                let v = a.at(vm, 2);
                let v = if elem(vm, o).is_big() {
                    let b = vm.to_big(v)?;
                    vm.heap.new_big(b)
                } else {
                    Value::num(vm.to_integer(v)?)
                };
                atomic_raw(vm, o, i)?;
                vm.typed_set(o, Some(i), v)?;
                Ok(v)
            }),
            ("sub", 3, |vm, a| modify(vm, a, |x, y| x.wrapping_sub(y))),
            ("wait", 4, |vm, a| {
                let view = a.at(vm, 0).as_obj().and_then(|o| vm.heap.view(o));
                if !view.and_then(|t| vm.heap.buf(t.buf)).is_some_and(|b| b.shared) {
                    return Err(vm.type_error("Atomics.wait requires a shared typed array"));
                }
                let (o, i) = atomic_at(vm, a, true)?;
                let e = elem(vm, o);
                let want = integer_raw(vm, e, a.at(vm, 2))?;
                let t = vm.to_number(a.at(vm, 3))?;
                if !vm.can_block {
                    return Err(vm.type_error("Atomics.wait cannot be called in this context"));
                }
                if atomic_raw(vm, o, i)?[..e.size()] != want[..e.size()] {
                    return Ok(vm.string("not-equal"));
                }
                // Nikt inny nie obudzi wątku, więc zostaje odczekanie limitu.
                let end = std::time::Instant::now() + std::time::Duration::from_millis(if t.is_nan() { 1 << 40 } else { t.clamp(0.0, 1e12) as u64 });
                while std::time::Instant::now() < end {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    vm.safepoint()?;
                }
                Ok(vm.string("timed-out"))
            }),
            ("xor", 3, |vm, a| modify(vm, a, |x, y| x ^ y)),
        ],
    );
}
fn atomic_at(vm: &mut Vm, a: Args, waitable: bool) -> JsResult<(ObjId, usize)> {
    let v = a.at(vm, 0);
    let ok = v.as_obj().and_then(|o| match &vm.heap.objs[o.0].kind {
        Kind::Typed(t) => Some(if waitable {
            matches!(t.elem, Elem::I32 | Elem::I64)
        } else {
            !matches!(t.elem, Elem::U8C | Elem::F16 | Elem::F32 | Elem::F64)
        }),
        _ => None,
    });
    if ok != Some(true) {
        let t = vm.brief(v);
        return Err(vm.type_error(&format!("{t} is not an integer typed array.")));
    }
    let (o, n) = valid(vm, v, "Atomics operation")?;
    let i = vm.to_index(a.at(vm, 1))?;
    if i >= n {
        return Err(vm.range_error("Invalid atomic access index"));
    }
    Ok((o, i))
}
fn integer_raw(vm: &mut Vm, e: Elem, v: Value) -> JsResult<[u8; 8]> {
    if e.is_big() {
        return vm.to_raw(e, v);
    }
    Ok(encode(e, vm.to_integer(v)?))
}
/// Element po konwersjach, które mogły odłączyć bufor.
fn atomic_raw(vm: &mut Vm, o: ObjId, i: usize) -> JsResult<[u8; 8]> {
    match vm.raw_at(o, i) {
        Some((_, raw)) => Ok(raw),
        None if vm.heap.typed_len(o).is_some() => Err(vm.range_error("Invalid atomic access index")),
        None => Err(vm.type_error("Cannot perform Atomics operation on a detached ArrayBuffer")),
    }
}
fn modify(vm: &mut Vm, a: Args, f: fn(u64, u64) -> u64) -> JsResult {
    let (o, i) = atomic_at(vm, a, false)?;
    let e = elem(vm, o);
    let v = integer_raw(vm, e, a.at(vm, 2))?;
    let old = atomic_raw(vm, o, i)?;
    vm.heap.put_raw(o, i, f(u64::from_le_bytes(old), u64::from_le_bytes(v)).to_le_bytes());
    Ok(vm.load(e, old))
}
