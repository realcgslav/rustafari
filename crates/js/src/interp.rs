//! The virtual machine: frames, calls and the loop of the interpreter.
//!
//! Calling a JS function from JS code does not nest Rust calls: the registers of the new frame begin where the caller
//! put the arguments. Rust recursion comes only from native functions and is limited by the address of the stack.

use crate::ast::FnKind;
use crate::atoms;
use crate::builtins::I;
use crate::code::*;
use crate::compiler::{self, VAL_THROW};
use crate::heap::{C, E, FxMap, Heap, Marker, NONE, W, WC, WEC};
use crate::modules::Module;
use crate::object::*;
use crate::parser::stack_addr;
use crate::props::Desc;
use crate::sprint::Pause;
use crate::value::{ObjId, PropKey, StrId, Value};
use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Arguments of a call of a native function. The values themselves lie on the stack of the machine.
#[derive(Clone, Copy)]
pub struct Args {
    pub callee: ObjId,
    pub this: Value,
    /// The function that `new` was used on, or undefined for an ordinary call.
    pub new_target: Value,
    base: usize,
    argc: usize,
}

impl Args {
    /// The same arguments for another object.
    pub fn with_this(self, this: Value) -> Args {
        Args { this, ..self }
    }

    /// The argument number `i` or undefined.
    #[inline]
    pub fn at(&self, vm: &Vm, i: usize) -> Value {
        if i < self.argc { vm.stack[self.base + i] } else { Value::UNDEFINED }
    }
    pub fn len(&self) -> usize {
        self.argc
    }
    pub fn is_empty(&self) -> bool {
        self.argc == 0
    }
    /// A copy of the arguments from `from`.
    pub fn rest(&self, vm: &Vm, from: usize) -> Vec<Value> {
        (from..self.argc).map(|i| self.at(vm, i)).collect()
    }
    pub fn is_new(&self) -> bool {
        !self.new_target.is_undefined()
    }
}

/// The result of the frame goes back to Rust, not to JS code.
pub(crate) const F_ENTRY: u8 = 1;
pub(crate) const F_CTOR: u8 = 2;
/// The frame of a callback that the last entry of `Vm::runs` describes.
pub(crate) const F_RUN: u8 = 4;

#[derive(Clone)]
pub(crate) struct Frame {
    pub code: Rc<Code>,
    pub func: ObjId,
    pub base: usize,
    pub pc: u32,
    pub env: u32,
    pub envs: u16,
    pub dst: R,
    pub flags: u8,
    pub realm: u16,
    /// The object of a generator or of a suspended async function.
    pub gen_obj: ObjId,
    pub new_target: Value,
}

/// A loop of a native function that calls a script function for every element of an array. The fast loop takes the next
/// turn by itself, in the same frame, as long as the native function has nothing to do between turns.
#[derive(Clone, Copy)]
pub(crate) struct Run {
    pub array: ObjId,
    /// The number of the element of the last turn.
    pub i: u32,
    pub n: u32,
    pub turn: Turn,
}
/// What becomes of the result of a turn.
#[derive(Clone, Copy)]
pub(crate) enum Turn {
    /// Nothing.
    Ignored,
    /// It ends the loop unless it is true or false like this.
    While(bool),
    /// It goes to the same place of another array.
    Into(ObjId),
}

/// A function for `Vm::call_back`, with its `this`.
pub(crate) struct Callback {
    f: Value,
    this: Value,
    state: Prepared,
    flags: u8,
}
enum Prepared {
    /// Not called yet.
    Unknown,
    Ready { code: Rc<Code>, func: ObjId, env: u32, realm: u16, this: Value },
    /// Every call has to go the ordinary way.
    Never,
}
impl Callback {
    pub fn new(f: Value, this: Value) -> Callback {
        Callback { f, this, state: Prepared::Unknown, flags: F_ENTRY }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum GenOut {
    Yield,
    /// A finished result of the inner iterator from `yield*`.
    Raw,
    Done,
}

pub(crate) struct LexVar {
    pub value: Value,
    pub is_const: bool,
}

pub(crate) struct Realm {
    pub global: ObjId,
    pub lex: FxMap<PropKey, u32>,
    pub lex_vals: Vec<LexVar>,
    pub intr: Vec<ObjId>,
    pub object_shape: u32,
    pub array_shape: u32,
    pub function_shape: u32,
    /// Classes of native functions by the number of values that they capture.
    pub capturing_shapes: Vec<u32>,
    /// Classes of the object `arguments`, for sloppy and for strict functions.
    pub args_shapes: [u32; 2],
    /// What every strict `arguments` has as `callee`; created at the first need.
    pub args_callee: ObjId,
    /// The class of objects `{value, done}`.
    pub result_shape: u32,
    /// The class of objects `{value, writable, enumerable, configurable}`.
    pub desc_shape: u32,
    /// The class of new regular expressions and the original fields of their prototype: when they match, calls that a
    /// page could replace can be skipped.
    pub regexp_shape: u32,
    pub regexp_slots: Vec<Value>,
    pub last_match: LastMatch,
    /// Under this key old `Intl` constructors put the real object; created at the first need.
    pub intl_symbol: Value,
    /// The same host once as data and once as a participant of garbage collection.
    pub data: Option<Rc<dyn std::any::Any>>,
    pub host: Option<Rc<dyn crate::object::Embedder>>,
    /// Whether the realm lives even when nobody points at it. The realm of a closed frame lives as long as somebody
    /// holds something from it.
    pub pinned: bool,
}

/// What `RegExp.$1` and similar old properties tell about the last successful match.
#[derive(Default)]
pub(crate) struct LastMatch {
    pub text: crate::string::JsStr,
    pub caps: crate::regexp::Caps,
    /// `RegExp.input`, which scripts can also set.
    pub input: crate::string::JsStr,
}

impl Realm {
    /// The place of a realm that nobody uses any more.
    fn dead() -> Realm {
        Realm {
            global: ObjId::NONE,
            lex: Default::default(),
            lex_vals: Vec::new(),
            intr: Vec::new(),
            object_shape: NONE,
            array_shape: NONE,
            function_shape: NONE,
            capturing_shapes: Vec::new(),
            args_shapes: [NONE; 2],
            args_callee: ObjId::NONE,
            result_shape: NONE,
            desc_shape: NONE,
            regexp_shape: NONE,
            regexp_slots: Vec::new(),
            last_match: LastMatch::default(),
            intl_symbol: Value::UNDEFINED,
            data: None,
            host: None,
            pinned: false,
        }
    }
    pub fn is_dead(&self) -> bool {
        self.global.is_none()
    }
    fn trace(&self, m: &mut Marker, h: &Heap) {
        m.obj(self.global);
        self.intr.iter().for_each(|&o| m.obj(o));
        self.lex.keys().for_each(|&k| m.key(k));
        self.lex_vals.iter().for_each(|v| m.value(v.value));
        m.values(&self.regexp_slots);
        m.value(self.intl_symbol);
        for s in [self.object_shape, self.array_shape, self.function_shape, self.result_shape, self.desc_shape, self.regexp_shape] {
            m.shape(s, h);
        }
        self.capturing_shapes.iter().chain(&self.args_shapes).for_each(|&s| m.shape(s, h));
        if let Some(o) = self.args_callee.some() {
            m.obj(o);
        }
    }
}

pub(crate) enum Job {
    Reaction { reaction: Reaction, ok: bool, value: Value },
    Thenable { promise: ObjId, thenable: Value, then: Value },
    Call { func: Value, args: Vec<Value> },
}

pub(crate) struct HandleSlab {
    pub vals: Vec<(Value, bool)>,
    pub free: Vec<u32>,
}

/// Silnik JavaScript: sterta, realmy i stan wykonania. Zobacz opis w [`crate`].
pub struct Vm {
    pub(crate) heap: Heap,
    /// The registers of all frames, with a spare window at the end.
    pub(crate) stack: Vec<Value>,
    /// The hidden class whose prototypes were last seen to have nothing for `for-in`, with the number of the last
    /// collection and the epoch of that.
    pub(crate) bare_protos: (u32, u32, u32),
    /// Where the methods that iterating an array depends on were found: the number of the last collection, the
    /// hidden class and the place.
    /// `Object.prototype` that has no fields of a property descriptor, at this epoch.
    pub(crate) no_descriptor: (ObjId, u32),
    pub(crate) iter_places: [Cell<((u32, u32), u32)>; 2],
    /// Working memory of regular expressions.
    pub(crate) regex_room: crate::regexp::Room,
    /// `stack` without the spare window.
    pub(crate) stack_end: usize,
    /// The first free place of the stack for calls from Rust.
    pub(crate) top: usize,
    pub(crate) frames: Vec<Frame>,
    /// The loops of native functions whose callbacks are running.
    pub(crate) runs: Vec<Run>,
    pub(crate) cur: Frame,
    /// The register of the caller for the result of the frame taken off last.
    pub(crate) last_dst: R,
    pub(crate) realm: usize,
    /// The realm of the code that called the current native function.
    pub(crate) caller: usize,
    /// The host's exception for values that can't be copied.
    pub(crate) refuse_clone: Option<fn(&mut Vm) -> Throw>,
    pub(crate) realms: Vec<Realm>,
    pub(crate) jobs: VecDeque<Job>,
    pub(crate) modules: Vec<Module>,
    pub(crate) loader: Option<Rc<crate::modules::LoaderFn>>,
    pub(crate) import_meta: Option<Rc<crate::modules::MetaFn>>,
    pub(crate) stack_limit: usize,
    pub(crate) stack_budget: usize,
    pub(crate) entered: u32,
    pub(crate) deadline: Option<Deadline>,
    /// Private names of the classes of the host, by the file, the place of the class and the name. See `shared_name`.
    pub(crate) names: std::collections::HashMap<(String, u32, Option<StrId>), u32>,
    /// Where the last interrupted script was.
    pub(crate) stopped: Trace,
    pub(crate) interrupt: Arc<AtomicBool>,
    pub(crate) handles: Rc<std::cell::RefCell<HandleSlab>>,
    pub(crate) weak: Rc<std::cell::RefCell<HandleSlab>>,
    pub(crate) rejections: Vec<ObjId>,
    pub(crate) errors: Vec<crate::Handle>,
    /// Arrays that are being turned into strings right now.
    pub(crate) join_stack: Vec<ObjId>,
    pub(crate) symbols: FxMap<StrId, u32>,
    pub(crate) rng: u64,
    pub(crate) tz: Option<Rc<crate::tz::Zone>>,
    pub(crate) locale: String,
    /// What the generator resumed last gave.
    pub(crate) gen_out: GenOut,
    /// Read with `WeakRef.deref()`: they live until the end of the job.
    pub(crate) kept: FxMap<Value, ()>,
    /// Symbols of the keys of hidden fields of the host.
    pub(crate) pinned: Vec<(Box<str>, PropKey, crate::Handle)>,
    /// The `proto_epoch` at which the prototypes of arrays had no indices.
    pub(crate) clean_protos: u32,
    pub(crate) gc_stress: bool,
    pub(crate) gc_gap: u32,
    pub(crate) can_block: bool,
    pub(crate) learning: Vec<Learning>,
    /// Made when a page first uses WebAssembly.
    pub(crate) wasm: Option<Box<crate::wasm::Wasm>>,
    /// See [`Vm::web_assembly`].
    pub(crate) wasm_host: Option<crate::WasmHost>,
}

/// A script that the host remembers between visits, until it asks what was learned about it.
pub(crate) struct Learning {
    pub key: [u8; 32],
    pub realm: usize,
    pub script: Rc<Script>,
}

const FUEL: i32 = 5_000;

/// When a script has run for too long.
#[derive(Clone, Copy)]
pub(crate) struct Deadline {
    pub at: Instant,
    pub limit: Duration,
    /// How much of it a script loses when the reader leaves its page.
    pub spare: Duration,
    /// How long this thread has worked, now and at the beginning.
    pub clock: fn() -> Option<Duration>,
    pub began: Option<Duration>,
}

impl Deadline {
    /// What the host did meanwhile doesn't count.
    pub fn later(self, by: Duration) -> Deadline {
        Deadline { at: self.at + by, limit: self.limit + by, ..self }
    }

    /// The work is looked at only when the time is up, because asking about it costs more.
    pub fn passed(&self) -> bool {
        let less = if LEAVING.get() { self.spare } else { Duration::ZERO };
        Instant::now() + less >= self.at && self.began.zip((self.clock)()).is_none_or(|(a, b)| b.saturating_sub(a) + less >= self.limit)
    }
}
/// A native function may take a hundred times longer than a turn of a loop, and one that asks the page about
/// its styles 50 µs. A hundred of them in a row is as much as whoever waits outside should wait for.
const NATIVE_FUEL: i32 = FUEL / 100;

thread_local!(static HURRY: Cell<bool> = const { Cell::new(false) });
thread_local!(static LEAVING: Cell<bool> = const { Cell::new(false) });

/// While the reader is leaving the page, its script gets a second in all and not the whole limit.
pub fn leaving(yes: bool) {
    LEAVING.set(yes);
}

/// A native function took long, so whoever waits for the script gets a turn soon and not after a hundred such calls.
pub fn hurry() {
    HURRY.set(true);
}
pub(crate) const MAX_FRAMES: usize = 9_000;
const MAX_STACK: usize = 1 << 20;
/// What a 16-bit register number can reach. The fast loop sees a frame as an array of exactly this many values, so no
/// register number needs a range check.
pub(crate) const WINDOW: usize = 1 << 16;
/// A mark in `Ic::shape`: a lexical variable of a script.
pub(crate) const LEX: u32 = NONE - 1;

impl Vm {
    pub(crate) fn empty_frame() -> Frame {
        Frame {
            code: Rc::new(Code::default()),
            func: ObjId::NONE,
            base: 2,
            pc: 0,
            env: NONE,
            envs: 0,
            dst: 0,
            flags: F_ENTRY,
            realm: 0,
            gen_obj: ObjId::NONE,
            new_target: Value::UNDEFINED,
        }
    }

    /// Replaces the stack with one for `n` values. It starts as zeroed memory straight from the system, and `Value`
    /// has the layout of `u64`, so mapping one to the other in place uses no memory for the spare window.
    pub(crate) fn resize_stack(&mut self, n: usize) {
        let used = self.stack_end.min(n);
        let new = vec![0u64; n + WINDOW].into_iter().map(Value::from_bits).collect();
        let old = std::mem::replace(&mut self.stack, new);
        self.stack[..used].copy_from_slice(&old[..used]);
        self.stack_end = n;
    }

    // ----- calls -----

    /// Calls a function. The result is safe until the end of the current native function.
    pub fn call(&mut self, f: Value, this: Value, args: &[Value]) -> JsResult {
        let at = self.push_call(f, this, args)?;
        self.invoke(at, args.len(), Value::UNDEFINED)
    }
    /// Calls a function that native code runs many times, e.g. for every element of an array. A plain script function
    /// is checked once, and then a call is only a new frame.
    pub(crate) fn call_back<const N: usize>(&mut self, c: &mut Callback, args: [Value; N]) -> JsResult {
        if matches!(c.state, Prepared::Unknown) {
            c.state = self.prepare(c.f, c.this);
        }
        let at = self.top;
        let base = at + 2;
        let ready = match &c.state {
            Prepared::Ready { code, .. } => {
                self.frames.len() < MAX_FRAMES && base + N.max(code.nregs as usize) < self.stack_end
            }
            _ => false,
        };
        let Prepared::Ready { code, func, env, realm, this } = &c.state else {
            return self.call(c.f, c.this, &args);
        };
        if !ready {
            return self.call(c.f, c.this, &args);
        }
        self.guard()?;
        self.stack[at] = c.f;
        self.stack[at + 1] = *this;
        self.stack[base..base + N].copy_from_slice(&args);
        let old = self.realm;
        let frame = Frame {
            code: code.clone(),
            func: *func,
            base,
            pc: 0,
            env: *env,
            envs: 0,
            dst: 0,
            flags: c.flags,
            realm: *realm,
            gen_obj: ObjId::NONE,
            new_target: Value::UNDEFINED,
        };
        self.open_frame(frame, N);
        let r = self.interpret();
        self.top = at;
        self.realm = old;
        let (Ok(v) | Err(Throw(v))) = r;
        self.heap.temp.push(v);
        r
    }
    /// Calls the function for element `v` of the array, and then for as many next ones as need nothing from the native
    /// function in between. Returns the last element that got its turn and the result for it; `run.i` is its number.
    pub(crate) fn call_run(&mut self, c: &mut Callback, v: Value, run: &mut Run) -> JsResult<(Value, Value)> {
        // The element lies under the call, where the collector sees it.
        let at = self.top;
        self.reserve(at + 1)?;
        self.stack[at] = v;
        self.top += 1;
        self.runs.push(*run);
        c.flags = F_ENTRY | F_RUN;
        let r = self.call_back(c, [v, Value::int(run.i as i32), run.array.into()]);
        self.top = at;
        if let Some(done) = self.runs.pop() {
            *run = done;
        }
        let v = self.stack[at];
        self.heap.temp.push(v);
        Ok((v, r?))
    }
    fn prepare(&mut self, f: Value, this: Value) -> Prepared {
        let Some(func) = f.as_obj() else { return Prepared::Never };
        let Kind::Function(c) = &self.heap.objs[func.0].kind else { return Prepared::Never };
        let (tpl, env, realm) = (c.tpl.clone(), c.env, c.realm);
        match self.code_of(&tpl) {
            Ok(code) if code.plain && (code.strict || this.is_object() || this.is_nullish()) => {
                let own = code.strict || this.is_object();
                let this = if own { this } else { self.realms[realm as usize].global.into() };
                Prepared::Ready { code, func, env, realm, this }
            }
            _ => Prepared::Never,
        }
    }
    /// The operator `new` with the given `new.target`.
    pub fn construct(&mut self, f: ObjId, args: &[Value], new_target: ObjId) -> JsResult<ObjId> {
        let at = self.push_call(Value::obj(f), Value::EMPTY, args)?;
        let v = self.invoke(at, args.len(), Value::obj(new_target))?;
        v.as_obj().ok_or_else(|| self.type_error("Constructor did not return an object"))
    }
    pub(crate) fn push_call(&mut self, f: Value, this: Value, args: &[Value]) -> JsResult<usize> {
        let at = self.top;
        self.reserve(at + 2 + args.len())?;
        self.stack[at] = f;
        self.stack[at + 1] = this;
        self.stack[at + 2..at + 2 + args.len()].copy_from_slice(args);
        Ok(at)
    }
    pub(crate) fn reserve(&mut self, n: usize) -> JsResult<()> {
        if n > self.stack_end {
            if n > MAX_STACK {
                return Err(self.range_error("Maximum call stack size exceeded"));
            }
            self.resize_stack((n * 2).clamp(1024, MAX_STACK));
        }
        Ok(())
    }
    pub(crate) fn guard(&mut self) -> JsResult<()> {
        if stack_addr() < self.stack_limit {
            return Err(self.range_error("Maximum call stack size exceeded"));
        }
        Ok(())
    }
    /// Calls what lies on the stack from `at`: the function, `this`, arguments.
    pub(crate) fn invoke(&mut self, at: usize, argc: usize, nt: Value) -> JsResult {
        self.guard()?;
        let (top, realm) = (self.top, self.realm);
        let r = self.enter(at, argc, nt, 0, F_ENTRY).and_then(|v| match v {
            Some(v) => Ok(v),
            None => self.interpret(),
        });
        self.top = top;
        self.realm = realm;
        let (Ok(v) | Err(Throw(v))) = r;
        self.heap.temp.push(v);
        r
    }

    /// Starts a call that needs nothing but a frame. `false`: this one needs more, and nothing has changed.
    #[inline]
    pub(crate) fn enter_plain(&mut self, at: usize, argc: usize, dst: R, flags: u8) -> bool {
        let Some(func) = self.stack[at].as_obj() else { return false };
        let Kind::Function(c) = &self.heap.objs[func.0].kind else { return false };
        let (env, realm) = (c.env, c.realm);
        let code = match &*c.tpl.code.borrow() {
            Some(x) if x.plain || x.loose_args => x.clone(),
            _ => return false,
        };
        let mut base = at + 2;
        let moved = if code.loose_args { argc + 2 } else { 0 };
        if self.frames.len() >= MAX_FRAMES || base + moved + argc.max(code.nregs as usize) >= self.stack_end {
            return false;
        }
        let this = self.stack[at + 1];
        if !code.strict && !this.is_object() {
            if !this.is_nullish() {
                return false;
            }
            self.stack[at + 1] = Value::obj(self.realms[realm as usize].global);
        }
        code.used.set(self.heap.gc_count);
        let new_target = Value::UNDEFINED;
        if moved > 0 {
            base = self.move_frame(base, argc, code.nparams as usize);
        }
        let count = code.args_reg;
        self.open_frame(Frame { code, func, base, pc: 0, env, envs: 0, dst, flags, realm, gen_obj: ObjId::NONE, new_target }, argc);
        if let Some(r) = count {
            self.stack[base + r as usize] = Value::int(argc as i32);
        }
        true
    }
    /// Begins a call. `None`: we entered a new JS frame. `Some`: a native function has already run.
    pub(crate) fn enter(&mut self, at: usize, argc: usize, nt: Value, dst: R, flags: u8) -> JsResult<Option<Value>> {
        if nt.is_undefined() && self.enter_plain(at, argc, dst, flags) {
            return Ok(None);
        }
        self.enter_other(at, argc, nt, dst, flags)
    }
    /// The same for what `enter_plain` refused.
    pub(crate) fn enter_other(&mut self, at: usize, mut argc: usize, nt: Value, dst: R, flags: u8) -> JsResult<Option<Value>> {
        let ctor = !nt.is_undefined();
        for _ in 0..1000 {
            let f = self.stack[at];
            let Some(fo) = f.as_obj() else { return Err(self.not_callable(f, ctor)) };
            match &self.heap.objs[fo.0].kind {
                Kind::Function(c) => {
                    let (tpl, env, fields, realm) = (c.tpl.clone(), c.env, c.fields, c.realm);
                    if ctor && !is_ctor_kind(&tpl) {
                        return Err(self.not_callable(f, true));
                    }
                    if !ctor && tpl.is_class {
                        let name = self.key_text(tpl.name);
                        // The error comes from the realm of the class, not of the caller.
                        let old = std::mem::replace(&mut self.realm, realm as usize);
                        let e = self.type_error(&format!("Class constructor {name} cannot be invoked without 'new'"));
                        self.realm = old;
                        return Err(e);
                    }
                    let code = self.code_of(&tpl)?;
                    let base = at + 2;
                    if self.frames.len() >= MAX_FRAMES {
                        return Err(self.range_error("Maximum call stack size exceeded"));
                    }
                    let moved = if code.loose_args { argc + 2 } else { 0 };
                    self.reserve(base + moved + (code.nregs as usize).max(argc) + 1)?;
                    if ctor {
                        if code.derived {
                            self.stack[at + 1] = Value::EMPTY;
                        } else {
                            let shape = self.instance_shape(&code, nt)?;
                            let o = self.heap.new_obj_shaped(shape, Slots::None, Kind::Ordinary);
                            self.stack[at + 1] = Value::obj(o);
                            if !fields.is_none() {
                                let top = std::mem::replace(&mut self.top, base + argc);
                                let r = self.call(Value::obj(fields), Value::obj(o), &[]);
                                self.top = top;
                                r?;
                            }
                        }
                    } else if !code.strict && !self.stack[at + 1].is_object() {
                        self.stack[at + 1] = self.sloppy_this(self.stack[at + 1], realm);
                    }
                    self.push_frame(code, fo, base, argc, env, nt, dst, flags | if ctor { F_CTOR } else { 0 }, realm);
                    return Ok(None);
                }
                Kind::Native(n) => {
                    let n = *n;
                    if ctor && !n.ctor {
                        return Err(self.not_callable(f, true));
                    }
                    let realm = self.native_realm(&n, at);
                    return self.call_native(n.f, realm, fo, at, argc, nt).map(Some);
                }
                Kind::HostFn(h) => {
                    let (g, n) = (h.f.clone(), h.n);
                    if ctor && !n.ctor {
                        return Err(self.not_callable(f, true));
                    }
                    return self.call_native(|vm, a| g(vm, a), n.realm, fo, at, argc, nt).map(Some);
                }
                Kind::Bound(b) => {
                    let (target, this, extra) = (b.target, b.this, b.args.clone());
                    let k = extra.len();
                    self.reserve(at + 2 + argc + k)?;
                    self.stack.copy_within(at + 2..at + 2 + argc, at + 2 + k);
                    self.stack[at + 2..at + 2 + k].copy_from_slice(&extra);
                    argc += k;
                    self.stack[at] = Value::obj(target);
                    self.stack[at + 1] = this;
                    if ctor && nt == f {
                        // `new.target` of a bound function is its target.
                        return self.enter(at, argc, Value::obj(target), dst, flags);
                    }
                }
                Kind::Proxy(p) => {
                    if !(if ctor { p.ctor } else { p.callable }) {
                        return Err(self.not_callable(f, ctor));
                    }
                    let args = self.stack[at + 2..at + 2 + argc].to_vec();
                    let this = self.stack[at + 1];
                    let top = std::mem::replace(&mut self.top, at + 2 + argc);
                    let r = self.proxy_call(fo, this, args, nt);
                    self.top = top;
                    return r.map(Some);
                }
                _ => return Err(self.not_callable(f, ctor)),
            }
        }
        Err(self.range_error("Maximum call stack size exceeded"))
    }
    /// The hidden class of a new instance. The constructor remembers the last one until the next collection.
    #[inline]
    fn instance_shape(&mut self, code: &Code, nt: Value) -> JsResult<u32> {
        if let Some(f) = nt.as_obj()
            && let ob = &self.heap.objs[f.0]
            && matches!(ob.kind, Kind::Function(_))
            && let Some((slot, _)) = self.heap.find(ob.shape, atoms::prototype)
            && let Some(proto) = ob.slots[slot as usize].as_obj()
        {
            if let Some((gc, p, shape)) = code.instance.get()
                && gc == self.heap.gc_count
                && p == proto
            {
                return Ok(shape);
            }
            let shape = self.heap.root_shape(proto);
            code.instance.set(Some((self.heap.gc_count, proto, shape)));
            return Ok(shape);
        }
        let proto = self.proto_from_ctor(nt, I::ObjectProto)?;
        Ok(self.heap.root_shape(proto))
    }
    /// The realm in which a native function should work. A method of a node from another frame needs the document of
    /// that frame.
    #[inline]
    pub(crate) fn native_realm(&self, n: &Native, at: usize) -> u16 {
        if !n.host || self.realms.len() == 1 {
            return n.realm;
        }
        self.stack[at + 1].as_obj().and_then(|o| self.home_realm(o)).map_or(n.realm, |r| r as u16)
    }
    /// The realm of a host object.
    pub(crate) fn home_realm(&self, o: ObjId) -> Option<usize> {
        match &self.heap.objs[o.0].kind {
            Kind::Foreign(tag, _) => Some((tag >> 8) as usize),
            Kind::Host(h) => Some(h.realm as usize),
            _ => None,
        }
    }
    pub(crate) fn call_native(
        &mut self,
        f: impl Fn(&mut Vm, Args) -> JsResult,
        realm: u16,
        callee: ObjId,
        at: usize,
        argc: usize,
        new_target: Value,
    ) -> JsResult {
        self.guard()?;
        self.heap.fuel -= NATIVE_FUEL;
        let (top, old_realm, mark) = (self.top, self.realm, self.heap.temp.len());
        self.top = at + 2 + argc;
        self.realm = realm as usize;
        let caller = std::mem::replace(&mut self.caller, old_realm);
        let this = self.stack[at + 1];
        let r = f(self, Args { callee, this, new_target, base: at + 2, argc });
        self.caller = caller;
        self.top = top;
        self.realm = old_realm;
        self.heap.temp.truncate(mark);
        let (Ok(v) | Err(Throw(v))) = r;
        self.heap.temp.push(v);
        if HURRY.get() {
            HURRY.set(false);
            self.heap.fuel = 0;
        }
        r
    }
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn push_frame(
        &mut self,
        code: Rc<Code>,
        func: ObjId,
        mut base: usize,
        argc: usize,
        env: u32,
        new_target: Value,
        dst: R,
        flags: u8,
        realm: u16,
    ) {
        let np = code.nparams as usize;
        // The object `arguments` and the rest parameters are made before local variables take the place of excess
        // arguments.
        let mut extra = [None, None];
        if code.args_reg.is_some() || code.rest_reg.is_some() {
            if let (true, Some(r)) = (code.loose_args, code.args_reg) {
                base = self.move_frame(base, argc, np);
                extra[0] = Some((r, Value::int(argc as i32)));
            } else if let Some(r) = code.args_reg {
                extra[0] = Some((r, self.make_arguments(func, base, argc, code.strict, realm)));
            }
            if let Some(r) = code.rest_reg {
                let items = if argc > np { self.stack[base + np..base + argc].to_vec() } else { Vec::new() };
                extra[1] = Some((r, Value::obj(self.new_array_in(items, realm as usize))));
            }
        }
        self.open_frame(Frame { code, func, base, pc: 0, env, envs: 0, dst, flags, realm, gen_obj: ObjId::NONE, new_target }, argc);
        for (r, v) in extra.into_iter().flatten() {
            self.stack[base + r as usize] = v;
        }
    }
    /// Makes `f` the current frame and clears the registers that got no argument.
    #[inline(always)]
    pub(crate) fn open_frame(&mut self, f: Frame, argc: usize) {
        self.top = f.base + f.code.nregs as usize;
        self.stack[f.base + argc.min(f.code.nparams as usize)..self.top].fill(Value::UNDEFINED);
        self.realm = f.realm as usize;
        self.frames.push(std::mem::replace(&mut self.cur, f));
    }
    /// `arguments[i]` of the current function that has no such object. In a sloppy function it is the parameter itself.
    pub(crate) fn loose_arg(&self, argc: usize, i: usize) -> Value {
        let (f, code) = (&self.cur, &self.cur.code);
        if code.strict || i >= code.nparams as usize {
            return self.stack[f.base - 2 - argc + i];
        }
        match code.param_slots.get(i) {
            Some(&slot) if slot != u16::MAX => {
                self.heap.envs[self.heap.env_above(f.env, f.envs - 1)].vars[slot as usize]
            }
            _ => self.stack[f.base + i],
        }
    }
    /// The same for keys that are not the number of an argument: the object is made to answer.
    fn loose_arg_slow(&mut self, argc: usize, key: Value) -> JsResult {
        let (at, func, strict, realm) = (self.top, self.cur.func, self.cur.code.strict, self.cur.realm);
        self.reserve(at + argc)?;
        for i in 0..argc {
            self.stack[at + i] = self.loose_arg(argc, i);
        }
        let args = self.make_arguments(func, at, argc, strict, realm);
        self.heap.temp.push(args);
        self.get_elem(args, key)
    }
    /// The frame of a function with `Code::loose_args` begins after the arguments, with a copy of the function, `this`
    /// and parameters. Gives its base.
    #[inline]
    fn move_frame(&mut self, base: usize, argc: usize, nparams: usize) -> usize {
        self.stack.copy_within(base - 2..base + argc.min(nparams), base + argc);
        base + argc + 2
    }
    fn make_arguments(&mut self, func: ObjId, base: usize, argc: usize, strict: bool, realm: u16) -> Value {
        let elems = self.stack[base..base + argc].to_vec();
        let sloppy = !strict
            && matches!(&self.heap.objs[func.0].kind, Kind::Function(c) if c.tpl.func.simple);
        let data = ArgsData { elems, env: NONE, slots: Vec::new(), attrs: Vec::new() };
        let r = &mut self.realms[realm as usize];
        let callee = if sloppy {
            Value::obj(func)
        } else {
            if r.args_callee.is_none() {
                let t = Value::obj(r.intr[I::ThrowTypeError as usize]);
                r.args_callee = self.heap.new_obj(ObjId::NONE, Kind::Accessor(t, t));
            }
            Value::accessor(r.args_callee)
        };
        let fields = Slots::from(&[Value::int(argc as i32), Value::obj(r.intr[I::ArrayValues as usize]), callee][..]);
        let shape = r.args_shapes[usize::from(!sloppy)];
        Value::obj(self.heap.new_obj_shaped(shape, fields, Kind::Arguments(Box::new(data))))
    }
    fn sloppy_this(&mut self, this: Value, realm: u16) -> Value {
        if this.is_nullish() {
            return Value::obj(self.realms[realm as usize].global);
        }
        let old = std::mem::replace(&mut self.realm, realm as usize);
        let v = self.to_object(this).map_or(this, Value::obj);
        self.realm = old;
        v
    }
    pub(crate) fn code_of(&mut self, t: &Rc<Template>) -> JsResult<Rc<Code>> {
        if let Some(c) = &*t.code.borrow() {
            c.used.set(self.heap.gc_count);
            return Ok(c.clone());
        }
        let code = compiler::compile_function(&mut self.heap, t, self.stack_limit)
            .map_err(|e| self.compile_error(&t.script, e))?;
        code.used.set(self.heap.gc_count);
        self.heap.charge(code.bytes());
        *t.code.borrow_mut() = Some(code.clone());
        self.heap.keep_code(t);
        Ok(code)
    }

    // ----- the main loop -----

    /// Runs the current frame until the one returns with which the entry from Rust began.
    pub(crate) fn interpret(&mut self) -> JsResult {
        self.run_from(None)
    }
    /// Like `run`, but begins with throwing an exception at the place of suspension.
    pub(crate) fn run_from(&mut self, mut pending: Option<Throw>) -> JsResult {
        let mark = self.heap.temp.len();
        loop {
            let e = match pending.take() {
                Some(e) => e,
                None => {
                    // A short function often finishes without the main loop and its long preparations.
                    let r = match self.sprint(mark) {
                        Pause::Done(v) => Ok(v),
                        Pause::Threw(e) => Err(e),
                        Pause::Stuck | Pause::Moved => self.exec(mark),
                    };
                    match r {
                        Ok(v) => return Ok(v),
                        Err(e) => e,
                    }
                }
            };
            // We look for a handler of the exception in successive frames.
            loop {
                let pc = self.cur.pc.wrapping_sub(1);
                let found = if e.0.is_empty() {
                    None
                } else {
                    self.cur.code.handlers.iter().find(|h| h.start <= pc && pc < h.end).copied()
                };
                if let Some(h) = found {
                    while self.cur.envs > h.envs {
                        self.cur.env = self.heap.envs[self.cur.env].parent;
                        self.cur.envs -= 1;
                    }
                    self.stack[self.cur.base + h.reg as usize] = e.0;
                    self.cur.pc = h.target;
                    break;
                }
                let async_result = if e.0.is_empty() { self.abandon_gen() } else { self.frame_threw(e) };
                let entry = self.pop_frame();
                match async_result {
                    // An async function does not throw, it rejects its promise.
                    Some(v) if entry => return Ok(v),
                    Some(v) => {
                        let dst = self.last_dst;
                        self.stack[self.cur.base + dst as usize] = v;
                        break;
                    }
                    None if entry => return Err(e),
                    None => {}
                }
            }
        }
    }
    /// Takes a frame off; `true` when the result belongs to a caller from Rust.
    pub(crate) fn pop_frame(&mut self) -> bool {
        let f = self.frames.pop().expect("under every running frame lies the one that was current before");
        let f = std::mem::replace(&mut self.cur, f);
        self.last_dst = f.dst;
        self.realm = self.cur.realm as usize;
        self.top = self.cur.base + self.cur.code.nregs as usize;
        f.flags & F_ENTRY != 0
    }
    /// The distance between trial collections: dense at the beginning, then ever sparser, so that long tests also end.
    fn stress_gap(&mut self) -> i32 {
        self.gc_gap += 1;
        5 + (self.gc_gap / 100) as i32
    }
    /// A safepoint: garbage collection, the limit of time and interruption from outside.
    #[cold]
    pub(crate) fn safepoint(&mut self) -> JsResult<()> {
        self.heap.fuel = if self.gc_stress { self.stress_gap() } else { FUEL };
        self.collect_if_due();
        if self.heap.over(0) {
            // Before the script is stopped for its memory, it is known how much of that is garbage.
            self.collect_garbage();
            // With almost nothing freed, the script would go on in ever smaller steps from one collection to the next.
            if self.heap.over(1) {
                return Err(Throw(Value::EMPTY));
            }
        }
        self.check_limits()
    }
    /// The rest of a safepoint: time, memory and interruption. The host calls it between slow steps of a function of its own.
    pub fn check_limits(&mut self) -> JsResult<()> {
        self.heap.fuel = self.heap.fuel.max(if self.gc_stress { 5 } else { FUEL });
        // The time the host takes for itself is not the script's fault.
        if let Some(began) = self.deadline.map(|_| Instant::now())
            && self.heap.pause.is_some_and(|f| f())
        {
            self.deadline = self.deadline.map(|d| d.later(began.elapsed()));
        }
        let late = self.deadline.is_some_and(|d| d.passed());
        if late || self.interrupt.load(Ordering::Relaxed) || self.heap.over(0) {
            return Err(self.stop());
        }
        Ok(())
    }
    /// A page may take a function from the window of a frame and call it on an object of its own window, and in other browsers
    /// that works for everything the browser itself provides. Every window runs our files anew, so their classes have to share
    /// their private names. (YouTube changes its address with `replaceState` from a frame.)
    #[cold]
    fn shared_name(&mut self, file: String, at: u32, name: Option<StrId>) -> Value {
        let name = name.map(|n| self.heap.atom_of(n));
        if let Some(&s) = self.names.get(&(file.clone(), at, name)) {
            return Value::sym(s);
        }
        let v = self.heap.new_symbol(name, true, false);
        self.names
            .insert((file, at, name), v.as_sym().unwrap_or(crate::heap::NONE));
        v
    }
    #[cold]
    pub(crate) fn stop(&mut self) -> Throw {
        self.stopped = self.capture_trace(None);
        Throw(Value::EMPTY)
    }
    /// Called in loops of native functions, so that they can be interrupted.
    #[inline]
    pub(crate) fn tick(&mut self) -> JsResult<()> {
        self.heap.fuel -= 1;
        if self.heap.fuel < 0 { self.safepoint() } else { Ok(()) }
    }
    /// The next step of the collector, if it is time for one. The host calls it between jobs: a short job without loops
    /// and calls meets no safepoint, so a page made only of such jobs would never give memory back.
    pub fn collect_if_due(&mut self) {
        if self.heap.is_due() || self.gc_stress {
            self.collect_step();
        }
    }
    /// A step of a collection, a new one if none is in progress.
    pub fn collect_step(&mut self) {
        let start = Instant::now();
        let mut size = self.heap.step_size();
        if self.gc_stress {
            self.heap.until = None;
            // Every size, from a single object to everything.
            size = [1, 1, 200, 5_000, 100_000, 100_000, 100_000, usize::MAX][self.gc_gap as usize % 8];
        }
        if !self.heap.sweep_step(size) {
            self.mark_step(size);
        }
        let took = start.elapsed();
        self.heap.spent += took;
        self.heap.longest_pause = self.heap.longest_pause.max(took);
    }
    /// A whole collection on demand.
    pub fn collect_garbage(&mut self) {
        self.heap.forget_marking();
        self.heap.until = None;
        self.mark_step(usize::MAX);
        while self.heap.sweep_step(usize::MAX) {}
    }
    fn mark_step(&mut self, size: usize) {
        let Vm {
            heap, stack, top, frames, cur, realm, realms, jobs, modules, handles, weak, rejections, symbols, names, kept, learning, wasm, ..
        } = self;
        let marks = std::cell::RefCell::new(rf_wasm::Marks::default());
        let roots = |m: &mut Marker, h: &Heap| {
            if let Some(w) = &wasm {
                *marks.borrow_mut() = rf_wasm::Marks::default();
                w.trace_roots(m, h, &mut marks.borrow_mut());
            }
            let top = frames.iter().map(|f| f.base + f.code.nregs as usize).max().unwrap_or(0).max(*top);
            m.values(&stack[..top]);
            for f in frames.iter().chain([&*cur]) {
                f.code.trace(m, h);
                m.obj(f.func);
                m.obj(f.gen_obj);
                m.env(f.env, h);
                m.value(f.new_target);
            }
            for f in frames.iter().chain([&*cur]) {
                m.realm(f.realm as usize);
            }
            m.realm(*realm);
            realms.iter().enumerate().filter(|r| r.1.pinned).for_each(|r| m.realm(r.0));
            for j in jobs.iter() {
                match j {
                    Job::Reaction { reaction, value, .. } => {
                        reaction.trace(m);
                        m.value(*value);
                    }
                    Job::Thenable { promise, thenable, then } => {
                        m.obj(*promise);
                        m.value(*thenable);
                        m.value(*then);
                    }
                    Job::Call { func, args } => {
                        m.value(*func);
                        m.values(args);
                    }
                }
            }
            handles.borrow().vals.iter().for_each(|v| m.value(v.0));
            rejections.iter().for_each(|&o| m.obj(o));
            kept.keys().for_each(|&v| m.value(v));
            for (s, &y) in symbols.iter() {
                m.str(s.0);
                m.str(y);
            }
            names.values().for_each(|&y| m.str(y));
            learning.iter().for_each(|l| l.script.trace(m));
        };
        let more = |m: &mut Marker, h: &Heap| {
            if let Some(w) = &wasm {
                w.trace(m, h, &mut marks.borrow_mut());
            }
            for (i, r) in realms.iter().enumerate().filter(|r| !r.1.is_dead()) {
                if m.has_realm(i) {
                    r.trace(m, h);
                    modules.iter().filter(|x| x.realm == i).for_each(|x| x.trace(m, h));
                    r.host.iter().for_each(|x| x.trace(m));
                }
            }
        };
        let Some(done) = heap.mark_step(size, &roots, &more) else { return };
        if let Some(w) = wasm {
            w.swept(&marks.borrow());
        }
        for v in weak.borrow_mut().vals.iter_mut() {
            if !heap.is_marked(v.0) {
                *v = (Value::UNDEFINED, v.1);
            }
        }
        for (i, r) in realms.iter_mut().enumerate().filter(|r| !r.1.is_dead()) {
            if done.realms.get(i) == Some(&true) {
                r.host.iter().for_each(|h| h.swept(&|o| heap.is_marked(o.into())));
            } else {
                modules.iter_mut().filter(|x| x.realm == i).for_each(|x| x.kill());
                *r = Realm::dead();
                learning.retain(|l| l.realm != i);
            }
        }
        for r in done.registries {
            if let Kind::Registry(d) = &mut self.heap.objs[r.0].kind
                && !d.queued
            {
                d.queued = true;
                let f = self.intr(I::RegistryCleanup);
                self.jobs.push_back(Job::Call { func: Value::obj(f), args: vec![Value::obj(r)] });
            }
        }
        // Deep recursion is over, so its pages go back to the system.
        if self.stack_end > 1 << 14 && self.stack_end > self.top * 8 {
            self.resize_stack(self.top.max(1024) * 2);
        }
    }

    fn exec(&mut self, mark: usize) -> JsResult {
        'frame: loop {
            let mut code = self.cur.code.clone();
            let mut base = self.cur.base;
            let mut pc = self.cur.pc as usize;
            macro_rules! r {
                ($i:expr) => {
                    self.stack[base + $i as usize]
                };
            }
            // Entering a function: a new frame or the finished result of a native function.
            macro_rules! call {
                ($at:expr, $argc:expr, $nt:expr, $dst:expr) => {{
                    self.heap.temp.truncate(mark);
                    self.heap.fuel -= 1;
                    if self.heap.fuel < 0 {
                        self.safepoint()?;
                    }
                    match self.enter($at, $argc, $nt, $dst, 0)? {
                        Some(v) => r!($dst) = v,
                        None => continue 'frame,
                    }
                }};
            }
            // Reading a property with the memory of the place; a getter gets an ordinary frame.
            macro_rules! get_prop {
                ($dst:expr, $v:expr, $ic:expr) => {{
                    let x = self.heap.recall($v, $ic);
                    if x.is_empty() {
                        r!($dst) = self.get_prop_ic($v, $ic)?;
                    } else if let Some(a) = x.as_accessor() {
                        match self.heap.objs[a.0].kind {
                            Kind::Accessor(g, _) if !g.is_undefined() => {
                                let at = self.push_call(g, $v, &[])?;
                                call!(at, 0, Value::UNDEFINED, $dst);
                            }
                            _ => r!($dst) = Value::UNDEFINED,
                        }
                    } else {
                        r!($dst) = x;
                    }
                }};
            }
            loop {
                // Simple operations run in a loop of their own, which stops at the first one that needs this loop.
                self.cur.pc = pc as u32;
                match self.sprint(mark) {
                    Pause::Stuck => {}
                    Pause::Moved => {
                        code = self.cur.code.clone();
                        base = self.cur.base;
                    }
                    Pause::Done(v) => return Ok(v),
                    Pause::Threw(e) => return Err(e),
                }
                pc = self.cur.pc as usize;
                let op = code.ops[pc];
                pc += 1;
                self.cur.pc = pc as u32;
                match op {
                    Op::LoadThis { .. } => return Err(self.this_error()),
                    Op::CheckInit { .. } | Op::LoadEnv { .. } => return Err(self.tdz_error()),
                    Op::StoreEnvChecked { src, depth, slot } => {
                        let e = self.env_at(depth);
                        let v = &mut self.heap.envs[e].vars[slot as usize];
                        if v.is_empty() {
                            return Err(self.tdz_error());
                        }
                        *v = r!(src);
                    }
                    Op::LoadImport { dst, depth, slot } => {
                        let mut v = self.heap.envs[self.env_at(depth)].vars[slot as usize];
                        if let Some(c) = v.as_accessor()
                            && let Kind::ImportCell { env, slot } = self.heap.objs[c.0].kind
                        {
                            v = self.heap.envs[env].vars[slot as usize];
                        }
                        if v.is_empty() {
                            return Err(self.tdz_error());
                        }
                        r!(dst) = v;
                    }
                    Op::PushWith { obj } => {
                        let o = self.to_object(r!(obj))?;
                        self.cur.env = self.heap.new_env(self.cur.env, Slots::One([Value::obj(o)]));
                        self.cur.envs += 1;
                    }
                    Op::PushVarObj => {
                        let o = self.heap.new_obj(ObjId::NONE, Kind::VarObj);
                        self.cur.env = self.heap.new_env(self.cur.env, Slots::One([Value::obj(o)]));
                        self.cur.envs += 1;
                    }
                    Op::WithHas { dst, depth, k } => {
                        let key = self.const_key(&code, k as u32);
                        let v = self.heap.envs[self.env_at(depth)].vars[0];
                        r!(dst) = if self.with_has(v, key)? { v } else { Value::UNDEFINED };
                    }
                    Op::WithCheck { obj, k } => {
                        let key = self.const_key(&code, k as u32);
                        if let Some(o) = r!(obj).as_obj()
                            && !matches!(self.heap.objs[o.0].kind, Kind::VarObj)
                            && !self.has_property(o, key)?
                            && code.strict
                        {
                            return Err(self.not_defined(key));
                        }
                    }
                    Op::HideVarObj { r } => {
                        if let Some(o) = r!(r).as_obj()
                            && matches!(self.heap.objs[o.0].kind, Kind::VarObj)
                        {
                            r!(r) = Value::UNDEFINED;
                        }
                    }
                    Op::LoadGlobal { dst, ic } => {
                        let ic = &code.ics[ic as usize];
                        r!(dst) = self.load_global(ic, false)?;
                    }
                    Op::LoadGlobalTypeof { dst, ic } => {
                        let ic = &code.ics[ic as usize];
                        r!(dst) = self.load_global(ic, true)?;
                    }
                    Op::StoreGlobal { src, ic } => self.store_global(&code.ics[ic as usize], r!(src), code.strict)?,
                    Op::LoadGlobalK { typeof_, dst, k } => {
                        let ic = Cell::new(Ic::new(self.const_key(&code, k)));
                        r!(dst) = self.load_global(&ic, typeof_)?;
                    }
                    Op::StoreGlobalK { src, k } => {
                        let ic = Cell::new(Ic::new(self.const_key(&code, k)));
                        self.store_global(&ic, r!(src), code.strict)?;
                    }
                    Op::HasGlobal { dst, k } => {
                        let key = self.const_key(&code, k);
                        let realm = &self.realms[self.realm];
                        let has = realm.lex.contains_key(&key) || {
                            let g = realm.global;
                            self.has_property(g, key)?
                        };
                        r!(dst) = Value::bool(has);
                    }
                    Op::StoreGlobalStrict { src, had, ic } => {
                        let ic = &code.ics[ic as usize];
                        if r!(had) == Value::FALSE {
                            return Err(self.not_defined(ic.get().key));
                        }
                        self.store_global(ic, r!(src), true)?;
                    }
                    Op::InitGlobalLex { src, k } => {
                        let key = self.const_key(&code, k);
                        let v = r!(src);
                        let realm = &mut self.realms[self.realm];
                        if let Some(&i) = realm.lex.get(&key) {
                            realm.lex_vals[i as usize].value = v;
                        }
                    }
                    Op::DeclGlobals => self.declare_globals(&code)?,
                    Op::DefGlobalFn { src, k } => {
                        let key = self.const_key(&code, k);
                        self.define_global_fn(key, r!(src))?;
                    }
                    Op::DeclEvalVar { k } => {
                        let key = self.const_key(&code, k);
                        self.declare_eval_var(key);
                    }
                    Op::DeleteName { dst, k } => {
                        let key = self.const_key(&code, k);
                        let realm = &self.realms[self.realm];
                        let ok = !realm.lex.contains_key(&key) && {
                            let g = realm.global;
                            self.delete(g, key)?
                        };
                        r!(dst) = Value::bool(ok);
                    }
                    Op::ThrowConst => return Err(self.type_error("Assignment to constant variable.")),
                    Op::ThrowError { kind, k } => {
                        let v = code.consts[k as usize];
                        let msg = match v.as_str() {
                            Some(s) => format!("Identifier '{}' has already been declared", self.heap.peek(s).to_utf8()),
                            None => "Invalid left-hand side in assignment".into(),
                        };
                        return Err(self.error(kind, &msg));
                    }

                    Op::GetLength { dst, obj, ic } | Op::GetProp { dst, obj, ic } => {
                        let v = r!(obj);
                        get_prop!(dst, v, &code.ics[ic as usize]);
                    }
                    Op::SetProp { obj, val, ic } => self.set_prop_ic(r!(obj), r!(val), &code.ics[ic as usize], code.strict)?,
                    Op::GetArg { dst, args, key } => {
                        let argc = r!(args).as_int().unwrap_or(0) as usize;
                        r!(dst) = self.loose_arg_slow(argc, r!(key))?;
                    }
                    Op::GetElem { dst, obj, key } => r!(dst) = self.get_elem(r!(obj), r!(key))?,
                    Op::SetElem { obj, key, val } => self.set_elem(r!(obj), r!(key), r!(val), code.strict)?,
                    Op::GetSuper { dst, this, key } => {
                        let t = r!(this);
                        let home = self.home_proto()?;
                        let key = self.to_key(r!(key))?;
                        r!(dst) = match home {
                            Some(p) => self.get_from(p, key, t)?,
                            None => return Err(self.nullish_error(Value::NULL, key, "read")),
                        };
                    }
                    Op::SetSuper { this, key, val } => {
                        let (t, v) = (r!(this), r!(val));
                        let home = self.home_proto()?;
                        let key = self.to_key(r!(key))?;
                        let ok = match home {
                            Some(p) => self.set_on(p, key, v, t)?,
                            None => return Err(self.nullish_error(Value::NULL, key, "set")),
                        };
                        if !ok && code.strict {
                            return Err(self.readonly_error(t, key));
                        }
                    }
                    Op::GetPrivate { dst, obj, key } => r!(dst) = self.get_private(r!(obj), r!(key))?,
                    Op::SetPrivate { obj, key, val } => self.set_private(r!(obj), r!(key), r!(val))?,
                    Op::HasPrivate { dst, obj, key } => {
                        let Some(o) = r!(obj).as_obj() else {
                            return Err(self.type_error("Cannot use 'in' operator to search for a private field in a non-object"));
                        };
                        let key = PropKey(r!(key).as_sym().unwrap_or(0));
                        let shape = self.heap.objs[o.0].shape;
                        r!(dst) = Value::bool(self.heap.find(shape, key).is_some());
                    }
                    Op::DefPrivate { kind, obj, key, val } => self.def_private(kind, r!(obj), r!(key), r!(val))?,
                    Op::NewPrivate { dst, k } => {
                        let desc = code.consts[k as usize].as_str();
                        let own = match &self.heap.objs[self.cur.func.0].kind {
                            Kind::Function(c) if c.tpl.script.name.starts_with(crate::INTERNAL) => {
                                Some(c.tpl.script.name.clone())
                            }
                            _ => None,
                        };
                        r!(dst) = match own {
                            Some(file) => {
                                self.shared_name(file, code.position(pc as u32 - 1), desc)
                            }
                            None => self.heap.new_symbol(desc, true, false),
                        };
                    }
                    Op::Delete { dst, obj, key } => {
                        let o = r!(obj);
                        if o.is_nullish() {
                            return Err(self.type_error("Cannot convert undefined or null to object"));
                        }
                        let key = self.to_key(r!(key))?;
                        let o = self.to_object(o)?;
                        let ok = self.delete(o, key)?;
                        if !ok && code.strict {
                            let k = self.key_text(key);
                            let t = self.brief(Value::obj(o));
                            return Err(self.type_error(&format!("Cannot delete property '{k}' of {t}")));
                        }
                        r!(dst) = Value::bool(ok);
                    }
                    Op::DeleteSuper => {
                        return Err(self.error(ErrKind::Reference, "Unsupported reference to 'super'"));
                    }
                    Op::ToKey { dst, src } => {
                        let v = r!(src);
                        if !(v.is_int() || v.is_string() || v.is_symbol()) {
                            let k = self.to_key(v)?;
                            r!(dst) = self.heap.key_value(k);
                        } else {
                            r!(dst) = v;
                        }
                    }

                    Op::Add { dst, a, b } => r!(dst) = self.add_slow(r!(a), r!(b))?,
                    Op::Sub { dst, a, b } => r!(dst) = self.arith_slow(crate::ops::Bin::Sub, r!(a), r!(b))?,
                    Op::Mul { dst, a, b } => r!(dst) = self.arith_slow(crate::ops::Bin::Mul, r!(a), r!(b))?,
                    Op::MulI { dst, a, i } => r!(dst) = self.arith_slow(crate::ops::Bin::Mul, r!(a), Value::int(i as i32))?,
                    Op::ModI { dst, a, i } => r!(dst) = self.arith_slow(crate::ops::Bin::Mod, r!(a), Value::int(i as i32))?,
                    Op::AddI { dst, a, i } => r!(dst) = self.add_slow(r!(a), Value::int(i as i32))?,
                    Op::SubI { dst, a, i } => r!(dst) = self.arith_slow(crate::ops::Bin::Sub, r!(a), Value::int(i as i32))?,
                    Op::Div { dst, a, b } => r!(dst) = self.arith_slow(crate::ops::Bin::Div, r!(a), r!(b))?,
                    Op::Mod { dst, a, b } => r!(dst) = self.arith_slow(crate::ops::Bin::Mod, r!(a), r!(b))?,
                    Op::Exp { dst, a, b } => r!(dst) = self.arith_slow(crate::ops::Bin::Exp, r!(a), r!(b))?,
                    Op::BitAnd { dst, a, b } => r!(dst) = self.bit_op(r!(a), r!(b), crate::ops::Bit::And)?,
                    Op::BitOr { dst, a, b } => r!(dst) = self.bit_op(r!(a), r!(b), crate::ops::Bit::Or)?,
                    Op::BitXor { dst, a, b } => r!(dst) = self.bit_op(r!(a), r!(b), crate::ops::Bit::Xor)?,
                    Op::Shl { dst, a, b } => r!(dst) = self.bit_op(r!(a), r!(b), crate::ops::Bit::Shl)?,
                    Op::Sar { dst, a, b } => r!(dst) = self.bit_op(r!(a), r!(b), crate::ops::Bit::Sar)?,
                    Op::Shr { dst, a, b } => r!(dst) = self.bit_op(r!(a), r!(b), crate::ops::Bit::Shr)?,
                    Op::BitAndI { dst, a, i } => r!(dst) = self.bit_op(r!(a), Value::int(i as i32), crate::ops::Bit::And)?,
                    Op::BitOrI { dst, a, i } => r!(dst) = self.bit_op(r!(a), Value::int(i as i32), crate::ops::Bit::Or)?,
                    Op::ShlI { dst, a, i } => r!(dst) = self.bit_op(r!(a), Value::int(i as i32), crate::ops::Bit::Shl)?,
                    Op::SarI { dst, a, i } => r!(dst) = self.bit_op(r!(a), Value::int(i as i32), crate::ops::Bit::Sar)?,
                    Op::ShrI { dst, a, i } => r!(dst) = self.bit_op(r!(a), Value::int(i as i32), crate::ops::Bit::Shr)?,
                    Op::Cmp { op, dst, a, b } => r!(dst) = Value::bool(self.compare(op, r!(a), r!(b))?),
                    Op::CmpJump { op, a, .. } | Op::CmpJumpI { op, a, .. } => {
                        let b = match code.ops[pc - 1] {
                            Op::CmpJump { b, .. } => r!(b),
                            Op::CmpJumpI { i, .. } => Value::int(i as i32),
                            _ => continue,
                        };
                        // The next operation is the jump to take.
                        if !self.compare(op, r!(a), b)? {
                            pc += 1;
                        }
                    }
                    Op::New { base: b, .. } if !self.is_constructor(r!(b)) => return Err(self.not_callable(r!(b), true)),
                    // The fast loop stops at a jump back or a call only when it is time for a safepoint.
                    Op::Call { .. }
                    | Op::New { .. }
                    | Op::Jump { .. }
                    | Op::JumpIf { .. }
                    | Op::JumpIfNot { .. }
                    | Op::JumpNullish { .. }
                    | Op::JumpNotNullish { .. }
                    | Op::JumpUndef { .. }
                    | Op::JumpNotUndef { .. } => {
                        self.safepoint()?;
                        pc -= 1;
                    }
                    Op::InstanceOf { dst, a, b } => r!(dst) = Value::bool(self.instance_of(r!(a), r!(b))?),
                    Op::In { dst, a, b } => {
                        let Some(o) = r!(b).as_obj() else {
                            let (k, t) = (self.brief(r!(a)), self.brief(r!(b)));
                            return Err(self.type_error(&format!("Cannot use 'in' operator to search for '{k}' in {t}")));
                        };
                        let key = self.to_key(r!(a))?;
                        r!(dst) = Value::bool(self.has_property(o, key)?);
                    }
                    Op::Neg { dst, src } => r!(dst) = self.negate(r!(src))?,
                    Op::ToNumber { dst, src } => r!(dst) = Value::num(self.to_number(r!(src))?),
                    Op::ToNumeric { dst, src } => r!(dst) = self.to_numeric(r!(src))?,
                    Op::Inc { dst, src } => r!(dst) = self.step(r!(src), 1)?,
                    Op::Dec { dst, src } => r!(dst) = self.step(r!(src), -1)?,
                    Op::BitNot { dst, src } => r!(dst) = self.bit_not(r!(src))?,
                    Op::Typeof { dst, src } => r!(dst) = self.type_of(r!(src)).str().into(),
                    Op::ToText { dst, src } => r!(dst) = Value::str(self.to_str(r!(src))?),
                    Op::Concat { dst, first, n } => {
                        let mut acc = atoms::empty.str();
                        for i in 0..n {
                            let v = r!(first + i);
                            let s = match v.as_str() {
                                Some(s) => s,
                                None => self.to_str(v)?,
                            };
                            acc = self.concat(acc, s)?;
                        }
                        r!(dst) = Value::str(acc);
                    }

                    Op::CallSpread { dst, base: b } => {
                        let at = base + b as usize;
                        let argc = self.unpack_args(at + 2)?;
                        call!(at, argc, Value::UNDEFINED, dst);
                    }
                    Op::NewSpread { dst, base: b } => {
                        let at = base + b as usize;
                        let argc = self.unpack_args(at + 2)?;
                        let f = self.stack[at];
                        let nt = self.ctor_target(f)?;
                        call!(at, argc, nt, dst);
                    }
                    Op::SuperCall { dst, base: b, argc } => {
                        let at = base + b as usize;
                        let nt = self.super_target(at)?;
                        call!(at, argc as usize, nt, dst);
                    }
                    Op::SuperCallSpread { dst, base: b } => {
                        let at = base + b as usize;
                        // The parent is settled before the arguments, but checked after them.
                        let argc = self.unpack_args(at + 2)?;
                        let nt = self.super_target(at)?;
                        call!(at, argc, nt, dst);
                    }
                    Op::InitFields { this, func } => {
                        if let Some(f) = r!(func).as_obj()
                            && let Kind::Function(c) = &self.heap.objs[f.0].kind
                            && !c.fields.is_none()
                        {
                            let fields = Value::obj(c.fields);
                            self.call(fields, r!(this), &[])?;
                        }
                    }
                    Op::BindThis { src } => {
                        if !self.stack[base - 1].is_empty() {
                            return Err(self.error(ErrKind::Reference, "Super constructor may only be called once"));
                        }
                        self.stack[base - 1] = r!(src);
                    }
                    Op::BindThisEnv { src, depth, slot } => {
                        let e = self.env_at(depth);
                        let v = &mut self.heap.envs[e].vars[slot as usize];
                        if !v.is_empty() {
                            return Err(self.error(ErrKind::Reference, "Super constructor may only be called once"));
                        }
                        *v = self.stack[base + src as usize];
                    }
                    Op::CallEval { dst, base: b, argc } => {
                        let at = base + b as usize;
                        pc += 1;
                        self.cur.pc = pc as u32;
                        let argc = if argc == u16::MAX { self.unpack_args(at + 2)? } else { argc as usize };
                        if self.stack[at].as_obj() == Some(self.intr(I::Eval)) {
                            let src = if argc > 0 { self.stack[at + 2] } else { Value::UNDEFINED };
                            let Op::Ext(site) = code.ops[pc - 1] else { continue };
                            r!(dst) = self.direct_eval(src, &code.evals[site as usize], code.strict)?;
                        } else {
                            call!(at, argc, Value::UNDEFINED, dst);
                        }
                    }
                    Op::Ext(_) => {}
                    // The fast loop always finishes these.
                    Op::LoadInt { .. }
                    | Op::LoadConst { .. }
                    | Op::Load { .. }
                    | Op::Move { .. }
                    | Op::LoadCallee { .. }
                    | Op::LoadNewTarget { .. }
                    | Op::StoreEnv { .. }
                    | Op::MapArgs { .. }
                    | Op::PushEnv { .. }
                    | Op::PopEnv { .. }
                    | Op::CopyEnv
                    | Op::NewObject { .. }
                    | Op::ObjLit { .. }
                    | Op::NewArray { .. }
                    | Op::Closure { .. }
                    | Op::ArrayPush { .. }
                    | Op::Not { .. } => unreachable!("handled by `sprint`"),
                    Op::Return { src } => {
                        let mut v = r!(src);
                        if self.cur.flags & F_CTOR != 0 && !v.is_object() {
                            if code.derived {
                                // The error belongs to the realm of the caller.
                                self.realm = self.frames.last().map_or(self.realm, |f| f.realm as usize);
                                return Err(self.type_error("Derived constructors may only return object or undefined"));
                            }
                            v = self.stack[base - 1];
                        }
                        if code.is_async || code.is_gen {
                            v = self.frame_returned(v)?;
                        }
                        if self.cur.flags & F_RUN != 0 && self.next_turn(v) {
                            continue 'frame;
                        }
                        let entry = self.pop_frame();
                        if entry {
                            return Ok(v);
                        }
                        self.stack[self.cur.base + self.last_dst as usize] = v;
                        continue 'frame;
                    }
                    Op::Throw { src } => return Err(Throw(r!(src))),

                    Op::ArrayHole { arr } => {
                        if let Some(o) = r!(arr).as_obj() {
                            self.heap.array_push(o, Value::EMPTY);
                        }
                    }
                    Op::ArraySpread { arr, src } => {
                        let Some(o) = r!(arr).as_obj() else { continue };
                        let mut it = self.iter_open(r!(src))?;
                        while let Some(v) = self.iter_next(&mut it)? {
                            self.heap.array_push(o, v);
                            self.tick()?;
                        }
                    }
                    Op::DefField { obj, val, ic } => {
                        let (t, v) = (r!(obj), r!(val));
                        let ic = &code.ics[ic as usize];
                        if let Some(o) = t.as_obj() {
                            self.define_field_ic(o, v, ic)?;
                        }
                    }
                    Op::DefElem { obj, key, val } => {
                        let key = self.to_key(r!(key))?;
                        if let Some(o) = r!(obj).as_obj() {
                            self.create_data_or_throw(o, key, r!(val))?;
                        }
                    }
                    Op::DefMethod { kind, obj, key, val } => {
                        let key = self.to_key(r!(key))?;
                        if let (Some(o), Some(f)) = (r!(obj).as_obj(), r!(val).as_obj()) {
                            self.set_home(f, o);
                            let e = if kind & 16 != 0 { E } else { 0 };
                            let v = Some(r!(val));
                            let d = match kind & 15 {
                                2 => Desc { get: v, flags: e | C, mask: E | C, ..Desc::default() },
                                3 => Desc { set: v, flags: e | C, mask: E | C, ..Desc::default() },
                                _ => Desc { value: v, flags: e | WC, mask: WEC, ..Desc::default() },
                            };
                            self.define_or_throw(o, key, &d)?;
                        }
                    }
                    Op::SetProto { obj, val } => {
                        let v = r!(val);
                        if let Some(o) = r!(obj).as_obj()
                            && (v.is_object() || v.is_null())
                        {
                            self.heap.set_proto(o, v.as_obj().unwrap_or(ObjId::NONE));
                        }
                    }
                    Op::CopyProps { obj, src } => {
                        if let Some(o) = r!(obj).as_obj() {
                            self.copy_props(o, r!(src), &[])?;
                        }
                    }
                    Op::RestObj { dst, src, first } => {
                        let Op::Ext(n) = code.ops[pc] else { continue };
                        pc += 1;
                        let mut skip = Vec::with_capacity(n as usize);
                        for i in 0..n {
                            skip.push(self.to_key(r!(first + i as u16))?);
                        }
                        let o = self.new_object();
                        self.copy_props(o, r!(src), &skip)?;
                        r!(dst) = Value::obj(o);
                    }
                    Op::SetHome { func, home } => {
                        if let (Some(f), Some(h)) = (r!(func).as_obj(), r!(home).as_obj()) {
                            self.set_home(f, h);
                        }
                    }
                    Op::SetFnName { prefix, func, key } => {
                        if let Some(f) = r!(func).as_obj() {
                            let key = self.to_key(r!(key))?;
                            self.set_fn_name(f, key, prefix);
                        }
                    }
                    Op::ClassCreate { derived, dst, heritage } => {
                        let Op::Ext(f) = code.ops[pc] else { continue };
                        pc += 1;
                        let h = if derived { Some(r!(heritage)) } else { None };
                        let (c, p) = self.create_class(&code.funcs[f as usize], h)?;
                        r!(dst) = Value::obj(c);
                        r!(dst + 1) = Value::obj(p);
                    }
                    Op::SetFields { ctor, func } => {
                        if let (Some(c), Some(f)) = (r!(ctor).as_obj(), r!(func).as_obj())
                            && let Kind::Function(cl) = &mut self.heap.objs[c.0].kind
                        {
                            cl.fields = f;
                        }
                    }
                    Op::RegExp { dst, k } => r!(dst) = self.regexp_literal(&code.regexes[k as usize])?,
                    Op::Data { dst, start } => {
                        let Op::Ext(len) = code.ops[pc] else { unreachable!() };
                        pc += 1;
                        r!(dst) = self.data_literal(start as usize, len as usize)?;
                    }
                    Op::TemplateObj { dst, k } => r!(dst) = self.template_object(&code, k as usize)?,
                    Op::RequireObj { src } => {
                        let v = r!(src);
                        if v.is_nullish() {
                            let t = self.brief(v);
                            return Err(self.type_error(&format!("Cannot destructure '{t}' as it is {t}.")));
                        }
                    }
                    Op::ImportMeta { dst } => r!(dst) = self.import_meta_object()?,
                    Op::ImportCall { dst, spec, opts } => r!(dst) = self.import_call(r!(spec), r!(opts))?,

                    Op::GetIter { is_async, it, src } => {
                        let i = if is_async { self.iter_open_async(r!(src))? } else { self.iter_open(r!(src))? };
                        self.save_iter(base + it as usize, i);
                    }
                    Op::IterNext { dst, it } => {
                        let at = base + it as usize;
                        let mut i = Iter { it: self.stack[at], next: self.stack[at + 1], pos: self.stack[at + 2] };
                        // When `next` throws, the iterator counts as ended.
                        self.stack[at] = Value::UNDEFINED;
                        match self.iter_next(&mut i)? {
                            Some(v) => {
                                r!(dst) = v;
                                self.save_iter(at, i);
                                pc += 1;
                            }
                            None => r!(dst) = Value::UNDEFINED,
                        }
                    }
                    Op::IterCall { dst, it } => {
                        let at = base + it as usize;
                        r!(dst) = self.call(self.stack[at + 1], self.stack[at], &[])?;
                    }
                    Op::IterUnpack { dst, src, it } => {
                        let Some(o) = r!(src).as_obj() else { return Err(self.iter_result_error(r!(src))) };
                        let done = self.get(o, atoms::done)?;
                        if self.truthy(done) {
                            r!(it) = Value::UNDEFINED;
                            r!(dst) = Value::UNDEFINED;
                        } else {
                            r!(dst) = self.get(o, atoms::value)?;
                            pc += 1;
                        }
                    }
                    Op::IterClose { quiet, it } => {
                        let at = base + it as usize;
                        let i = Iter { it: self.stack[at], next: self.stack[at + 1], pos: self.stack[at + 2] };
                        self.stack[at] = Value::UNDEFINED;
                        let r = self.iter_close(&i);
                        match r {
                            Err(e) if !quiet || e.0.is_empty() => return Err(e),
                            _ => {}
                        }
                    }
                    Op::IterReturn { quiet, dst, it } => {
                        let i = std::mem::replace(&mut r!(it), Value::UNDEFINED);
                        r!(dst) = Value::UNDEFINED;
                        if let Some(o) = i.as_obj() {
                            let r = self.get_method(o, atoms::return_).and_then(|m| match m {
                                Some(m) => self.call(m, i, &[]).map(Some),
                                None => Ok(None),
                            });
                            match r {
                                // Undefined means that there is no method, so its result is turned into null.
                                Ok(Some(v)) => r!(dst) = if v.is_undefined() { Value::NULL } else { v },
                                Ok(None) => {}
                                Err(e) if !quiet || e.0.is_empty() => return Err(e),
                                Err(_) => {}
                            }
                        }
                    }
                    Op::CheckObject { src } => {
                        if !r!(src).is_object() {
                            return Err(self.iter_result_error(r!(src)));
                        }
                    }
                    Op::IterRest { dst, it } => {
                        let at = base + it as usize;
                        let mut i = Iter { it: self.stack[at], next: self.stack[at + 1], pos: self.stack[at + 2] };
                        self.stack[at] = Value::UNDEFINED;
                        let arr = self.new_array(Vec::new());
                        while let Some(v) = self.iter_next(&mut i)? {
                            self.heap.array_push(arr, v);
                            self.tick()?;
                        }
                        r!(dst) = Value::obj(arr);
                    }
                    Op::ForInStart { dst, src } => r!(dst) = self.for_in_start(r!(src))?,
                    Op::ForInNext { dst, it } => {
                        if let Some(k) = self.for_in_next(r!(it))? {
                            r!(dst) = k;
                            pc += 1;
                        }
                    }

                    Op::GenStart => {
                        let v = self.start_generator()?;
                        if self.pop_frame() {
                            return Ok(v);
                        }
                        self.stack[self.cur.base + self.last_dst as usize] = v;
                        continue 'frame;
                    }
                    Op::Yield { src, .. } | Op::YieldRaw { src, .. } => {
                        let v = r!(src);
                        self.suspend();
                        let v = self.yielded(v, matches!(op, Op::Yield { .. }))?;
                        // It is always a native function that resumes, so we go back to it.
                        self.pop_frame();
                        return Ok(v);
                    }
                    Op::Await { src, .. } => {
                        let v = r!(src);
                        let out = self.await_value(v)?;
                        if self.pop_frame() {
                            return Ok(out);
                        }
                        self.stack[self.cur.base + self.last_dst as usize] = out;
                        continue 'frame;
                    }
                    Op::Delegate { it, mode, val } => {
                        let at = base + it as usize;
                        if self.stack[at + 1].is_empty() {
                            // Delegation calls methods openly, so it needs a real iterator.
                            if let Some(i) = self.stack[at + 2].as_int() {
                                let state = IterState::Array { target: self.stack[at], pos: i as f64, kind: 1 };
                                let p = self.intr(I::ArrayIteratorProto);
                                self.stack[at] = self.heap.new_obj(p, Kind::Iter(Box::new(state))).into();
                                self.stack[at + 2] = Value::UNDEFINED;
                            }
                            self.stack[at + 1] = self.get_v(self.stack[at], atoms::next)?;
                        }
                        let (iter, next, v) = (self.stack[at], self.stack[at + 1], r!(val));
                        let Some(o) = iter.as_obj() else { continue };
                        let r = match r!(mode).as_int() {
                            Some(0) => self.call(next, iter, &[v])?,
                            Some(1) => match self.get_method(o, atoms::return_)? {
                                Some(m) => self.call(m, iter, &[v])?,
                                None => continue,
                            },
                            _ => match self.get_method(o, atoms::throw)? {
                                Some(m) => self.call(m, iter, &[v])?,
                                None => {
                                    self.close_delegate(o, code.is_async)?;
                                    return Err(self.type_error("The iterator does not provide a 'throw' method"));
                                }
                            },
                        };
                        r!(val) = r;
                        pc += 1;
                    }

                    Op::AddResource { is_async, list, val } => self.add_resource(r!(list), r!(val), is_async)?,
                    Op::DisposeNext { dst, list } => {
                        if let Some(v) = self.dispose_next(r!(list))? {
                            r!(dst) = v;
                            pc += 1;
                        }
                    }
                    Op::Suppress { err, kind, val } => {
                        let e = r!(err);
                        r!(val) = if r!(kind).as_int() == Some(VAL_THROW) {
                            Value::obj(self.suppressed_error(e, r!(val)))
                        } else {
                            e
                        };
                        r!(kind) = Value::int(VAL_THROW);
                    }
                }
            }
        }
    }

    #[inline(always)]
    fn env_at(&self, depth: u16) -> u32 {
        self.heap.env_above(self.cur.env, depth)
    }
    fn const_key(&mut self, code: &Code, k: u32) -> PropKey {
        match code.consts[k as usize].as_str() {
            Some(s) => self.heap.key_of(s),
            None => PropKey::NONE,
        }
    }
    /// Spreads the array of arguments on the stack from `at`.
    fn unpack_args(&mut self, at: usize) -> JsResult<usize> {
        let Some(o) = self.stack[at].as_obj() else { return Ok(0) };
        let Kind::Array(a) = &self.heap.objs[o.0].kind else { return Ok(0) };
        let args: Vec<Value> = a.iter().map(|v| v.or_undefined()).collect();
        self.reserve(at + args.len() + 1)?;
        self.stack[at..at + args.len()].copy_from_slice(&args);
        // Values behind the registers of the frame have to survive a collection too.
        self.top = self.top.max(at + args.len());
        Ok(args.len())
    }
    fn ctor_target(&mut self, f: Value) -> JsResult {
        if self.is_constructor(f) { Ok(f) } else { Err(self.not_callable(f, true)) }
    }
    /// Turns the active function in `at` into the constructor of the parent; gives new.target.
    fn super_target(&mut self, at: usize) -> JsResult {
        let nt = self.stack[at + 1];
        let parent = match self.stack[at].as_obj() {
            Some(f) => Value::obj_or_null(self.heap.proto_of(f)),
            None => Value::NULL,
        };
        if !self.is_constructor(parent) {
            let t = self.brief(parent);
            return Err(self.type_error(&format!("Super constructor {t} of anonymous class is not a constructor")));
        }
        self.stack[at] = parent;
        self.stack[at + 1] = Value::EMPTY;
        Ok(nt)
    }
    fn home_proto(&mut self) -> JsResult<Option<ObjId>> {
        // Arrows have no home object of their own, they get it when created.
        let home = match &self.heap.objs[self.cur.func.0].kind {
            Kind::Function(c) => c.home,
            _ => ObjId::NONE,
        };
        if home.is_none() {
            return Err(self.error(ErrKind::Syntax, "'super' keyword unexpected here"));
        }
        self.get_proto(home)
    }
    pub(crate) fn set_home(&mut self, f: ObjId, home: ObjId) {
        if let Kind::Function(c) = &mut self.heap.objs[f.0].kind {
            c.home = home;
        }
    }
    pub(crate) fn new_closure(&mut self, tpl: Rc<Template>) -> ObjId {
        // An arrow and `eval` see the `super` of the function in which they were made.
        let mut home = ObjId::NONE;
        let func = tpl.func;
        if func.kind == FnKind::Arrow
            && let Some(Kind::Function(c)) = self.cur.func.some().map(|f| &self.heap.objs[f.0].kind)
        {
            home = c.home;
        }
        let realm = self.realm as u16;
        let c = Closure { tpl, env: self.cur.env, home, fields: ObjId::NONE, realm };
        let shape = match (func.is_async, func.is_gen) {
            (false, false) => self.realms[self.realm].function_shape,
            (a, g) => {
                let p = match (a, g) {
                    (true, true) => I::AsyncGeneratorFunctionProto,
                    (true, false) => I::AsyncFunctionProto,
                    _ => I::GeneratorFunctionProto,
                };
                let p = self.intr(p);
                self.heap.root_shape(p)
            }
        };
        let o = self.heap.new_obj_shaped(shape, Slots::None, Kind::Function(c));
        self.heap.objs[o.0].flags |= Obj::LAZY;
        o
    }
    fn create_class(&mut self, t: &Rc<Template>, heritage: Option<Value>) -> JsResult<(ObjId, ObjId)> {
        let mut proto_parent = self.intr(I::ObjectProto);
        let mut ctor_parent = self.intr(I::FunctionProto);
        if let Some(h) = heritage {
            if h.is_null() {
                proto_parent = ObjId::NONE;
            } else {
                let Some(p) = h.as_obj().filter(|_| self.is_constructor(h)) else {
                    let t = self.brief(h);
                    return Err(self.type_error(&format!("Class extends value {t} is not a constructor or null")));
                };
                let v = self.get(p, atoms::prototype)?;
                proto_parent = match v.as_obj() {
                    Some(o) => o,
                    None if v.is_null() => ObjId::NONE,
                    None => {
                        let t = self.brief(v);
                        let m = format!("Class extends value does not have valid prototype property {t}");
                        return Err(self.type_error(&m));
                    }
                };
                ctor_parent = p;
            }
        }
        let proto = self.heap.new_obj(proto_parent, Kind::Ordinary);
        let ctor = self.new_closure(t.clone());
        self.heap.set_proto(ctor, ctor_parent);
        self.set_home(ctor, proto);
        self.materialize(ctor);
        self.heap.add_prop(ctor, atoms::prototype, Value::obj(proto), 0);
        self.heap.add_prop(proto, atoms::constructor, Value::obj(ctor), WC);
        Ok((ctor, proto))
    }

    // ----- zmienne globalne -----

    fn load_global(&mut self, ic: &Cell<Ic>, typeof_: bool) -> JsResult {
        let mut c = ic.get();
        let realm = &self.realms[self.realm];
        let v = realm.recall(&self.heap, c);
        if !v.is_empty() {
            return Ok(v);
        } else if c.shape == LEX {
            return Err(self.tdz_error());
        }
        let g = realm.global;
        let shape = self.heap.objs[g.0].shape;
        if let Some(&i) = realm.lex.get(&c.key) {
            c.shape = LEX;
            c.slot = i;
            ic.set(c);
            return self.load_global(ic, typeof_);
        }
        if let Some((slot, _)) = self.heap.find(shape, c.key) {
            self.heap.note_cached(shape);
            c = Ic { shape, slot, epoch: self.heap.proto_epoch, ..Ic::new(c.key) };
            self.heap.remember(ic, c);
            return self.get(g, c.key);
        }
        if self.has_property(g, c.key)? {
            return self.get(g, c.key);
        }
        if typeof_ { Ok(Value::UNDEFINED) } else { Err(self.not_defined(c.key)) }
    }
    fn store_global(&mut self, ic: &Cell<Ic>, v: Value, strict: bool) -> JsResult<()> {
        let mut c = ic.get();
        let realm = &mut self.realms[self.realm];
        if c.shape != LEX
            && let Some(&i) = realm.lex.get(&c.key)
        {
            c.shape = LEX;
            c.slot = i;
            ic.set(c);
        }
        if c.shape == LEX {
            let x = &mut realm.lex_vals[c.slot as usize];
            if x.value.is_empty() {
                return Err(self.tdz_error());
            }
            if x.is_const {
                return Err(self.type_error("Assignment to constant variable."));
            }
            x.value = v;
            return Ok(());
        }
        let g = realm.global;
        let shape = self.heap.objs[g.0].shape;
        if c.shape == shape {
            self.heap.objs[g.0].slots[c.slot as usize] = v;
            return Ok(());
        }
        match self.heap.find(shape, c.key) {
            Some((slot, f)) if f & (W | crate::heap::ACC) == W => {
                self.heap.note_cached(shape);
                self.heap.remember(ic, Ic { shape, slot, ..Ic::new(c.key) });
                self.heap.objs[g.0].slots[slot as usize] = v;
                return Ok(());
            }
            None if strict && !self.has_property(g, c.key)? => return Err(self.not_defined(c.key)),
            _ => {}
        }
        if !self.set_on(g, c.key, v, Value::obj(g))? && strict {
            return Err(self.readonly_error(Value::obj(g), c.key));
        }
        Ok(())
    }
    /// Announces the variables of a script; on a conflict nothing is created.
    fn declare_globals(&mut self, code: &Code) -> JsResult<()> {
        use crate::ast::DeclKind;
        let g = self.realms[self.realm].global;
        let clash = |vm: &mut Vm, k: PropKey| {
            let k = vm.key_text(k);
            vm.error(ErrKind::Syntax, &format!("Identifier '{k}' has already been declared"))
        };
        for d in &code.globals {
            if self.realms[self.realm].lex.contains_key(&d.name) {
                return Err(clash(self, d.name));
            }
            if d.kind.is_lexical()
                && let Some(p) = self.get_own(g, d.name)?
                && p.flags & C == 0
            {
                return Err(clash(self, d.name));
            }
        }
        for d in &code.globals {
            if d.kind.is_lexical() {
                continue;
            }
            let own = self.get_own(g, d.name)?;
            let ok = match own {
                None => self.is_extensible(g)?,
                Some(p) if d.kind == DeclKind::Func => {
                    p.flags & C != 0 || p.flags & (W | E | crate::heap::ACC) == W | E
                }
                Some(_) => true,
            };
            if !ok {
                let k = self.key_text(d.name);
                return Err(self.type_error(&format!("Cannot declare global '{k}'")));
            }
        }
        // Variables from `eval` can be deleted later.
        let is_eval = code.is_eval;
        for d in &code.globals {
            if d.kind.is_lexical() {
                let realm = &mut self.realms[self.realm];
                let i = realm.lex_vals.len() as u32;
                realm.lex_vals.push(LexVar { value: Value::EMPTY, is_const: d.kind.is_const() });
                realm.lex.insert(d.name, i);
                self.heap.proto_epoch = self.heap.proto_epoch.wrapping_add(1);
            } else if d.kind != DeclKind::Func && self.get_own(g, d.name)?.is_none() {
                self.heap.add_prop(g, d.name, Value::UNDEFINED, W | E | if is_eval { C } else { 0 });
            }
        }
        Ok(())
    }
    fn define_global_fn(&mut self, key: PropKey, v: Value) -> JsResult<()> {
        let g = self.realms[self.realm].global;
        let c = if self.cur.code.is_eval { C } else { 0 };
        let d = match self.get_own(g, key)? {
            Some(p) if p.flags & C == 0 => Desc { value: Some(v), ..Desc::default() },
            _ => Desc { value: Some(v), flags: W | E | c, mask: WEC, ..Desc::default() },
        };
        self.define_or_throw(g, key, &d)
    }
    /// The object for variables from `eval` in the nearest function.
    fn declare_eval_var(&mut self, key: PropKey) {
        let mut e = self.cur.env;
        while e != NONE {
            let env = &self.heap.envs[e];
            if let Some(o) = env.vars.first().and_then(|v| v.as_obj())
                && matches!(self.heap.objs[o.0].kind, Kind::VarObj)
            {
                if self.heap.find(self.heap.objs[o.0].shape, key).is_none() {
                    self.heap.add_prop(o, key, Value::UNDEFINED, WEC);
                }
                return;
            }
            e = env.parent;
        }
    }
    /// Whether the object of `with` provides the name (taking `Symbol.unscopables` into account).
    fn with_has(&mut self, v: Value, key: PropKey) -> JsResult<bool> {
        let Some(o) = v.as_obj() else { return Ok(false) };
        if !self.has_property(o, key)? {
            return Ok(false);
        }
        if matches!(self.heap.objs[o.0].kind, Kind::VarObj) {
            return Ok(true);
        }
        let u = self.get(o, atoms::sym_unscopables)?;
        if let Some(u) = u.as_obj() {
            let hidden = self.get(u, key)?;
            return Ok(!self.truthy(hidden));
        }
        Ok(true)
    }

    // ----- access to properties with a cache -----

    /// The value from the remembered place (can be an accessor) or EMPTY.
    fn get_prop_ic(&mut self, v: Value, ic: &Cell<Ic>) -> JsResult {
        let key = ic.get().key;
        let start = match v.as_obj() {
            Some(o) => o,
            None => {
                if let Some(s) = v.as_str()
                    && key == atoms::length
                {
                    return Ok(Value::int(self.heap.str_len(s) as i32));
                }
                if let Some(o) = v.as_ghost() {
                    return self.get(o, key);
                }
                match self.proto_of_primitive(v) {
                    Some(p) => {
                        let c = ic.get();
                        if self.heap.objs[p.0].shape == c.shape && c.holder.is_none() {
                            let x = self.heap.objs[p.0].slots[c.slot as usize];
                            if !x.is_accessor() {
                                return Ok(x);
                            }
                        }
                        p
                    }
                    None => return Err(self.nullish_error(v, key, "read")),
                }
            }
        };
        if self.heap.objs[start.0].flags & Obj::LAZY != 0 && is_fn_prop(key) {
            self.materialize(start);
        }
        // Typed arrays catch only names that are numbers (`1`, `-0`, `Infinity`, `NaN`); none of them begins with a
        // small letter.
        let plain_name = |vm: &Vm| {
            matches!(vm.heap.objs[start.0].kind, Kind::Typed(_))
                && key.as_index().is_none()
                && vm.heap.peek(key.str()).code_points().next().is_some_and(|c| (97..=122).contains(&c))
        };
        let typed = plain_name(self);
        if self.is_exotic(start) && !typed {
            return self.get_from(start, key, v);
        }
        // We search by ourselves, to remember the place.
        let shape = self.heap.objs[start.0].shape;
        let mut o = start;
        loop {
            if self.is_exotic(o) {
                return self.get_from(o, key, v);
            }
            if let Some((slot, _)) = self.heap.find(self.heap.objs[o.0].shape, key) {
                let x = self.heap.objs[o.0].slots[slot as usize];
                let own = o == start;
                let dict = self.heap.shapes[shape].dict && self.heap.objs[start.0].flags & Obj::IS_PROTO == 0;
                if own || (typed || !is_fn_prop(key)) && !dict {
                    self.heap.note_cached(shape);
                    self.heap.note_cached(self.heap.objs[o.0].shape);
                    let holder = if own { ObjId::NONE } else { o };
                    let epoch = self.heap.proto_epoch;
                    self.heap.remember(ic, Ic { shape, slot, holder, epoch, ..Ic::new(key) });
                }
                if let Some(a) = x.as_accessor() {
                    return self.call_getter(a, v);
                }
                return Ok(x);
            }
            // Own properties outside of the class, such as the length of an array.
            if key == atoms::length
                && let Some(p) = self.own(o, key)
            {
                return Ok(p.v);
            }
            o = self.heap.proto_of(o);
            if o.is_none() {
                // Fields that some objects lack are read all the time to check whether they are there.
                if matches!(self.heap.objs[start.0].kind, Kind::Ordinary) && !self.heap.shapes[shape].dict {
                    let epoch = self.heap.proto_epoch;
                    self.heap.remember(ic, Ic { shape, holder: ABSENT, epoch, ..Ic::new(key) });
                }
                return Ok(self.absent(v, key));
            }
            if self.heap.objs[o.0].flags & Obj::LAZY != 0 && is_fn_prop(key) {
                self.materialize(o);
            }
        }
    }
    fn set_prop_ic(&mut self, t: Value, v: Value, ic: &Cell<Ic>, strict: bool) -> JsResult<()> {
        let key = ic.get().key;
        let Some(o) = t.as_obj() else {
            let Some(p) = self.proto_of_primitive(t) else { return Err(self.nullish_error(t, key, "set")) };
            if !self.set_on(p, key, v, t)? && strict {
                let (k, b) = (self.key_text(key), self.brief(t));
                let ty = self.type_name(t);
                return Err(self.type_error(&format!("Cannot create property '{k}' on {ty} '{b}'")));
            }
            return Ok(());
        };
        let before = self.heap.objs[o.0].shape;
        let plain = !self.is_exotic(o) && self.heap.objs[o.0].flags & Obj::LAZY == 0;
        if plain
            && let Some((slot, f)) = self.heap.find(before, key)
            && f & (W | crate::heap::ACC) == W
        {
            self.heap.note_cached(before);
            self.heap.remember(ic, Ic { shape: before, slot, ..Ic::new(key) });
            self.heap.store(o, v).slots[slot as usize] = v;
            return Ok(());
        }
        let fields = self.heap.objs[o.0].slots.len();
        let epoch = self.heap.proto_epoch;
        if !self.set_on(o, key, v, t)? {
            return if strict { Err(self.readonly_error(t, key)) } else { Ok(()) };
        }
        // Adding a new field: the next object of the same kind goes straight to the new class.
        let ob = &self.heap.objs[o.0];
        if plain
            && ob.slots.len() == fields + 1
            && ob.shape != before
            && !self.heap.shapes[ob.shape].dict
            && !self.heap.shapes[before].dict
            && epoch == self.heap.proto_epoch
            && self.heap.find(ob.shape, key).is_some_and(|p| p == (fields as u32, WEC))
        {
            let next = ob.shape;
            self.heap.remember(ic, Ic { shape: before, next, epoch, ..Ic::new(key) });
        }
        Ok(())
    }
    fn define_field_ic(&mut self, o: ObjId, v: Value, ic: &Cell<Ic>) -> JsResult<()> {
        let key = ic.get().key;
        let before = self.heap.objs[o.0].shape;
        let ob = &self.heap.objs[o.0];
        let plain = matches!(ob.kind, Kind::Ordinary)
            && ob.flags & (Obj::EXTENSIBLE | Obj::LAZY | Obj::IS_PROTO) == Obj::EXTENSIBLE
            && !self.heap.shapes[before].dict
            && self.heap.find(before, key).is_none();
        if !plain {
            return self.create_data_or_throw(o, key, v);
        }
        self.heap.add_prop(o, key, v, WEC);
        let next = self.heap.objs[o.0].shape;
        if !self.heap.shapes[next].dict {
            self.heap.remember(ic, Ic { shape: before, next, ..Ic::new(key) });
        }
        Ok(())
    }
    /// Checks whether the prototypes of arrays have no indices, and remembers the result.
    #[inline(always)]
    pub(crate) fn protos_clean(&mut self) -> bool {
        self.clean_protos == self.heap.proto_epoch || self.look_at_protos()
    }
    #[cold]
    fn look_at_protos(&mut self) -> bool {
        for (r, i) in (0..self.realms.len()).flat_map(|r| [(r, I::ArrayProto), (r, I::ObjectProto)]) {
            // A released realm no longer has its objects.
            let Some(&o) = self.realms[r].intr.get(i as usize) else { continue };
            if matches!(&self.heap.objs[o.0].kind, Kind::Array(a) if !a.is_empty())
                || self.heap.props(o).any(|(_, k, _)| k.as_index().is_some())
            {
                return false;
            }
        }
        if self.heap.proto_of(self.intr(I::ArrayProto)) != self.intr(I::ObjectProto) {
            return false;
        }
        self.clean_protos = self.heap.proto_epoch;
        true
    }

    // ----- pola prywatne -----

    fn private_error(&mut self, key: PropKey, what: &str) -> Throw {
        let name = self.key_text(key);
        self.type_error(&format!("Cannot {what} private member {name} from an object whose class did not declare it"))
    }
    fn get_private(&mut self, t: Value, k: Value) -> JsResult {
        let key = PropKey(k.as_sym().unwrap_or(0));
        let Some(o) = t.as_obj() else { return Err(self.private_error(key, "read")) };
        let ob = &self.heap.objs[o.0];
        let Some((slot, _)) = self.heap.find(ob.shape, key) else { return Err(self.private_error(key, "read")) };
        let v = ob.slots[slot as usize];
        match v.as_accessor() {
            Some(a) => {
                if matches!(self.heap.objs[a.0].kind, Kind::Accessor(Value::UNDEFINED, _)) {
                    let name = self.key_text(key);
                    return Err(self.type_error(&format!("'{name}' was defined without a getter")));
                }
                self.call_getter(a, t)
            }
            None => Ok(v),
        }
    }
    fn set_private(&mut self, t: Value, k: Value, v: Value) -> JsResult<()> {
        let key = PropKey(k.as_sym().unwrap_or(0));
        let Some(o) = t.as_obj() else { return Err(self.private_error(key, "write")) };
        let Some((slot, f)) = self.heap.find(self.heap.objs[o.0].shape, key) else { return Err(self.private_error(key, "write")) };
        let old = self.heap.objs[o.0].slots[slot as usize];
        if let Some(a) = old.as_accessor() {
            let set = match self.heap.objs[a.0].kind {
                Kind::Accessor(_, s) => s,
                _ => Value::UNDEFINED,
            };
            if set.is_undefined() {
                let name = self.key_text(key);
                return Err(self.type_error(&format!("'{name}' was defined without a setter")));
            }
            self.call(set, t, &[v])?;
            return Ok(());
        }
        if f & W == 0 {
            let name = self.key_text(key);
            return Err(self.type_error(&format!("Private method '{name}' is not writable")));
        }
        self.heap.objs[o.0].slots[slot as usize] = v;
        Ok(())
    }
    fn def_private(&mut self, kind: u8, t: Value, k: Value, v: Value) -> JsResult<()> {
        let key = PropKey(k.as_sym().unwrap_or(0));
        let Some(o) = t.as_obj() else { return Ok(()) };
        let shape = self.heap.objs[o.0].shape;
        let found = self.heap.find(shape, key);
        if kind >= 2 {
            // A getter and a setter of the same name share one field.
            if let Some((slot, _)) = found
                && let Some(a) = self.heap.objs[o.0].slots[slot as usize].as_accessor()
                && let Kind::Accessor(g, s) = &mut self.heap.objs[a.0].kind
            {
                let half = if kind == 2 { g } else { s };
                if half.is_undefined() {
                    *half = v;
                    return Ok(());
                }
            }
        }
        if found.is_some() {
            let name = self.key_text(key);
            return Err(self.type_error(&format!("Cannot initialize {name} twice on the same object")));
        }
        if !self.is_extensible(o)? {
            return Err(self.type_error("Cannot define private field on a non-extensible object"));
        }
        self.materialize(o);
        let (v, flags) = match kind {
            0 => (v, W),
            1 => (v, 0),
            _ => {
                let (g, s) = if kind == 2 { (v, Value::UNDEFINED) } else { (Value::UNDEFINED, v) };
                (Value::accessor(self.heap.new_obj(ObjId::NONE, Kind::Accessor(g, s))), crate::heap::ACC)
            }
        };
        self.heap.add_prop(o, key, v, flags);
        Ok(())
    }

    // ----- for-in -----

    fn for_in_start(&mut self, v: Value) -> JsResult {
        let (obj, keys) = if v.is_nullish() {
            (ObjId::NONE, Vec::new())
        } else {
            let o = self.to_object(v)?;
            (o, self.for_in_keys(o)?)
        };
        let shape = if obj.is_none() || self.is_exotic(obj) || !matches!(self.heap.objs[obj.0].kind, Kind::Ordinary) {
            NONE
        } else {
            self.heap.objs[obj.0].shape
        };
        let st = ForInState { obj, keys, pos: 0, seen: None, shape };
        let o = self.heap.new_obj(ObjId::NONE, Kind::ForIn(Box::new(st)));
        Ok(Value::obj(o))
    }
    fn for_in_keys(&mut self, o: ObjId) -> JsResult<Vec<PropKey>> {
        if let Some(props) = self.heap.plain_fields(o) {
            return Ok(props.iter().map(|p| p.0).collect());
        }
        let mut keys = self.own_keys(o)?;
        keys.retain(|&k| !self.heap.is_symbol_key(k));
        Ok(keys)
    }
    fn for_in_next(&mut self, it: Value) -> JsResult<Option<Value>> {
        let Some(it) = it.as_obj() else { return Ok(None) };
        loop {
            let Kind::ForIn(st) = &mut self.heap.objs[it.0].kind else { return Ok(None) };
            if st.obj.is_none() {
                return Ok(None);
            }
            let obj = st.obj;
            if let Some(&key) = st.keys.get(st.pos) {
                st.pos += 1;
                let shape = st.shape;
                if st.seen.as_ref().is_some_and(|s| s.contains_key(&key)) {
                    continue;
                }
                if let Some(s) = &mut st.seen {
                    s.insert(key, ());
                }
                // The key could disappear during the loop.
                let flags = if shape != NONE && self.heap.objs[obj.0].shape == shape && !self.heap.shapes[shape].dict {
                    self.heap.find(shape, key).map(|p| p.1)
                } else {
                    self.get_own(obj, key)?.map(|p| p.flags)
                };
                if flags.is_some_and(|f| f & E != 0) {
                    return Ok(Some(self.heap.key_value(key)));
                }
                continue;
            }
            // Then the prototype. The set of visited names is made only when that one has something enumerable, which
            // is almost never.
            let visited = std::mem::take(&mut st.keys);
            let first = st.seen.is_none();
            let shape = self.heap.objs[obj.0].shape;
            let bare = (self.heap.gc_count, self.heap.proto_epoch, shape);
            if self.bare_protos == bare {
                if let Kind::ForIn(st) = &mut self.heap.objs[it.0].kind {
                    st.obj = ObjId::NONE;
                }
                return Ok(None);
            }
            let mut ordinary = first && !self.heap.shapes[shape].dict && !self.is_exotic(obj);
            let mut p = self.get_proto(obj)?;
            let mut keys = Vec::new();
            while let Some(o) = p {
                if self.is_exotic(o) || self.heap.props(o).any(|(_, _, f)| f & E != 0) || self.has_elements(o) {
                    keys = self.for_in_keys(o)?;
                    break;
                }
                // Names that are not enumerable hide further prototypes as well.
                if matches!(&self.heap.objs[it.0].kind, Kind::ForIn(st) if st.seen.is_some()) {
                    let names: Vec<PropKey> = self.heap.props(o).map(|p| p.1).collect();
                    if let Kind::ForIn(st) = &mut self.heap.objs[it.0].kind
                        && let Some(s) = &mut st.seen
                    {
                        s.extend(names.into_iter().map(|k| (k, ())));
                    }
                }
                ordinary &= matches!(self.heap.objs[o.0].kind, Kind::Ordinary);
                p = self.get_proto(o)?;
            }
            if p.is_none() && ordinary {
                self.bare_protos = bare;
            }
            let Kind::ForIn(st) = &mut self.heap.objs[it.0].kind else { return Ok(None) };
            if p.is_some() {
                st.seen.get_or_insert_default().extend(visited.into_iter().map(|k| (k, ())));
            }
            st.obj = p.unwrap_or(ObjId::NONE);
            st.keys = keys;
            st.pos = 0;
            st.shape = NONE;
        }
    }
    fn has_elements(&self, o: ObjId) -> bool {
        match &self.heap.objs[o.0].kind {
            Kind::Array(a) => !a.is_empty(),
            Kind::Arguments(a) => !a.elems.is_empty(),
            Kind::Primitive(v) => v.is_string(),
            Kind::Typed(_) => true,
            _ => false,
        }
    }
}


pub(crate) fn is_fn_prop(k: PropKey) -> bool {
    k == atoms::length || k == atoms::name || k == atoms::prototype
}
pub(crate) fn is_ctor_kind(t: &Template) -> bool {
    match t.func.kind {
        FnKind::Normal => !t.func.is_async && !t.func.is_gen,
        FnKind::Ctor | FnKind::DerivedCtor => true,
        _ => false,
    }
}
pub(crate) fn lit(l: Lit) -> Value {
    match l {
        Lit::Undefined => Value::UNDEFINED,
        Lit::Null => Value::NULL,
        Lit::True => Value::TRUE,
        Lit::False => Value::FALSE,
        Lit::Empty => Value::EMPTY,
    }
}

/// The state of an iteration. `next` equal to `EMPTY` means that the engine itself does the step: an array (then `pos`
/// is the index) or a built-in iterator.
#[derive(Clone, Copy)]
pub(crate) struct Iter {
    pub it: Value,
    pub next: Value,
    pub pos: Value,
}

impl Vm {
    fn save_iter(&mut self, at: usize, i: Iter) {
        self.stack[at] = i.it;
        self.stack[at + 1] = i.next;
        self.stack[at + 2] = i.pos;
    }
}

impl Vm {
    /// The array of parts of a tagged template, frozen together with `raw`.
    fn template_object(&mut self, code: &Code, k: usize) -> JsResult {
        let t = &code.templates[k];
        if !t.object.get().is_empty() {
            return Ok(t.object.get());
        }
        let raw = self.new_array(t.raw.clone());
        let o = self.new_array(t.cooked.clone());
        self.heap.add_prop(o, atoms::raw, raw.into(), 0);
        self.freeze(raw, true)?;
        self.freeze(o, true)?;
        t.object.set(o.into());
        self.heap.keep(o.into());
        Ok(o.into())
    }
}
