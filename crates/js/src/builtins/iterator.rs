//! Iteratory wbudowane, `Iterator` z metodami pomocniczymi i obiekty generatorów.

use super::array::MAX_SAFE;
use super::*;
use crate::interp::Iter;
use crate::interp::GenOut;

pub(crate) fn init(vm: &mut Vm) {
    let p = vm.proto(I::IteratorProto, I::ObjectProto);
    vm.method(p, &("@@iterator", 0, return_this));
    vm.methods(
        p,
        &[
            ("chunks", 1, |vm, a| grouped(vm, a, HelperKind::Chunks)),
            ("drop", 1, |vm, a| counted(vm, a, HelperKind::Drop)),
            ("every", 1, |vm, a| walk(vm, a, Walk::Every)),
            ("filter", 1, |vm, a| mapped(vm, a, HelperKind::Filter)),
            ("find", 1, |vm, a| walk(vm, a, Walk::Find)),
            ("flatMap", 1, |vm, a| mapped(vm, a, HelperKind::FlatMap)),
            ("forEach", 1, |vm, a| walk(vm, a, Walk::Each)),
            ("includes", 1, includes),
            ("map", 1, |vm, a| mapped(vm, a, HelperKind::Map)),
            ("reduce", 1, reduce),
            ("some", 1, |vm, a| walk(vm, a, Walk::Some)),
            ("take", 1, |vm, a| counted(vm, a, HelperKind::Take)),
            ("windows", 1, |vm, a| grouped(vm, a, HelperKind::Windows)),
            ("toArray", 0, |vm, a| {
                let o = this_obj(vm, a)?;
                let mut it = vm.iter_direct(o)?;
                let mut out = Vec::new();
                while let Some(v) = vm.iter_next(&mut it)? {
                    out.push(v);
                    vm.tick()?;
                }
                Ok(vm.new_array(out).into())
            }),
            ("@@dispose", 0, |vm, a| {
                if let Some(f) = vm.get_method_v(a.this, atoms::return_)? {
                    vm.call(f, a.this, &[])?;
                }
                Ok(Value::UNDEFINED)
            }),
        ],
    );
    let c = vm.ctor(
        "Iterator",
        0,
        |vm, a| {
            if !a.is_new() || a.new_target == Value::obj(a.callee) {
                return Err(vm.type_error("Abstract class Iterator not directly constructable"));
            }
            let p = vm.proto_from_ctor(a.new_target, I::IteratorProto)?;
            Ok(vm.heap.new_obj(p, Kind::Ordinary).into())
        },
        p,
    );
    // Zgodność ze stronami, które przypisują te pola w obiektach pochodnych.
    if let Some((slot, _)) = vm.heap.find(vm.heap.objs[p.0].shape, atoms::constructor) {
        vm.heap.remove_prop(p, slot);
    }
    vm.getter(
        p,
        "constructor",
        |vm, _| Ok(vm.intr(I::Iterator).into()),
        Some(|vm, a| set_ignoring_proto(vm, a, atoms::constructor)),
    );
    vm.getter(p, "@@toStringTag", |vm, _| Ok(vm.string("Iterator")), Some(|vm, a| {
        set_ignoring_proto(vm, a, atoms::sym_to_string_tag)
    }));
    vm.methods(
        c,
        &[
            ("concat", 0, concat),
            ("from", 1, from),
            ("zip", 1, |vm, a| zip(vm, a, false)),
            ("zipKeyed", 1, |vm, a| zip(vm, a, true)),
        ],
    );

    for (i, next_i, tag, f) in [
        (I::ArrayIteratorProto, Some(I::ArrayIterNext), "Array Iterator", (|vm, a| next(vm, a, 0)) as NativeFn),
        (I::MapIteratorProto, Some(I::MapIterNext), "Map Iterator", |vm, a| next(vm, a, 1)),
        (I::SetIteratorProto, Some(I::SetIterNext), "Set Iterator", |vm, a| next(vm, a, 2)),
        (I::StringIteratorProto, Some(I::StringIterNext), "String Iterator", |vm, a| next(vm, a, 3)),
        (I::RegExpStringIteratorProto, None, "RegExp String Iterator", |vm, a| next(vm, a, 4)),
        (I::HelperProto, Some(I::HelperNext), "Iterator Helper", |vm, a| next(vm, a, 5)),
    ] {
        let p = vm.proto(i, I::IteratorProto);
        let f = vm.method(p, &("next", 0, f));
        if let Some(n) = next_i {
            vm.set_intr(n, f);
        }
        if i == I::HelperProto {
            vm.method(p, &("return", 0, helper_return));
        }
        vm.tag(p, tag);
    }
    let w = vm.proto(I::WrapProto, I::IteratorProto);
    vm.methods(
        w,
        &[
            ("next", 0, |vm, a| {
                let (it, next) = wrapped(vm, a)?;
                vm.call(next, it, &[])
            }),
            ("return", 0, |vm, a| {
                let (it, _) = wrapped(vm, a)?;
                match vm.get_method_v(it, atoms::return_)? {
                    Some(f) => vm.call(f, it, &[]),
                    None => Ok(vm.iter_result(Value::UNDEFINED, true)),
                }
            }),
        ],
    );

    let ap = vm.proto(I::AsyncIteratorProto, I::ObjectProto);
    vm.method(ap, &("@@asyncIterator", 0, return_this));
    vm.method(ap, &("@@asyncDispose", 0, |vm, a| {
        let p = vm.new_promise();
        let r = match vm.get_method_v(a.this, atoms::return_) {
            Ok(None) => Ok(Value::UNDEFINED),
            Ok(Some(f)) => vm.call(f, a.this, &[Value::UNDEFINED]),
            Err(e) => Err(e),
        };
        match r.and_then(|v| vm.promise_resolve(v)) {
            Err(e) if e.0.is_empty() => return Err(e),
            Err(e) => vm.reject_promise(p, e.0),
            Ok(q) => {
                let f = vm.native(atoms::empty, 0, nothing, 0, false);
                let cap = Cap { promise: p.into(), resolve: Value::EMPTY, reject: Value::EMPTY };
                vm.add_reaction(q, Reaction::Then { ok: f.into(), err: Value::UNDEFINED, cap: Some(cap) });
            }
        }
        Ok(p.into())
    }));
    let s = vm.proto(I::AsyncFromSyncProto, I::AsyncIteratorProto);
    vm.methods(
        s,
        &[
            ("next", 1, |vm, a| from_sync(vm, a, Mode::Next)),
            ("return", 1, |vm, a| from_sync(vm, a, Mode::Return)),
            ("throw", 1, |vm, a| from_sync(vm, a, Mode::Throw)),
        ],
    );

    for (fun, proto, parent, tag, defs) in [
        (
            I::GeneratorFunctionProto,
            I::GeneratorProto,
            I::IteratorProto,
            "Generator",
            [
                ("next", 1, (|vm, a| gen_call(vm, a, Mode::Next)) as NativeFn),
                ("return", 1, |vm, a| gen_call(vm, a, Mode::Return)),
                ("throw", 1, |vm, a| gen_call(vm, a, Mode::Throw)),
            ],
        ),
        (
            I::AsyncGeneratorFunctionProto,
            I::AsyncGeneratorProto,
            I::AsyncIteratorProto,
            "AsyncGenerator",
            [
                ("next", 1, |vm, a| vm.async_gen_enqueue(a.this, Mode::Next, a.at(vm, 0))),
                ("return", 1, |vm, a| vm.async_gen_enqueue(a.this, Mode::Return, a.at(vm, 0))),
                ("throw", 1, |vm, a| vm.async_gen_enqueue(a.this, Mode::Throw, a.at(vm, 0))),
            ],
        ),
    ] {
        let p = vm.proto(proto, parent);
        let f = vm.intr(fun);
        vm.heap.add_prop(f, atoms::prototype, p.into(), C);
        vm.heap.add_prop(p, atoms::constructor, f.into(), C);
        for (i, d) in defs.iter().enumerate() {
            let m = vm.method(p, d);
            if i == 0 && proto == I::GeneratorProto {
                vm.set_intr(I::GeneratorNext, m);
            }
        }
        vm.tag(p, tag);
    }
    vm.set_intr(I::Iterator, c);
}

/// Setter, który nie zmienia samego `Iterator.prototype`.
fn set_ignoring_proto(vm: &mut Vm, a: Args, key: PropKey) -> JsResult {
    let Some(o) = a.this.as_obj().filter(|&o| o != vm.intr(I::IteratorProto)) else {
        return Err(vm.type_error("Cannot assign to this property on Iterator.prototype"));
    };
    let v = a.at(vm, 0);
    if vm.get_own(o, key)?.is_none() {
        vm.create_data_or_throw(o, key, v)?;
    } else {
        vm.set(o, key, v)?;
    }
    Ok(Value::UNDEFINED)
}

fn this_obj(vm: &mut Vm, a: Args) -> JsResult<ObjId> {
    match a.this.as_obj() {
        Some(o) => Ok(o),
        None => {
            let t = vm.brief(a.this);
            Err(vm.type_error(&format!("Iterator helper called on non-object {t}")))
        }
    }
}
/// Iterator, który jeszcze nie był czytany: służy tylko do domknięcia.
fn unread(o: ObjId) -> Iter {
    Iter { it: o.into(), next: Value::UNDEFINED, pos: Value::UNDEFINED }
}
fn next(vm: &mut Vm, a: Args, kind: u8) -> JsResult {
    let fits = |s: &IterState| {
        matches!(
            (kind, s),
            (0, IterState::Array { .. })
                | (1, IterState::Map { .. })
                | (2, IterState::Set { .. })
                | (3, IterState::Str { .. })
                | (4, IterState::RegExp { .. })
                | (5, IterState::Helper(_))
                | (_, IterState::Done(_))
        ) && !matches!(s, IterState::Done(k) if *k != kind)
    };
    match a.this.as_obj() {
        Some(o) if matches!(&vm.heap.objs[o.0].kind, Kind::Iter(s) if fits(s)) => {
            let r = vm.iter_step(o)?;
            Ok(vm.iter_result(r.unwrap_or(Value::UNDEFINED), r.is_none()))
        }
        _ => Err(vm.incompatible("next", a.this)),
    }
}
fn pick(vm: &mut Vm, kind: u8, k: Value, v: Value) -> Value {
    match kind {
        0 => k,
        1 => v,
        _ => vm.new_array(vec![k, v]).into(),
    }
}

impl Vm {
    fn iter_state(&mut self, o: ObjId) -> Option<&mut IterState> {
        match &mut self.heap.objs[o.0].kind {
            Kind::Iter(s) => Some(s),
            _ => None,
        }
    }
    fn iter_done(&mut self, o: ObjId, kind: u8) -> JsResult<Option<Value>> {
        if let Some(s) = self.iter_state(o) {
            *s = IterState::Done(kind);
        }
        Ok(None)
    }
    /// Następna wartość wbudowanego iteratora.
    pub(crate) fn iter_step(&mut self, o: ObjId) -> JsResult<Option<Value>> {
        let Kind::Iter(state) = &mut self.heap.objs[o.0].kind else { return Ok(None) };
        match &mut **state {
            IterState::Array { target, pos, kind } => {
                let (t, i, kind) = (*target, *pos, *kind);
                let Some(t) = t.as_obj() else { return Ok(None) };
                let n = if let Kind::Typed(_) = self.heap.objs[t.0].kind {
                    match self.typed_len(t) {
                        Some(n) => n as f64,
                        None => return Err(self.type_error("Cannot perform %ArrayIteratorPrototype%.next on a detached ArrayBuffer")),
                    }
                } else {
                    self.length_of(t)?
                };
                if i >= n {
                    return self.iter_done(o, 0);
                }
                if let Some(IterState::Array { pos, .. }) = self.iter_state(o) {
                    *pos = i + 1.0;
                }
                if kind == 0 {
                    return Ok(Some(Value::num(i)));
                }
                let k = self.num_key(i);
                let v = self.get(t, k)?;
                Ok(Some(pick(self, kind, Value::num(i), v)))
            }
            IterState::Map { map, seq, kind } => {
                let (t, s, kind) = (*map, *seq, *kind);
                let e = match &self.heap.objs[t.0].kind {
                    Kind::Map(t) => t.next(s),
                    _ => None,
                };
                let Some((k, v, n)) = e else { return self.iter_done(o, 1) };
                if let Some(IterState::Map { seq, .. }) = self.iter_state(o) {
                    *seq = n;
                }
                self.root(k);
                self.root(v);
                Ok(Some(pick(self, kind, k, v)))
            }
            IterState::Set { set, seq, kind } => {
                let (t, s, kind) = (*set, *seq, *kind);
                let e = match &self.heap.objs[t.0].kind {
                    Kind::Set(t) => t.next(s),
                    _ => None,
                };
                let Some((k, _, n)) = e else { return self.iter_done(o, 2) };
                if let Some(IterState::Set { seq, .. }) = self.iter_state(o) {
                    *seq = n;
                }
                self.root(k);
                Ok(Some(pick(self, kind, k, k)))
            }
            IterState::Str { s, pos } => {
                let (s, i) = (*s, *pos as usize);
                let v = self.heap.flat(s);
                if i >= v.len() {
                    return self.iter_done(o, 3);
                }
                let (_, n) = v.code_point(i);
                let r = if n == 1 {
                    let c = v.at(i);
                    self.heap.char_str(c)
                } else {
                    let s = crate::string::JsStr::from_view(v.slice(i, i + n));
                    self.heap.str_from(s)
                };
                if let Some(IterState::Str { pos, .. }) = self.iter_state(o) {
                    *pos += n as u32;
                }
                Ok(Some(r.into()))
            }
            IterState::RegExp { rx, s, global, unicode } => {
                let (rx, s, global, unicode) = (*rx, *s, *global, *unicode);
                let m = self.regexp_exec(rx, s)?;
                let Some(m) = m else { return self.iter_done(o, 4) };
                if !global {
                    self.iter_done(o, 4)?;
                    return Ok(Some(m.into()));
                }
                let t = self.get(m, PropKey::index(0))?;
                if self.to_js(t)?.is_empty() {
                    self.regexp_advance(rx, s, unicode)?;
                }
                Ok(Some(m.into()))
            }
            IterState::Helper(h) => {
                if h.running {
                    return Err(self.type_error("Generator is already running"));
                }
                h.running = true;
                h.started = true;
                let r = self.guard().and_then(|_| helper_step(self, o));
                match (&r, helper(self, o)) {
                    (Ok(Some(_)), Some(h)) => h.running = false,
                    _ => {
                        self.iter_done(o, 5)?;
                    }
                }
                r
            }
            IterState::Wrap { .. } | IterState::FromSync { .. } | IterState::Done(_) => Ok(None),
        }
    }
}

// ----- metody pomocnicze -----

fn helper(vm: &mut Vm, o: ObjId) -> Option<&mut Helper> {
    match vm.iter_state(o) {
        Some(IterState::Helper(h)) => Some(h),
        _ => None,
    }
}
fn new_helper(kind: HelperKind, it: Iter, func: Value, count: f64) -> Helper {
    Helper {
        kind,
        it: it.it,
        next: it.next,
        func,
        count,
        inner: None,
        list: Vec::new(),
        list2: Vec::new(),
        pads: Vec::new(),
        keys: Vec::new(),
        mode: 0,
        started: false,
        running: false,
    }
}
fn helper_obj(vm: &mut Vm, h: Helper) -> JsResult {
    let p = vm.intr(I::HelperProto);
    Ok(vm.heap.new_obj(p, Kind::Iter(Box::new(IterState::Helper(h)))).into())
}
fn mapped(vm: &mut Vm, a: Args, kind: HelperKind) -> JsResult {
    let o = this_obj(vm, a)?;
    let f = a.at(vm, 0);
    if let Err(e) = vm.need_callable(f) {
        return Err(vm.close_with(&unread(o), e));
    }
    let it = vm.iter_direct(o)?;
    let h = new_helper(kind, it, f, 0.0);
    helper_obj(vm, h)
}
fn counted(vm: &mut Vm, a: Args, kind: HelperKind) -> JsResult {
    let o = this_obj(vm, a)?;
    let v = a.at(vm, 0);
    let n = vm.to_number(v).and_then(|f| {
        if f.is_nan() || f.trunc() < 0.0 || f.is_finite() && f > MAX_SAFE {
            let t = vm.brief(v);
            return Err(vm.range_error(&format!("{t} must be positive")));
        }
        Ok(f.trunc())
    });
    let n = match n {
        Ok(n) => n,
        Err(e) => return Err(vm.close_with(&unread(o), e)),
    };
    let it = vm.iter_direct(o)?;
    let h = new_helper(kind, it, Value::UNDEFINED, n);
    helper_obj(vm, h)
}
/// `chunks` i `windows`: rozmiar musi być liczbą całkowitą od 1 do 2^32 - 1.
fn grouped(vm: &mut Vm, a: Args, kind: HelperKind) -> JsResult {
    let o = this_obj(vm, a)?;
    let v = a.at(vm, 0);
    let t = vm.brief(v);
    let mut bad = match v.as_num() {
        Some(n) if n.fract() == 0.0 && !(1.0..=4294967295.0).contains(&n) => {
            Some(vm.range_error(&format!("{t} is not a valid size")))
        }
        Some(n) if n.fract() == 0.0 => None,
        _ => Some(vm.type_error(&format!("{t} is not an integral number"))),
    };
    let mut partial = false;
    if kind == HelperKind::Windows && bad.is_none() {
        let m = a.at(vm, 1);
        let m = match m.as_str() {
            Some(s) => vm.text(s),
            None if m.is_undefined() => "only-full".into(),
            None => String::new(),
        };
        partial = m == "allow-partial";
        if !partial && m != "only-full" {
            bad = Some(vm.type_error("undersized must be 'only-full' or 'allow-partial'"));
        }
    }
    if let Some(e) = bad {
        return Err(vm.close_with(&unread(o), e));
    }
    let it = vm.iter_direct(o)?;
    let mut h = new_helper(kind, it, Value::UNDEFINED, v.as_num().unwrap_or(1.0));
    h.mode = partial as u8;
    helper_obj(vm, h)
}
fn grouped_step(vm: &mut Vm, o: ObjId) -> JsResult<Option<Value>> {
    let Some(h) = helper(vm, o) else { return Ok(None) };
    // Po niepełnej ostatniej grupie rozmiar jest zerem i źródła już nie pytamy.
    let (size, windows, partial) = (h.count as usize, h.kind == HelperKind::Windows, h.mode == 1);
    if size == 0 {
        return Ok(None);
    }
    let mut it = Iter { it: h.it, next: h.next, pos: Value::UNDEFINED };
    loop {
        vm.tick()?;
        let v = vm.iter_next(&mut it)?;
        let Some(h) = helper(vm, o) else { return Ok(None) };
        let Some(v) = v else {
            h.count = 0.0;
            let rest = std::mem::take(&mut h.list);
            let give = !rest.is_empty() && (!windows || partial && rest.len() < size);
            return Ok(give.then(|| vm.new_array(rest).into()));
        };
        if h.list.len() == size {
            h.list.remove(0);
        }
        h.list.push(v);
        if h.list.len() == size {
            let full = if windows { h.list.clone() } else { std::mem::take(&mut h.list) };
            return Ok(Some(vm.new_array(full).into()));
        }
        vm.heap.charge(8);
    }
}
fn includes(vm: &mut Vm, a: Args) -> JsResult {
    let o = this_obj(vm, a)?;
    let (want, v) = (a.at(vm, 0), a.at(vm, 1));
    let bad = match v.as_num() {
        _ if v.is_undefined() => None,
        Some(n) if n.is_nan() || n.is_finite() && n.fract() != 0.0 => Some(false),
        Some(n) if n < 0.0 || n.is_finite() && n > MAX_SAFE => Some(true),
        Some(_) => None,
        None => Some(false),
    };
    if let Some(range) = bad {
        let t = vm.brief(v);
        let m = format!("{t} is not a valid number of elements to skip");
        let e = if range { vm.range_error(&m) } else { vm.type_error(&m) };
        return Err(vm.close_with(&unread(o), e));
    }
    let mut skip = v.as_num().unwrap_or(0.0);
    let mut it = vm.iter_direct(o)?;
    while let Some(x) = vm.iter_next(&mut it)? {
        vm.tick()?;
        if skip > 0.0 {
            skip -= 1.0;
        } else if vm.same_value_zero(x, want) {
            vm.iter_close(&it)?;
            return Ok(Value::TRUE);
        }
    }
    Ok(Value::FALSE)
}
fn helper_step(vm: &mut Vm, o: ObjId) -> JsResult<Option<Value>> {
    let Some(h) = helper(vm, o) else { return Ok(None) };
    let (kind, func) = (h.kind, h.func);
    match kind {
        HelperKind::Zip | HelperKind::ZipKeyed => return zip_step(vm, o),
        HelperKind::Concat => return concat_step(vm, o),
        HelperKind::Chunks | HelperKind::Windows => return grouped_step(vm, o),
        _ => {}
    }
    let mut it = Iter { it: h.it, next: h.next, pos: Value::UNDEFINED };
    if kind == HelperKind::Take {
        if h.count == 0.0 {
            vm.iter_close(&it)?;
            return Ok(None);
        }
        h.count -= 1.0;
        return vm.iter_next(&mut it);
    }
    loop {
        if let Some((i, n)) = helper(vm, o).and_then(|h| h.inner) {
            let mut inner = Iter { it: i, next: n, pos: Value::UNDEFINED };
            match vm.iter_next(&mut inner) {
                Ok(Some(v)) => return Ok(Some(v)),
                Ok(None) => {
                    if let Some(h) = helper(vm, o) {
                        h.inner = None;
                    }
                }
                Err(e) => return Err(vm.close_with(&it, e)),
            }
        }
        vm.tick()?;
        if kind == HelperKind::Drop {
            let Some(h) = helper(vm, o).filter(|h| h.count > 0.0) else { return vm.iter_next(&mut it) };
            h.count -= 1.0;
            if !vm.iter_skip(&mut it)? {
                return Ok(None);
            }
            continue;
        }
        let Some(v) = vm.iter_next(&mut it)? else { return Ok(None) };
        let Some(h) = helper(vm, o) else { return Ok(None) };
        let i = h.count;
        h.count += 1.0;
        let r = match vm.call(func, Value::UNDEFINED, &[v, Value::num(i)]) {
            Ok(r) => r,
            Err(e) => return Err(vm.close_with(&it, e)),
        };
        match kind {
            HelperKind::Map => return Ok(Some(r)),
            HelperKind::Filter if vm.truthy(r) => return Ok(Some(v)),
            HelperKind::FlatMap => match flattenable(vm, r, false) {
                Ok(n) => {
                    if let Some(h) = helper(vm, o) {
                        h.inner = Some((n.it, n.next));
                    }
                }
                Err(e) => return Err(vm.close_with(&it, e)),
            },
            _ => {}
        }
    }
}
fn flattenable(vm: &mut Vm, v: Value, strings: bool) -> JsResult<Iter> {
    if !v.is_object() && !(strings && v.is_string()) {
        let t = vm.brief(v);
        return Err(vm.type_error(&format!("{t} is not an object")));
    }
    let it = match vm.get_method_v(v, atoms::sym_iterator)? {
        Some(m) => vm.call(m, v, &[])?,
        None => v,
    };
    match it.as_obj() {
        Some(o) => vm.iter_direct(o),
        None => {
            let t = vm.brief(it);
            Err(vm.type_error(&format!("{t} is not an object")))
        }
    }
}
fn helper_return(vm: &mut Vm, a: Args) -> JsResult {
    let done = |vm: &mut Vm| Ok(vm.iter_result(Value::UNDEFINED, true));
    let Some(o) = a.this.as_obj() else { return Err(vm.incompatible("return", a.this)) };
    let h = match vm.iter_state(o) {
        Some(IterState::Helper(h)) => h,
        Some(IterState::Done(5)) => return done(vm),
        _ => return Err(vm.incompatible("return", a.this)),
    };
    if h.running {
        return Err(vm.type_error("Generator is already running"));
    }
    let (it, next, inner, started) = (h.it, h.next, h.inner, h.started);
    let list: Vec<Value> = if matches!(h.kind, HelperKind::Zip | HelperKind::ZipKeyed) { h.list.clone() } else { Vec::new() };
    for &v in list.iter().chain([&it]) {
        vm.root(v);
    }
    if !started {
        // Nierozpoczęty kończy się od razu.
        vm.iter_done(o, 5)?;
    } else if let Some(h) = helper(vm, o) {
        h.running = true;
    }
    let r = (|| {
        if let Some((i, n)) = inner {
            let inner = Iter { it: i, next: n, pos: Value::UNDEFINED };
            if let Err(e) = vm.iter_close(&inner) {
                return Err(if it.is_object() { vm.close_with(&Iter { it, next, pos: Value::UNDEFINED }, e) } else { e });
            }
        }
        vm.iter_close(&Iter { it, next, pos: Value::UNDEFINED })?;
        close_all(vm, &list, Ok(()))
    })();
    vm.iter_done(o, 5)?;
    r?;
    done(vm)
}
/// Domyka iteratory od ostatniego; pierwszy błąd wygrywa.
fn close_all(vm: &mut Vm, list: &[Value], mut r: JsResult<()>) -> JsResult<()> {
    for it in list.iter().rev().filter_map(|v| v.as_obj()) {
        match r {
            Ok(()) => r = vm.iter_close(&unread(it)),
            Err(e) => r = Err(vm.close_with(&unread(it), e)),
        }
    }
    r
}
fn concat(vm: &mut Vm, a: Args) -> JsResult {
    let mut h = new_helper(HelperKind::Concat, unread_none(), Value::UNDEFINED, 0.0);
    for i in 0..a.len() {
        let v = a.at(vm, i);
        if !v.is_object() {
            let t = vm.brief(v);
            return Err(vm.type_error(&format!("{t} is not an object")));
        }
        let Some(m) = vm.get_method_v(v, atoms::sym_iterator)? else {
            let t = vm.brief(v);
            return Err(vm.type_error(&format!("{t} is not iterable")));
        };
        h.list.push(v);
        h.list2.push(m);
    }
    helper_obj(vm, h)
}
fn unread_none() -> Iter {
    Iter { it: Value::UNDEFINED, next: Value::UNDEFINED, pos: Value::UNDEFINED }
}
fn concat_step(vm: &mut Vm, o: ObjId) -> JsResult<Option<Value>> {
    loop {
        vm.tick()?;
        let Some(h) = helper(vm, o) else { return Ok(None) };
        if let Some((it, next)) = h.inner {
            let mut inner = Iter { it, next, pos: Value::UNDEFINED };
            if let Some(v) = vm.iter_next(&mut inner)? {
                return Ok(Some(v));
            }
        }
        let Some(h) = helper(vm, o) else { return Ok(None) };
        h.inner = None;
        let i = h.count as usize;
        h.count += 1.0;
        let (Some(&v), Some(&m)) = (h.list.get(i), h.list2.get(i)) else { return Ok(None) };
        let it = vm.iter_from(v, m)?;
        if let Some(h) = helper(vm, o) {
            h.inner = Some((it.it, it.next));
        }
    }
}
fn from(vm: &mut Vm, a: Args) -> JsResult {
    let v = a.at(vm, 0);
    let it = flattenable(vm, v, true)?;
    let c = vm.intr(I::Iterator);
    if vm.ordinary_has_instance(c.into(), it.it)? {
        return Ok(it.it);
    }
    // Opakowanie woła `next` jak zwykłą funkcję, więc potrzebuje jej wartości.
    let next = match it.it.as_obj() {
        Some(o) if it.next.is_empty() => vm.get(o, atoms::next)?,
        _ => it.next,
    };
    let p = vm.intr(I::WrapProto);
    Ok(vm.heap.new_obj(p, Kind::Iter(Box::new(IterState::Wrap { it: it.it, next }))).into())
}
fn wrapped(vm: &mut Vm, a: Args) -> JsResult<(Value, Value)> {
    match a.this.as_obj().and_then(|o| vm.iter_state(o)) {
        Some(IterState::Wrap { it, next }) => Ok((*it, *next)),
        _ => Err(vm.incompatible("next", a.this)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Walk {
    Each,
    Some,
    Every,
    Find,
}
fn walk(vm: &mut Vm, a: Args, what: Walk) -> JsResult {
    let o = this_obj(vm, a)?;
    let f = a.at(vm, 0);
    if let Err(e) = vm.need_callable(f) {
        return Err(vm.close_with(&unread(o), e));
    }
    let mut it = vm.iter_direct(o)?;
    let mut i = 0.0;
    while let Some(v) = vm.iter_next(&mut it)? {
        let r = match vm.call(f, Value::UNDEFINED, &[v, Value::num(i)]) {
            Ok(r) => vm.truthy(r),
            Err(e) => return Err(vm.close_with(&it, e)),
        };
        let out = match what {
            Walk::Some if r => Some(Value::TRUE),
            Walk::Every if !r => Some(Value::FALSE),
            Walk::Find if r => Some(v),
            _ => None,
        };
        if let Some(out) = out {
            vm.iter_close(&it)?;
            return Ok(out);
        }
        i += 1.0;
        vm.tick()?;
    }
    Ok(match what {
        Walk::Some => Value::FALSE,
        Walk::Every => Value::TRUE,
        _ => Value::UNDEFINED,
    })
}
fn reduce(vm: &mut Vm, a: Args) -> JsResult {
    let o = this_obj(vm, a)?;
    let f = a.at(vm, 0);
    if let Err(e) = vm.need_callable(f) {
        return Err(vm.close_with(&unread(o), e));
    }
    let mut it = vm.iter_direct(o)?;
    let mut i = 0.0;
    let mut acc = if a.len() > 1 {
        a.at(vm, 1)
    } else {
        i = 1.0;
        match vm.iter_next(&mut it)? {
            Some(v) => v,
            None => return Err(vm.type_error("Reduce of a done iterator with no initial value")),
        }
    };
    while let Some(v) = vm.iter_next(&mut it)? {
        acc = match vm.call(f, Value::UNDEFINED, &[acc, v, Value::num(i)]) {
            Ok(r) => r,
            Err(e) => return Err(vm.close_with(&it, e)),
        };
        i += 1.0;
        vm.tick()?;
    }
    Ok(acc)
}

fn zip(vm: &mut Vm, a: Args, keyed: bool) -> JsResult {
    let src = a.at(vm, 0);
    let Some(so) = src.as_obj() else {
        let t = vm.brief(src);
        return Err(vm.type_error(&format!("{t} is not an object")));
    };
    let opts = a.at(vm, 1);
    if !opts.is_undefined() && !opts.is_object() {
        return Err(vm.type_error("options must be an object"));
    }
    let (mut mode, mut padding) = (0, Value::UNDEFINED);
    if let Some(oo) = opts.as_obj() {
        let m = vm.get(oo, atoms::mode)?;
        if !m.is_undefined() {
            let t = m.as_str().map(|s| vm.text(s)).unwrap_or_default();
            mode = match t.as_str() {
                "shortest" => 0,
                "longest" => 1,
                "strict" => 2,
                _ => return Err(vm.type_error("Invalid mode option")),
            };
        }
        if mode == 1 {
            padding = vm.get(oo, atoms::padding)?;
            if !padding.is_undefined() && !padding.is_object() {
                return Err(vm.type_error("padding must be an object"));
            }
        }
    }
    let mut h = new_helper(if keyed { HelperKind::ZipKeyed } else { HelperKind::Zip }, unread_none(), Value::UNDEFINED, 0.0);
    h.mode = mode;
    if let Err(e) = zip_open(vm, so, padding, keyed, &mut h) {
        return Err(close_all(vm, &h.list, Err(e)).err().unwrap_or(e));
    }
    helper_obj(vm, h)
}
fn zip_open(vm: &mut Vm, src: ObjId, padding: Value, keyed: bool, h: &mut Helper) -> JsResult<()> {
    let add = |h: &mut Helper, it: Iter| {
        h.list.push(it.it);
        h.list2.push(it.next);
    };
    if keyed {
        for k in vm.own_keys(src)? {
            if !vm.get_own(src, k)?.is_some_and(|p| p.flags & crate::heap::E != 0) {
                continue;
            }
            let v = vm.get(src, k)?;
            if v.is_undefined() {
                continue;
            }
            let it = flattenable(vm, v, false)?;
            h.keys.push(k);
            add(h, it);
        }
    } else {
        let mut input = vm.iter_open(src.into())?;
        while let Some(v) = vm.iter_next(&mut input)? {
            match flattenable(vm, v, false) {
                Ok(it) => add(h, it),
                Err(e) => {
                    // Najpierw otwarte iteratory, na końcu źródło.
                    let e = close_all(vm, &h.list, Err(e)).err().unwrap_or(e);
                    h.list.clear();
                    return Err(vm.close_with(&input, e));
                }
            }
        }
    }
    let n = h.list.len();
    let Some(po) = padding.as_obj() else {
        h.pads = vec![Value::UNDEFINED; n];
        return Ok(());
    };
    if keyed {
        for &k in &h.keys {
            h.pads.push(vm.get(po, k)?);
        }
        return Ok(());
    }
    let mut it = vm.iter_open(padding)?;
    while h.pads.len() < n {
        match vm.iter_next(&mut it)? {
            Some(v) => h.pads.push(v),
            None => {
                h.pads.resize(n, Value::UNDEFINED);
                return Ok(());
            }
        }
    }
    vm.iter_close(&it)
}
fn zip_step(vm: &mut Vm, o: ObjId) -> JsResult<Option<Value>> {
    let Some(h) = helper(vm, o) else { return Ok(None) };
    let (mode, n) = (h.mode, h.list.len());
    if n == 0 {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(n);
    // Krok jednego iteratora; skończony lub zepsuty znika z listy otwartych.
    let step = |vm: &mut Vm, i: usize| -> JsResult<Option<Value>> {
        let Some(h) = helper(vm, o) else { return Ok(None) };
        let mut it = Iter { it: h.list[i], next: h.list2[i], pos: Value::UNDEFINED };
        let r = vm.iter_next(&mut it);
        if !matches!(r, Ok(Some(_)))
            && let Some(h) = helper(vm, o)
        {
            h.list[i] = Value::UNDEFINED;
        }
        r
    };
    let finish = |vm: &mut Vm, r: JsResult<()>| -> JsResult<Option<Value>> {
        let list = helper(vm, o).map(|h| h.list.clone()).unwrap_or_default();
        close_all(vm, &list, r).map(|_| None)
    };
    for i in 0..n {
        vm.tick()?;
        let Some(h) = helper(vm, o) else { return Ok(None) };
        let pad = h.pads[i];
        if h.list[i].is_undefined() {
            out.push(pad);
            continue;
        }
        match step(vm, i) {
            Err(e) => return finish(vm, Err(e)),
            Ok(Some(v)) => out.push(v),
            Ok(None) if mode == 0 => return finish(vm, Ok(())),
            Ok(None) if mode == 1 => {
                if helper(vm, o).is_none_or(|h| h.list.iter().all(|v| v.is_undefined())) {
                    return Ok(None);
                }
                out.push(pad);
            }
            Ok(None) => {
                let uneven = |vm: &mut Vm| vm.type_error("Iterators passed to Iterator.zip with \"strict\" mode have different lengths");
                if i > 0 {
                    let e = uneven(vm);
                    return finish(vm, Err(e));
                }
                for k in 1..n {
                    // Tu liczy się tylko koniec, wartości nikt nie zobaczy.
                    match zip_done(vm, o, k) {
                        Err(e) => return finish(vm, Err(e)),
                        Ok(true) => {}
                        Ok(false) => {
                            let e = uneven(vm);
                            return finish(vm, Err(e));
                        }
                    }
                }
                return Ok(None);
            }
        }
    }
    let keys = helper(vm, o).map(|h| h.keys.clone()).unwrap_or_default();
    if keys.is_empty() {
        return Ok(Some(vm.new_array(out).into()));
    }
    let r = vm.heap.new_obj(ObjId::NONE, Kind::Ordinary);
    for (k, v) in keys.into_iter().zip(out) {
        vm.create_data_or_throw(r, k, v)?;
    }
    Ok(Some(r.into()))
}
/// Czy iterator `k` się skończył, bez odczytywania `value`.
fn zip_done(vm: &mut Vm, o: ObjId, k: usize) -> JsResult<bool> {
    let Some(h) = helper(vm, o) else { return Ok(true) };
    let (it, next) = (h.list[k], h.list2[k]);
    let r = (|| {
        if next.is_empty() {
            return Ok(vm.iter_next(&mut Iter { it, next, pos: Value::UNDEFINED })?.is_none());
        }
        let r = vm.call(next, it, &[])?;
        let Some(ro) = r.as_obj() else { return Err(vm.iter_result_error(r)) };
        let d = vm.get(ro, atoms::done)?;
        Ok(vm.truthy(d))
    })();
    if !matches!(r, Ok(false))
        && let Some(h) = helper(vm, o)
    {
        h.list[k] = Value::UNDEFINED;
    }
    r
}

// ----- generatory i iterator synchroniczny jako asynchroniczny -----

fn gen_call(vm: &mut Vm, a: Args, mode: Mode) -> JsResult {
    let name = ["next", "return", "throw"][mode as usize];
    let Some(g) = a.this.as_obj().filter(|g| matches!(&vm.heap.objs[g.0].kind, Kind::Generator(d) if d.kind == GenKind::Sync))
    else {
        return Err(vm.incompatible(name, a.this));
    };
    let v = vm.gen_resume(g, mode, a.at(vm, 0))?;
    Ok(match vm.gen_out {
        GenOut::Raw => v,
        out => vm.iter_result(v, out == GenOut::Done),
    })
}
fn from_sync(vm: &mut Vm, a: Args, mode: Mode) -> JsResult {
    let (it, next) = match a.this.as_obj().and_then(|o| vm.iter_state(o)) {
        Some(IterState::FromSync { it, next }) => (*it, *next),
        _ => return Err(vm.incompatible("next", a.this)),
    };
    let p = vm.new_promise();
    match from_sync_inner(vm, a, mode, it, next, p) {
        Err(e) if e.0.is_empty() => return Err(e),
        Err(e) => vm.reject_promise(p, e.0),
        Ok(()) => {}
    }
    Ok(p.into())
}
fn from_sync_inner(vm: &mut Vm, a: Args, mode: Mode, it: Value, next: Value, p: ObjId) -> JsResult<()> {
    let args = a.rest(vm, 0);
    let args = &args[..args.len().min(1)];
    let rec = Iter { it, next: Value::UNDEFINED, pos: Value::UNDEFINED };
    let r = match mode {
        Mode::Next => vm.call(next, it, args)?,
        Mode::Return => match vm.get_method_v(it, atoms::return_)? {
            Some(f) => vm.call(f, it, args)?,
            None => {
                let r = vm.iter_result(a.at(vm, 0), true);
                return vm.resolve_promise(p, r);
            }
        },
        Mode::Throw => match vm.get_method_v(it, atoms::throw)? {
            Some(f) => vm.call(f, it, args)?,
            None => {
                vm.iter_close(&rec)?;
                return Err(vm.type_error("The iterator does not provide a 'throw' method"));
            }
        },
    };
    let Some(ro) = r.as_obj() else { return Err(vm.iter_result_error(r)) };
    let done = vm.get(ro, atoms::done)?;
    let done = vm.truthy(done);
    let v = vm.get(ro, atoms::value)?;
    let close = !done && mode != Mode::Return;
    let q = match vm.promise_resolve(v) {
        Ok(q) => q,
        Err(e) if close => return Err(vm.close_with(&rec, e)),
        Err(e) => return Err(e),
    };
    let ok = vm.native_with(|vm, a| {
        let done = vm.captured(a.callee, 0) == Value::TRUE;
        Ok(vm.iter_result(a.at(vm, 0), done))
    }, atoms::empty, 1, vec![done.into()]);
    let err = if close {
        let f = vm.native_with(|vm, a| {
            let rec = Iter { it: vm.captured(a.callee, 0), next: Value::UNDEFINED, pos: Value::UNDEFINED };
            Err(vm.close_with(&rec, Throw(a.at(vm, 0))))
        }, atoms::empty, 1, vec![it]);
        f.into()
    } else {
        Value::UNDEFINED
    };
    let cap = Cap { promise: p.into(), resolve: Value::EMPTY, reject: Value::EMPTY };
    vm.add_reaction(q, Reaction::Then { ok: ok.into(), err, cap: Some(cap) });
    Ok(())
}
