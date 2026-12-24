//! `RegExp`: the object, methods of symbols and fast paths for unchanged patterns.

use super::*;
use crate::code::{ErrKind, RegexLit};
use crate::heap::WEC;
use crate::regexp::{self as rx, Caps, Program, Stop};
use crate::string::{JsStr, StrBuf, View};
use crate::value::StrId;
use std::rc::Rc;

macro_rules! flag_getters {
    ($($name:literal $flag:expr),*) => { [$(($name, (|vm, a| flag(vm, a, $flag, $name)) as NativeFn)),*] };
}

pub(crate) fn init(vm: &mut Vm) {
    let p = vm.proto(I::RegExpProto, I::ObjectProto);
    let c = vm.ctor("RegExp", 2, construct, p);
    vm.set_intr(I::RegExp, c);
    vm.species_getter(c);
    // The numbers of groups are 1-9, and 0 is the whole match.
    vm.getters(
        c,
        &[
            ("$1", |vm, a| legacy(vm, a, 1)),
            ("$2", |vm, a| legacy(vm, a, 2)),
            ("$3", |vm, a| legacy(vm, a, 3)),
            ("$4", |vm, a| legacy(vm, a, 4)),
            ("$5", |vm, a| legacy(vm, a, 5)),
            ("$6", |vm, a| legacy(vm, a, 6)),
            ("$7", |vm, a| legacy(vm, a, 7)),
            ("$8", |vm, a| legacy(vm, a, 8)),
            ("$9", |vm, a| legacy(vm, a, 9)),
            ("lastMatch", |vm, a| legacy(vm, a, 0)),
            ("$&", |vm, a| legacy(vm, a, 0)),
            ("lastParen", |vm, a| legacy(vm, a, LAST_PAREN)),
            ("$+", |vm, a| legacy(vm, a, LAST_PAREN)),
            ("leftContext", |vm, a| legacy(vm, a, LEFT)),
            ("$`", |vm, a| legacy(vm, a, LEFT)),
            ("rightContext", |vm, a| legacy(vm, a, RIGHT)),
            ("$'", |vm, a| legacy(vm, a, RIGHT)),
        ],
    );
    for name in ["input", "$_"] {
        vm.getter(
            c,
            name,
            |vm, a| {
                legacy_receiver(vm, a)?;
                let s = vm.realms[vm.realm].last_match.input.clone();
                Ok(vm.string(s))
            },
            Some(|vm, a| {
                legacy_receiver(vm, a)?;
                let s = vm.to_js(a.at(vm, 0))?;
                vm.realms[vm.realm].last_match.input = s;
                Ok(Value::UNDEFINED)
            }),
        );
    }
    vm.method(c, &("escape", 1, escape));
    let exec = vm.method(p, &("exec", 1, |vm, a| {
        let r = this_regexp(vm, a, "exec")?;
        let s = vm.to_str(a.at(vm, 0))?;
        Ok(match vm.builtin_exec(r, s)? {
            Some(caps) => match_array(vm, r, s, &caps)?.into(),
            None => Value::NULL,
        })
    }));
    vm.set_intr(I::RegExpExec, exec);
    vm.getters(
        p,
        &flag_getters![
            "dotAll" rx::S, "global" rx::G, "hasIndices" rx::D, "ignoreCase" rx::I, "multiline" rx::M,
            "sticky" rx::Y, "unicode" rx::U, "unicodeSets" rx::V
        ],
    );
    vm.getter(p, "flags", flags_getter, None);
    vm.getter(
        p,
        "source",
        |vm, a| {
            let Some(o) = a.this.as_obj() else { return Err(vm.incompatible("RegExp.prototype.source getter", a.this)) };
            let Kind::RegExp(d) = &vm.heap.objs[o.0].kind else {
                if o == vm.intr(I::RegExpProto) {
                    return Ok(vm.string("(?:)"));
                }
                return Err(vm.incompatible("RegExp.prototype.source getter", a.this));
            };
            let s = d.source;
            let s = vm.heap.str(s);
            Ok(vm.string(source_text(s.view())))
        },
        None,
    );
    vm.methods(
        p,
        &[
            ("compile", 2, |vm, a| {
                let r = this_regexp(vm, a, "compile")?;
                let (pat, flags) = (a.at(vm, 0), a.at(vm, 1));
                let (src, f) = match pat.as_obj().map(|o| &vm.heap.objs[o.0].kind) {
                    Some(Kind::RegExp(d)) => {
                        if !flags.is_undefined() {
                            return Err(vm.type_error("Invalid flags for RegExp.prototype.compile"));
                        }
                        (d.source, d.flags)
                    }
                    _ => pattern_and_flags(vm, pat, flags)?,
                };
                let plain = matches!(&vm.heap.objs[r.0].kind, Kind::RegExp(d) if d.plain && d.realm as usize == vm.realm);
                if !plain {
                    return Err(vm.type_error("RegExp.prototype.compile called on a subclass instance"));
                }
                let prog = vm.compile_regexp(src, f)?;
                if let Kind::RegExp(d) = &mut vm.heap.objs[r.0].kind {
                    (d.source, d.flags, d.prog) = (src, f, prog);
                }
                set_last(vm, r, 0)?;
                Ok(r.into())
            }),
            ("toString", 0, |vm, a| {
                let Some(o) = a.this.as_obj() else {
                    return Err(vm.incompatible("RegExp.prototype.toString", a.this));
                };
                let s = vm.get(o, atoms::source)?;
                let s = vm.to_js(s)?;
                let f = vm.get(o, atoms::flags)?;
                let f = vm.to_js(f)?;
                let mut b = StrBuf::new();
                b.push(b'/' as u16);
                b.push_view(s.view());
                b.push(b'/' as u16);
                b.push_view(f.view());
                vm.string_buf(b)
            }),
            ("test", 1, |vm, a| {
                let Some(o) = a.this.as_obj() else { return Err(vm.incompatible("RegExp.prototype.test", a.this)) };
                let s = vm.to_str(a.at(vm, 0))?;
                if vm.pristine(o) {
                    return Ok(vm.builtin_exec(o, s)?.is_some().into());
                }
                Ok(vm.regexp_exec(o, s)?.is_some().into())
            }),
            ("@@match", 1, sym_match),
            ("@@matchAll", 1, sym_match_all),
            ("@@replace", 2, sym_replace),
            ("@@search", 1, sym_search),
            ("@@split", 2, sym_split),
        ],
    );
    let root = vm.heap.root_shape(p);
    let shape = vm.heap.shape_add(root, atoms::last_index, W);
    let slots = vm.heap.objs[p.0].slots.to_vec();
    let r = vm.realm;
    vm.realms[r].regexp_shape = shape;
    vm.realms[r].regexp_slots = slots;
}

fn this_regexp(vm: &mut Vm, a: Args, name: &str) -> JsResult<ObjId> {
    match a.this.as_obj() {
        Some(o) if matches!(vm.heap.objs[o.0].kind, Kind::RegExp(_)) => Ok(o),
        _ => Err(vm.incompatible(&format!("RegExp.prototype.{name}"), a.this)),
    }
}
fn this_object(vm: &mut Vm, a: Args, name: &str) -> JsResult<ObjId> {
    match a.this.as_obj() {
        Some(o) => Ok(o),
        None => Err(vm.incompatible(&format!("RegExp.prototype.{name}"), a.this)),
    }
}
fn flag(vm: &mut Vm, a: Args, bit: u16, name: &str) -> JsResult {
    match a.this.as_obj().map(|o| &vm.heap.objs[o.0].kind) {
        Some(Kind::RegExp(d)) => Ok((d.flags & bit != 0).into()),
        Some(_) if a.this == Value::obj(vm.intr(I::RegExpProto)) => Ok(Value::UNDEFINED),
        _ => Err(vm.incompatible(&format!("RegExp.prototype.{name} getter"), a.this)),
    }
}
fn flags_getter(vm: &mut Vm, a: Args) -> JsResult {
    let Some(o) = a.this.as_obj() else { return Err(vm.incompatible("RegExp.prototype.flags getter", a.this)) };
    let mut out = String::new();
    for (k, c) in [
        (atoms::has_indices, 'd'),
        (atoms::global, 'g'),
        (atoms::ignore_case, 'i'),
        (atoms::multiline, 'm'),
        (atoms::dot_all, 's'),
        (atoms::unicode, 'u'),
        (atoms::unicode_sets, 'v'),
        (atoms::sticky, 'y'),
    ] {
        let v = vm.get(o, k)?;
        if vm.truthy(v) {
            out.push(c);
        }
    }
    Ok(vm.string(out))
}
/// The source in a form that can be put between slashes.
fn source_text(s: View) -> JsStr {
    if s.is_empty() {
        return "(?:)".into();
    }
    let mut b = StrBuf::new();
    let (mut class, mut esc) = (false, false);
    for c in s.iter() {
        let line = match c {
            10 => "n",
            13 => "r",
            0x2028 => "u2028",
            0x2029 => "u2029",
            _ => "",
        };
        if !line.is_empty() {
            if !esc {
                b.push_str("\\");
            }
            b.push_str(line);
            esc = false;
            continue;
        }
        if c == b'/' as u16 && !esc && !class {
            b.push_str("\\");
        }
        b.push(c);
        if esc {
            esc = false;
            continue;
        }
        match u8::try_from(c).unwrap_or(0) {
            b'\\' => esc = true,
            b'[' => class = true,
            b']' => class = false,
            _ => {}
        }
    }
    b.finish()
}
fn pattern_and_flags(vm: &mut Vm, p: Value, f: Value) -> JsResult<(StrId, u16)> {
    let src = if p.is_undefined() { atoms::empty.str() } else { vm.to_str(p)? };
    if f.is_undefined() {
        return Ok((src, 0));
    }
    let f = vm.to_js(f)?;
    match rx::parse_flags(f.view()) {
        Some(bits) => Ok((src, bits)),
        None => Err(vm.error(ErrKind::Syntax, &format!("Invalid flags supplied to RegExp constructor '{f}'"))),
    }
}
fn construct(vm: &mut Vm, a: Args) -> JsResult {
    let (p, f) = (a.at(vm, 0), a.at(vm, 1));
    let is_rx = vm.is_regexp(p)?;
    let nt = if a.is_new() {
        a.new_target
    } else {
        if is_rx && f.is_undefined() && vm.get_v(p, atoms::constructor)? == Value::obj(a.callee) {
            return Ok(p);
        }
        a.callee.into()
    };
    let (src, flags) = match p.as_obj().map(|o| &vm.heap.objs[o.0].kind) {
        Some(Kind::RegExp(d)) => {
            let (s, bits) = (d.source, d.flags);
            if f.is_undefined() { (Ok((s, bits)), None) } else { (Err(Value::str(s)), Some(f)) }
        }
        _ if is_rx => {
            let s = vm.get_v(p, atoms::source)?;
            let f = if f.is_undefined() { vm.get_v(p, atoms::flags)? } else { f };
            (Err(s), Some(f))
        }
        _ => (Err(p), Some(f)),
    };
    let proto = vm.proto_from_ctor(nt, I::RegExpProto)?;
    let (src, flags) = match src {
        Ok(x) => x,
        Err(p) => pattern_and_flags(vm, p, flags.unwrap_or(Value::UNDEFINED))?,
    };
    let prog = vm.compile_regexp(src, flags)?;
    let plain = nt == Value::obj(a.callee);
    Ok(vm.new_regexp(proto, src, flags, prog, plain).into())
}
fn escape(vm: &mut Vm, a: Args) -> JsResult {
    let v = a.at(vm, 0);
    let Some(s) = v.as_str() else {
        let t = vm.brief(v);
        return Err(vm.type_error(&format!("RegExp.escape requires a string, got {t}")));
    };
    let s = vm.heap.str(s);
    let mut b = StrBuf::new();
    for (i, c) in s.view().code_points().enumerate() {
        let low = u8::try_from(c).unwrap_or(0);
        match low {
            _ if i == 0 && low.is_ascii_alphanumeric() => b.push_str(&format!("\\x{c:02x}")),
            9 => b.push_str("\\t"),
            10 => b.push_str("\\n"),
            11 => b.push_str("\\v"),
            12 => b.push_str("\\f"),
            13 => b.push_str("\\r"),
            _ if low != 0 && b"^$\\.*+?()[]{}|/".contains(&low) => {
                b.push(b'\\' as u16);
                b.push(c as u16);
            }
            _ if low != 0 && b",-=<>#&!%:;@~'`\"".contains(&low)
                || crate::string::is_space(c)
                || (0xD800..0xE000).contains(&c) =>
            {
                b.push_str(&if c < 256 { format!("\\x{c:02x}") } else { format!("\\u{c:04x}") });
            }
            _ => b.push_cp(c),
        }
    }
    vm.string_buf(b)
}

const LAST_PAREN: usize = 10;
const LEFT: usize = 11;
const RIGHT: usize = 12;
fn legacy_receiver(vm: &mut Vm, a: Args) -> JsResult<()> {
    if a.this == vm.intr(I::RegExp).into() { Ok(()) } else { Err(vm.incompatible("RegExp getter", a.this)) }
}
/// A part of the last match for the old properties of `RegExp`: the number of a group or one of the constants above.
fn legacy(vm: &mut Vm, a: Args, what: usize) -> JsResult {
    legacy_receiver(vm, a)?;
    let m = &vm.realms[vm.realm].last_match;
    let s = &m.text;
    let part = if m.caps.is_empty() {
        None
    } else {
        match what {
            LEFT => Some(m.text.slice(0, m.caps[0] as usize)),
            RIGHT => Some(m.text.slice(m.caps[1] as usize, m.text.len())),
            LAST_PAREN if m.caps.len() == 2 => None,
            LAST_PAREN => cap(s, &m.caps, m.caps.len() / 2 - 1),
            i if i * 2 < m.caps.len() => cap(s, &m.caps, i),
            _ => None,
        }
    };
    Ok(vm.string(part.unwrap_or_default()))
}

impl Vm {
    pub(crate) fn is_regexp(&mut self, v: Value) -> JsResult<bool> {
        let Some(o) = v.as_obj() else { return Ok(false) };
        let m = self.get(o, atoms::sym_match)?;
        if !m.is_undefined() {
            return Ok(self.truthy(m));
        }
        Ok(matches!(self.heap.objs[o.0].kind, Kind::RegExp(_)))
    }
    fn compile_regexp(&mut self, src: StrId, flags: u16) -> JsResult<Rc<Program>> {
        let s = self.heap.str(src);
        self.heap.charge(s.len() * 16);
        match rx::compile(s.view(), flags) {
            Ok(p) => Ok(Rc::new(p)),
            Err(e) => Err(self.error(ErrKind::Syntax, &e)),
        }
    }
    /// An expression with the same source, a zero `lastIndex` and the prototype of the current realm.
    pub(crate) fn regexp_copy(&mut self, source: StrId, flags: u16) -> JsResult<ObjId> {
        let prog = self.compile_regexp(source, flags)?;
        let proto = self.intr(I::RegExpProto);
        Ok(self.new_regexp(proto, source, flags, prog, true))
    }
    fn new_regexp(&mut self, proto: ObjId, source: StrId, flags: u16, prog: Rc<Program>, plain: bool) -> ObjId {
        let realm = self.realm as u16;
        let d = Kind::RegExp(Box::new(RegExpData { source, flags, prog, plain, realm }));
        if proto == self.intr(I::RegExpProto) {
            let shape = self.realms[self.realm].regexp_shape;
            return self.heap.new_obj_shaped(shape, Slots::One([Value::ZERO]), d);
        }
        let o = self.heap.new_obj(proto, d);
        self.heap.add_prop(o, atoms::last_index, Value::ZERO, W);
        o
    }
    /// The object for a literal `/pattern/flags`.
    pub(crate) fn regexp_literal(&mut self, l: &RegexLit) -> JsResult {
        let flags = rx::parse_flags(l.flags.view()).unwrap_or(0);
        let prog = match l.prog.get() {
            Some(p) => p.clone(),
            None => {
                let s = self.heap.str_from(l.pattern.clone());
                let p = self.compile_regexp(s, flags)?;
                l.prog.get_or_init(|| p).clone()
            }
        };
        let src = self.heap.str_from(l.pattern.clone());
        let proto = self.intr(I::RegExpProto);
        Ok(self.new_regexp(proto, src, flags, prog, true).into())
    }
    /// `RegExpCreate`: a pattern from any value.
    pub(crate) fn regexp_create(&mut self, v: Value, flags: &str) -> JsResult<ObjId> {
        let f = self.string(flags);
        let (src, flags) = pattern_and_flags(self, v, f)?;
        let prog = self.compile_regexp(src, flags)?;
        let proto = self.intr(I::RegExpProto);
        Ok(self.new_regexp(proto, src, flags, prog, true))
    }
    /// Whether the object and its prototype are as the engine made them.
    fn pristine(&self, o: ObjId) -> bool {
        let r = &self.realms[self.realm];
        let ob = &self.heap.objs[o.0];
        ob.shape == r.regexp_shape
            && ob.slots[0].is_int()
            && self.heap.objs[r.intr[I::RegExpProto as usize].0].slots[..] == r.regexp_slots
    }
    fn run_program(&mut self, p: &Program, s: &JsStr, at: usize) -> JsResult<Option<Caps>> {
        let (deadline, interrupt) = (self.deadline, self.interrupt.clone());
        let mut poll = || {
            interrupt.load(std::sync::atomic::Ordering::Relaxed)
                || deadline.is_some_and(|d| std::time::Instant::now() >= d)
        };
        match p.exec(s.view(), at, &mut self.regex_room, &mut poll) {
            Ok(r) => {
                if let Some(c) = &r {
                    let last = &mut self.realms[self.realm].last_match;
                    last.caps.clone_from(c);
                    last.text = s.clone();
                    last.input = s.clone();
                }
                Ok(r)
            }
            Err(Stop::Interrupted) => Err(Throw(Value::EMPTY)),
            Err(Stop::TooComplex) => Err(self.range_error("Regular expression is too complex to execute")),
        }
    }
    /// `RegExpBuiltinExec` without building the result.
    fn builtin_exec(&mut self, r: ObjId, s: StrId) -> JsResult<Option<Caps>> {
        let v = self.get(r, atoms::last_index)?;
        let last = self.to_length(v)?;
        let Kind::RegExp(d) = &self.heap.objs[r.0].kind else { return Ok(None) };
        let (prog, moving) = (d.prog.clone(), d.flags & (rx::G | rx::Y) != 0);
        let at = if moving { last } else { 0.0 };
        let text = self.heap.str(s);
        let m = if at > text.len() as f64 { None } else { self.run_program(&prog, &text, at as usize)? };
        if moving {
            set_last(self, r, m.as_ref().map_or(0, |c| c[1]))?;
        }
        Ok(m)
    }
    /// `RegExpExec`: uses the method `exec` if the page replaced it.
    pub(crate) fn regexp_exec(&mut self, r: ObjId, s: StrId) -> JsResult<Option<ObjId>> {
        let exec = self.get(r, atoms::exec)?;
        let own = exec == Value::obj(self.intr(I::RegExpExec));
        let is_rx = matches!(self.heap.objs[r.0].kind, Kind::RegExp(_));
        if self.is_callable(exec) && !(own && is_rx) {
            let v = self.call(exec, r.into(), &[s.into()])?;
            return match v.as_obj() {
                Some(o) => Ok(Some(o)),
                None if v.is_null() => Ok(None),
                None => Err(self.type_error("object null is not a function")),
            };
        }
        if !is_rx {
            return Err(self.incompatible("RegExp.prototype.exec", r.into()));
        }
        match self.builtin_exec(r, s)? {
            Some(c) => match_array(self, r, s, &c).map(Some),
            None => Ok(None),
        }
    }
    /// Moves `lastIndex` after an empty match.
    pub(crate) fn regexp_advance(&mut self, r: ObjId, s: StrId, unicode: bool) -> JsResult<()> {
        let v = self.get(r, atoms::last_index)?;
        let i = self.to_length(v)?;
        let n = advance(self.heap.flat(s), i, unicode);
        self.set(r, atoms::last_index, Value::num(n))
    }
}
fn advance(s: View, i: f64, unicode: bool) -> f64 {
    let step = if unicode && i < s.len() as f64 { s.code_point(i as usize).1 } else { 1 };
    i + step as f64
}
fn set_last(vm: &mut Vm, r: ObjId, n: u32) -> JsResult<()> {
    let v = Value::int(n as i32);
    let ob = &vm.heap.objs[r.0];
    if ob.shape == vm.realms[vm.realm].regexp_shape {
        vm.heap.objs[r.0].slots[0] = v;
        return Ok(());
    }
    vm.set(r, atoms::last_index, v)
}
/// The text of the group `i`, or `None` when it took no part.
fn cap(s: &JsStr, c: &Caps, i: usize) -> Option<JsStr> {
    let (a, b) = (c[i * 2], c[i * 2 + 1]);
    (a != u32::MAX && b != u32::MAX).then(|| s.slice(a as usize, b as usize))
}
fn cap_value(vm: &mut Vm, s: &JsStr, c: &Caps, i: usize) -> Value {
    match cap(s, c, i) {
        Some(t) => vm.string(t),
        None => Value::UNDEFINED,
    }
}
/// The object `groups`; `pick` gives the value for a number of a group.
fn groups_object(vm: &mut Vm, p: &Program, pick: &mut dyn FnMut(&mut Vm, usize) -> Value) -> Value {
    if p.names.is_empty() {
        return Value::UNDEFINED;
    }
    let o = vm.heap.new_obj(ObjId::NONE, Kind::Ordinary);
    for (name, list) in &p.names {
        let k = vm.heap.str_from(name.clone());
        let k = vm.heap.key_of(k);
        let v = list.iter().map(|&g| pick(vm, g as usize)).find(|v| !v.is_undefined());
        vm.heap.add_prop(o, k, v.unwrap_or(Value::UNDEFINED), WEC);
    }
    o.into()
}
fn match_array(vm: &mut Vm, r: ObjId, s: StrId, c: &Caps) -> JsResult<ObjId> {
    let Kind::RegExp(d) = &vm.heap.objs[r.0].kind else { return Ok(vm.new_array(Vec::new())) };
    let (prog, flags) = (d.prog.clone(), d.flags);
    let text = vm.heap.str(s);
    let items: Vec<Value> = (0..prog.ncaps).map(|i| cap_value(vm, &text, c, i)).collect();
    let groups = groups_object(vm, &prog, &mut |_, g| items[g]);
    let o = vm.new_array(items);
    vm.heap.add_prop(o, atoms::index, Value::int(c[0] as i32), WEC);
    vm.heap.add_prop(o, atoms::input, s.into(), WEC);
    vm.heap.add_prop(o, atoms::groups, groups, WEC);
    if flags & rx::D != 0 {
        let pairs: Vec<Value> = (0..prog.ncaps)
            .map(|i| match (c[i * 2], c[i * 2 + 1]) {
                (u32::MAX, _) | (_, u32::MAX) => Value::UNDEFINED,
                (a, b) => vm.new_array(vec![Value::int(a as i32), Value::int(b as i32)]).into(),
            })
            .collect();
        let groups = groups_object(vm, &prog, &mut |_, g| pairs[g]);
        let ind = vm.new_array(pairs);
        vm.heap.add_prop(ind, atoms::groups, groups, WEC);
        vm.heap.add_prop(o, atoms::indices, ind.into(), WEC);
    }
    Ok(o)
}
fn flags_text(vm: &mut Vm, r: ObjId) -> JsResult<String> {
    let f = vm.get(r, atoms::flags)?;
    vm.to_text(f)
}
/// Successive matches of an unchanged expression without calling methods.
fn each_match(
    vm: &mut Vm,
    prog: &Program,
    s: &JsStr,
    mut at: usize,
    unicode: bool,
    f: &mut dyn FnMut(&mut Vm, &Caps) -> JsResult<bool>,
) -> JsResult<()> {
    while at <= s.len() {
        let Some(c) = vm.run_program(prog, s, at)? else { return Ok(()) };
        if !f(vm, &c)? {
            return Ok(());
        }
        at = c[1] as usize;
        if c[0] == c[1] {
            at = advance(s.view(), at as f64, unicode) as usize;
        }
        vm.tick()?;
    }
    Ok(())
}
/// The program and flags, when the fast path is allowed.
fn fast(vm: &Vm, r: ObjId) -> Option<(Rc<Program>, u16)> {
    match &vm.heap.objs[r.0].kind {
        Kind::RegExp(d) if vm.pristine(r) => Some((d.prog.clone(), d.flags)),
        _ => None,
    }
}

fn sym_match(vm: &mut Vm, a: Args) -> JsResult {
    let r = this_object(vm, a, "[Symbol.match]")?;
    let s = vm.to_str(a.at(vm, 0))?;
    if let Some((prog, f)) = fast(vm, r) {
        if f & rx::G == 0 {
            return Ok(match vm.builtin_exec(r, s)? {
                Some(c) => match_array(vm, r, s, &c)?.into(),
                None => Value::NULL,
            });
        }
        let text = vm.heap.str(s);
        let mut out = Vec::new();
        set_last(vm, r, 0)?;
        each_match(vm, &prog, &text, 0, f & (rx::U | rx::V) != 0, &mut |vm, c| {
            out.push(cap_value(vm, &text, c, 0));
            Ok(true)
        })?;
        return Ok(if out.is_empty() { Value::NULL } else { vm.new_array(out).into() });
    }
    let f = flags_text(vm, r)?;
    if !f.contains('g') {
        return Ok(vm.regexp_exec(r, s)?.map_or(Value::NULL, Value::obj));
    }
    let unicode = f.contains(['u', 'v']);
    vm.set(r, atoms::last_index, Value::ZERO)?;
    let mut out = Vec::new();
    while let Some(m) = vm.regexp_exec(r, s)? {
        let t = vm.get(m, PropKey::index(0))?;
        let t = vm.to_str(t)?;
        out.push(Value::str(t));
        if vm.heap.str_len(t) == 0 {
            vm.regexp_advance(r, s, unicode)?;
        }
        vm.tick()?;
    }
    Ok(if out.is_empty() { Value::NULL } else { vm.new_array(out).into() })
}
fn sym_match_all(vm: &mut Vm, a: Args) -> JsResult {
    let r = this_object(vm, a, "[Symbol.matchAll]")?;
    let s = vm.to_str(a.at(vm, 0))?;
    let c = vm.species(r, I::RegExp)?;
    let f = flags_text(vm, r)?;
    let fv = vm.string(f.as_str());
    let m = vm.construct(c, &[r.into(), fv], c)?;
    let last = vm.get(r, atoms::last_index)?;
    let last = vm.to_length(last)?;
    vm.set(m, atoms::last_index, Value::num(last))?;
    let p = vm.intr(I::RegExpStringIteratorProto);
    let st = IterState::RegExp { rx: m, s, global: f.contains('g'), unicode: f.contains(['u', 'v']) };
    Ok(vm.heap.new_obj(p, Kind::Iter(Box::new(st))).into())
}
fn sym_search(vm: &mut Vm, a: Args) -> JsResult {
    let r = this_object(vm, a, "[Symbol.search]")?;
    let s = vm.to_str(a.at(vm, 0))?;
    let old = vm.get(r, atoms::last_index)?;
    if !vm.same_value(old, Value::ZERO) {
        vm.set(r, atoms::last_index, Value::ZERO)?;
    }
    let m = vm.regexp_exec(r, s)?;
    let now = vm.get(r, atoms::last_index)?;
    if !vm.same_value(now, old) {
        vm.set(r, atoms::last_index, old)?;
    }
    match m {
        Some(m) => vm.get(m, atoms::index),
        None => Ok(Value::int(-1)),
    }
}
fn sym_split(vm: &mut Vm, a: Args) -> JsResult {
    let r = this_object(vm, a, "[Symbol.split]")?;
    let s = vm.to_str(a.at(vm, 0))?;
    let lim = a.at(vm, 1);
    let to_lim = |vm: &mut Vm| -> JsResult<usize> {
        Ok(if lim.is_undefined() { u32::MAX } else { vm.to_int32(lim)? as u32 } as usize)
    };
    let text = vm.heap.str(s);
    let v = text.view();
    let mut out: Vec<Value> = Vec::new();
    if let Some((prog, f)) = fast(vm, r)
        && f & rx::Y == 0
    {
        let lim = to_lim(vm)?;
        if lim == 0 {
            return Ok(vm.new_array(out).into());
        }
        let unicode = f & (rx::U | rx::V) != 0;
        let (mut p, mut q) = (0, 0);
        if v.is_empty() {
            if vm.run_program(&prog, &text, 0)?.is_none() {
                out.push(s.into());
            }
            return Ok(vm.new_array(out).into());
        }
        while q < v.len() {
            let Some(c) = vm.run_program(&prog, &text, q)? else { break };
            let (from, e) = (c[0] as usize, c[1] as usize);
            if from >= v.len() {
                break;
            }
            if e == p || e == from && from == p {
                q = advance(v, from.max(q) as f64, unicode) as usize;
                continue;
            }
            out.push(vm.string(text.slice(p, from)));
            if out.len() == lim {
                return Ok(vm.new_array(out).into());
            }
            p = e;
            for i in 1..prog.ncaps {
                out.push(cap_value(vm, &text, &c, i));
                if out.len() == lim {
                    return Ok(vm.new_array(out).into());
                }
            }
            q = if e == from { advance(v, e as f64, unicode) as usize } else { p };
            vm.tick()?;
        }
        out.push(vm.string(text.slice(p, v.len())));
        return Ok(vm.new_array(out).into());
    }
    let c = vm.species(r, I::RegExp)?;
    let mut f = flags_text(vm, r)?;
    let unicode = f.contains(['u', 'v']);
    if !f.contains('y') {
        f.push('y');
    }
    let fv = vm.string(f);
    let sp = vm.construct(c, &[r.into(), fv], c)?;
    let lim = to_lim(vm)?;
    if lim == 0 {
        return Ok(vm.new_array(out).into());
    }
    if v.is_empty() {
        if vm.regexp_exec(sp, s)?.is_none() {
            out.push(s.into());
        }
        return Ok(vm.new_array(out).into());
    }
    let n = v.len() as f64;
    let (mut p, mut q) = (0.0, 0.0);
    while q < n {
        vm.tick()?;
        vm.set(sp, atoms::last_index, Value::num(q))?;
        let m = vm.regexp_exec(sp, s)?;
        let Some(m) = m else {
            q = advance(v, q, unicode);
            continue;
        };
        let e = vm.get(sp, atoms::last_index)?;
        let e = vm.to_length(e)?.min(n);
        if e == p {
            q = advance(v, q, unicode);
            continue;
        }
        out.push(vm.string(text.slice(p as usize, q as usize)));
        if out.len() == lim {
            return Ok(vm.new_array(out).into());
        }
        p = e;
        let k = vm.length_of(m)?;
        for i in 1..k.max(1.0) as u32 {
            out.push(vm.get(m, PropKey::index(i))?);
            if out.len() == lim {
                return Ok(vm.new_array(out).into());
            }
        }
        q = p;
    }
    out.push(vm.string(text.slice(p as usize, v.len())));
    Ok(vm.new_array(out).into())
}
fn sym_replace(vm: &mut Vm, a: Args) -> JsResult {
    let r = this_object(vm, a, "[Symbol.replace]")?;
    let s = vm.to_str(a.at(vm, 0))?;
    let text = vm.heap.str(s);
    let v = text.view();
    let mut rep = a.at(vm, 1);
    let func = vm.is_callable(rep);
    if !func {
        rep = vm.to_str(rep)?.into();
    }
    let rep_text = rep.as_str().map(|x| vm.heap.str(x));
    let simple = rep_text.as_ref().is_some_and(|t| !t.view().iter().any(|c| c == b'$' as u16));
    let mut out = StrBuf::new();
    let mut end = 0;
    if let Some((prog, f)) = fast(vm, r) {
        let global = f & rx::G != 0;
        let start = if global || f & rx::Y == 0 { 0 } else { vm.heap.objs[r.0].slots[0].as_int().unwrap_or(0).max(0) as usize };
        if global {
            set_last(vm, r, 0)?;
        }
        let mut last = 0;
        each_match(vm, &prog, &text, start, f & (rx::U | rx::V) != 0, &mut |vm, c| {
            let (x, y) = (c[0] as usize, c[1] as usize);
            last = c[1];
            // A function of the page can change the expression itself, but not the work already begun.
            out.push_view(v.slice(end, x));
            end = y;
            if let (true, Some(t)) = (simple, &rep_text) {
                out.push_view(t.view());
            } else if let Some(t) = &rep_text {
                let caps: Vec<Option<JsStr>> = (1..prog.ncaps).map(|i| cap(&text, c, i)).collect();
                let g = groups_object(vm, &prog, &mut |vm, g| cap_value(vm, &text, c, g));
                string::substitute(vm, &mut out, t.view(), v, x, y, &caps, g.as_obj())?;
            } else {
                let mark = vm.heap.temp.len();
                let mut args: Vec<Value> = (0..prog.ncaps).map(|i| cap_value(vm, &text, c, i)).collect();
                args.push(Value::int(c[0] as i32));
                args.push(s.into());
                let g = groups_object(vm, &prog, &mut |vm, g| cap_value(vm, &text, c, g));
                if !g.is_undefined() {
                    args.push(g);
                }
                let t = vm.call(rep, Value::UNDEFINED, &args)?;
                out.push_view(vm.to_js(t)?.view());
                vm.heap.temp.truncate(mark);
            }
            if out.len() > crate::string::MAX_LEN {
                return Err(vm.range_error("Invalid string length"));
            }
            Ok(global)
        })?;
        if f & rx::Y != 0 && !global {
            set_last(vm, r, last)?;
        }
        if end == 0 && out.len() == 0 {
            return Ok(s.into());
        }
        out.push_view(v.slice(end, v.len()));
        return vm.string_buf(out);
    }
    let f = flags_text(vm, r)?;
    let global = f.contains('g');
    let unicode = f.contains(['u', 'v']);
    if global {
        vm.set(r, atoms::last_index, Value::ZERO)?;
    }
    let mut results = Vec::new();
    while let Some(m) = vm.regexp_exec(r, s)? {
        results.push(m);
        if !global {
            break;
        }
        let t = vm.get(m, PropKey::index(0))?;
        if vm.to_js(t)?.is_empty() {
            vm.regexp_advance(r, s, unicode)?;
        }
        vm.tick()?;
    }
    for m in results {
        let n = (vm.length_of(m)? - 1.0).max(0.0) as u32;
        let t = vm.get(m, PropKey::index(0))?;
        let t = vm.to_str(t)?;
        let tl = vm.heap.str_len(t);
        let pos = vm.get(m, atoms::index)?;
        let pos = vm.to_integer(pos)?.clamp(0.0, v.len() as f64) as usize;
        let mut caps = Vec::new();
        for i in 1..=n {
            let c = vm.get(m, PropKey::index(i))?;
            caps.push(if c.is_undefined() { c } else { vm.to_str(c)?.into() });
            vm.tick()?;
        }
        let mut groups = vm.get(m, atoms::groups)?;
        let mut piece = StrBuf::new();
        if func {
            let mut args = vec![t.into()];
            args.extend(&caps);
            args.extend([Value::int(pos as i32), s.into()]);
            if !groups.is_undefined() {
                args.push(groups);
            }
            let x = vm.call(rep, Value::UNDEFINED, &args)?;
            piece.push_view(vm.to_js(x)?.view());
        } else {
            if !groups.is_undefined() {
                groups = vm.to_object(groups)?.into();
            }
            let caps: Vec<Option<JsStr>> = caps.iter().map(|c| c.as_str().map(|c| vm.heap.str(c))).collect();
            if let Some(rt) = &rep_text {
                // `$&` is the text from the result, not a part of the string.
                let matched = vm.heap.str(t);
                substitute_matched(vm, &mut piece, rt.view(), v, pos, matched.view(), &caps, groups.as_obj())?;
            }
        }
        if pos >= end {
            out.push_view(v.slice(end, pos));
            out.push_view(match &piece {
                StrBuf::L(b) => View::L(b),
                StrBuf::W(u) => View::W(u),
            });
            end = (pos + tl).min(v.len());
        }
        vm.tick()?;
    }
    if end < v.len() {
        out.push_view(v.slice(end, v.len()));
    }
    vm.string_buf(out)
}
/// `substitute` for when `exec` of the page gave a text other than a part of the source.
#[allow(clippy::too_many_arguments)]
fn substitute_matched(
    vm: &mut Vm,
    out: &mut StrBuf,
    t: View,
    s: View,
    pos: usize,
    matched: View,
    caps: &[Option<JsStr>],
    groups: Option<ObjId>,
) -> JsResult<()> {
    let end = pos + matched.len();
    if end <= s.len() && s.slice(pos, end).eq(matched) {
        return string::substitute(vm, out, t, s, pos, end, caps, groups);
    }
    let mut b = StrBuf::new();
    b.push_view(s.slice(0, pos));
    b.push_view(matched);
    b.push_view(s.slice(end.min(s.len()), s.len()));
    let whole = b.finish();
    string::substitute(vm, out, t, whole.view(), pos, end, caps, groups)
}
