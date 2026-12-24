//! Konwersje typów, operatory i komunikaty błędów.

use crate::atoms;
use crate::bigint::BigInt;
use crate::builtins::I;
use crate::code::{Cond, ErrKind, Op, Script};
use crate::heap::{NONE, StrData, WC, WEC};
use crate::interp::Vm;
use crate::lexer::SyntaxError;
use crate::number;
use crate::object::*;
use crate::string::{JsStr, MAX_LEN, StrBuf};
use crate::value::{ObjId, PropKey, StrId, Value};
use std::cmp::Ordering;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bin {
    Sub,
    Mul,
    Div,
    Mod,
    Exp,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bit {
    And,
    Or,
    Xor,
    Shl,
    Sar,
    Shr,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hint {
    Default,
    Number,
    String,
}

/// Potęgowanie według ECMAScript: `1 ** Infinity` to NaN.
pub(crate) fn pow(a: f64, b: f64) -> f64 {
    if b.is_nan() || (a.abs() == 1.0 && b.is_infinite()) { f64::NAN } else { a.powf(b) }
}

impl Vm {
    // ----- konwersje -----

    #[inline]
    pub fn truthy(&self, v: Value) -> bool {
        if let Some(i) = v.as_int() {
            return i != 0;
        }
        if v.is_object() {
            return true;
        }
        if let Some(s) = v.as_str() {
            return self.heap.str_len(s) != 0;
        }
        if let Some(f) = v.as_num() {
            return f != 0.0 && !f.is_nan();
        }
        if let Some(b) = v.as_big() {
            return !self.heap.bigs[b].is_zero();
        }
        v == Value::TRUE || v.is_symbol()
    }
    pub(crate) fn to_primitive(&mut self, v: Value, hint: Hint) -> JsResult {
        let Some(o) = v.as_obj() else { return Ok(v) };
        if let Some(f) = self.get_method(o, atoms::sym_to_primitive)? {
            let h = match hint {
                Hint::Default => atoms::default,
                Hint::Number => atoms::number,
                Hint::String => atoms::string,
            };
            let r = self.call(f, v, &[Value::str(h.str())])?;
            return if r.is_object() { Err(self.type_error("Cannot convert object to primitive value")) } else { Ok(r) };
        }
        self.ordinary_to_primitive(o, hint == Hint::String)
    }
    pub(crate) fn ordinary_to_primitive(&mut self, o: ObjId, string: bool) -> JsResult {
        let order = if string { [atoms::to_string, atoms::value_of] } else { [atoms::value_of, atoms::to_string] };
        for name in order {
            let f = self.get(o, name)?;
            if self.is_callable(f) {
                let r = self.call(f, Value::obj(o), &[])?;
                if !r.is_object() {
                    return Ok(r);
                }
            }
        }
        Err(self.type_error("Cannot convert object to primitive value"))
    }
    pub fn to_number(&mut self, v: Value) -> JsResult<f64> {
        if let Some(f) = v.as_num() {
            return Ok(f);
        }
        if let Some(s) = v.as_str() {
            return Ok(number::from_str(self.heap.flat(s)));
        }
        if v.is_undefined() {
            return Ok(f64::NAN);
        }
        if v.is_null() || v == Value::FALSE {
            return Ok(0.0);
        }
        if v == Value::TRUE {
            return Ok(1.0);
        }
        if v.is_symbol() {
            return Err(self.type_error("Cannot convert a Symbol value to a number"));
        }
        if v.is_bigint() {
            return Err(self.type_error("Cannot convert a BigInt value to a number"));
        }
        let p = self.to_primitive(v, Hint::Number)?;
        self.to_number(p)
    }
    /// Liczba albo BigInt.
    pub(crate) fn to_numeric(&mut self, v: Value) -> JsResult {
        let p = self.to_primitive(v, Hint::Number)?;
        if p.is_bigint() { Ok(p) } else { Ok(Value::num(self.to_number(p)?)) }
    }
    /// Liczba całkowita z możliwą nieskończonością; NaN daje 0.
    pub(crate) fn to_integer(&mut self, v: Value) -> JsResult<f64> {
        if let Some(i) = v.as_int() {
            return Ok(i as f64);
        }
        let f = self.to_number(v)?;
        Ok(if f.is_nan() { 0.0 } else { f.trunc() + 0.0 })
    }
    pub(crate) fn to_length(&mut self, v: Value) -> JsResult<f64> {
        Ok(self.to_integer(v)?.clamp(0.0, 9007199254740991.0))
    }
    pub(crate) fn to_index(&mut self, v: Value) -> JsResult<usize> {
        let n = self.to_integer(v)?;
        if !(0.0..=9007199254740991.0).contains(&n) {
            return Err(self.range_error("Invalid index"));
        }
        Ok(n as usize)
    }
    pub fn to_int32(&mut self, v: Value) -> JsResult<i32> {
        match v.as_int() {
            Some(i) => Ok(i),
            None => Ok(number::to_int32(self.to_number(v)?)),
        }
    }
    /// Pozycja względna do długości: ujemne liczone od końca.
    pub(crate) fn relative(&mut self, v: Value, len: f64, default: f64) -> JsResult<f64> {
        if v.is_undefined() {
            return Ok(default);
        }
        let r = self.to_integer(v)?;
        Ok(if r < 0.0 { (len + r).max(0.0) } else { r.min(len) })
    }
    pub(crate) fn to_big(&mut self, v: Value) -> JsResult<BigInt> {
        let p = self.to_primitive(v, Hint::Number)?;
        if let Some(b) = p.as_big() {
            return Ok(self.heap.bigs[b].clone());
        }
        if p.is_bool() {
            return Ok(BigInt::from_i64((p == Value::TRUE) as i64));
        }
        if let Some(s) = p.as_str() {
            return match self.string_to_big(s) {
                Some(b) => Ok(b),
                None => {
                    let t = self.text(s);
                    Err(self.error(ErrKind::Syntax, &format!("Cannot convert {t} to a BigInt")))
                }
            };
        }
        let t = self.brief(p);
        Err(self.type_error(&format!("Cannot convert {t} to a BigInt")))
    }
    pub(crate) fn string_to_big(&mut self, s: StrId) -> Option<BigInt> {
        let js = self.heap.str(s);
        let (a, b) = crate::string::trim(js.view(), true, true);
        let t: Vec<u8> = js.view().slice(a, b).iter().map(|c| u8::try_from(c).unwrap_or(b'?')).collect();
        if t.is_empty() {
            return Some(BigInt::zero());
        }
        if let [b'0', p, rest @ ..] = &t[..]
            && let Some(radix) = match p | 32 {
                b'x' => Some(16),
                b'o' => Some(8),
                b'b' => Some(2),
                _ => None,
            }
        {
            return if rest.is_empty() { None } else { BigInt::parse(rest, radix) };
        }
        let (neg, digits) = match &t[..] {
            [b'-', r @ ..] => (true, r),
            [b'+', r @ ..] => (false, r),
            r => (false, r),
        };
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let v = BigInt::parse(digits, 10)?;
        Some(if neg { v.negate() } else { v })
    }
    /// Napis jako wartość sterty.
    pub fn to_str(&mut self, v: Value) -> JsResult<StrId> {
        if let Some(s) = v.as_str() {
            return Ok(s);
        }
        if let Some(i) = v.as_int() {
            if (0..10).contains(&i) {
                return Ok(self.heap.char_str(48 + i as u16));
            }
            let mut buf = [0u8; 11];
            return Ok(self.heap.str_from(JsStr::latin1(int_text(i, &mut buf))));
        }
        if let Some(f) = v.as_num() {
            return Ok(self.heap.str_from(number::to_js(f)));
        }
        if let Some(b) = v.as_big() {
            let t = self.heap.bigs[b].to_string_radix(10);
            return Ok(self.heap.str_from(t));
        }
        if v.is_symbol() {
            return Err(self.type_error("Cannot convert a Symbol value to a string"));
        }
        if v.is_object() {
            let p = self.to_primitive(v, Hint::String)?;
            return self.to_str(p);
        }
        Ok(if v.is_undefined() {
            atoms::undefined
        } else if v.is_null() {
            atoms::null
        } else if v == Value::TRUE {
            atoms::true_
        } else {
            atoms::false_
        }
        .str())
    }
    /// Treść napisu po konwersji.
    pub(crate) fn to_js(&mut self, v: Value) -> JsResult<JsStr> {
        let s = self.to_str(v)?;
        Ok(self.heap.str(s))
    }
    /// Tekst UTF-8 wartości po konwersji na napis.
    pub fn to_text(&mut self, v: Value) -> JsResult<String> {
        Ok(self.to_js(v)?.to_string())
    }
    pub(crate) fn text(&mut self, s: StrId) -> String {
        self.heap.flat(s).to_utf8()
    }
    /// Nowy napis z tekstu Rusta.
    pub fn string(&mut self, s: impl Into<JsStr>) -> Value {
        Value::str(self.heap.str_from(s))
    }
    pub fn to_key(&mut self, v: Value) -> JsResult<PropKey> {
        if let Some(i) = v.as_int()
            && i >= 0
        {
            return Ok(PropKey::index(i as u32));
        }
        if let Some(s) = v.as_str() {
            return Ok(self.heap.key_of(s));
        }
        if let Some(s) = v.as_sym() {
            return Ok(PropKey(s));
        }
        if v.is_object() {
            let p = self.to_primitive(v, Hint::String)?;
            return self.to_key(p);
        }
        let s = self.to_str(v)?;
        Ok(self.heap.key_of(s))
    }
    /// Klucz z liczby, która może wykraczać poza zakres indeksów.
    pub(crate) fn num_key(&mut self, f: f64) -> PropKey {
        if f >= 0.0 && f <= PropKey::MAX_INDEX as f64 {
            return PropKey::index(f as u32);
        }
        let s = self.heap.str_from(number::to_js(f));
        self.heap.key_of(s)
    }
    /// Klucz właściwości o podanej nazwie.
    pub fn key(&mut self, name: &str) -> PropKey {
        self.heap.key(name)
    }
    pub fn to_object(&mut self, v: Value) -> JsResult<ObjId> {
        if let Some(o) = v.as_obj() {
            return Ok(o);
        }
        match self.proto_of_primitive(v) {
            Some(p) => Ok(self.heap.new_obj(p, Kind::Primitive(v))),
            None => Err(self.type_error("Cannot convert undefined or null to object")),
        }
    }
    pub(crate) fn concat(&mut self, a: StrId, b: StrId) -> JsResult<StrId> {
        if self.heap.str_len(a) + self.heap.str_len(b) > MAX_LEN {
            return Err(self.range_error("Invalid string length"));
        }
        Ok(self.heap.concat(a, b))
    }

    // ----- operatory -----

    pub(crate) fn add_slow(&mut self, a: Value, b: Value) -> JsResult {
        if let (Some(x), Some(y)) = (a.as_str(), b.as_str()) {
            return Ok(Value::str(self.concat(x, y)?));
        }
        let a = self.to_primitive(a, Hint::Default)?;
        let b = self.to_primitive(b, Hint::Default)?;
        if a.is_string() || b.is_string() {
            let x = self.to_str(a)?;
            let y = self.to_str(b)?;
            return Ok(Value::str(self.concat(x, y)?));
        }
        if let (Some(x), Some(y)) = (a.as_big(), b.as_big()) {
            let r = self.heap.bigs[x].add(&self.heap.bigs[y]);
            return self.big_result(r);
        }
        if a.is_bigint() || b.is_bigint() {
            return Err(self.mix_error());
        }
        let x = self.to_number(a)?;
        Ok(Value::num(x + self.to_number(b)?))
    }
    fn mix_error(&mut self) -> Throw {
        self.type_error("Cannot mix BigInt and other types, use explicit conversions")
    }
    pub(crate) fn big_result(&mut self, r: Result<BigInt, crate::bigint::TooBig>) -> JsResult {
        match r {
            Ok(b) => Ok(self.heap.new_big(b)),
            Err(_) => Err(self.range_error("Maximum BigInt size exceeded")),
        }
    }
    pub(crate) fn arith_slow(&mut self, op: Bin, a: Value, b: Value) -> JsResult {
        let (x, y) = match (a.as_num(), b.as_num()) {
            (Some(x), Some(y)) => (x, y),
            _ => {
                let a = self.to_numeric(a)?;
                let b = self.to_numeric(b)?;
                if let (Some(x), Some(y)) = (a.as_big(), b.as_big()) {
                    let (x, y) = (&self.heap.bigs[x], &self.heap.bigs[y]);
                    let r = match op {
                        Bin::Sub => x.sub(y),
                        Bin::Mul => x.mul(y),
                        Bin::Exp if y.is_neg() => return Err(self.range_error("Exponent must be non-negative")),
                        Bin::Exp => x.pow(y),
                        Bin::Div | Bin::Mod => match x.div_rem(y) {
                            Some((q, r)) => Ok(if op == Bin::Div { q } else { r }),
                            None => return Err(self.range_error("Division by zero")),
                        },
                    };
                    return self.big_result(r);
                }
                match (a.as_num(), b.as_num()) {
                    (Some(x), Some(y)) => (x, y),
                    _ => return Err(self.mix_error()),
                }
            }
        };
        Ok(Value::num(match op {
            Bin::Sub => x - y,
            Bin::Mul => x * y,
            Bin::Div => x / y,
            Bin::Mod => x % y,
            Bin::Exp => pow(x, y),
        }))
    }
    pub(crate) fn bit_op(&mut self, a: Value, b: Value, op: Bit) -> JsResult {
        let a = if a.is_number() { a } else { self.to_numeric(a)? };
        let b = if b.is_number() { b } else { self.to_numeric(b)? };
        if let (Some(x), Some(y)) = (a.as_big(), b.as_big()) {
            let (x, y) = (&self.heap.bigs[x], &self.heap.bigs[y]);
            let r = match op {
                Bit::And => Ok(x.bitop(y, |a, b| a & b)),
                Bit::Or => Ok(x.bitop(y, |a, b| a | b)),
                Bit::Xor => Ok(x.bitop(y, |a, b| a ^ b)),
                Bit::Shl => x.shl(y),
                Bit::Sar => x.shl(&y.negate()),
                Bit::Shr => return Err(self.type_error("BigInts have no unsigned right shift, use >> instead")),
            };
            return self.big_result(r);
        }
        let (Some(x), Some(y)) = (a.as_num(), b.as_num()) else { return Err(self.mix_error()) };
        let (x, y) = (number::to_int32(x), number::to_int32(y));
        Ok(match op {
            Bit::And => Value::int(x & y),
            Bit::Or => Value::int(x | y),
            Bit::Xor => Value::int(x ^ y),
            Bit::Shl => Value::int(x.wrapping_shl(y as u32)),
            Bit::Sar => Value::int(x.wrapping_shr(y as u32)),
            Bit::Shr => Value::num((x as u32).wrapping_shr(y as u32) as f64),
        })
    }
    pub(crate) fn bit_not(&mut self, v: Value) -> JsResult {
        let v = self.to_numeric(v)?;
        if let Some(b) = v.as_big() {
            let r = self.heap.bigs[b].not();
            return self.big_result(r);
        }
        Ok(Value::int(!self.to_int32(v)?))
    }
    pub(crate) fn negate(&mut self, v: Value) -> JsResult {
        let v = self.to_numeric(v)?;
        if let Some(b) = v.as_big() {
            let r = self.heap.bigs[b].negate();
            return Ok(self.heap.new_big(r));
        }
        Ok(Value::num(-self.to_number(v)?))
    }
    pub(crate) fn step(&mut self, v: Value, by: i64) -> JsResult {
        let v = if v.is_number() { v } else { self.to_numeric(v)? };
        if let Some(b) = v.as_big() {
            let r = self.heap.bigs[b].add(&BigInt::from_i64(by));
            return self.big_result(r);
        }
        Ok(Value::num(self.to_number(v)? + by as f64))
    }
    #[inline(always)]
    pub(crate) fn compare(&mut self, op: Cond, a: Value, b: Value) -> JsResult<bool> {
        if let (Some(x), Some(y)) = (a.as_int(), b.as_int()) {
            return Ok(match op {
                Cond::Lt => x < y,
                Cond::Le => x <= y,
                Cond::Gt => x > y,
                Cond::Ge => x >= y,
                Cond::Eq | Cond::StrictEq => x == y,
                Cond::Ne | Cond::StrictNe => x != y,
            });
        }
        self.compare_slow(op, a, b)
    }
    fn compare_slow(&mut self, op: Cond, a: Value, b: Value) -> JsResult<bool> {
        match op {
            Cond::StrictEq => return Ok(self.strict_eq(a, b)),
            Cond::StrictNe => return Ok(!self.strict_eq(a, b)),
            Cond::Eq => return self.loose_eq(a, b),
            Cond::Ne => return Ok(!self.loose_eq(a, b)?),
            _ => {}
        }
        let (x, y) = match (a.as_num(), b.as_num()) {
            (Some(x), Some(y)) => (x, y),
            _ => {
                let a = self.to_primitive(a, Hint::Number)?;
                let b = self.to_primitive(b, Hint::Number)?;
                let ord = self.order(a, b)?;
                return Ok(match op {
                    Cond::Lt => ord == Some(Ordering::Less),
                    Cond::Le => matches!(ord, Some(Ordering::Less | Ordering::Equal)),
                    Cond::Gt => ord == Some(Ordering::Greater),
                    _ => matches!(ord, Some(Ordering::Greater | Ordering::Equal)),
                });
            }
        };
        Ok(match op {
            Cond::Lt => x < y,
            Cond::Le => x <= y,
            Cond::Gt => x > y,
            _ => x >= y,
        })
    }
    fn order(&mut self, a: Value, b: Value) -> JsResult<Option<Ordering>> {
        if let (Some(x), Some(y)) = (a.as_str(), b.as_str()) {
            let x = self.heap.str(x);
            return Ok(Some(x.view().cmp(self.heap.flat(y))));
        }
        match (a.as_big(), b.as_big()) {
            (Some(x), Some(y)) => return Ok(Some(self.heap.bigs[x].cmp(&self.heap.bigs[y]))),
            (Some(x), None) => {
                if let Some(s) = b.as_str() {
                    return Ok(self.string_to_big(s).map(|y| self.heap.bigs[x].cmp(&y)));
                }
                let y = self.to_number(b)?;
                return Ok(self.heap.bigs[x].cmp_f64(y));
            }
            (None, Some(_)) => return Ok(self.order(b, a)?.map(Ordering::reverse)),
            _ => {}
        }
        let x = self.to_number(a)?;
        Ok(x.partial_cmp(&self.to_number(b)?))
    }
    pub(crate) fn strict_eq(&mut self, a: Value, b: Value) -> bool {
        if let (Some(x), Some(y)) = (a.as_num(), b.as_num()) {
            return x == y;
        }
        if a == b {
            return true;
        }
        if let (Some(x), Some(y)) = (a.as_str(), b.as_str()) {
            if self.heap.str_len(x) != self.heap.str_len(y) {
                return false;
            }
            let x = self.heap.str(x);
            return x.view().eq(self.heap.flat(y));
        }
        if let (Some(x), Some(y)) = (a.as_big(), b.as_big()) {
            return self.heap.bigs[x].cmp(&self.heap.bigs[y]).is_eq();
        }
        false
    }
    pub(crate) fn loose_eq(&mut self, a: Value, b: Value) -> JsResult<bool> {
        let kind = |v: Value| match v {
            v if v.is_nullish() => 0,
            v if v.is_number() => 1,
            v if v.is_string() => 2,
            v if v.is_bool() => 3,
            v if v.is_bigint() => 4,
            v if v.is_symbol() => 5,
            _ => 6,
        };
        let (x, y) = (kind(a), kind(b));
        if x == y {
            return Ok(x == 0 || self.strict_eq(a, b));
        }
        if x == 0 || y == 0 {
            return Ok(false);
        }
        if x == 6 || y == 6 {
            let (a, b) = if x == 6 { (self.to_primitive(a, Hint::Default)?, b) } else { (a, self.to_primitive(b, Hint::Default)?) };
            return self.loose_eq(a, b);
        }
        if x == 5 || y == 5 {
            return Ok(false);
        }
        if x == 3 || y == 3 {
            let num = |vm: &mut Vm, v: Value| if v.is_bool() { Value::num(vm.to_number(v).unwrap_or(0.0)) } else { v };
            let (a, b) = (num(self, a), num(self, b));
            return self.loose_eq(a, b);
        }
        Ok(self.order(a, b)? == Some(Ordering::Equal))
    }
    pub(crate) fn same_value(&mut self, a: Value, b: Value) -> bool {
        match (a.as_num(), b.as_num()) {
            (Some(x), Some(y)) => x.to_bits() == y.to_bits() || x.is_nan() && y.is_nan(),
            _ => self.strict_eq(a, b),
        }
    }
    pub(crate) fn same_value_zero(&mut self, a: Value, b: Value) -> bool {
        match (a.as_num(), b.as_num()) {
            (Some(x), Some(y)) => x == y || x.is_nan() && y.is_nan(),
            _ => self.strict_eq(a, b),
        }
    }
    pub(crate) fn instance_of(&mut self, v: Value, c: Value) -> JsResult<bool> {
        if !c.is_object() {
            return Err(self.type_error("Right-hand side of 'instanceof' is not callable"));
        }
        let h = self.get_method_v(c, atoms::sym_has_instance)?;
        if let Some(h) = h
            && h.as_obj() != Some(self.intr(I::FnHasInstance))
        {
            let r = self.call(h, c, &[v])?;
            return Ok(self.truthy(r));
        }
        if !self.is_callable(c) {
            return Err(self.type_error("Right-hand side of 'instanceof' is not callable"));
        }
        self.ordinary_has_instance(c, v)
    }
    pub(crate) fn ordinary_has_instance(&mut self, c: Value, v: Value) -> JsResult<bool> {
        if !self.is_callable(c) {
            return Ok(false);
        }
        let Some(co) = c.as_obj() else { return Ok(false) };
        if let Kind::Bound(b) = &self.heap.objs[co.0].kind {
            let t = Value::obj(b.target);
            return self.instance_of(v, t);
        }
        let Some(mut o) = v.as_obj() else { return Ok(false) };
        let p = self.get(co, atoms::prototype)?;
        let Some(p) = p.as_obj() else {
            let t = self.brief(p);
            return Err(self.type_error(&format!("Function has non-object prototype '{t}' in instanceof check")));
        };
        while let Some(q) = self.get_proto(o)? {
            if q == p {
                return Ok(true);
            }
            self.tick()?;
            o = q;
        }
        Ok(false)
    }
    pub(crate) fn type_of(&self, v: Value) -> PropKey {
        if v.is_object() {
            if self.is_callable(v) { atoms::function } else { atoms::object }
        } else if v.is_string() {
            atoms::string
        } else if v.is_number() {
            atoms::number
        } else if v.is_undefined() {
            atoms::undefined
        } else if v.is_null() {
            atoms::object
        } else if v.is_bool() {
            atoms::boolean
        } else if v.is_symbol() {
            atoms::symbol
        } else {
            atoms::bigint
        }
    }
    /// Nazwa typu, jak operator `typeof`.
    pub fn type_name(&self, v: Value) -> String {
        self.heap.peek(self.type_of(v).str()).to_utf8()
    }

    // ----- błędy -----

    pub(crate) fn intr(&self, i: I) -> ObjId {
        self.realms[self.realm].intr[i as usize]
    }
    /// Wyjątek TypeError.
    pub fn type_error(&mut self, msg: &str) -> Throw {
        self.error(ErrKind::Type, msg)
    }
    pub fn range_error(&mut self, msg: &str) -> Throw {
        self.error(ErrKind::Range, msg)
    }
    /// Wyjątek podanego rodzaju.
    pub fn error(&mut self, kind: ErrKind, msg: &str) -> Throw {
        let trace = self.capture_trace(None);
        Throw(Value::obj(self.error_with(kind, msg, trace)))
    }
    fn error_with(&mut self, kind: ErrKind, msg: &str, trace: Trace) -> ObjId {
        let proto = self.intr(error_proto(kind));
        let m = self.string(msg);
        let o = self.heap.new_obj(proto, Kind::Error(Box::new(trace)));
        self.heap.add_prop(o, atoms::message, m, WC);
        o
    }
    pub(crate) fn suppressed_error(&mut self, error: Value, suppressed: Value) -> ObjId {
        let trace = self.capture_trace(None);
        let o = self.error_with(ErrKind::Suppressed, "An error was suppressed during disposal.", trace);
        self.heap.add_prop(o, atoms::error, error, WC);
        self.heap.add_prop(o, atoms::suppressed, suppressed, WC);
        o
    }
    /// Ramki od bieżącej w górę. `skip_until` pomija ramki nad podaną funkcją.
    pub(crate) fn capture_trace(&mut self, skip_until: Option<ObjId>) -> Trace {
        let mut out = Vec::new();
        let mut skipping = skip_until.is_some_and(|f| self.cur.func == f || self.frames.iter().any(|x| x.func == f));
        for f in std::iter::once(&self.cur).chain(self.frames.iter().rev()) {
            if out.len() >= 10 {
                break;
            }
            if f.func.is_none() {
                continue;
            }
            if skipping {
                skipping = Some(f.func) != skip_until;
                continue;
            }
            if let Kind::Function(c) = &self.heap.objs[f.func.0].kind {
                let pos = f.code.position(f.pc.saturating_sub(1));
                out.push(TraceFrame { script: c.tpl.script.clone(), pos, func: c.tpl.name });
            }
        }
        out
    }
    pub(crate) fn compile_error(&mut self, script: &Rc<Script>, e: SyntaxError) -> Throw {
        if e.msg.starts_with("Maximum call stack") {
            return self.range_error(&e.msg);
        }
        let mut trace = vec![TraceFrame { script: script.clone(), pos: e.pos, func: PropKey::NONE }];
        trace.extend(self.capture_trace(None));
        Throw(Value::obj(self.error_with(ErrKind::Syntax, &e.msg, trace)))
    }
    /// Tekst stosu w formacie Chrome.
    pub(crate) fn stack_text(&mut self, o: ObjId) -> String {
        let head = self.error_text(Value::obj(o));
        let mut out = head;
        let mut frames = Vec::new();
        if let Kind::Error(t) = &self.heap.objs[o.0].kind {
            for f in t.iter() {
                let (l, c) = f.script.line_col(f.pos);
                frames.push((f.func, format!("{}:{l}:{c}", f.script.name)));
            }
        }
        for (func, at) in frames {
            let name = if func == PropKey::NONE { String::new() } else { self.key_text(func) };
            if name.is_empty() {
                out += &format!("\n    at {at}");
            } else {
                out += &format!("\n    at {name} ({at})");
            }
        }
        out
    }
    /// Describes an error as `Name: message` without running any page code.
    pub(crate) fn error_text(&mut self, v: Value) -> String {
        let Some(o) = v.as_obj() else { return self.brief(v) };
        let mut part = |name: PropKey| {
            let mut p = o;
            while !p.is_none() && !self.is_exotic(p) {
                if let Some(x) = self.own(p, name) {
                    return x.v.as_str().map(|s| self.text(s)).unwrap_or_default();
                }
                p = self.heap.proto_of(p);
            }
            String::new()
        };
        let (name, msg) = (part(atoms::name), part(atoms::message));
        match (name.is_empty(), msg.is_empty()) {
            // `brief` describes errors with this function, so only other objects may go back to it.
            (true, true) if matches!(self.heap.objs[o.0].kind, Kind::Error(_)) => "Error".into(),
            (true, true) => self.brief(v),
            (false, true) => name,
            (true, false) => msg,
            _ => format!("{name}: {msg}"),
        }
    }
    /// Pozycja w źródle instrukcji, która się właśnie wykonuje.
    fn source_at(&self) -> Option<(Rc<Script>, u32)> {
        let f = self.cur.func.some()?;
        let Kind::Function(c) = &self.heap.objs[f.0].kind else { return None };
        Some((c.tpl.script.clone(), self.cur.code.position(self.cur.pc.saturating_sub(1))))
    }
    pub(crate) fn tdz_error(&mut self) -> Throw {
        let mut name = String::new();
        if let Some((s, pos)) = self.source_at() {
            let rest = &s.src[(pos as usize).min(s.src.len())..];
            let n = rest.iter().position(|c| !(c.is_ascii_alphanumeric() || b"_$".contains(c) || *c >= 128));
            name = String::from_utf8_lossy(&rest[..n.unwrap_or(rest.len())]).into_owned();
        }
        match name.as_str() {
            "this" | "super" => self.this_error(),
            _ => {
                let what = if name.is_empty() { "lexical declaration".into() } else { format!("'{name}'") };
                self.error(ErrKind::Reference, &format!("Cannot access {what} before initialization"))
            }
        }
    }
    pub(crate) fn this_error(&mut self) -> Throw {
        self.error(
            ErrKind::Reference,
            "Must call super constructor in derived class before accessing 'this' or returning from derived constructor",
        )
    }
    pub(crate) fn not_callable(&mut self, f: Value, ctor: bool) -> Throw {
        let what = if ctor { "constructor" } else { "function" };
        let text = self.callee_text(f).unwrap_or_else(|| self.brief(f));
        self.type_error(&format!("{text} is not a {what}"))
    }
    /// Tekst wywoływanego wyrażenia, np. `a.b`, wycięty ze źródła.
    fn callee_text(&self, f: Value) -> Option<String> {
        let op = self.cur.code.ops.get(self.cur.pc.checked_sub(1)? as usize)?;
        let (Op::Call { base, .. } | Op::New { base, .. }) = *op else { return None };
        if self.stack[self.cur.base + base as usize] != f {
            return None;
        }
        let (s, pos) = self.source_at()?;
        let src = &s.src;
        let pos = (pos as usize).min(src.len());
        let word = |c: u8| c.is_ascii_alphanumeric() || b"_$.#?".contains(&c) || c >= 128;
        let (from, to) = if matches!(op, Op::New { .. }) {
            let a = pos + src[pos..].iter().position(|&c| c == b' ').unwrap_or(0) + 1;
            (a, a + src.get(a..)?.iter().position(|&c| !word(c)).unwrap_or(0))
        } else {
            // Pozycją wywołania jest nawias; cofamy się po wyrażeniu z nawiasami.
            let (mut i, mut depth) = (pos, 0);
            while i > 0 && pos - i < 60 {
                let c = src[i - 1];
                match c {
                    b')' | b']' => depth += 1,
                    b'(' | b'[' if depth > 0 => depth -= 1,
                    _ if depth > 0 || word(c) => {}
                    _ => break,
                }
                i -= 1;
            }
            (i, pos)
        };
        let t = String::from_utf8_lossy(src.get(from..to)?).trim().to_string();
        (!t.is_empty() && !t.contains('\n')).then_some(t)
    }
    pub(crate) fn nullish_error(&mut self, v: Value, key: PropKey, what: &str) -> Throw {
        let t = self.brief(v);
        if key == PropKey::NONE {
            return self.type_error(&format!("Cannot {what} properties of {t}"));
        }
        let k = self.key_text(key);
        self.type_error(&format!("Cannot {what} properties of {t} ({what}ting '{k}')").replace("(readting", "(reading"))
    }
    pub(crate) fn readonly_error(&mut self, t: Value, key: PropKey) -> Throw {
        let k = self.key_text(key);
        let b = self.brief(t);
        if let Some(o) = t.as_obj() {
            match self.get_own(o, key) {
                Err(e) => return e,
                Ok(None) if !self.is_extensible(o).unwrap_or(true) => {
                    return self.type_error(&format!("Cannot add property {k}, object is not extensible"));
                }
                Ok(Some(p)) if p.v.is_accessor() => {
                    return self.type_error(&format!("Cannot set property {k} of {b} which has only a getter"));
                }
                _ => {}
            }
        }
        self.type_error(&format!("Cannot assign to read only property '{k}' of object '{b}'"))
    }
    pub(crate) fn iter_result_error(&mut self, v: Value) -> Throw {
        let t = self.brief(v);
        self.type_error(&format!("Iterator result {t} is not an object"))
    }
    /// Tekst klucza do komunikatów i dla gospodarza.
    pub fn key_text(&mut self, k: PropKey) -> String {
        if let Some(i) = k.as_index() {
            return i.to_string();
        }
        if k == PropKey::NONE {
            return String::new();
        }
        match &self.heap.strs[k.0].data {
            StrData::Symbol { desc, private, .. } => {
                let d = desc.map(|d| self.heap.peek(d).to_utf8()).unwrap_or_default();
                if *private { d } else { format!("Symbol({d})") }
            }
            _ => self.heap.peek(StrId(k.0)).to_utf8(),
        }
    }
    /// Krótki opis wartości do komunikatów; nie uruchamia kodu strony.
    pub(crate) fn brief(&mut self, v: Value) -> String {
        if let Some(s) = v.as_str() {
            let t = self.text(s);
            return if t.chars().count() > 80 { t.chars().take(80).collect::<String>() + "..." } else { t };
        }
        if let Some(s) = v.as_sym() {
            return self.key_text(PropKey(s));
        }
        let Some(o) = v.as_obj() else {
            return self.to_str(v).map(|s| self.text(s)).unwrap_or_default();
        };
        if let Kind::Function(c) = &self.heap.objs[o.0].kind {
            let t = &c.tpl;
            let src = &t.script.src[t.func.start as usize..(t.func.end as usize).min(t.script.src.len())];
            let s = String::from_utf8_lossy(&src[..src.len().min(100)]).into_owned();
            return if src.len() > 100 { s + "..." } else { s };
        }
        if self.is_callable(v) {
            return "function () { [native code] }".into();
        }
        if matches!(self.heap.objs[o.0].kind, Kind::Array(_) | Kind::SlowArray(_)) {
            return "[object Array]".into();
        }
        if matches!(self.heap.objs[o.0].kind, Kind::Error(_)) {
            return self.error_text(v);
        }
        // Nazwa konstruktora z prototypu, o ile to zwykła wartość.
        let mut p = self.heap.proto_of(o);
        while !p.is_none() && !self.is_exotic(p) {
            if let Some((slot, _)) = self.heap.find(self.heap.objs[p.0].shape, atoms::constructor)
                && let Some(f) = self.heap.objs[p.0].slots[slot as usize].as_obj()
            {
                let name = match &self.heap.objs[f.0].kind {
                    Kind::Function(c) => c.tpl.name,
                    Kind::Native(n) => n.name,
                    _ => PropKey::NONE,
                };
                if name != PropKey::NONE {
                    return format!("#<{}>", self.key_text(name));
                }
            }
            p = self.heap.proto_of(p);
        }
        "#<Object>".into()
    }
    pub(crate) fn string_buf(&mut self, b: StrBuf) -> JsResult {
        if b.len() > MAX_LEN {
            return Err(self.range_error("Invalid string length"));
        }
        Ok(self.string(b.finish()))
    }
    /// Tworzy obiekt z podanymi zwykłymi właściwościami.
    pub(crate) fn object_with(&mut self, props: &[(PropKey, Value)]) -> ObjId {
        let o = self.new_object();
        for &(k, v) in props {
            self.heap.add_prop(o, k, v, WEC);
        }
        o
    }
    /// Numer symbolu z rejestru `Symbol.for`.
    pub(crate) fn symbol_for(&mut self, name: StrId) -> Value {
        let a = self.heap.atom_of(name);
        if let Some(&s) = self.symbols.get(&a) {
            return Value::sym(s);
        }
        let v = self.heap.new_symbol(Some(a), false, true);
        self.symbols.insert(a, v.as_sym().unwrap_or(NONE));
        v
    }
}

pub(crate) fn error_proto(kind: ErrKind) -> I {
    match kind {
        ErrKind::Error => I::ErrorProto,
        ErrKind::Type => I::TypeErrorProto,
        ErrKind::Range => I::RangeErrorProto,
        ErrKind::Reference => I::ReferenceErrorProto,
        ErrKind::Syntax => I::SyntaxErrorProto,
        ErrKind::Eval => I::EvalErrorProto,
        ErrKind::Uri => I::URIErrorProto,
        ErrKind::Aggregate => I::AggregateErrorProto,
        ErrKind::Suppressed => I::SuppressedErrorProto,
    }
}

pub(crate) fn int_text(i: i32, buf: &mut [u8; 11]) -> &[u8] {
    let mut n = i.unsigned_abs();
    let mut at = 11;
    loop {
        at -= 1;
        buf[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if i < 0 {
        at -= 1;
        buf[at] = b'-';
    }
    &buf[at..]
}
