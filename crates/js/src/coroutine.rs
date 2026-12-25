//! Generators, async functions, promises, microtasks and iteration.
//!
//! Suspending a function means copying its window of registers to the generator object, and resuming it means putting
//! the window back on top of the stack.

use crate::atoms;
use crate::builtins::I;
use crate::code::Op;
use crate::interp::{F_ENTRY, Frame, GenOut, Iter, Job, Vm};
use crate::object::*;
use crate::value::{ObjId, PropKey, Value};
use std::collections::VecDeque;

impl Vm {
    // ----- wstrzymywanie i wznawianie -----

    fn new_gen(&mut self, kind: GenKind, proto: ObjId, promise: Value) -> ObjId {
        let g = GenData {
            kind,
            state: GenState::Start,
            code: None,
            func: self.cur.func,
            pc: 0,
            env: self.cur.env,
            envs: 0,
            realm: self.cur.realm,
            new_target: self.cur.new_target,
            window: Vec::new(),
            promise,
            queue: VecDeque::new(),
        };
        let g = self.heap.new_obj(proto, Kind::Generator(Box::new(g)));
        self.cur.gen_obj = g;
        g
    }
    pub(crate) fn gen_data(&mut self, g: ObjId) -> Option<&mut GenData> {
        match &mut self.heap.objs[g.0].kind {
            Kind::Generator(d) => Some(d),
            _ => None,
        }
    }
    /// Stores the current frame in its generator object.
    fn save_frame(&mut self, state: GenState) {
        let Vm { heap, stack, cur, .. } = self;
        if let Kind::Generator(d) = &mut heap.objs[cur.gen_obj.0].kind {
            let window = &stack[cur.base - 2..cur.base + cur.code.nregs as usize];
            d.window.clear();
            d.window.extend_from_slice(window);
            d.code = Some(cur.code.clone());
            d.pc = cur.pc;
            d.env = cur.env;
            d.envs = cur.envs;
            d.state = state;
        }
    }
    pub(crate) fn suspend(&mut self) {
        self.save_frame(GenState::Suspended);
    }
    /// The end of the introduction: the generator comes to be, and the frame waits for the first resumption.
    pub(crate) fn start_generator(&mut self) -> JsResult {
        let (is_async, is_gen) = (self.cur.code.is_async, self.cur.code.is_gen);
        let g = if is_gen {
            let f = self.cur.func;
            let default = if is_async { I::AsyncGeneratorProto } else { I::GeneratorProto };
            let proto = match self.get(f, atoms::prototype)?.as_obj() {
                Some(p) => p,
                None => self.realms[self.cur.realm as usize].intr[default as usize],
            };
            self.new_gen(if is_async { GenKind::AsyncGen } else { GenKind::Sync }, proto, Value::UNDEFINED)
        } else {
            // A module: the result is a promise only with `await` at the top level.
            let p = if is_async { Value::obj(self.new_promise()) } else { Value::UNDEFINED };
            self.new_gen(GenKind::AsyncFn, ObjId::NONE, p)
        };
        self.save_frame(GenState::Start);
        Ok(Value::obj(g))
    }
    /// Resumes a suspended frame and waits until it is suspended again or ends.
    pub(crate) fn resume(&mut self, g: ObjId, mode: Mode, v: Value) -> JsResult {
        self.guard()?;
        let (top, realm) = (self.top, self.realm);
        let n = self.gen_data(g).map_or(0, |d| d.window.len());
        self.reserve(top + n + 1)?;
        let Vm { heap, stack, .. } = self;
        let Kind::Generator(d) = &mut heap.objs[g.0].kind else { return Ok(Value::UNDEFINED) };
        let Some(code) = d.code.take() else { return Ok(Value::UNDEFINED) };
        stack[top..top + n].copy_from_slice(&d.window);
        d.window.clear();
        d.state = GenState::Running;
        let base = top + 2;
        let frame = Frame {
            func: d.func,
            base,
            pc: d.pc,
            env: d.env,
            envs: d.envs,
            dst: 0,
            flags: F_ENTRY,
            realm: d.realm,
            gen_obj: g,
            new_target: d.new_target,
            code,
        };
        self.top = base + frame.code.nregs as usize;
        self.realm = frame.realm as usize;
        let mut pending = None;
        let reg = |r: u16| base + r as usize;
        let mut pc = frame.pc;
        match frame.code.ops[pc as usize - 1] {
            Op::Yield { dst, .. } => match mode {
                Mode::Throw => pending = Some(Throw(v)),
                _ => {
                    self.stack[reg(dst)] = v;
                    // Behind `Yield` stands a jump to the path of `return()`.
                    pc += (mode == Mode::Next) as u32;
                }
            },
            Op::YieldRaw { mode: m, val, .. } => {
                self.stack[reg(m)] = Value::int(mode as i32);
                self.stack[reg(val)] = v;
            }
            Op::Await { dst, .. } => match mode {
                Mode::Throw => pending = Some(Throw(v)),
                _ => self.stack[reg(dst)] = v,
            },
            _ => {}
        }
        self.frames.push(std::mem::replace(&mut self.cur, Frame { pc, ..frame }));
        let r = self.run_from(pending);
        self.top = top;
        self.realm = realm;
        let (Ok(v) | Err(Throw(v))) = r;
        self.root(v);
        r
    }
    fn finish_gen(&mut self, g: ObjId) {
        if let Some(d) = self.gen_data(g) {
            d.state = GenState::Done;
            d.window = Vec::new();
            d.code = None;
        }
        self.gen_out = GenOut::Done;
    }
    /// An interrupted script: the generator is finished, nothing gets settled.
    pub(crate) fn abandon_gen(&mut self) -> Option<Value> {
        if let Some(g) = self.cur.gen_obj.some() {
            self.finish_gen(g);
        }
        None
    }
    /// `return` in a generator or an async function; gives the result of the call.
    pub(crate) fn frame_returned(&mut self, v: Value) -> JsResult {
        let g = self.cur.gen_obj;
        let (is_async, is_gen) = (self.cur.code.is_async, self.cur.code.is_gen);
        if !is_async {
            self.finish_gen(g);
            return Ok(v);
        }
        if is_gen {
            self.finish_gen(g);
            self.complete_request(g, Ok(v), true);
            return Ok(Value::UNDEFINED);
        }
        if g.is_none() {
            let p = self.new_promise();
            self.resolve_promise(p, v)?;
            return Ok(Value::obj(p));
        }
        self.finish_gen(g);
        if let Some(p) = self.gen_data(g).and_then(|d| d.promise.as_obj()) {
            self.resolve_promise(p, v)?;
        }
        Ok(Value::UNDEFINED)
    }
    /// An exception leaves the frame. `Some`: it is an async function and this is its result.
    pub(crate) fn frame_threw(&mut self, e: Throw) -> Option<Value> {
        let g = self.cur.gen_obj;
        let (is_async, is_gen) = (self.cur.code.is_async, self.cur.code.is_gen);
        if g.some().is_some() {
            self.finish_gen(g);
        }
        if !is_async {
            return None;
        }
        if is_gen {
            g.some()?;
            self.complete_request(g, Err(e), true);
            return Some(Value::UNDEFINED);
        }
        let p = match g.some() {
            Some(g) => self.gen_data(g)?.promise.as_obj()?,
            None => self.new_promise(),
        };
        self.reject_promise(p, e.0);
        Some(if g.is_none() { Value::obj(p) } else { Value::UNDEFINED })
    }
    /// `yield` gave a value.
    pub(crate) fn yielded(&mut self, v: Value, plain: bool) -> JsResult {
        let g = self.cur.gen_obj;
        if self.cur.code.is_async {
            self.complete_request(g, Ok(v), false);
            return Ok(Value::UNDEFINED);
        }
        self.gen_out = if plain { GenOut::Yield } else { GenOut::Raw };
        Ok(v)
    }
    /// Suspends the function until `v` is settled. The result is the promise of the whole function when it is
    /// suspended for the first time.
    pub(crate) fn await_value(&mut self, v: Value) -> JsResult {
        let p = self.promise_resolve(v)?;
        let first = self.cur.gen_obj.is_none();
        let mut out = Value::UNDEFINED;
        if first {
            out = Value::obj(self.new_promise());
            self.new_gen(GenKind::AsyncFn, ObjId::NONE, out);
        }
        let state = if self.cur.code.is_gen { GenState::Running } else { GenState::Suspended };
        self.save_frame(state);
        self.add_reaction(p, Reaction::Await(self.cur.gen_obj));
        Ok(out)
    }
    /// A step of an ordinary generator: `None` after the end.
    fn gen_step(&mut self, g: ObjId) -> JsResult<Option<Value>> {
        let v = self.gen_resume(g, Mode::Next, Value::UNDEFINED)?;
        match self.gen_out {
            GenOut::Done => Ok(None),
            GenOut::Yield => Ok(Some(v)),
            GenOut::Raw => self.unpack_result(v),
        }
    }
    /// Resumes an ordinary generator; the kind of the result stays in `gen_out`.
    pub(crate) fn gen_resume(&mut self, g: ObjId, mode: Mode, v: Value) -> JsResult {
        let state = match self.gen_data(g) {
            Some(d) if d.kind == GenKind::Sync => d.state,
            _ => return Err(self.type_error("next method called on incompatible receiver")),
        };
        match state {
            GenState::Running => return Err(self.type_error("Generator is already running")),
            GenState::Start if mode != Mode::Next => self.finish_gen(g),
            GenState::Start | GenState::Suspended => return self.resume(g, mode, v),
            _ => {}
        }
        self.gen_out = GenOut::Done;
        match mode {
            Mode::Next => Ok(Value::UNDEFINED),
            Mode::Return => Ok(v),
            Mode::Throw => Err(Throw(v)),
        }
    }

    // ----- generatory asynchroniczne -----

    pub(crate) fn async_gen_enqueue(&mut self, g: Value, mode: Mode, value: Value) -> JsResult {
        let p = self.new_promise();
        let cap = Cap { promise: Value::obj(p), resolve: Value::EMPTY, reject: Value::EMPTY };
        let state = match g.as_obj().and_then(|g| self.gen_data(g)) {
            Some(d) if d.kind == GenKind::AsyncGen => {
                d.queue.push_back(GenRequest { mode, value, cap });
                d.state
            }
            _ => {
                let e = self.type_error("next method called on incompatible receiver");
                self.reject_promise(p, e.0);
                return Ok(Value::obj(p));
            }
        };
        if let Some(g) = g.as_obj()
            && !matches!(state, GenState::Running | GenState::Draining)
        {
            self.async_gen_drain(g)?;
        }
        Ok(Value::obj(p))
    }
    fn complete_request(&mut self, g: ObjId, r: JsResult, done: bool) {
        let Some(q) = self.gen_data(g).and_then(|d| d.queue.pop_front()) else { return };
        match r {
            Ok(v) => {
                let v = self.iter_result(v, done);
                if let Some(p) = q.cap.promise.as_obj() {
                    self.fulfill_promise(p, v);
                }
            }
            Err(e) => {
                if let Some(p) = q.cap.promise.as_obj() {
                    self.reject_promise(p, e.0);
                }
            }
        }
    }
    /// Handles the following requests as long as the generator isn't waiting for something.
    fn async_gen_drain(&mut self, g: ObjId) -> JsResult<()> {
        loop {
            self.tick()?;
            let Some(d) = self.gen_data(g) else { return Ok(()) };
            let Some(q) = d.queue.front().copied() else { return Ok(()) };
            if d.state == GenState::Start && q.mode != Mode::Next {
                self.finish_gen(g);
            }
            let Some(d) = self.gen_data(g) else { return Ok(()) };
            match (d.state, q.mode) {
                (GenState::Running | GenState::Draining, _) => return Ok(()),
                (GenState::Start | GenState::Suspended, m) => {
                    self.resume(g, m, q.value)?;
                }
                (GenState::Done, Mode::Next) => self.complete_request(g, Ok(Value::UNDEFINED), true),
                (GenState::Done, Mode::Throw) => self.complete_request(g, Err(Throw(q.value)), true),
                (GenState::Done, Mode::Return) => match self.promise_resolve(q.value) {
                    Ok(p) => {
                        if let Some(d) = self.gen_data(g) {
                            d.state = GenState::Draining;
                        }
                        self.add_reaction(p, Reaction::Await(g));
                        return Ok(());
                    }
                    Err(e) if e.0.is_empty() => return Err(e),
                    Err(e) => self.complete_request(g, Err(e), true),
                },
            }
        }
    }
    /// An iterator without the method `throw` in `yield*`: it has to be closed.
    pub(crate) fn close_delegate(&mut self, o: ObjId, is_async: bool) -> JsResult<()> {
        if let Some(m) = self.get_method(o, atoms::return_)? {
            let r = self.call(m, Value::obj(o), &[])?;
            // An asynchronous one should still await the result; an error is coming in a moment anyway.
            if !r.is_object() && !is_async {
                return Err(self.iter_result_error(r));
            }
        }
        Ok(())
    }

    // ----- obietnice -----

    pub fn new_promise(&mut self) -> ObjId {
        let proto = self.intr(I::PromiseProto);
        self.new_promise_in(proto)
    }
    pub(crate) fn new_promise_in(&mut self, proto: ObjId) -> ObjId {
        let d = PromiseData { state: PState::Pending, handled: false };
        self.heap.new_obj(proto, Kind::Promise(d))
    }
    pub(crate) fn promise_data(&mut self, p: ObjId) -> Option<&mut PromiseData> {
        match &mut self.heap.objs[p.0].kind {
            Kind::Promise(d) => Some(d),
            _ => None,
        }
    }
    fn settle(&mut self, p: ObjId, ok: bool, v: Value) {
        let Some(d) = self.promise_data(p) else { return };
        if let PState::Fulfilled(_) | PState::Rejected(_) = d.state {
            return;
        }
        let old = std::mem::replace(&mut d.state, if ok { PState::Fulfilled(v) } else { PState::Rejected(v) });
        let handled = d.handled;
        match old {
            PState::Awaited(g) => self.jobs.push_back(Job::Reaction { reaction: Reaction::Await(g), ok, value: v }),
            PState::Waited(r) => {
                self.jobs.push_back(Job::Reaction { reaction: r.first, ok, value: v });
                self.jobs.extend(r.rest.into_iter().map(|reaction| Job::Reaction { reaction, ok, value: v }));
            }
            _ => {}
        }
        if !ok && !handled {
            self.rejections.push(p);
        }
    }
    pub(crate) fn fulfill_promise(&mut self, p: ObjId, v: Value) {
        self.settle(p, true, v);
    }
    /// Rejects the promise.
    pub fn reject_promise(&mut self, p: ObjId, reason: Value) {
        self.settle(p, false, reason);
    }
    /// Settles a promise with a value; objects with `then` are followed.
    pub fn resolve_promise(&mut self, p: ObjId, v: Value) -> JsResult<()> {
        let Some(o) = v.as_obj() else {
            self.fulfill_promise(p, v);
            return Ok(());
        };
        if o == p {
            let e = self.type_error("Chaining cycle detected for promise #<Promise>");
            self.reject_promise(p, e.0);
            return Ok(());
        }
        match self.get(o, atoms::then) {
            Ok(then) if self.is_callable(then) => {
                self.jobs.push_back(Job::Thenable { promise: p, thenable: v, then });
            }
            Ok(_) => self.fulfill_promise(p, v),
            Err(e) if e.0.is_empty() => return Err(e),
            Err(e) => self.reject_promise(p, e.0),
        }
        Ok(())
    }
    /// The functions `resolve` and `reject`; only the first one called works.
    pub(crate) fn resolving_functions(&mut self, p: ObjId) -> (Value, Value) {
        let resolve = self.resolve_function(p);
        (resolve.into(), self.reject_function(p, resolve).into())
    }
    pub(crate) fn resolve_function(&mut self, p: ObjId) -> ObjId {
        // Whether either was called already is kept in this one.
        self.native_with(resolve_fn, atoms::empty, 1, [Value::obj(p), Value::FALSE])
    }
    pub(crate) fn reject_function(&mut self, p: ObjId, resolve: ObjId) -> ObjId {
        self.native_with(reject_fn, atoms::empty, 1, [Value::obj(p), resolve.into()])
    }
    /// Whether this is a function that can't tell one argument from more of them, like `resolve => ...`.
    pub(crate) fn sees_one_argument(&mut self, f: Value) -> bool {
        let Some(f) = f.as_obj() else { return false };
        let Kind::Function(c) = &self.heap.objs[f.0].kind else { return false };
        let tpl = c.tpl.clone();
        self.code_of(&tpl).is_ok_and(|c| c.nparams <= 1 && c.args_reg.is_none() && c.rest_reg.is_none())
    }
    /// `Promise.resolve(v)` for the built-in constructor.
    pub(crate) fn promise_resolve(&mut self, v: Value) -> JsResult<ObjId> {
        if let Some(o) = v.as_obj()
            && matches!(self.heap.objs[o.0].kind, Kind::Promise(_))
        {
            let c = self.get(o, atoms::constructor)?;
            if c.as_obj() == Some(self.intr(I::Promise)) {
                return Ok(o);
            }
        }
        let p = self.new_promise();
        self.resolve_promise(p, v)?;
        Ok(p)
    }
    pub(crate) fn add_reaction(&mut self, p: ObjId, reaction: Reaction) {
        let Some(d) = self.promise_data(p) else { return };
        let was_handled = std::mem::replace(&mut d.handled, true);
        let several = |first, rest| PState::Waited(Box::new(Reactions { first, rest }));
        let (ok, value) = match &mut d.state {
            PState::Fulfilled(v) => (true, *v),
            PState::Rejected(v) => (false, *v),
            PState::Waited(r) => return r.rest.push(reaction),
            PState::Awaited(g) => {
                d.state = several(Reaction::Await(*g), vec![reaction]);
                return;
            }
            PState::Pending => {
                d.state = if let Reaction::Await(g) = reaction { PState::Awaited(g) } else { several(reaction, Vec::new()) };
                return;
            }
        };
        if !ok && !was_handled {
            self.rejections.retain(|&r| r != p);
        }
        self.jobs.push_back(Job::Reaction { reaction, ok, value });
    }
    /// Attaches functions to a promise, like `promise.then(ok, err)` without a result.
    pub fn on_settled(&mut self, p: ObjId, ok: Value, err: Value) {
        self.add_reaction(p, Reaction::Then { ok, err, cap: None });
    }
    pub(crate) fn new_capability(&mut self, c: Value) -> JsResult<Cap> {
        if c.as_obj() == Some(self.intr(I::Promise)) {
            let promise = Value::obj(self.new_promise());
            return Ok(Cap { promise, resolve: Value::EMPTY, reject: Value::EMPTY });
        }
        let Some(ctor) = c.as_obj().filter(|_| self.is_constructor(c)) else {
            let t = self.brief(c);
            return Err(self.type_error(&format!("{t} is not a constructor")));
        };
        let u = Value::UNDEFINED;
        let exec = self.native_with(capability_executor, atoms::empty, 2, vec![u, u]);
        let p = self.construct(ctor, &[Value::obj(exec)], ctor)?;
        let (resolve, reject) = (self.captured(exec, 0), self.captured(exec, 1));
        if !self.is_callable(resolve) || !self.is_callable(reject) {
            return Err(self.type_error("Promise resolve or reject function is not callable"));
        }
        Ok(Cap { promise: Value::obj(p), resolve, reject })
    }
    pub(crate) fn cap_resolve(&mut self, c: &Cap, v: Value) -> JsResult<()> {
        if c.resolve.is_empty() {
            return match c.promise.as_obj() {
                Some(p) => self.resolve_promise(p, v),
                None => Ok(()),
            };
        }
        self.call(c.resolve, Value::UNDEFINED, &[v]).map(|_| ())
    }
    pub(crate) fn cap_reject(&mut self, c: &Cap, v: Value) -> JsResult<()> {
        if c.reject.is_empty() {
            if let Some(p) = c.promise.as_obj() {
                self.reject_promise(p, v);
            }
            return Ok(());
        }
        self.call(c.reject, Value::UNDEFINED, &[v]).map(|_| ())
    }
    /// The settling functions as values (for combinators that pass them on).
    pub(crate) fn cap_functions(&mut self, c: Cap) -> Cap {
        match c.promise.as_obj() {
            Some(p) if c.resolve.is_empty() => {
                let (resolve, reject) = self.resolving_functions(p);
                Cap { resolve, reject, ..c }
            }
            _ => c,
        }
    }

    // ----- mikrozadania -----

    /// Runs microtasks until the queue is empty. An error means only that the script was interrupted: exceptions of
    /// jobs go to promises. An interruption drops the rest of the queue, so that an endless chain of jobs does not
    /// come back.
    pub fn run_microtasks(&mut self) -> JsResult<()> {
        self.enter_host(|vm| {
            while let Some(job) = vm.jobs.pop_front() {
                let mark = vm.heap.temp.len();
                let r = vm.run_job(job).and_then(|_| vm.tick());
                vm.heap.temp.truncate(mark);
                if r.is_err() {
                    vm.jobs.clear();
                    return r;
                }
            }
            vm.kept.clear();
            Ok(())
        })
    }
    fn run_job(&mut self, job: Job) -> JsResult<()> {
        match job {
            Job::Call { func, args } => {
                func.as_obj().into_iter().for_each(|o| self.root(Value::obj(o)));
                args.iter().for_each(|&a| self.root(a));
                match self.call(func, Value::UNDEFINED, &args) {
                    Err(e) if e.0.is_empty() => Err(e),
                    Err(e) => {
                        self.report_error(e.0);
                        Ok(())
                    }
                    Ok(_) => Ok(()),
                }
            }
            Job::Thenable { promise, thenable, then } => {
                for v in [Value::obj(promise), thenable, then] {
                    self.root(v);
                }
                let (res, rej) = self.resolving_functions(promise);
                match self.call(then, thenable, &[res, rej]) {
                    Err(e) if e.0.is_empty() => Err(e),
                    Err(e) => self.call(rej, Value::UNDEFINED, &[e.0]).map(|_| ()),
                    Ok(_) => Ok(()),
                }
            }
            Job::Reaction { reaction, ok, value } => {
                self.root(value);
                match reaction {
                    Reaction::Await(g) => {
                        self.root(Value::obj(g));
                        self.resume_awaiting(g, ok, value)
                    }
                    Reaction::Then { ok: f_ok, err: f_err, cap } => {
                        let f = if ok { f_ok } else { f_err };
                        for v in [f, cap.map_or(f, |c| c.promise), cap.map_or(f, |c| c.resolve), cap.map_or(f, |c| c.reject)] {
                            if !v.is_empty() {
                                self.root(v);
                            }
                        }
                        let r = if f.is_undefined() {
                            if ok { Ok(value) } else { Err(Throw(value)) }
                        } else {
                            self.call(f, Value::UNDEFINED, &[value])
                        };
                        match (r, cap) {
                            (Err(e), _) if e.0.is_empty() => Err(e),
                            (Ok(v), Some(c)) => self.cap_resolve(&c, v),
                            (Err(e), Some(c)) => self.cap_reject(&c, e.0),
                            (Err(e), None) => {
                                self.report_error(e.0);
                                Ok(())
                            }
                            _ => Ok(()),
                        }
                    }
                }
            }
        }
    }
    fn resume_awaiting(&mut self, g: ObjId, ok: bool, value: Value) -> JsResult<()> {
        let Some(d) = self.gen_data(g) else { return Ok(()) };
        let kind = d.kind;
        if d.state == GenState::Draining {
            // A finished generator got the value from `return()` that it waited for.
            d.state = GenState::Done;
            self.complete_request(g, if ok { Ok(value) } else { Err(Throw(value)) }, true);
            return self.async_gen_drain(g);
        }
        let r = self.resume(g, if ok { Mode::Next } else { Mode::Throw }, value);
        match r {
            Err(e) if e.0.is_empty() => return Err(e),
            _ => {}
        }
        if kind == GenKind::AsyncGen {
            return self.async_gen_drain(g);
        }
        Ok(())
    }

    // ----- iteracja -----

    /// Whether iterating an ordinary array is just walking over its elements.
    pub(crate) fn plain_array_iteration(&self, o: ObjId) -> bool {
        let ob = &self.heap.objs[o.0];
        if !matches!(ob.kind, Kind::Array(_)) || ob.shape != self.realms[self.realm].array_shape {
            return false;
        }
        let check = [
            (I::ArrayProto, atoms::sym_iterator, I::ArrayValues),
            (I::ArrayIteratorProto, atoms::next, I::ArrayIterNext),
        ];
        check.into_iter().zip(&self.iter_places).all(|((p, k, f), place)| {
            let p = &self.heap.objs[self.intr(p).0];
            // A hidden class can only get another meaning after a collection.
            let key = (self.heap.gc_count, p.shape);
            if place.get().0 != key {
                let Some((slot, _)) = self.heap.find(p.shape, k) else { return false };
                place.set((key, slot));
            }
            p.slots[place.get().1 as usize] == Value::obj(self.intr(f))
        })
    }
    pub(crate) fn iter_open(&mut self, v: Value) -> JsResult<Iter> {
        if let Some(o) = v.as_obj()
            && self.plain_array_iteration(o)
        {
            return Ok(Iter { it: v, next: Value::EMPTY, pos: Value::ZERO });
        }
        let f = if v.is_nullish() { None } else { Some(self.get_v(v, atoms::sym_iterator)?) };
        match f {
            Some(f) if self.is_callable(f) => self.iter_from(v, f),
            _ => {
                let t = self.brief(v);
                let t = if v.is_string() || v.is_object() || v.is_symbol() { t } else { format!("{} {t}", self.type_name(v)) };
                let t = t.replace("undefined undefined", "undefined").replace("object null", "null");
                Err(self.type_error(&format!("{t} is not iterable")))
            }
        }
    }
    pub(crate) fn iter_from(&mut self, v: Value, method: Value) -> JsResult<Iter> {
        let it = self.call(method, v, &[])?;
        let Some(o) = it.as_obj() else {
            return Err(self.type_error("Result of the Symbol.iterator method is not an object"));
        };
        self.iter_direct(o)
    }
    /// An iterator without calling `Symbol.iterator`.
    pub(crate) fn iter_direct(&mut self, o: ObjId) -> JsResult<Iter> {
        let next = self.get(o, atoms::next)?;
        // A built-in step is done by ourselves, without an object with the result.
        let engine = next.as_obj().is_some_and(|n| match &self.heap.objs[o.0].kind {
            Kind::Iter(_) => {
                [I::ArrayIterNext, I::MapIterNext, I::SetIterNext, I::StringIterNext, I::HelperNext]
                    .iter()
                    .any(|&i| self.intr(i) == n)
            }
            Kind::Generator(g) => g.kind == GenKind::Sync && self.intr(I::GeneratorNext) == n,
            _ => false,
        });
        let next = if engine { Value::EMPTY } else { next };
        Ok(Iter { it: Value::obj(o), next, pos: Value::UNDEFINED })
    }
    pub(crate) fn iter_open_async(&mut self, v: Value) -> JsResult<Iter> {
        if v.is_nullish() {
            let t = self.brief(v);
            return Err(self.type_error(&format!("{t} is not async iterable")));
        }
        if let Some(m) = self.get_method_v(v, atoms::sym_async_iterator)? {
            let it = self.call(m, v, &[])?;
            let Some(o) = it.as_obj() else {
                return Err(self.type_error("Result of the Symbol.asyncIterator method is not an object"));
            };
            let next = self.get(o, atoms::next)?;
            return Ok(Iter { it, next, pos: Value::UNDEFINED });
        }
        let Some(m) = self.get_method_v(v, atoms::sym_iterator)? else {
            let t = self.brief(v);
            return Err(self.type_error(&format!("{t} is not async iterable")));
        };
        let it = self.call(m, v, &[])?;
        let Some(o) = it.as_obj() else {
            return Err(self.type_error("Result of the Symbol.iterator method is not an object"));
        };
        let next = self.get(o, atoms::next)?;
        let proto = self.intr(I::AsyncFromSyncProto);
        let w = self.heap.new_obj(proto, Kind::Iter(Box::new(IterState::FromSync { it, next })));
        let next = self.get(w, atoms::next)?;
        Ok(Iter { it: Value::obj(w), next, pos: Value::UNDEFINED })
    }
    /// The next value or `None` at the end.
    #[inline]
    pub(crate) fn iter_next(&mut self, i: &mut Iter) -> JsResult<Option<Value>> {
        let Some(o) = i.it.as_obj() else { return Ok(None) };
        if i.next.is_empty()
            && let Some(p) = i.pos.as_int()
        {
            let v = match &self.heap.objs[o.0].kind {
                Kind::Array(a) => a.get(p as usize).copied(),
                _ => None,
            };
            let v = match v {
                Some(v) if !v.is_empty() => v,
                _ if (p as u32) < self.array_len(o).unwrap_or(0) => self.get(o, PropKey::index(p as u32))?,
                _ => {
                    i.it = Value::UNDEFINED;
                    return Ok(None);
                }
            };
            self.root(v);
            i.pos = Value::int(p + 1);
            return Ok(Some(v));
        }
        self.iter_next_slow(o, i)
    }
    fn iter_next_slow(&mut self, o: ObjId, i: &mut Iter) -> JsResult<Option<Value>> {
        // In the loop of the interpreter the iterator lies in no register now.
        self.root(i.it);
        let r = if i.next.is_empty() {
            if matches!(self.heap.objs[o.0].kind, Kind::Generator(_)) { self.gen_step(o)? } else { self.iter_step(o)? }
        } else {
            self.root(i.next);
            let r = self.call(i.next, i.it, &[])?;
            self.unpack_result(r)?
        };
        if r.is_none() {
            i.it = Value::UNDEFINED;
        }
        Ok(r)
    }
    pub(crate) fn unpack_result(&mut self, r: Value) -> JsResult<Option<Value>> {
        match self.unpack_done(r)? {
            Some(o) => self.get(o, atoms::value).map(Some),
            None => Ok(None),
        }
    }
    /// The object of the result, unless the iterator has ended.
    fn unpack_done(&mut self, r: Value) -> JsResult<Option<ObjId>> {
        let Some(o) = r.as_obj() else { return Err(self.iter_result_error(r)) };
        let done = self.get(o, atoms::done)?;
        Ok((!self.truthy(done)).then_some(o))
    }
    /// Skips one element without reading its value; false means the end.
    pub(crate) fn iter_skip(&mut self, i: &mut Iter) -> JsResult<bool> {
        if i.next.is_empty() {
            return Ok(self.iter_next(i)?.is_some());
        }
        let r = self.call(i.next, i.it, &[])?;
        Ok(self.unpack_done(r)?.is_some())
    }
    pub(crate) fn iter_close(&mut self, i: &Iter) -> JsResult<()> {
        let Some(o) = i.it.as_obj() else { return Ok(()) };
        if i.next.is_empty() && i.pos.is_int() {
            return Ok(());
        }
        self.root(i.it);
        if let Some(f) = self.get_method(o, atoms::return_)? {
            let r = self.call(f, i.it, &[])?;
            if !r.is_object() {
                return Err(self.iter_result_error(r));
            }
        }
        Ok(())
    }
    /// Closes the iterator because of the error `e`, which goes first.
    pub(crate) fn close_with(&mut self, i: &Iter, e: Throw) -> Throw {
        self.root(e.0);
        match self.iter_close(i) {
            Err(x) if x.0.is_empty() => x,
            _ => e,
        }
    }
    /// Walks over all values; an error of `f` closes the iterator.
    pub(crate) fn for_each(&mut self, v: Value, mut f: impl FnMut(&mut Vm, Value) -> JsResult<()>) -> JsResult<()> {
        let mut it = self.iter_open(v)?;
        while let Some(x) = self.iter_next(&mut it)? {
            if let Err(e) = f(self, x) {
                return Err(self.close_with(&it, e));
            }
            self.tick()?;
        }
        Ok(())
    }
    pub(crate) fn collect_iter(&mut self, v: Value) -> JsResult<Vec<Value>> {
        let mut out = Vec::new();
        self.for_each(v, |_, x| {
            out.push(x);
            Ok(())
        })?;
        Ok(out)
    }

    // ----- zasoby `using` -----

    /// Adds a resource: value, method and its kind (0 ordinary, 1 asynchronous, 2 ordinary called asynchronously).
    pub(crate) fn add_resource(&mut self, list: Value, v: Value, is_async: bool) -> JsResult<()> {
        let Some(list) = list.as_obj() else { return Ok(()) };
        let (method, kind) = if v.is_nullish() {
            if !is_async {
                return Ok(());
            }
            (Value::UNDEFINED, 0)
        } else {
            self.dispose_method(v, is_async)?
        };
        for x in [v, method, Value::int(kind)] {
            self.heap.array_push(list, x);
        }
        Ok(())
    }
    pub(crate) fn dispose_method(&mut self, v: Value, is_async: bool) -> JsResult<(Value, i32)> {
        if !v.is_object() {
            return Err(self.type_error("Symbol.dispose is not a function"));
        }
        if is_async && let Some(m) = self.get_method_v(v, atoms::sym_async_dispose)? {
            return Ok((m, 1));
        }
        match self.get_method_v(v, atoms::sym_dispose)? {
            Some(m) => Ok((m, if is_async { 2 } else { 0 })),
            None => Err(self.type_error("Symbol.dispose is not a function")),
        }
    }
    /// Releases the last resource; `None` when the list is empty.
    pub(crate) fn dispose_next(&mut self, list: Value) -> JsResult<Option<Value>> {
        let Some(o) = list.as_obj() else { return Ok(None) };
        let Kind::Array(a) = &mut self.heap.objs[o.0].kind else { return Ok(None) };
        let n = a.len();
        if n < 3 {
            return Ok(None);
        }
        let (v, m, kind) = (a[n - 3], a[n - 2], a[n - 1]);
        a.truncate(n - 3);
        self.root(v);
        self.root(m);
        self.dispose_one(v, m, kind.as_int().unwrap_or(0)).map(Some)
    }
    pub(crate) fn dispose_one(&mut self, v: Value, m: Value, kind: i32) -> JsResult {
        if m.is_undefined() {
            return Ok(m);
        }
        let r = self.call(m, v, &[]);
        if kind != 2 {
            return r;
        }
        // Ordinary releasing in an `await using` block: the result does not count, an error rejects.
        let p = self.new_promise();
        match r {
            Err(e) if e.0.is_empty() => return Err(e),
            Err(e) => self.reject_promise(p, e.0),
            Ok(_) => self.fulfill_promise(p, Value::UNDEFINED),
        }
        Ok(Value::obj(p))
    }

    // ----- native functions with data -----

    /// A native function that captures values; it reads them with [`Vm::captured`]. They are its first fields, under
    /// private names that scripts can't see, so they take no memory outside of the object.
    pub fn native_with(&mut self, f: NativeFn, name: PropKey, len: u8, data: impl Into<Slots>) -> ObjId {
        let n = Native { f, quick: None, name, len, ctor: false, prefix: 0, realm: self.realm as u16, host: false };
        let data = data.into();
        let shape = self.capturing_shape(data.len());
        let o = self.heap.new_obj_shaped(shape, data, Kind::Native(n));
        self.heap.objs[o.0].flags |= Obj::LAZY;
        o
    }
    /// The class of native functions with `n` captured values.
    fn capturing_shape(&mut self, n: usize) -> u32 {
        while self.realms[self.realm].capturing_shapes.len() <= n {
            let name = self.heap.new_symbol(None, true, false).as_sym().unwrap_or(crate::heap::NONE);
            let last = self.realms[self.realm].capturing_shapes.last().copied();
            let next = match last {
                Some(s) => self.heap.shape_add(s, PropKey(name), 0),
                None => self.realms[self.realm].function_shape,
            };
            self.realms[self.realm].capturing_shapes.push(next);
        }
        self.realms[self.realm].capturing_shapes[n]
    }
    pub fn captured(&self, f: ObjId, i: usize) -> Value {
        self.heap.objs[f.0].slots[i]
    }
    pub(crate) fn set_captured(&mut self, f: ObjId, i: usize, v: Value) {
        self.heap.store(f, v).slots[i] = v;
    }
}

impl Vm {
    /// Marks the pair of a promise's functions as used; `false` when it already was.
    pub(crate) fn first_answer(&mut self, resolve: ObjId) -> bool {
        let first = self.captured(resolve, 1) == Value::FALSE;
        self.set_captured(resolve, 1, Value::TRUE);
        first
    }
}
fn resolve_fn(vm: &mut Vm, a: Args) -> JsResult {
    if vm.first_answer(a.callee)
        && let Some(p) = vm.captured(a.callee, 0).as_obj()
    {
        let v = a.at(vm, 0);
        vm.resolve_promise(p, v)?;
    }
    Ok(Value::UNDEFINED)
}
fn reject_fn(vm: &mut Vm, a: Args) -> JsResult {
    if let Some(resolve) = vm.captured(a.callee, 1).as_obj()
        && vm.first_answer(resolve)
        && let Some(p) = vm.captured(a.callee, 0).as_obj()
    {
        let v = a.at(vm, 0);
        vm.reject_promise(p, v);
    }
    Ok(Value::UNDEFINED)
}
fn capability_executor(vm: &mut Vm, a: Args) -> JsResult {
    if !vm.captured(a.callee, 0).is_undefined() || !vm.captured(a.callee, 1).is_undefined() {
        return Err(vm.type_error("Promise executor has already been invoked with non-undefined arguments"));
    }
    for i in 0..2 {
        let v = a.at(vm, i);
        vm.set_captured(a.callee, i, v);
    }
    Ok(Value::UNDEFINED)
}
use crate::interp::Args;
