//! ECMAScript modules: linking, running (also with `await` at the top level), namespaces and `import()`.
//!
//! The engine does not fetch files. The host compiles a module, asks for its dependencies ([`Vm::module_requests`]),
//! points at finished modules and runs the whole.

use crate::atoms;
use crate::code::{ErrKind, Script, Template};
use crate::compiler::{self, Outer};
use crate::heap::{FxMap, Heap, Marker, NONE};
use crate::interp::{Args, Vm};
use crate::object::*;
use crate::parser::{Ctx, ModuleAst, Options, Parser};
use crate::string::JsStr;
use crate::table::FnTable;
use crate::value::{ObjId, PropKey, Value};
use crate::interp::Learning;
use crate::Known;
use std::rc::Rc;

/// The number of a module in the engine.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct ModuleId(pub(crate) u32);

/// A request of the page for `import()`. The host ends it with [`Vm::finish_import`].
pub struct ImportRequest {
    pub specifier: String,
    /// The name of the script or module where the call comes from.
    pub referrer: String,
    /// The attribute `type`, such as `json`; empty when it was not given.
    pub kind: String,
    pub promise: crate::Handle,
}
pub type LoaderFn = dyn Fn(&mut Vm, ImportRequest);
/// Fills in the object `import.meta` of the module with the given name.
pub type MetaFn = dyn Fn(&mut Vm, ObjId, &str);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Debug)]
enum Status {
    New,
    Linked,
    Evaluating,
    EvaluatingAsync,
    Evaluated,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Binding {
    Cell { module: u32, slot: u16 },
    Ns(u32),
}
enum Found {
    None,
    Ambiguous,
    One(Binding),
}

pub(crate) struct Module {
    name: String,
    pub(crate) realm: usize,
    ast: ModuleAst,
    deps: Vec<u32>,
    func: ObjId,
    gen_obj: ObjId,
    env: u32,
    slots: FxMap<PropKey, u16>,
    status: Status,
    error: Option<Value>,
    index: u32,
    ancestor: u32,
    root: u32,
    async_order: u32,
    pending: u32,
    parents: Vec<u32>,
    /// The promise of the run; the root of a cycle has it.
    promise: ObjId,
    ns: ObjId,
    exports: Vec<(PropKey, Binding)>,
    meta: ObjId,
}

impl Module {
    /// Forgets a module whose realm no longer exists.
    pub fn kill(&mut self) {
        self.realm = usize::MAX;
        self.ast = ModuleAst::default();
        self.slots = FxMap::default();
        self.exports = Vec::new();
        self.error = None;
    }
    pub fn trace(&self, m: &mut Marker, h: &Heap) {
        for o in [self.func, self.gen_obj, self.promise, self.ns, self.meta] {
            m.obj(o);
        }
        m.env(self.env, h);
        if let Some(e) = self.error {
            m.value(e);
        }
        let a = &self.ast;
        a.requests.iter().for_each(|r| {
            m.key(r.0);
            m.key(r.1);
        });
        a.imports.iter().for_each(|i| {
            m.key(i.name);
            m.key(i.local);
        });
        a.locals.iter().for_each(|l| {
            m.key(l.0);
            m.key(l.1);
        });
        a.indirect.iter().for_each(|i| {
            m.key(i.0);
            m.key(i.2);
        });
        self.slots.keys().for_each(|&k| m.key(k));
        self.exports.iter().for_each(|e| m.key(e.0));
    }
}

impl Vm {
    fn add_module(&mut self, name: &str, ast: ModuleAst, func: ObjId) -> u32 {
        self.modules.push(Module {
            name: name.into(),
            realm: self.realm,
            ast,
            deps: Vec::new(),
            func,
            gen_obj: ObjId::NONE,
            env: NONE,
            slots: FxMap::default(),
            status: Status::New,
            error: None,
            index: NONE,
            ancestor: NONE,
            root: NONE,
            async_order: NONE,
            pending: 0,
            parents: Vec::new(),
            promise: ObjId::NONE,
            ns: ObjId::NONE,
            exports: Vec::new(),
            meta: ObjId::NONE,
        });
        self.modules.len() as u32 - 1
    }
    /// Compiles a module. A syntax error comes back as an exception.
    pub fn compile_module(&mut self, src: &str, name: &str) -> JsResult<ModuleId> {
        self.compile_module_known(src, name, None)
    }
    /// The same with what an earlier visit learned about exactly this source.
    pub fn compile_module_known(&mut self, src: &str, name: &str, known: Option<Known>) -> JsResult<ModuleId> {
        self.enter_host(|vm| {
            let (t, ast) = vm.compile_whole(src, name, true, known)?;
            let script = t.script.clone();
            let scope = t.code.borrow().as_ref().and_then(|c| c.module_scope.clone());
            let func = vm.program_closure(t, NONE, ObjId::NONE);
            let m = vm.add_module(name, ast.unwrap_or_default(), func);
            script.module.set(m);
            if let Some(s) = scope {
                vm.modules[m as usize].slots =
                    s.vars.iter().enumerate().map(|(i, v)| (v.name, i as u16)).collect();
            }
            Ok(ModuleId(m))
        })
    }
    /// A module with a ready value of the default export (such as `type: "json"`).
    pub fn value_module(&mut self, name: &str, v: Value) -> ModuleId {
        let ast = ModuleAst { locals: vec![(atoms::default, atoms::default)], ..ModuleAst::default() };
        let env = self.heap.new_env(NONE, crate::object::Slots::One([v]));
        let promise = self.new_promise();
        self.fulfill_promise(promise, Value::UNDEFINED);
        let i = self.add_module(name, ast, ObjId::NONE);
        let m = &mut self.modules[i as usize];
        m.env = env;
        m.slots.insert(atoms::default, 0);
        m.status = Status::Evaluated;
        m.root = i;
        m.promise = promise;
        ModuleId(i)
    }
    /// Dependencies of the module in the order of numbers: the address and the attribute `type`.
    pub fn module_requests(&mut self, m: ModuleId) -> Vec<(String, String)> {
        let r = self.modules[m.0 as usize].ast.requests.clone();
        r.into_iter().map(|(a, b)| (self.key_text(a), if b == PropKey::NONE { String::new() } else { self.key_text(b) })).collect()
    }
    pub fn module_name(&self, m: ModuleId) -> &str {
        &self.modules[m.0 as usize].name
    }
    /// Gives the modules that answer [`Vm::module_requests`], in the same order.
    pub fn set_module_deps(&mut self, m: ModuleId, deps: &[ModuleId]) {
        self.modules[m.0 as usize].deps = deps.iter().map(|d| d.0).collect();
    }
    /// Links the module with its dependencies and runs it. Gives the promise of the run.
    pub fn run_module(&mut self, m: ModuleId) -> JsResult<ObjId> {
        self.enter_host(|vm| {
            vm.link(m.0)?;
            vm.evaluate(m.0)
        })
    }
    /// The namespace of a module, the result of `import * as x`.
    pub fn module_namespace(&mut self, m: ModuleId) -> JsResult<ObjId> {
        self.namespace(m.0)
    }

    // ----- linking -----

    pub(crate) fn link(&mut self, start: u32) -> JsResult<()> {
        // The order: dependencies before those that depend on them, without Rust recursion.
        let mut order = Vec::new();
        let mut seen = vec![false; self.modules.len()];
        let mut stack = vec![(start, 0usize)];
        seen[start as usize] = true;
        while let Some(&mut (m, ref mut i)) = stack.last_mut() {
            let md = &self.modules[m as usize];
            if md.status == Status::New && md.deps.len() < md.ast.requests.len() {
                let name = md.name.clone();
                return Err(self.type_error(&format!("Module '{name}' has unresolved dependencies")));
            }
            match md.deps.get(*i) {
                Some(&d) => {
                    *i += 1;
                    if !std::mem::replace(&mut seen[d as usize], true) {
                        stack.push((d, 0));
                    }
                }
                None => {
                    order.push(m);
                    stack.pop();
                }
            }
        }
        order.retain(|&m| self.modules[m as usize].status == Status::New);
        for &m in &order {
            if self.modules[m as usize].env != NONE {
                continue;
            }
            // The introduction of a module creates variables and functions, and then stops.
            let f = self.modules[m as usize].func;
            let old = std::mem::replace(&mut self.realm, self.modules[m as usize].realm);
            let g = self.call(Value::obj(f), Value::UNDEFINED, &[]);
            self.realm = old;
            let Some(g) = g?.as_obj() else { continue };
            let env = self.gen_data(g).map_or(NONE, |d| d.env);
            let md = &mut self.modules[m as usize];
            md.gen_obj = g;
            md.env = env;
        }
        for &m in &order {
            self.bind_imports(m)?;
        }
        for m in order {
            self.modules[m as usize].status = Status::Linked;
        }
        Ok(())
    }
    fn missing(&mut self, m: u32, request: u32, name: PropKey, found: Found) -> Throw {
        let spec = self.modules[m as usize].ast.requests[request as usize].0;
        let (spec, name) = (self.key_text(spec), self.key_text(name));
        self.error(ErrKind::Syntax, &match found {
            Found::Ambiguous => {
                format!("The requested module '{spec}' contains conflicting star exports for name '{name}'")
            }
            _ => format!("The requested module '{spec}' does not provide an export named '{name}'"),
        })
    }
    fn bind_imports(&mut self, m: u32) -> JsResult<()> {
        for (name, request, _) in self.modules[m as usize].ast.indirect.clone() {
            match self.resolve_export(m, name, &mut Vec::new())? {
                Found::One(_) => {}
                f => return Err(self.missing(m, request, name, f)),
            }
        }
        for i in self.modules[m as usize].ast.imports.clone() {
            let dep = self.modules[m as usize].deps[i.request as usize];
            let v = if i.name == atoms::star {
                Value::obj(self.namespace(dep)?)
            } else {
                match self.resolve_export(dep, i.name, &mut Vec::new())? {
                    Found::One(Binding::Ns(d)) => Value::obj(self.namespace(d)?),
                    Found::One(Binding::Cell { module, slot }) => {
                        let env = self.modules[module as usize].env;
                        Value::accessor(self.heap.new_obj(ObjId::NONE, Kind::ImportCell { env, slot }))
                    }
                    f => return Err(self.missing(m, i.request, i.name, f)),
                }
            };
            let md = &self.modules[m as usize];
            if let Some(&slot) = md.slots.get(&i.local) {
                self.heap.envs[md.env].vars[slot as usize] = v;
            }
        }
        Ok(())
    }
    fn resolve_export(&mut self, m: u32, name: PropKey, seen: &mut Vec<(u32, PropKey)>) -> JsResult<Found> {
        self.guard()?;
        if seen.contains(&(m, name)) {
            return Ok(Found::None);
        }
        seen.push((m, name));
        let md = &self.modules[m as usize];
        if let Some(&(_, local)) = md.ast.locals.iter().find(|l| l.0 == name) {
            return Ok(match md.slots.get(&local) {
                Some(&slot) => Found::One(Binding::Cell { module: m, slot }),
                None => Found::None,
            });
        }
        if let Some(&(_, request, inner)) = md.ast.indirect.iter().find(|l| l.0 == name) {
            let dep = md.deps[request as usize];
            if inner == atoms::star {
                return Ok(Found::One(Binding::Ns(dep)));
            }
            return self.resolve_export(dep, inner, seen);
        }
        if name == atoms::default {
            return Ok(Found::None);
        }
        let mut found = None;
        for request in md.ast.stars.clone() {
            let dep = self.modules[m as usize].deps[request as usize];
            match self.resolve_export(dep, name, seen)? {
                Found::Ambiguous => return Ok(Found::Ambiguous),
                Found::None => {}
                Found::One(b) => match found {
                    None => found = Some(b),
                    Some(a) if a != b => return Ok(Found::Ambiguous),
                    _ => {}
                },
            }
        }
        Ok(found.map_or(Found::None, Found::One))
    }
    fn export_names(&self, m: u32, seen: &mut Vec<u32>, out: &mut Vec<PropKey>) {
        if seen.contains(&m) {
            return;
        }
        seen.push(m);
        let md = &self.modules[m as usize];
        let top = seen.len() == 1;
        for n in md.ast.locals.iter().map(|l| l.0).chain(md.ast.indirect.iter().map(|i| i.0)) {
            if (top || n != atoms::default) && !out.contains(&n) {
                out.push(n);
            }
        }
        for &r in &md.ast.stars {
            self.export_names(md.deps[r as usize], seen, out);
        }
    }
    fn namespace(&mut self, m: u32) -> JsResult<ObjId> {
        if let Some(o) = self.modules[m as usize].ns.some() {
            return Ok(o);
        }
        let mut names = Vec::new();
        self.export_names(m, &mut Vec::new(), &mut names);
        let mut exports = Vec::new();
        for n in names {
            if let Found::One(b) = self.resolve_export(m, n, &mut Vec::new())? {
                exports.push((n, b));
            }
        }
        let text = |vm: &Vm, k: PropKey| match k.as_index() {
            Some(i) => JsStr::from(i.to_string()),
            None => JsStr::from_view(vm.heap.peek(k.str())),
        };
        exports.sort_by(|a, b| text(self, a.0).view().cmp(text(self, b.0).view()));
        let o = self.heap.new_obj(ObjId::NONE, Kind::ModuleNs(m));
        let tag = self.string("Module");
        self.heap.add_prop(o, atoms::sym_to_string_tag, tag, 0);
        self.heap.make_dict(o);
        self.heap.objs[o.0].flags &= !Obj::EXTENSIBLE;
        let md = &mut self.modules[m as usize];
        md.ns = o;
        md.exports = exports;
        Ok(o)
    }
    pub(crate) fn ns_get(&mut self, m: u32, key: PropKey) -> JsResult<Option<Value>> {
        let Some(&(_, b)) = self.modules[m as usize].exports.iter().find(|e| e.0 == key) else { return Ok(None) };
        let v = match b {
            Binding::Ns(d) => return self.namespace(d).map(|o| Some(Value::obj(o))),
            Binding::Cell { module, slot } => match self.modules[module as usize].env {
                NONE => Value::EMPTY,
                env => self.heap.envs[env].vars[slot as usize],
            },
        };
        if v.is_empty() {
            let k = self.key_text(key);
            return Err(self.error(ErrKind::Reference, &format!("Cannot access '{k}' before initialization")));
        }
        Ok(Some(v))
    }
    pub(crate) fn ns_has(&self, m: u32, key: PropKey) -> bool {
        self.modules[m as usize].exports.iter().any(|e| e.0 == key)
    }
    pub(crate) fn ns_names(&self, m: u32) -> Vec<PropKey> {
        self.modules[m as usize].exports.iter().map(|e| e.0).collect()
    }

    // ----- wykonanie -----

    pub(crate) fn evaluate(&mut self, m: u32) -> JsResult<ObjId> {
        let mut m = m;
        if self.modules[m as usize].status >= Status::EvaluatingAsync {
            m = self.modules[m as usize].root;
        }
        if let Some(p) = self.modules[m as usize].promise.some() {
            return Ok(p);
        }
        let p = self.new_promise();
        self.modules[m as usize].promise = p;
        let mut stack = Vec::new();
        match self.evaluate_inner(m, &mut stack, 0) {
            Ok(_) => {
                if self.modules[m as usize].status == Status::Evaluated {
                    self.fulfill_promise(p, Value::UNDEFINED);
                }
            }
            Err(e) if e.0.is_empty() => return Err(e),
            Err(e) => {
                for i in stack {
                    let md = &mut self.modules[i as usize];
                    md.status = Status::Evaluated;
                    md.error = Some(e.0);
                    md.root = i;
                }
                let md = &mut self.modules[m as usize];
                md.error = Some(e.0);
                self.reject_promise(p, e.0);
            }
        }
        Ok(p)
    }
    fn evaluate_inner(&mut self, m: u32, stack: &mut Vec<u32>, mut index: u32) -> JsResult<u32> {
        self.guard()?;
        let md = &mut self.modules[m as usize];
        if md.status >= Status::EvaluatingAsync {
            return match md.error {
                Some(e) => Err(Throw(e)),
                None => Ok(index),
            };
        }
        if md.status == Status::Evaluating {
            return Ok(index);
        }
        md.status = Status::Evaluating;
        md.index = index;
        md.ancestor = index;
        md.pending = 0;
        index += 1;
        stack.push(m);
        for d in md.deps.clone() {
            index = self.evaluate_inner(d, stack, index)?;
            let mut d = d;
            if self.modules[d as usize].status == Status::Evaluating {
                let a = self.modules[d as usize].ancestor;
                let md = &mut self.modules[m as usize];
                md.ancestor = md.ancestor.min(a);
            } else {
                d = self.modules[d as usize].root;
                if let Some(e) = self.modules[d as usize].error {
                    return Err(Throw(e));
                }
            }
            if self.modules[d as usize].async_order != NONE && self.modules[d as usize].status != Status::Evaluated {
                self.modules[m as usize].pending += 1;
                self.modules[d as usize].parents.push(m);
            }
        }
        let has_await = self.modules[m as usize].ast.has_await;
        if self.modules[m as usize].pending > 0 || has_await {
            self.modules[m as usize].async_order = self.next_async_order();
            if self.modules[m as usize].pending == 0 {
                self.execute_async(m)?;
            }
        } else {
            self.execute_sync(m)?;
        }
        if self.modules[m as usize].ancestor == self.modules[m as usize].index {
            while let Some(i) = stack.pop() {
                let md = &mut self.modules[i as usize];
                md.status = if md.async_order == NONE { Status::Evaluated } else { Status::EvaluatingAsync };
                md.root = m;
                if i == m {
                    break;
                }
            }
        }
        Ok(index)
    }
    fn next_async_order(&self) -> u32 {
        self.modules.iter().map(|m| m.async_order).filter(|&o| o != NONE).max().map_or(0, |o| o + 1)
    }
    fn execute_sync(&mut self, m: u32) -> JsResult<()> {
        let g = std::mem::replace(&mut self.modules[m as usize].gen_obj, ObjId::NONE);
        if !g.is_none() {
            self.root(Value::obj(g));
            self.resume(g, Mode::Next, Value::UNDEFINED)?;
        }
        Ok(())
    }
    fn execute_async(&mut self, m: u32) -> JsResult<()> {
        let g = std::mem::replace(&mut self.modules[m as usize].gen_obj, ObjId::NONE);
        let Some(p) = self.gen_data(g).and_then(|d| d.promise.as_obj()) else { return Ok(()) };
        self.root(Value::obj(g));
        let id = Value::int(m as i32);
        let ok = self.native_with(async_done, atoms::empty, 0, vec![id]);
        let err = self.native_with(async_failed, atoms::empty, 1, vec![id]);
        self.on_settled(p, Value::obj(ok), Value::obj(err));
        self.resume(g, Mode::Next, Value::UNDEFINED)?;
        Ok(())
    }
    fn finish_async(&mut self, m: u32) -> JsResult<()> {
        if self.modules[m as usize].status == Status::Evaluated {
            return Ok(());
        }
        self.modules[m as usize].status = Status::Evaluated;
        if let Some(p) = self.modules[m as usize].promise.some() {
            self.fulfill_promise(p, Value::UNDEFINED);
        }
        let mut ready = Vec::new();
        self.gather_ready(m, &mut ready)?;
        ready.sort_unstable_by_key(|&i| self.modules[i as usize].async_order);
        for i in ready {
            if self.modules[i as usize].status == Status::Evaluated {
                continue;
            }
            if self.modules[i as usize].ast.has_await {
                self.execute_async(i)?;
                continue;
            }
            match self.execute_sync(i) {
                Ok(()) => {
                    self.modules[i as usize].status = Status::Evaluated;
                    if let Some(p) = self.modules[i as usize].promise.some() {
                        self.fulfill_promise(p, Value::UNDEFINED);
                    }
                }
                Err(e) if e.0.is_empty() => return Err(e),
                Err(e) => self.fail_async(i, e.0),
            }
        }
        Ok(())
    }
    fn gather_ready(&mut self, m: u32, out: &mut Vec<u32>) -> JsResult<()> {
        self.guard()?;
        for p in self.modules[m as usize].parents.clone() {
            let root = self.modules[p as usize].root;
            let failed = root != NONE && self.modules[root as usize].error.is_some();
            if out.contains(&p) || failed {
                continue;
            }
            let md = &mut self.modules[p as usize];
            md.pending -= 1;
            if md.pending == 0 {
                out.push(p);
                if !md.ast.has_await {
                    self.gather_ready(p, out)?;
                }
            }
        }
        Ok(())
    }
    fn fail_async(&mut self, m: u32, e: Value) {
        let mut todo = vec![m];
        while let Some(m) = todo.pop() {
            let md = &mut self.modules[m as usize];
            if md.status == Status::Evaluated {
                continue;
            }
            md.status = Status::Evaluated;
            md.error = Some(e);
            let p = md.promise;
            todo.extend(md.parents.iter().rev());
            if !p.is_none() {
                self.reject_promise(p, e);
            }
        }
    }

    // ----- import() i import.meta -----

    fn current_script(&self) -> Option<Rc<Script>> {
        std::iter::once(&self.cur).chain(self.frames.iter().rev()).find_map(|f| {
            match f.func.some().map(|f| &self.heap.objs[f.0].kind) {
                Some(Kind::Function(c)) => Some(c.tpl.script.clone()),
                _ => None,
            }
        })
    }
    pub(crate) fn import_meta_object(&mut self) -> JsResult {
        let Some(m) = self.current_script().map(|s| s.module.get()).filter(|&m| m != NONE) else {
            return Ok(Value::UNDEFINED);
        };
        if let Some(o) = self.modules[m as usize].meta.some() {
            return Ok(Value::obj(o));
        }
        let o = self.heap.new_obj(ObjId::NONE, Kind::Ordinary);
        self.modules[m as usize].meta = o;
        let name = self.modules[m as usize].name.clone();
        match self.import_meta.clone() {
            Some(f) => f(self, o, &name),
            None => {
                let url = self.string(name);
                self.heap.add_prop(o, atoms::url, url, crate::heap::WEC);
            }
        }
        Ok(Value::obj(o))
    }
    pub(crate) fn import_call(&mut self, spec: Value, opts: Value) -> JsResult {
        let p = self.new_promise();
        match self.import_request(spec, opts, p) {
            Ok(()) => {}
            Err(e) if e.0.is_empty() => return Err(e),
            Err(e) => self.reject_promise(p, e.0),
        }
        Ok(Value::obj(p))
    }
    fn import_request(&mut self, spec: Value, opts: Value, p: ObjId) -> JsResult<()> {
        let specifier = self.to_text(spec)?;
        let mut kind = String::new();
        if !opts.is_undefined() {
            let Some(o) = opts.as_obj() else {
                return Err(self.type_error("The second argument of import() must be an object"));
            };
            let with = self.key("with");
            let w = self.get(o, with)?;
            if !w.is_undefined() {
                let Some(w) = w.as_obj() else {
                    return Err(self.type_error("The 'with' option of import() must be an object"));
                };
                for k in self.own_keys(w)? {
                    if self.heap.is_symbol_key(k) || self.get_own(w, k)?.is_none_or(|p| p.flags & crate::heap::E == 0) {
                        continue;
                    }
                    let v = self.get(w, k)?;
                    let Some(s) = v.as_str() else {
                        return Err(self.type_error("Import attribute value must be a string"));
                    };
                    let name = self.key_text(k);
                    if name != "type" {
                        return Err(self.type_error(&format!("Import attribute '{name}' is not supported")));
                    }
                    kind = self.text(s);
                }
            }
        }
        let referrer = self.current_script().map(|s| s.base.clone().unwrap_or(s.name.clone())).unwrap_or_default();
        match self.loader.clone() {
            Some(f) => {
                let promise = self.handle(Value::obj(p));
                f(self, ImportRequest { specifier, referrer, kind, promise });
                Ok(())
            }
            None => Err(self.type_error("Dynamic import is not available")),
        }
    }
    /// Ends an `import()`. The module will start as a microtask, because it must not run in the middle of another
    /// module, and the host can answer at once.
    pub fn finish_import(&mut self, promise: &crate::Handle, m: Result<ModuleId, Value>) -> JsResult<()> {
        let Some(p) = promise.get(self).as_obj() else { return Ok(()) };
        self.enter_host(|vm| {
            match m {
                Ok(m) => {
                    let data = vec![Value::obj(p), Value::int(m.0 as i32)];
                    let start = vm.native_with(import_start, atoms::empty, 0, data);
                    let now = vm.new_promise();
                    vm.on_settled(now, Value::obj(start), Value::UNDEFINED);
                    vm.fulfill_promise(now, Value::UNDEFINED);
                }
                Err(e) => vm.reject_promise(p, e),
            }
            Ok(())
        })
    }

    // ----- compiling sources -----

    /// A script or a module of the page.
    pub(crate) fn compile_whole(&mut self, src: &str, name: &str, module: bool, known: Option<Known>) -> JsResult<(Template, Option<ModuleAst>)> {
        let src: Rc<[u8]> = src.as_bytes().into();
        let table = known.as_ref().and_then(|k| FnTable::unpack(k.table.as_deref()?, &src, &mut self.heap));
        let opt = Options { module, eval: false, ctx: Ctx::default(), private_names: &[], stack_limit: self.stack_limit, known: table.as_ref() };
        // Only a script without mistakes gets a table, so a mistake now means that the table is wrong.
        let made = match self.compile_source(src.clone(), name, opt, None) {
            Err(_) if table.is_some() => {
                let opt = Options { module, eval: false, ctx: Ctx::default(), private_names: &[], stack_limit: self.stack_limit, known: None };
                self.compile_source(src, name, opt, None)
            }
            made => made,
        };
        let (t, ast) = made?;
        if let Some(table) = table {
            t.script.table.borrow_mut().join(table);
        }
        if let Some(k) = known {
            self.learning.push(Learning { key: k.key, realm: self.realm, script: t.script.clone() });
        }
        Ok((t, ast))
    }
    /// What has been learned about scripts that [`Vm::compile_known`] got with these keys, up to now. Those that would have
    /// nothing new for the next visit are left out. The engine itself also forgets what it probably won't need any more.
    pub fn take_learned(&mut self, keys: &[[u8; 32]]) -> Vec<([u8; 32], Vec<u8>)> {
        let all = self.learning.extract_if(.., |l| keys.contains(&l.key));
        let pack = |l: Learning| {
            let mut table = l.script.table.borrow_mut();
            table.trim();
            Some((l.key, table.pack(&self.heap)?))
        };
        all.filter_map(pack).collect()
    }
    /// Parses and compiles a program. `outer` describes the surroundings of a direct `eval`.
    pub(crate) fn compile_source(
        &mut self,
        src: Rc<[u8]>,
        name: &str,
        opt: Options,
        outer: Option<Outer>,
    ) -> JsResult<(Template, Option<ModuleAst>)> {
        let limit = self.stack_limit;
        let module = opt.module;
        let parsed = Parser::program(&src, &mut self.heap, opt);
        let mut p = match parsed {
            Ok(p) => p,
            Err(e) => {
                let s = Rc::new(Script::new(name.into(), src, Default::default(), module));
                return Err(self.compile_error(&s, e));
            }
        };
        self.heap.charge(src.len());
        let ast = p.module.take();
        let mut script = Script::new(name.into(), src, p.table, module);
        if outer.as_ref().is_some_and(|o| o.eval) {
            script.base = self.current_script().map(|s| s.base.clone().unwrap_or(s.name.clone()));
        }
        let script = Rc::new(script);
        let t = compiler::compile_program(&mut self.heap, &script, p.ast, p.root, outer.unwrap_or_default(), limit)
            .map_err(|e| self.compile_error(&script, e))?;
        Ok((t, ast))
    }
    pub(crate) fn program_closure(&mut self, t: Template, env: u32, home: ObjId) -> ObjId {
        let realm = self.realm as u16;
        let c = Closure { tpl: Rc::new(t), env, home, fields: ObjId::NONE, realm };
        self.heap.new_obj(ObjId::NONE, Kind::Function(c))
    }
}

fn module_arg(vm: &Vm, a: &Args, i: usize) -> u32 {
    vm.captured(a.callee, i).as_int().unwrap_or(0) as u32
}
fn async_done(vm: &mut Vm, a: Args) -> JsResult {
    let m = module_arg(vm, &a, 0);
    vm.finish_async(m)?;
    Ok(Value::UNDEFINED)
}
fn async_failed(vm: &mut Vm, a: Args) -> JsResult {
    let (m, e) = (module_arg(vm, &a, 0), a.at(vm, 0));
    vm.fail_async(m, e);
    Ok(Value::UNDEFINED)
}
/// Links and runs the module, then settles the promise from `import()`.
fn import_start(vm: &mut Vm, a: Args) -> JsResult {
    let m = module_arg(vm, &a, 1);
    let p = vm.captured(a.callee, 0);
    match vm.link(m).and_then(|_| vm.evaluate(m)) {
        Ok(e) => {
            let data = vec![p, Value::int(m as i32)];
            let ok = vm.native_with(import_done, atoms::empty, 0, data.clone());
            let err = vm.native_with(import_failed, atoms::empty, 1, data);
            vm.on_settled(e, Value::obj(ok), Value::obj(err));
        }
        Err(e) if e.0.is_empty() => return Err(e),
        Err(e) => {
            if let Some(p) = p.as_obj() {
                vm.reject_promise(p, e.0);
            }
        }
    }
    Ok(Value::UNDEFINED)
}
fn import_done(vm: &mut Vm, a: Args) -> JsResult {
    let m = module_arg(vm, &a, 1);
    if let Some(p) = vm.captured(a.callee, 0).as_obj() {
        match vm.namespace(m) {
            Ok(ns) => vm.resolve_promise(p, Value::obj(ns))?,
            Err(e) => vm.reject_promise(p, e.0),
        }
    }
    Ok(Value::UNDEFINED)
}
fn import_failed(vm: &mut Vm, a: Args) -> JsResult {
    let e = a.at(vm, 0);
    if let Some(p) = vm.captured(a.callee, 0).as_obj() {
        vm.reject_promise(p, e);
    }
    Ok(Value::UNDEFINED)
}
