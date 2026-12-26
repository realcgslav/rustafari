//! Rustafari's own JavaScript engine.
//!
//! A lexer and parser of ECMAScript, compilation to bytecode, a register interpreter, a heap with garbage collection,
//! built-in objects and an engine of regular expressions. Without dependencies and without `unsafe`.
//!
//! # Basics
//!
//! ```
//! use rf_js::Vm;
//! let mut vm = Vm::new();
//! let v = vm.eval("[1, 2, 3].map(x => x * 2).join('-')", "example.js").unwrap();
//! assert_eq!(vm.to_text(v).unwrap(), "2-4-6");
//! vm.run_microtasks().unwrap();
//! ```
//!
//! # Values and their life
//!
//! [`Value`] and [`ObjId`] are numbers of places on the heap: they are `Copy` and borrow nothing. By themselves they
//! don't protect an object from being collected. The rules:
//!
//! - In a native function the arguments and everything that the engine gave live until it returns.
//! - Outside of it values live until the end of the nearest [`Vm::scope`]. Every job of the event loop should be
//!   wrapped in `scope`, otherwise the journal of values grows.
//! - For longer: [`Vm::handle`] gives a handle that holds the value until its `Drop`, and [`Vm::weak_handle`] does
//!   not hold it, it only tells whether the object is still alive.
//! - A handle in the data of a JS object can close a cycle and make a leak. Keep values that belong to an object (such
//!   as listeners of a node) in its hidden fields: [`Vm::private_key`], [`Vm::set_hidden`], [`Vm::hidden`]. The
//!   collector sees those.
//!
//! # Functions and objects of the host
//!
//! ```
//! use rf_js::Vm;
//! let mut vm = Vm::new();
//! let global = vm.global();
//! vm.define_fn(global, "sum", 2, |vm, a| {
//!     let (x, y) = (a.at(vm, 0), a.at(vm, 1));
//!     Ok((vm.to_number(x)? + vm.to_number(y)?).into())
//! });
//! let v = vm.eval("sum(2, 3)", "t.js").unwrap();
//! assert_eq!(v.as_num(), Some(5.0));
//! ```
//!
//! [`Vm::define_accessor`] adds a getter and a setter, [`Vm::define_class`] a constructor with a prototype. An object
//! with Rust data is made by [`Vm::new_host_object`]; its [`HostClass`] handles access by name and index (`NodeList`,
//! `dataset`).
//!
//! # Running
//!
//! - [`Vm::eval`] runs a script, [`Vm::call`] a function, [`Vm::run_microtasks`] empties the queue of microtasks
//!   (after
//!   every job and callback).
//! - [`Vm::set_limit`] and [`Vm::interrupter`] interrupt a script, also in an endless loop. An interruption is a
//!   [`Throw`] for which [`Throw::is_termination`] gives `true`; a page can't catch it.
//! - [`Vm::describe`] turns an exception into a message, a place and a stack.
//! - [`Vm::take_rejections`] gives promises rejected without handling, and [`Vm::take_errors`] errors from jobs
//!   without
//!   a promise.
//! - Modules are described at [`Vm::compile_module`], separate frames at [`Vm::new_realm`].

mod ast;
mod atoms;
mod bigint;
mod builtins;
mod code;
mod compiler;
mod coroutine;
mod heap;
mod host;
mod interp;
mod lexer;
mod modules;
mod number;
mod object;
mod ops;
mod parser;
mod props;
mod regexp;
mod sprint;
mod string;
mod table;
mod tz;
mod unicode;
mod value;
mod wasm;

pub use builtins::clone::Packed;
pub use code::ErrKind;
pub use heap::{HeapStats, Marker, Pool};
pub use host::INTERNAL;
pub use interp::{Args, Vm, hurry, leaving};
pub use modules::{ImportRequest, ModuleId};
pub use object::{Embedder, HostClass, JsResult, NativeFn, Throw};
pub use string::{JsStr, View};
pub use value::{ObjId, PropKey, StrId, Value};

use heap::{C, E, NONE, W, WC, WEC};
use interp::{GenOut, HandleSlab};
use object::{Closure, HostData, HostFn, Kind, Native, Obj, PState, PromiseData};
use parser::{Ctx, Options, stack_addr};
use props::Desc;
use std::any::Any;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::{Duration, Instant};

/// The number of this engine: another one doesn't understand tables from [`Vm::take_learned`].
pub const ENGINE: &str = env!("ENGINE");

/// A script that the host remembers between visits.
pub struct Known {
    /// Whatever the host recognises it by.
    pub key: [u8; 32],
    /// What [`Vm::take_learned`] gave under this key.
    pub table: Option<Vec<u8>>,
}

/// What [`Vm::web_assembly`] needs from the host.
#[derive(Clone, Copy)]
pub struct WasmHost {
    /// Turns an answer of a server, or a promise of one, into a promise of its bytes, for `compileStreaming`.
    pub answer: fn(&mut Vm, Value) -> JsResult,
    /// Does the work on another thread, and then calls the function in the current realm, in a job of its own.
    pub apart: fn(&mut Vm, Box<dyn FnOnce() + Send>, Value),
}

/// Keeps the value alive until its `Drop`.
pub struct Handle {
    slab: Rc<RefCell<HandleSlab>>,
    i: u32,
}
/// Points at a value, but does not protect it from being collected.
pub struct WeakHandle(Handle);

impl Handle {
    fn new(slab: &Rc<RefCell<HandleSlab>>, v: Value) -> Handle {
        let mut s = slab.borrow_mut();
        let i = match s.free.pop() {
            Some(i) => {
                s.vals[i as usize] = (v, true);
                i
            }
            None => {
                s.vals.push((v, true));
                s.vals.len() as u32 - 1
            }
        };
        Handle { slab: slab.clone(), i }
    }
    pub fn get(&self, _vm: &Vm) -> Value {
        self.slab.borrow().vals[self.i as usize].0
    }
    /// The object under the handle, if it is an object.
    pub fn obj(&self, vm: &Vm) -> Option<ObjId> {
        self.get(vm).as_obj()
    }
}
impl Clone for Handle {
    fn clone(&self) -> Handle {
        let v = self.slab.borrow().vals[self.i as usize].0;
        Handle::new(&self.slab, v)
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        let mut s = self.slab.borrow_mut();
        s.vals[self.i as usize] = (Value::UNDEFINED, false);
        s.free.push(self.i);
    }
}
impl WeakHandle {
    /// The object, or `None` when it was already collected.
    pub fn get(&self, vm: &Vm) -> Option<ObjId> {
        self.0.get(vm).as_obj()
    }
}

/// A readable description of an exception.
#[derive(Debug, Clone, Default)]
pub struct ErrorInfo {
    /// Np. `TypeError: x is not a function`.
    pub message: String,
    pub file: String,
    /// Line and column from 1; zero when unknown.
    pub line: u32,
    pub column: u32,
    /// The full stack in the format of Chrome; empty for values that are not errors.
    pub stack: String,
}

/// The number of a realm, which is a separate set of global objects (such as the frame of an `iframe`). The default
/// value is the first realm.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct RealmId(usize);

impl Throw {
    /// An exception from any value.
    pub fn new(v: Value) -> Throw {
        Throw(v)
    }
    /// The script was interrupted (limit of time, of memory or [`Vm::interrupter`]).
    pub fn is_termination(&self) -> bool {
        self.0.is_empty()
    }
    /// The thrown value; undefined for an interruption.
    pub fn value(&self) -> Value {
        self.0.or_undefined()
    }
}

impl Default for Vm {
    fn default() -> Vm {
        Vm::new()
    }
}

/// The default budget of the Rust stack. The main thread of Windows has only 1 MB.
const STACK_BUDGET: usize = if cfg!(windows) { 600 << 10 } else { 1 << 20 };

impl Vm {
    /// A new engine with one realm.
    pub fn new() -> Vm {
        let slab = || Rc::new(RefCell::new(HandleSlab { vals: Vec::new(), free: Vec::new() }));
        let seed = Instant::now();
        let mut vm = Vm {
            heap: heap::Heap::new(),
            stack: Vec::new(),
            stack_end: 0,
            regex_room: Default::default(),
            bare_protos: (0, 0, NONE),
            no_descriptor: (ObjId::NONE, 0),
            iter_places: [const { std::cell::Cell::new(((0, NONE), 0)) }; 2],
            top: 0,
            frames: Vec::new(),
            runs: Vec::new(),
            cur: Vm::empty_frame(),
            last_dst: 0,
            realm: 0,
            caller: 0,
            refuse_clone: None,
            realms: Vec::new(),
            jobs: VecDeque::new(),
            modules: Vec::new(),
            loader: None,
            import_meta: None,
            stack_limit: 0,
            stack_budget: STACK_BUDGET,
            entered: 0,
            deadline: None,
            names: Default::default(),
            stopped: Vec::new(),
            interrupt: Arc::new(AtomicBool::new(false)),
            handles: slab(),
            weak: slab(),
            rejections: Vec::new(),
            errors: Vec::new(),
            join_stack: Vec::new(),
            symbols: Default::default(),
            rng: 0,
            tz: None,
            locale: "en-US".into(),
            gen_out: GenOut::Done,
            kept: Default::default(),
            pinned: Vec::new(),
            clean_protos: 0,
            gc_stress: false,
            gc_gap: 0,
            can_block: false,
            learning: Vec::new(),
            wasm: None,
            wasm_host: None,
        };
        // The seed comes from the random hash of the standard library and from the clock.
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(seed.elapsed().as_nanos());
        vm.rng = h.finish() | 1;
        vm.new_realm();
        vm
    }
    /// Adds a realm with its own built-in objects.
    pub fn new_realm(&mut self) -> RealmId {
        let mark = self.heap.temp.len();
        let global = self.heap.new_obj(ObjId::NONE, Kind::Ordinary);
        let r = builtins::create_realm(self, global);
        self.heap.temp.truncate(mark);
        RealmId(r)
    }
    /// A new realm whose global object becomes `window`. What was under this number moves to a new one together with
    /// its realm, so all references made so far see the new page from now on, like `WindowProxy`.
    pub fn renew_realm(&mut self, window: ObjId) -> RealmId {
        self.vacate(window);
        let mark = self.heap.temp.len();
        let r = builtins::create_realm(self, window);
        self.heap.temp.truncate(mark);
        RealmId(r)
    }
    /// Moves the content of an object to a new number and leaves an empty object under the old one.
    fn vacate(&mut self, o: ObjId) {
        let new = self.heap.new_obj(ObjId::NONE, Kind::Ordinary);
        // From now on the realm holds it, and an entry in the journal would keep the old page forever.
        self.heap.temp.pop();
        self.heap.swap_objects(o, new);
        for r in self.realms.iter_mut().filter(|r| r.global == o) {
            r.global = new;
        }
    }
    /// Puts a host object without a prototype under the number `window`, such as a window of a page from another site.
    pub fn replace_window(&mut self, window: ObjId, class: Rc<dyn HostClass>, data: Box<dyn Any>) {
        self.vacate(window);
        self.heap.objs[window.0].kind = Kind::Host(Box::new(HostData { class, data, realm: self.realm as u16 }));
        self.heap.make_dict(window);
    }
    /// From now on the realm lives only as long as somebody holds something from it.
    pub fn release_realm(&mut self, r: RealmId) {
        self.realms[r.0].pinned = false;
    }
    pub fn current_realm(&self) -> RealmId {
        RealmId(self.realm)
    }
    /// The realm of the code that called the native function running now.
    pub fn caller_realm(&self) -> RealmId {
        RealmId(self.caller)
    }
    /// The realm of the nearest caller that does not run in the current realm. Without one: the current.
    pub fn outer_realm(&self) -> RealmId {
        let own = self.realm;
        let other = self.frames.iter().skip(1).chain([&self.cur]).rev().map(|f| f.realm as usize).find(|&r| r != own);
        RealmId(other.unwrap_or(own))
    }
    /// The realm of a node or another host object.
    pub fn realm_of(&self, v: Value) -> Option<RealmId> {
        self.home_realm(v.as_obj()?).map(RealmId)
    }
    /// The realm in which the function was made.
    pub fn realm_of_function(&mut self, v: Value) -> Option<RealmId> {
        self.function_realm(v.as_obj()?).ok().map(RealmId)
    }
    pub fn realms_alive(&self) -> usize {
        self.realms.iter().filter(|r| !r.is_dead()).count()
    }
    /// Runs `f` in the given realm.
    pub fn in_realm<T>(&mut self, r: RealmId, f: impl FnOnce(&mut Vm) -> T) -> T {
        let old = std::mem::replace(&mut self.realm, r.0);
        let out = f(self);
        self.realm = old;
        out
    }
    /// The global object of the current realm.
    pub fn global(&self) -> ObjId {
        self.realms[self.realm].global
    }

    // ----- the life of values -----

    /// Values that the engine gives during `f` live until its end.
    pub fn scope<T>(&mut self, f: impl FnOnce(&mut Vm) -> T) -> T {
        let mark = self.heap.temp.len();
        let r = f(self);
        self.heap.temp.truncate(mark);
        r
    }
    pub fn handle(&self, v: impl Into<Value>) -> Handle {
        Handle::new(&self.handles, v.into())
    }
    pub fn weak_handle(&self, o: ObjId) -> WeakHandle {
        WeakHandle(Handle::new(&self.weak, Value::obj(o)))
    }

    // ----- uruchamianie -----

    /// An entry from the code of the host: sets the limit of the stack relative to the current place.
    pub(crate) fn enter_host<T>(&mut self, f: impl FnOnce(&mut Vm) -> JsResult<T>) -> JsResult<T> {
        if self.entered == 0 {
            self.stack_limit = stack_addr().saturating_sub(self.stack_budget);
            self.heap.fuel = 0;
        }
        self.entered += 1;
        let r = f(self);
        self.entered -= 1;
        r
    }
    /// Runs a script in the current realm and gives its final value. `name` (an address) goes to messages and stacks.
    pub fn eval(&mut self, src: &str, name: &str) -> JsResult {
        let s = self.compile(src, name)?;
        self.run(&s)
    }
    /// Checks the syntax of a script and prepares it for running. Bodies of functions are compiled only at the first
    /// call.
    pub fn compile(&mut self, src: &str, name: &str) -> JsResult<Handle> {
        self.compile_known(src, name, None)
    }
    /// The same with what an earlier visit learned about exactly this source.
    pub fn compile_known(&mut self, src: &str, name: &str, known: Option<Known>) -> JsResult<Handle> {
        self.enter_host(|vm| {
            let (t, _) = vm.compile_whole(src, name, false, known)?;
            let f = vm.program_closure(t, heap::NONE, ObjId::NONE);
            Ok(vm.handle(f))
        })
    }
    /// Runs a script from [`Vm::compile`].
    pub fn run(&mut self, script: &Handle) -> JsResult {
        let (f, this) = (script.get(self), Value::obj(self.global()));
        self.call_function(f, this, &[])
    }
    /// Calls a function from the code of the host (such as a listener of an event).
    pub fn call_function(&mut self, f: Value, this: Value, args: &[Value]) -> JsResult {
        self.enter_host(|vm| vm.call(f, this, args))
    }
    /// A script that runs longer will be interrupted. `clock` tells how long this thread has worked, if the system knows. On a busy
    /// computer that is much less than what has passed, and only work counts: the page isn't to blame for the rest.
    pub fn set_limit(&mut self, limit: Option<Duration>, clock: fn() -> Option<Duration>) {
        self.deadline = limit.map(|limit| interp::Deadline { at: Instant::now() + limit, limit, spare: limit.saturating_sub(Duration::from_secs(1)), clock, began: clock() });
        self.heap.fuel = 0;
    }
    /// A flag that can be set from another thread to interrupt a script. The host itself puts it out afterwards.
    pub fn interrupter(&self) -> Arc<AtomicBool> {
        self.interrupt.clone()
    }
    /// A function called every few thousand instructions of a script with a deadline, and while its text is parsed. In it the host can do something that must
    /// not wait for the end of the script. It says whether it did anything.
    pub fn set_pause(&mut self, f: Option<fn() -> bool>) {
        self.heap.pause = f;
    }
    /// Does something outside of the script, whose limit of time stands still meanwhile.
    pub fn apart<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let began = Instant::now();
        let out = f();
        self.deadline = self.deadline.map(|d| d.later(began.elapsed()));
        out
    }
    /// The limit of memory of the heap in bytes (1 GB by default). A script that crosses it is interrupted.
    pub fn set_memory_limit(&mut self, bytes: usize) {
        self.heap.limit = bytes;
    }
    /// Shares a limit of memory with other engines, next to the own one.
    pub fn join_pool(&mut self, pool: Arc<Pool>) {
        self.heap.pool = Some(heap::Member::new(pool));
    }
    /// Tells the pool how much memory the engine has now. During a script that happens by itself.
    pub fn tell_pool(&mut self) {
        self.heap.over(0);
    }
    /// The counter of bytes outside the heap that belong to the engine all the same.
    pub fn outside(&self) -> Arc<AtomicUsize> {
        self.heap.outside.clone()
    }
    /// The object `WebAssembly` of the current realm, made at the first question. It isn't put in the global object, so that
    /// pages without it pay nothing.
    pub fn web_assembly(&mut self, host: WasmHost) -> ObjId {
        self.wasm_host = Some(host);
        builtins::wasm::namespace(self)
    }
    /// How much of the Rust stack nested calls can take (about 1 MB by default).
    pub fn set_stack_budget(&mut self, bytes: usize) {
        self.stack_budget = bytes;
    }
    pub fn stats(&self) -> HeapStats {
        self.heap.stats()
    }
    /// How many collections have finished.
    pub fn collections(&self) -> u32 {
        self.heap.gc_count
    }
    /// The longest time for which the collector stopped scripts.
    pub fn longest_pause(&self) -> Duration {
        self.heap.longest_pause
    }
    /// A step of the collector at every occasion, with every result checked; only for testing the engine.
    #[doc(hidden)]
    pub fn set_gc_stress(&mut self, on: bool) {
        self.gc_stress = on;
        self.heap.verify = on;
    }
    /// Allows `Atomics.wait` (forbidden in the thread of a window).
    pub fn set_can_block(&mut self, on: bool) {
        self.can_block = on;
    }
    /// Sets the time zone from data in the TZif format. Without it the engine reads the zone of the system at first
    /// use. `false` when the data are not correct.
    pub fn set_time_zone(&mut self, name: &str, tzif: &[u8]) -> bool {
        let z = tz::Zone::parse(name, tzif);
        let ok = z.is_some();
        self.tz = z.map(Rc::new).or(self.tz.take());
        ok
    }
    /// The default language for `Intl` and the methods `toLocale*String`, such as `pl-PL`.
    pub fn set_locale(&mut self, tag: &str) {
        self.locale = tag.into();
    }
    /// Handling of `import()`.
    pub fn set_import_handler(&mut self, f: impl Fn(&mut Vm, ImportRequest) + 'static) {
        self.loader = Some(Rc::new(f));
    }
    /// Filling in `import.meta`: the object and the name of the module.
    pub fn set_import_meta_handler(&mut self, f: impl Fn(&mut Vm, ObjId, &str) + 'static) {
        self.import_meta = Some(Rc::new(f));
    }
    /// Dopisuje mikrozadanie (`queueMicrotask`).
    pub fn queue_microtask(&mut self, f: Value, args: &[Value]) {
        self.jobs.push_back(interp::Job::Call { func: f, args: args.to_vec() });
    }
    pub fn has_microtasks(&self) -> bool {
        !self.jobs.is_empty()
    }

    // ----- errors -----

    pub(crate) fn report_error(&mut self, v: Value) {
        self.errors.push(self.handle(v));
    }
    /// Exceptions from jobs that nobody could catch.
    pub fn take_errors(&mut self) -> Vec<Handle> {
        std::mem::take(&mut self.errors)
    }
    /// Promises rejected without handling: the promise and the reason. Call it after microtasks.
    pub fn take_rejections(&mut self) -> Vec<(Handle, Handle)> {
        let list = std::mem::take(&mut self.rejections);
        list.into_iter()
            .filter_map(|p| {
                let v = match self.promise_data(p) {
                    Some(PromiseData { state: PState::Rejected(v), handled: false }) => *v,
                    _ => return None,
                };
                Some((self.handle(p), self.handle(v)))
            })
            .collect()
    }
    /// The state of a promise: `None` when it waits, `Ok` or `Err` with the value once settled.
    pub fn promise_result(&mut self, p: ObjId) -> Option<Result<Value, Value>> {
        let d = self.promise_data(p)?;
        match d.state {
            PState::Fulfilled(v) => Some(Ok(v)),
            PState::Rejected(v) => Some(Err(v)),
            _ => None,
        }
    }
    /// The message, place and stack of an exception. Does not run code of the page.
    pub fn describe(&mut self, e: Throw) -> ErrorInfo {
        if e.is_termination() {
            let trace = std::mem::take(&mut self.stopped);
            return ErrorInfo { message: "Script terminated".into(), stack: self.frames_text(&trace), ..ErrorInfo::default() };
        }
        let mut info = ErrorInfo { message: self.error_text(e.0), ..ErrorInfo::default() };
        if let Some(o) = e.0.as_obj()
            && let Kind::Error(t) = &self.heap.objs[o.0].kind
        {
            if let Some(f) = t.first() {
                (info.line, info.column) = f.script.line_col(f.pos);
                info.file = f.script.name.clone();
            }
            info.stack = self.stack_text(o);
        } else if let Some(s) = e.0.as_obj().and_then(|o| self.own(o, atoms::stack)).and_then(|p| p.v.as_str()) {
            // `DOMException` is not a built-in error, but it also knows where it came from.
            info.stack = self.text(s);
            info.message = info.stack.lines().next().unwrap_or_default().to_owned();
        }
        info
    }

    // ----- obiekty -----

    /// Pusty obiekt `{}`.
    pub fn object(&mut self) -> ObjId {
        self.new_object()
    }
    /// Pusty obiekt o podanym prototypie.
    pub fn object_with_proto(&mut self, proto: Option<ObjId>) -> ObjId {
        self.heap.new_obj(proto.unwrap_or(ObjId::NONE), Kind::Ordinary)
    }
    pub fn array(&mut self, items: Vec<Value>) -> ObjId {
        self.new_array(items)
    }
    /// Elements of an iterable object (an array, a `Set` and so on).
    pub fn iterate(&mut self, v: Value) -> JsResult<Vec<Value>> {
        self.collect_iter(v)
    }
    /// What an array of the browser's own code holds. Unlike [`Vm::iterate`] it runs no script.
    pub fn elements(&self, v: Value) -> &[Value] {
        match v.as_obj().map(|o| &self.heap.objs[o.0].kind) {
            Some(Kind::Array(a)) => a,
            _ => &[],
        }
    }
    pub fn is_function(&self, v: Value) -> bool {
        self.is_callable(v)
    }
    /// Changes the prototype of an object (for example when the hierarchy of the DOM is built).
    pub fn set_prototype(&mut self, o: ObjId, proto: Option<ObjId>) {
        self.heap.set_proto(o, proto.unwrap_or(ObjId::NONE));
    }
    pub fn prototype(&self, o: ObjId) -> Option<ObjId> {
        self.heap.proto_of(o).some()
    }
    /// The prototype for an object made with a constructor of the host: takes derived classes into account (`class X
    /// extends HTMLElement`).
    pub fn proto_for(&mut self, a: &Args, default: ObjId) -> JsResult<ObjId> {
        match a.new_target.as_obj() {
            Some(f) => Ok(self.get(f, atoms::prototype)?.as_obj().unwrap_or(default)),
            None => Ok(default),
        }
    }
    /// A function of the host; the closure can capture Rust data.
    pub fn function(&mut self, name: &str, len: u8, f: impl Fn(&mut Vm, Args) -> JsResult + 'static) -> ObjId {
        self.host_fn(name, len, 0, false, Rc::new(f))
    }
    fn host_fn(&mut self, name: &str, len: u8, prefix: u8, ctor: bool, f: Rc<object::HostCall>) -> ObjId {
        let name = self.heap.key(name);
        // The field `f` in `Native` is not used here.
        let n = Native { f: builtins::nothing, quick: None, name, len, ctor, prefix, realm: self.realm as u16, host: false };
        let proto = self.intr(builtins::I::FunctionProto);
        let o = self.heap.new_obj(proto, Kind::HostFn(Box::new(HostFn { f, n })));
        self.heap.objs[o.0].flags |= Obj::LAZY;
        o
    }
    /// Adds a method to an object (usually a prototype or the global object).
    pub fn define_fn(&mut self, o: ObjId, name: &str, len: u8, f: impl Fn(&mut Vm, Args) -> JsResult + 'static) -> ObjId {
        let v = self.function(name, len, f);
        // Methods of WebIDL interfaces are enumerable.
        self.define_value(o, name, Value::obj(v), true);
        v
    }
    /// Adds a property with a getter and an optional setter.
    pub fn define_accessor(
        &mut self,
        o: ObjId,
        name: &str,
        get: impl Fn(&mut Vm, Args) -> JsResult + 'static,
        set: Option<NativeFn>,
    ) {
        let g = self.host_fn(name, 0, 1, false, Rc::new(get));
        let s = set.map(|s| Value::obj(self.host_fn(name, 1, 2, false, Rc::new(s))));
        let key = self.heap.key(name);
        let d = Desc { get: Some(Value::obj(g)), set: s, flags: E | C, mask: E | C, ..Desc::default() };
        let _ = self.define(o, key, &d);
    }
    /// Defines an ordinary property; `enumerable` decides whether `for-in` sees it.
    pub fn define_value(&mut self, o: ObjId, name: &str, v: Value, enumerable: bool) {
        let key = self.heap.key(name);
        let _ = self.define(o, key, &Desc::data(v, if enumerable { WEC } else { WC }));
    }
    /// A constant, such as `Node.ELEMENT_NODE`.
    pub fn define_const(&mut self, o: ObjId, name: &str, v: Value) {
        let key = self.heap.key(name);
        let _ = self.define(o, key, &Desc::data(v, E));
    }
    /// Creates a constructor with a prototype and writes it to the global object. Gives the constructor and the
    /// prototype. `Args::is_new` tells whether `new` was used.
    pub fn define_class(
        &mut self,
        name: &str,
        len: u8,
        parent: Option<(ObjId, ObjId)>,
        f: impl Fn(&mut Vm, Args) -> JsResult + 'static,
    ) -> (ObjId, ObjId) {
        let object_proto = self.intr(builtins::I::ObjectProto);
        let ctor = self.host_fn(name, len, 0, true, Rc::new(f));
        let proto = self.heap.new_obj(parent.map_or(object_proto, |p| p.1), Kind::Ordinary);
        if let Some((c, _)) = parent {
            self.heap.set_proto(ctor, c);
        }
        self.materialize(ctor);
        self.heap.add_prop(ctor, atoms::prototype, Value::obj(proto), 0);
        self.heap.add_prop(proto, atoms::constructor, Value::obj(ctor), WC);
        let tag = self.string(name);
        self.heap.add_prop(proto, atoms::sym_to_string_tag, tag, C);
        let g = self.global();
        self.define_value(g, name, Value::obj(ctor), false);
        (ctor, proto)
    }
    /// An object with Rust data and the behaviour of the class `class`.
    pub fn new_host_object(&mut self, class: Rc<dyn HostClass>, proto: ObjId, data: Box<dyn Any>) -> ObjId {
        let exotic = class.exotic();
        let o = self.heap.new_obj(proto, Kind::Host(Box::new(HostData { class, data, realm: self.realm as u16 })));
        if exotic {
            // A class of fields of its own, so that caches don't take it for an ordinary one.
            self.heap.make_dict(o);
        }
        o
    }
    /// The data of a host object, if they are of the type `T`.
    pub fn host_data<T: 'static>(&self, v: impl Into<Value>) -> Option<&T> {
        match &self.heap.objs[v.into().as_obj()?.0].kind {
            Kind::Host(h) => h.data.downcast_ref(),
            _ => None,
        }
    }
    pub fn host_data_mut<T: 'static>(&mut self, v: impl Into<Value>) -> Option<&mut T> {
        match &mut self.heap.objs[v.into().as_obj()?.0].kind {
            Kind::Host(h) => h.data.downcast_mut(),
            _ => None,
        }
    }
    /// A key of hidden fields: not visible for the code of a page.
    pub fn private_key(&mut self, name: &str) -> PropKey {
        // Realms of one engine have common keys, because their objects meet.
        if let Some(k) = self.pinned.iter().find(|p| *p.0 == *name) {
            return k.1;
        }
        let desc = self.heap.str_from(name);
        let v = self.heap.new_symbol(Some(desc), true, false);
        // The host holds the key, so the symbol has to live always.
        let key = PropKey(v.as_sym().unwrap_or(0));
        self.pinned.push((name.into(), key, self.handle(v)));
        key
    }
    /// Writes a value to a hidden field of an object.
    pub fn set_hidden(&mut self, o: ObjId, key: PropKey, v: Value) {
        match self.heap.find(self.heap.objs[o.0].shape, key) {
            Some((slot, _)) => self.heap.objs[o.0].slots[slot as usize] = v,
            None => self.heap.add_prop(o, key, v, W),
        }
    }
    pub fn hidden(&self, o: ObjId, key: PropKey) -> Value {
        match self.heap.find(self.heap.objs[o.0].shape, key) {
            Some((slot, _)) => self.heap.objs[o.0].slots[slot as usize],
            None => Value::UNDEFINED,
        }
    }
    /// The key of the symbol `Symbol.iterator`, needed by iterable objects of the host.
    pub fn iterator_symbol() -> PropKey {
        atoms::sym_iterator
    }
    /// The function `Array.prototype.values`: the iterator of objects with `length` and indices.
    pub fn array_values_fn(&self) -> Value {
        Value::obj(self.intr(builtins::I::ArrayValues))
    }

    /// A direct `eval` in a function of the page.
    pub(crate) fn direct_eval(&mut self, src: Value, site: &code::EvalSite, strict: bool) -> JsResult {
        let Some(s) = src.as_str() else { return Ok(src) };
        let bytes: Rc<[u8]> = self.heap.flat(s).to_wtf8().into();
        let mut names = Vec::new();
        let mut scope = site.scope.as_ref();
        while let Some(i) = scope {
            names.extend(i.vars.iter().map(|v| v.name));
            scope = i.parent.as_ref();
        }
        let ctx = Ctx { strict, ..site.ctx };
        let opt =
            Options { module: false, eval: true, ctx, private_names: &names, stack_limit: self.stack_limit, known: None };
        let outer = compiler::Outer { scope: site.scope.clone(), ctx, eval: true };
        let (t, _) = self.compile_source(bytes, "eval", opt, Some(outer))?;
        let home = match self.cur.func.some().map(|f| &self.heap.objs[f.0].kind) {
            Some(Kind::Function(Closure { home, .. })) => *home,
            _ => ObjId::NONE,
        };
        let f = self.program_closure(t, self.cur.env, home);
        let this = self.stack[self.cur.base - 1].or_undefined();
        self.call(Value::obj(f), this, &[])
    }
    /// `eval` called indirectly works in the global scope.
    pub(crate) fn indirect_eval(&mut self, src: Value) -> JsResult {
        let Some(s) = src.as_str() else { return Ok(src) };
        let bytes: Rc<[u8]> = self.heap.flat(s).to_wtf8().into();
        let t = self.compile_eval(bytes)?;
        self.run_eval(t)
    }
    /// Code of a global `eval`, ready to run.
    pub(crate) fn compile_eval(&mut self, src: Rc<[u8]>) -> JsResult<code::Template> {
        let ctx = Ctx::default();
        let opt = Options { module: false, eval: true, ctx, private_names: &[], stack_limit: self.stack_limit, known: None };
        let outer = compiler::Outer { scope: None, ctx, eval: true };
        Ok(self.compile_source(src, "eval", opt, Some(outer))?.0)
    }
    pub(crate) fn run_eval(&mut self, t: code::Template) -> JsResult {
        let f = self.program_closure(t, heap::NONE, ObjId::NONE);
        let this = Value::obj(self.global());
        self.call(Value::obj(f), this, &[])
    }
}
