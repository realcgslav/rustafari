//! Compiling the syntax tree to bytecode.
//!
//! Variables that are not captured lie in registers, captured ones in environments on the heap. Inner functions get
//! only a description ([`Template`]); their bodies are compiled at the first call.

use crate::ast::*;
use crate::atoms;
use crate::code::*;
use crate::heap::{FxMap, Heap, NONE};
use crate::lexer::{PResult, SyntaxError, Tok, cook, raw_text, template_raw};
use crate::parser::{Ctx, Parser, parse_bigint, stack_addr};
use crate::value::{PropKey, Value};
use std::cell::{Cell, OnceCell};
use std::rc::Rc;

#[derive(Clone, Copy, Debug)]
enum Loc {
    Reg(R),
    Env(u16),
    /// The name of a function expression: we read the value from the frame.
    Callee,
    Global,
}

#[derive(Clone, Copy, Debug)]
struct Bind {
    name: PropKey,
    loc: Loc,
    kind: DeclKind,
    tdz: bool,
}

struct CScope {
    binds: Vec<Bind>,
    index: Option<FxMap<PropKey, u32>>,
    /// The environment created for this scope.
    info: Option<Rc<ScopeInfo>>,
    is_fn: bool,
    next_reg: u32,
}

impl CScope {
    fn find(&self, name: PropKey) -> Option<Bind> {
        match &self.index {
            Some(m) => m.get(&name).map(|&i| self.binds[i as usize]),
            None => self.binds.iter().rev().find(|b| b.name == name).copied(),
        }
    }
    fn add(&mut self, b: Bind) {
        self.binds.push(b);
        if let Some(m) = &mut self.index {
            m.insert(b.name, self.binds.len() as u32 - 1);
        }
    }
}

#[derive(Clone, Copy)]
enum Res {
    Reg(R, DeclKind, bool),
    Env(u16, u16, DeclKind),
    Callee,
    Global,
}

type Label = usize;

#[derive(Clone, Copy)]
enum Exit {
    Break(usize),
    Continue(usize),
    Return(R),
}

enum CtlKind {
    /// A loop, `switch` or a labelled block; `cont` only for loops.
    Target { brk: Label, cont: Option<Label>, plain: bool },
    Catch,
    Finally { kind: R, val: R, label: Label, exits: Vec<Exit> },
    Iter { it: R, is_async: bool },
}

struct Ctl {
    kind: CtlKind,
    labels: Vec<PropKey>,
    envs: u16,
    start: u32,
    /// Code inside of the region that already belongs to the outside (such as leaving a loop).
    gaps: Vec<(u32, u32)>,
}

struct FnState {
    func: Func,
    ctx: Ctx,
    outer: Option<Rc<ScopeInfo>>,
    scopes: Vec<CScope>,
    ops: Vec<Op>,
    labels: Vec<(u32, Vec<u32>)>,
    consts: Vec<Value>,
    const_map: FxMap<u64, u32>,
    /// Which registers hold variables of the open scopes. Asked for every literal, so nobody may search the scopes for it.
    locals: Vec<bool>,
    ics: Vec<PropKey>,
    funcs: Vec<Rc<Template>>,
    handlers: Vec<Handler>,
    evals: Vec<EvalSite>,
    lits: Vec<ObjLit>,
    regexes: Vec<RegexLit>,
    templates: Vec<TemplateLit>,
    globals: Vec<VarInfo>,
    positions: Vec<u8>,
    last_pc: u32,
    last_pos: i32,
    pos: u32,
    next: u32,
    max: u32,
    envs: u16,
    ctl: Vec<Ctl>,
    chain: Vec<Label>,
    completion: Option<R>,
    pending_labels: Vec<PropKey>,
    nparams: u16,
    args_reg: Option<R>,
    rest_reg: Option<R>,
    mapped: bool,
    loose_args: bool,
    /// Expressions in parameters are being compiled.
    in_params: bool,
    /// The place of the label put last.
    bound: u32,
    param_slots: Vec<u16>,
    module_scope: Option<Rc<ScopeInfo>>,
}

pub struct Compiler<'a> {
    heap: &'a mut Heap,
    script: &'a Rc<Script>,
    ast: Ast,
    fs: FnState,
    stack_limit: usize,
    /// Code of `eval`: sloppy variables go to the surroundings.
    eval_vars: bool,
    /// Code of `eval` in an expression of a parameter: its `var` must not repeat the name of a parameter.
    in_params: bool,
}

const VAL_NORMAL: i32 = -1;
pub const VAL_THROW: i32 = -2;

type CResult<T = ()> = PResult<T>;

/// Compiles a function from its description, parsing again only its piece.
pub fn compile_function(heap: &mut Heap, t: &Template, stack_limit: usize) -> CResult<Rc<Code>> {
    let src = t.script.src.clone();
    let mut p = Parser::function(&src, heap, &t.script.table.borrow(), t.func, t.script.is_module, stack_limit)?;
    // The collector may have been through this script already.
    p.table.free.iter().for_each(|&k| heap.keep_key(k));
    t.script.table.borrow_mut().ran(t.func.head, std::mem::take(&mut p.table));
    // Things known only from the context in which the function stood.
    let func = Func { kind: t.func.kind, start: t.func.start, ..p.ast.funcs[p.root as usize] };
    let fs = FnState::new(func, t.ctx, t.scope.clone());
    let mut c = Compiler { heap, script: &t.script, ast: p.ast, fs, stack_limit, eval_vars: false, in_params: false };
    c.function_body()?;
    Ok(Rc::new(c.finish()?))
}

/// The surroundings in which we compile a program.
#[derive(Default)]
pub struct Outer {
    pub scope: Option<Rc<ScopeInfo>>,
    pub ctx: Ctx,
    /// Code of `eval`: `var` and functions go to the surrounding function.
    pub eval: bool,
}

/// Compiles a program (script, module, `eval`).
pub fn compile_program(
    heap: &mut Heap,
    script: &Rc<Script>,
    ast: Ast,
    root: u32,
    outer: Outer,
    stack_limit: usize,
) -> CResult<Template> {
    let func = ast.funcs[root as usize];
    let ctx = Ctx { strict: func.strict, ..outer.ctx };
    let fs = FnState::new(func, ctx, outer.scope.clone());
    let mut c = Compiler { heap, script, ast, fs, stack_limit, eval_vars: outer.eval, in_params: outer.ctx.in_params };
    c.program()?;
    let code = c.finish()?;
    let mut t = Template::new(script.clone(), func, PropKey::NONE, outer.scope);
    *t.code.get_mut() = Some(Rc::new(code));
    t.pinned = true;
    t.ctx = ctx;
    Ok(t)
}

impl FnState {
    fn new(func: Func, ctx: Ctx, outer: Option<Rc<ScopeInfo>>) -> FnState {
        FnState {
            func,
            ctx,
            outer,
            scopes: Vec::new(),
            ops: Vec::new(),
            labels: Vec::new(),
            consts: Vec::new(),
            const_map: FxMap::default(),
            locals: Vec::new(),
            ics: Vec::new(),
            funcs: Vec::new(),
            handlers: Vec::new(),
            evals: Vec::new(),
            lits: Vec::new(),
            regexes: Vec::new(),
            templates: Vec::new(),
            globals: Vec::new(),
            positions: Vec::new(),
            last_pc: 0,
            last_pos: 0,
            pos: 0,
            next: 0,
            max: 0,
            envs: 0,
            ctl: Vec::new(),
            chain: Vec::new(),
            completion: None,
            pending_labels: Vec::new(),
            nparams: 0,
            args_reg: None,
            loose_args: false,
            rest_reg: None,
            mapped: false,
            in_params: false,
            bound: u32::MAX,
            param_slots: Vec::new(),
            module_scope: None,
        }
    }
    /// Whether there is no function outside, so that `var` from `eval` is global.
    fn outer_global(&self) -> bool {
        let mut i = self.outer.as_ref();
        while let Some(s) = i {
            if s.kind == EnvKind::EvalVars {
                return false;
            }
            i = s.parent.as_ref();
        }
        true
    }
}

fn leb(out: &mut Vec<u8>, mut n: u32) {
    while n > 127 {
        out.push(n as u8 & 127 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn is_logical(op: Tok) -> bool {
    matches!(op, Tok::LogAnd | Tok::LogOr | Tok::Coalesce)
}

impl Compiler<'_> {
    // ----- wydawanie instrukcji -----

    fn emit(&mut self, op: Op) -> u32 {
        let f = &mut self.fs;
        let pc = f.ops.len() as u32;
        let d = f.pos as i32 - f.last_pos;
        if d != 0 {
            leb(&mut f.positions, pc - f.last_pc);
            leb(&mut f.positions, ((d << 1) ^ (d >> 31)) as u32);
            f.last_pc = pc;
            f.last_pos = f.pos as i32;
        }
        f.ops.push(op);
        pc
    }
    fn at(&mut self, n: NodeId) {
        self.fs.pos = self.ast.pos[n as usize];
    }
    fn pc(&self) -> u32 {
        self.fs.ops.len() as u32
    }
    fn label(&mut self) -> Label {
        self.fs.labels.push((NONE, Vec::new()));
        self.fs.labels.len() - 1
    }
    fn bind(&mut self, l: Label) {
        self.fs.bound = self.fs.ops.len() as u32;
        self.fs.labels[l].0 = self.fs.bound;
    }
    /// Instrukcja ze skokiem; cel wpisze `finish`.
    fn jump_op(&mut self, op: Op, l: Label) {
        let pc = self.emit(op);
        self.fs.labels[l].1.push(pc);
    }
    fn jump(&mut self, l: Label) {
        self.jump_op(Op::Jump { to: 0 }, l);
    }
    fn err<T>(&self, msg: &str) -> CResult<T> {
        Err(Box::new(SyntaxError { msg: msg.into(), pos: self.fs.pos }))
    }
    fn guard(&self) -> CResult {
        if stack_addr() < self.stack_limit { self.err("Maximum call stack size exceeded") } else { Ok(()) }
    }
    fn regs(&mut self, n: u32) -> CResult<R> {
        let r = self.fs.next;
        self.fs.next += n;
        self.fs.max = self.fs.max.max(self.fs.next);
        if self.fs.next > u16::MAX as u32 - 8 {
            return self.err("Too many variables in one function");
        }
        Ok(r as R)
    }
    fn tmp(&mut self) -> CResult<R> {
        self.regs(1)
    }
    fn constant(&mut self, v: Value) -> u32 {
        if let Some(&k) = self.fs.const_map.get(&v.bits()) {
            return k;
        }
        self.fs.consts.push(v);
        let k = self.fs.consts.len() as u32 - 1;
        self.fs.const_map.insert(v.bits(), k);
        k
    }
    fn key_const(&mut self, k: PropKey) -> u32 {
        let v = self.heap.key_value(k);
        self.constant(v)
    }
    fn ic(&mut self, key: PropKey) -> Option<u16> {
        let n = self.fs.ics.len();
        if n >= u16::MAX as usize {
            return None;
        }
        self.fs.ics.push(key);
        Some(n as u16)
    }
    fn load(&mut self, dst: R, v: Lit) {
        self.emit(Op::Load { dst, v });
    }
    fn undef(&mut self, dst: R) {
        self.load(dst, Lit::Undefined);
    }
    fn mov(&mut self, dst: R, src: R) {
        if dst != src {
            self.emit(Op::Move { dst, src });
        }
    }
    fn load_key(&mut self, dst: R, k: PropKey) {
        match k.as_index() {
            Some(i) => self.emit(Op::LoadInt { dst, v: i as i32 }),
            None => {
                let k = self.key_const(k);
                self.emit(Op::LoadConst { dst, k })
            }
        };
    }
    /// The place in the cache for a name, unless it is an index.
    fn name_ic(&mut self, name: PropKey) -> Option<u16> {
        if name.as_index().is_some() { None } else { self.ic(name) }
    }
    fn get_prop(&mut self, dst: R, obj: R, name: PropKey) -> CResult {
        if let Some(ic) = self.name_ic(name) {
            self.emit(if name == atoms::length { Op::GetLength { dst, obj, ic } } else { Op::GetProp { dst, obj, ic } });
            return Ok(());
        }
        self.keyed(name, |key| Op::GetElem { dst, obj, key })
    }
    fn set_prop(&mut self, obj: R, name: PropKey, val: R) -> CResult {
        if let Some(ic) = self.name_ic(name) {
            self.emit(Op::SetProp { obj, val, ic });
            return Ok(());
        }
        self.keyed(name, |key| Op::SetElem { obj, key, val })
    }
    fn def_field(&mut self, obj: R, name: PropKey, val: R) -> CResult {
        if let Some(ic) = self.name_ic(name) {
            self.emit(Op::DefField { obj, val, ic });
            return Ok(());
        }
        self.keyed(name, |key| Op::DefElem { obj, key, val })
    }
    fn keyed(&mut self, name: PropKey, op: impl FnOnce(R) -> Op) -> CResult {
        let s = self.fs.next;
        let key = self.tmp()?;
        self.load_key(key, name);
        self.emit(op(key));
        self.fs.next = s;
        Ok(())
    }

    fn finish(&mut self) -> CResult<Code> {
        let dummy = FnState::new(self.fs.func, Ctx::default(), None);
        let mut f = std::mem::replace(&mut self.fs, dummy);
        for (target, uses) in &f.labels {
            for &pc in uses {
                use Op::*;
                if let Jump { to }
                | JumpIf { to, .. }
                | JumpIfNot { to, .. }
                | JumpNullish { to, .. }
                | JumpNotNullish { to, .. }
                | JumpUndef { to, .. }
                | JumpNotUndef { to, .. } = &mut f.ops[pc as usize]
                {
                    *to = *target;
                }
            }
        }
        // A jump to a jump leads straight to the target.
        for i in 0..f.ops.len() {
            if let Op::Jump { to } = f.ops[i]
                && let Some(Op::Jump { to: next }) = f.ops.get(to as usize).copied()
            {
                f.ops[i] = Op::Jump { to: next };
            }
        }
        f.ops.shrink_to_fit();
        f.positions.shrink_to_fit();
        Ok(Code {
            ops: f.ops,
            consts: f.consts,
            ics: f.ics.into_iter().map(|k| Cell::new(Ic::new(k))).collect(),
            funcs: f.funcs,
            handlers: f.handlers,
            evals: f.evals,
            lits: f.lits,
            regexes: f.regexes,
            templates: f.templates,
            globals: f.globals,
            positions: f.positions,
            nregs: f.max as u16,
            nparams: f.nparams,
            strict: f.func.strict,
            derived: f.func.kind == FnKind::DerivedCtor,
            is_async: f.func.is_async,
            is_gen: f.func.is_gen,
            plain: !matches!(f.func.kind, FnKind::Ctor | FnKind::DerivedCtor) && f.args_reg.is_none() && f.rest_reg.is_none(),
            instance: Default::default(),
            is_eval: self.eval_vars,
            args_reg: f.args_reg,
            loose_args: f.loose_args,
            rest_reg: f.rest_reg,
            param_slots: f.param_slots,
            module_scope: f.module_scope,
            marked: Cell::new(0),
            used: Cell::new(0),
        })
    }

    // ----- zakresy i nazwy -----

    fn cur_info(&self) -> Option<Rc<ScopeInfo>> {
        self.fs.scopes.iter().rev().find_map(|s| s.info.clone()).or_else(|| self.fs.outer.clone())
    }
    fn push_dynamic(&mut self, kind: EnvKind) {
        let info = ScopeInfo::new(self.cur_info(), kind, Vec::new(), false);
        let next_reg = self.fs.next;
        self.fs.scopes.push(CScope { binds: Vec::new(), index: None, info: Some(info), is_fn: false, next_reg });
        self.fs.envs += 1;
    }
    /// Opens the scopes `ids` as one: assigns registers and an environment.
    fn open(&mut self, ids: &[u32], is_fn: bool, global: bool) -> CResult {
        let next_reg = self.fs.next;
        // A declaration from the body (such as a function) stands later, so it hides the parameter.
        let decls: Vec<Decl> = ids.iter().flat_map(|&id| self.ast.scopes[id as usize].decls.iter().copied()).collect();
        let simple_params = is_fn && self.fs.func.simple;
        let is_param = |d: &Decl| d.kind == DeclKind::Param;
        // In an environment the variables that are undefined from the start go first.
        let starts_undef = |d: &Decl| matches!(d.kind, DeclKind::Var | DeclKind::Param) && !(is_param(d) && d.tdz);
        let force = self.fs.mapped && is_fn;
        let in_env = |d: &Decl| (d.captured || force && is_param(d)) && !(global && d.kind != DeclKind::Pseudo);
        let undef = decls.iter().filter(|d| in_env(d) && starts_undef(d)).count();
        let total = decls.iter().filter(|d| in_env(d)).count();
        if total > u16::MAX as usize {
            return self.err("Too many variables in one scope");
        }
        let (mut a, mut b) = (0, undef);
        let mut vars = vec![VarInfo { name: PropKey::NONE, kind: DeclKind::Var }; total];
        let mut binds = Vec::with_capacity(decls.len());
        let mut param = 0;
        for d in &decls {
            let loc = if in_env(d) {
                let slot = if starts_undef(d) { &mut a } else { &mut b };
                vars[*slot] = VarInfo { name: d.name, kind: d.kind };
                *slot += 1;
                Loc::Env(*slot as u16 - 1)
            } else if global && d.kind != DeclKind::Pseudo {
                self.fs.globals.push(VarInfo { name: d.name, kind: d.kind });
                Loc::Global
            } else if d.kind == DeclKind::FnName {
                Loc::Callee
            } else if simple_params && is_param(d) {
                Loc::Reg(param)
            } else {
                Loc::Reg(self.tmp()?)
            };
            param += is_param(d) as u16;
            binds.push(Bind { name: d.name, loc, kind: d.kind, tdz: d.tdz && d.kind != DeclKind::Var });
        }
        let index = (binds.len() > 8).then(|| binds.iter().enumerate().map(|(i, b)| (b.name, i as u32)).collect());
        let info = (total > 0).then(|| ScopeInfo::new(self.cur_info(), EnvKind::Vars, vars, is_fn));
        if total > 0 {
            self.emit(Op::PushEnv { n: total as u16, undef: undef as u16 });
            self.fs.envs += 1;
        }
        for b in &binds {
            if let Loc::Reg(r) = b.loc {
                self.set_local(r);
                if b.tdz && !(simple_params && b.kind == DeclKind::Param) {
                    self.load(r, Lit::Empty);
                }
            }
        }
        self.fs.scopes.push(CScope { binds, index, info, is_fn, next_reg });
        Ok(())
    }
    fn open_block(&mut self, id: u32) -> CResult {
        if id == NONE {
            let next_reg = self.fs.next;
            self.fs.scopes.push(CScope { binds: Vec::new(), index: None, info: None, is_fn: false, next_reg });
            return Ok(());
        }
        self.open(&[id], false, false)
    }
    fn close(&mut self) {
        if let Some(s) = self.fs.scopes.pop() {
            if s.info.is_some() {
                self.emit(Op::PopEnv { n: 1 });
                self.fs.envs -= 1;
            }
            self.fs.next = s.next_reg;
            self.fs.locals.truncate(s.next_reg as usize);
        }
    }
    /// Finds a variable; `only_fn` skips block scopes. The second result are the depths of dynamic environments
    /// (`with`, variables from `eval`) on the way.
    fn lookup(&self, name: PropKey, only_fn: bool) -> (Res, Vec<u16>) {
        let mut depth = 0u16;
        let mut dynamic = Vec::new();
        let pseudo = [atoms::this, atoms::new_target, atoms::active_fn].contains(&name) || {
            let v = self.heap.peek(name.str());
            !v.is_empty() && (v.at(0) == b'#' as u16 || v.at(0) == b'%' as u16)
        };
        let mut skip = only_fn;
        for s in self.fs.scopes.iter().rev() {
            if let Some(i) = &s.info
                && i.kind != EnvKind::Vars
            {
                if !pseudo {
                    dynamic.push(depth);
                }
                depth += 1;
                continue;
            }
            skip &= !s.is_fn;
            if !skip && let Some(b) = s.find(name) {
                let res = match b.loc {
                    Loc::Reg(r) => Res::Reg(r, b.kind, b.tdz),
                    Loc::Env(slot) => Res::Env(depth, slot, b.kind),
                    Loc::Callee => Res::Callee,
                    Loc::Global => Res::Global,
                };
                return (res, dynamic);
            }
            depth += s.info.is_some() as u16;
        }
        let mut info = self.fs.outer.as_ref();
        while let Some(i) = info {
            if i.kind != EnvKind::Vars {
                if !pseudo {
                    dynamic.push(depth);
                }
            } else {
                skip &= !i.is_fn;
                if !skip && let Some(k) = i.find(name) {
                    return (Res::Env(depth, k as u16, i.vars[k].kind), dynamic);
                }
            }
            depth = depth.saturating_add(1);
            info = i.parent.as_ref();
        }
        (Res::Global, dynamic)
    }
    /// The register with the object of the dynamic environment that has this name, or undefined.
    fn dynamic_ref(&mut self, name: PropKey, dynamic: &[u16]) -> CResult<R> {
        let r = self.tmp()?;
        let done = self.label();
        let k = self.key_const(name);
        if k > u16::MAX as u32 {
            return self.err("Too many constants");
        }
        for &depth in dynamic {
            self.emit(Op::WithHas { dst: r, depth, k: k as u16 });
            self.jump_op(Op::JumpNotUndef { c: r, to: 0 }, done);
        }
        self.bind(done);
        Ok(r)
    }
    /// Runs `dynamic` when the name is in the object `o`, and `fixed` otherwise.
    fn either(
        &mut self,
        o: R,
        dynamic: impl FnOnce(&mut Self) -> CResult,
        fixed: impl FnOnce(&mut Self),
    ) -> CResult {
        let (fall, end) = (self.label(), self.label());
        self.jump_op(Op::JumpUndef { c: o, to: 0 }, fall);
        dynamic(self)?;
        self.jump(end);
        self.bind(fall);
        fixed(self);
        self.bind(end);
        Ok(())
    }
    fn dynamic_get(&mut self, dst: R, o: R, name: PropKey) -> CResult {
        let k = self.key_const(name) as u16;
        self.emit(Op::WithCheck { obj: o, k });
        self.get_prop(dst, o, name)
    }
    fn dynamic_set(&mut self, o: R, name: PropKey, src: R) -> CResult {
        let k = self.key_const(name) as u16;
        self.emit(Op::WithCheck { obj: o, k });
        self.set_prop(o, name, src)
    }
    fn load_name(&mut self, name: PropKey, dst: R, typeof_: bool) -> CResult {
        let (res, dynamic) = self.lookup(name, false);
        if dynamic.is_empty() {
            self.load_res(res, name, dst, typeof_);
            return Ok(());
        }
        let s = self.fs.next;
        let o = self.dynamic_ref(name, &dynamic)?;
        self.either(o, |c| c.dynamic_get(dst, o, name), |c| c.load_res(res, name, dst, typeof_))?;
        self.fs.next = s;
        Ok(())
    }
    fn load_res(&mut self, res: Res, name: PropKey, dst: R, typeof_: bool) {
        match res {
            Res::Reg(r, _, tdz) => {
                if tdz {
                    self.emit(Op::CheckInit { src: r });
                }
                self.mov(dst, r);
            }
            Res::Env(depth, slot, DeclKind::Import) => {
                self.emit(Op::LoadImport { dst, depth, slot });
            }
            Res::Env(depth, slot, _) => {
                self.emit(Op::LoadEnv { dst, depth, slot });
            }
            Res::Callee => {
                self.emit(Op::LoadCallee { dst });
            }
            Res::Global if name == atoms::undefined => self.undef(dst),
            Res::Global => match self.ic(name) {
                Some(ic) if typeof_ => {
                    self.emit(Op::LoadGlobalTypeof { dst, ic });
                }
                Some(ic) => {
                    self.emit(Op::LoadGlobal { dst, ic });
                }
                None => {
                    let k = self.key_const(name);
                    self.emit(Op::LoadGlobalK { typeof_, dst, k });
                }
            },
        }
    }
    /// Writing to a variable. `init` means the initialisation of a declaration.
    fn store_res(&mut self, res: Res, name: PropKey, src: R, init: bool) {
        if !init {
            let kind = match res {
                Res::Reg(_, k, _) | Res::Env(_, _, k) => k,
                Res::Callee => DeclKind::FnName,
                Res::Global => DeclKind::Var,
            };
            if kind == DeclKind::FnName {
                if self.fs.func.strict {
                    self.emit(Op::ThrowConst);
                }
                return;
            }
            if kind.is_const() {
                // First the error about missing initialisation, then about the constant.
                let s = self.fs.next;
                if let Ok(t) = self.tmp() {
                    self.load_res(res, name, t, false);
                }
                self.fs.next = s;
                self.emit(Op::ThrowConst);
                return;
            }
        }
        match res {
            Res::Reg(r, _, tdz) => {
                if tdz && !init {
                    self.emit(Op::CheckInit { src: r });
                }
                self.mov(r, src);
            }
            Res::Env(depth, slot, kind) => {
                let check = !init && (kind.is_lexical() || matches!(kind, DeclKind::Param | DeclKind::CatchParam));
                self.emit(if check {
                    Op::StoreEnvChecked { src, depth, slot }
                } else {
                    Op::StoreEnv { src, depth, slot }
                });
            }
            Res::Callee => {}
            Res::Global => match self.ic(name) {
                Some(ic) => {
                    self.emit(Op::StoreGlobal { src, ic });
                }
                None => {
                    let k = self.key_const(name);
                    self.emit(Op::StoreGlobalK { src, k });
                }
            },
        }
    }
    /// Inicjalizacja zmiennej deklaracji `kind`.
    fn init_name(&mut self, name: PropKey, src: R, kind: DeclKind) -> CResult {
        let (res, dynamic) = self.lookup(name, false);
        if matches!(res, Res::Global) && kind.is_lexical() {
            let k = self.key_const(name);
            self.emit(Op::InitGlobalLex { src, k });
            return Ok(());
        }
        if kind == DeclKind::Var {
            return self.assign_name(name, src);
        }
        let _ = dynamic;
        self.store_res(res, name, src, true);
        Ok(())
    }
    /// An ordinary assignment to a name when the value is already computed.
    fn assign_name(&mut self, name: PropKey, src: R) -> CResult {
        let (res, dynamic) = self.lookup(name, false);
        if dynamic.is_empty() {
            self.store_res(res, name, src, false);
            return Ok(());
        }
        let s = self.fs.next;
        let o = self.dynamic_ref(name, &dynamic)?;
        self.either(o, |c| c.dynamic_set(o, name, src), |c| c.store_res(res, name, src, false))?;
        self.fs.next = s;
        Ok(())
    }
    /// The register of a local variable that can be read without copying.
    fn local_reg(&self, n: NodeId) -> Option<R> {
        match self.ast.nodes[n as usize] {
            Node::Ident(name) => match self.lookup(name, false) {
                (Res::Reg(r, _, false), d) if d.is_empty() => Some(r),
                _ => None,
            },
            Node::Paren(x) => self.local_reg(x),
            _ => None,
        }
    }

    // ----- programy i funkcje -----

    fn program(&mut self) -> CResult {
        let f = self.fs.func;
        // Register 0 holds the final value of the program.
        let comp = self.tmp()?;
        self.fs.completion = Some(comp);
        if self.eval_vars && !f.strict {
            // Variables of `var` and functions go outside, the rest is local.
            let global = self.fs.outer_global();
            let mut inner = Vec::new();
            for d in std::mem::take(&mut self.ast.scopes[f.param_scope as usize].decls) {
                if !matches!(d.kind, DeclKind::Var | DeclKind::Func) {
                    inner.push(d);
                    continue;
                }
                let k = self.key_const(d.name);
                let (clash, exists) = self.eval_conflict(d.name);
                if clash {
                    self.emit(Op::ThrowError { kind: ErrKind::Syntax, k });
                } else if global {
                    self.fs.globals.push(VarInfo { name: d.name, kind: d.kind });
                } else if !exists {
                    self.emit(Op::DeclEvalVar { k });
                }
            }
            self.ast.scopes[f.param_scope as usize].decls = inner;
        }
        let top = !self.script.is_module && !self.eval_vars;
        self.open(&[f.param_scope], true, top)?;
        if !self.fs.globals.is_empty() {
            self.emit(Op::DeclGlobals);
        }
        self.store_pseudo()?;
        let body = self.ast.items(f.body).to_vec();
        self.with_dispose(f.param_scope, |c| {
            c.hoist_functions(&body, true)?;
            if c.script.is_module {
                c.fs.module_scope = c.fs.scopes.last().and_then(|s| s.info.clone());
                c.emit(Op::GenStart);
            }
            c.statements(&body)
        })?;
        self.emit(Op::Return { src: comp });
        Ok(())
    }
    /// Whether `var` from `eval` collides with a `let` on the way and whether the variable already exists.
    fn eval_conflict(&self, name: PropKey) -> (bool, bool) {
        let mut info = self.fs.outer.as_ref();
        while let Some(i) = info {
            if self.in_params && i.is_fn && i.find(name).is_some() {
                return (true, false);
            }
            if i.kind == EnvKind::EvalVars {
                break;
            }
            if let Some(v) = i.vars.iter().find(|v| v.name == name) {
                if v.kind.is_lexical() || v.kind == DeclKind::Func && !i.is_fn {
                    return (true, false);
                }
                if i.is_fn {
                    return (false, true);
                }
            }
            info = i.parent.as_ref();
        }
        (false, false)
    }
    /// Writes `this` and the like to the environment when closures captured them.
    fn store_pseudo(&mut self) -> CResult {
        let Some(s) = self.fs.scopes.last() else { return Ok(()) };
        let own = |b: &&Bind| matches!(b.kind, DeclKind::Pseudo | DeclKind::FnName) && !matches!(b.loc, Loc::Callee);
        let mut binds: Vec<Bind> = s.binds.iter().filter(own).copied().collect();
        // `arguments` goes first: its register is filled from the entry, so `this` can't use it as a temporary one.
        binds.sort_by_key(|b| b.name != atoms::arguments);
        for b in binds {
            if b.name == atoms::arguments && b.kind == DeclKind::Pseudo {
                // The object is created by the entry to the function. The register stays taken, because a later
                // intermediate value must not overwrite it.
                let dst = match b.loc {
                    Loc::Reg(r) => r,
                    _ => self.tmp()?,
                };
                self.fs.args_reg = Some(dst);
                if self.fs.mapped {
                    self.emit(Op::MapArgs { args: dst });
                }
                if let Loc::Env(slot) = b.loc {
                    self.emit(Op::StoreEnv { src: dst, depth: 0, slot });
                }
                continue;
            }
            let Loc::Env(slot) = b.loc else { continue };
            let s = self.fs.next;
            let dst = self.tmp()?;
            if b.name == atoms::this {
                if self.fs.func.kind == FnKind::DerivedCtor {
                    self.fs.next = s;
                    continue;
                }
                self.emit(Op::LoadThis { dst });
            } else if b.name == atoms::new_target {
                self.emit(Op::LoadNewTarget { dst });
            } else {
                self.emit(Op::LoadCallee { dst });
            }
            self.emit(Op::StoreEnv { src: dst, depth: 0, slot });
            self.fs.next = s;
        }
        Ok(())
    }

    fn function_body(&mut self) -> CResult {
        let f = self.fs.func;
        self.fs.pos = f.head;
        let params = self.ast.items(f.params).to_vec();
        let has_rest = params.last().is_some_and(|&p| matches!(self.ast.nodes[p as usize], Node::Rest(_)));
        let n = params.len() - has_rest as usize;
        self.regs(n as u32)?;
        self.fs.nparams = n as u16;
        if f.uses_args && !f.strict && f.simple && n > 0 {
            self.fs.mapped = self.needs_mapped_args(&f);
        }
        if f.uses_args && self.only_reads_args(&f) {
            (self.fs.loose_args, self.fs.mapped) = (true, false);
        }
        if f.has_eval && !f.strict {
            self.emit(Op::PushVarObj);
            self.push_dynamic(EnvKind::EvalVars);
        }
        // Without expressions in parameters the body shares one scope with them.
        let merged = !f.param_exprs;
        if merged {
            self.open(&[f.param_scope, f.body_scope], true, false)?;
        } else {
            self.open(&[f.param_scope], true, false)?;
        }
        if f.simple {
            self.place_params(&params);
        }
        // The rest array is created by the entry to the function, so its register has to be taken before the first
        // intermediate value.
        let mut rest = 0;
        if has_rest {
            rest = self.tmp()?;
            self.fs.rest_reg = Some(rest);
        }
        self.store_pseudo()?;
        if !f.simple {
            self.fs.in_params = true;
            for (i, &p) in params.iter().enumerate() {
                self.at(p);
                match self.ast.nodes[p as usize] {
                    Node::Rest(t) => self.pattern(t, rest, Some(DeclKind::Param))?,
                    _ => self.pattern(p, i as R, Some(DeclKind::Param))?,
                }
            }
            self.fs.in_params = false;
        }
        if f.is_gen {
            self.emit(Op::GenStart);
        }
        if !merged {
            self.open_body_vars(f.body_scope)?;
        }
        if f.expr != 0 {
            let r = self.expr_any(f.expr)?;
            self.at(f.expr);
            self.emit(Op::Return { src: r });
            return Ok(());
        }
        let body = self.ast.items(f.body).to_vec();
        self.with_dispose(f.body_scope, |c| {
            c.hoist_functions(&body, false)?;
            c.statements(&body)
        })?;
        self.fs.pos = f.end.saturating_sub(1);
        let r = self.tmp()?;
        if f.kind == FnKind::DerivedCtor {
            self.this(r);
        } else {
            self.undef(r);
        }
        self.emit(Op::Return { src: r });
        Ok(())
    }
    /// Simple parameters: captured ones are copied from registers to the environment.
    fn place_params(&mut self, params: &[NodeId]) {
        let mut slots = vec![u16::MAX; params.len()];
        let name_of = |c: &Self, p: NodeId| match c.ast.nodes[p as usize] {
            Node::Ident(name) => name,
            _ => PropKey::NONE,
        };
        for (i, &p) in params.iter().enumerate() {
            let name = name_of(self, p);
            // With repeated names the last parameter wins.
            if params[i + 1..].iter().any(|&q| name_of(self, q) == name) {
                continue;
            }
            let loc = self.fs.scopes.last().and_then(|s| {
                s.binds.iter().rfind(|b| b.name == name && b.kind == DeclKind::Param).map(|b| b.loc)
            });
            if let Some(Loc::Env(slot)) = loc {
                self.emit(Op::StoreEnv { src: i as R, depth: 0, slot });
                slots[i] = slot;
            }
        }
        if self.fs.mapped || self.fs.loose_args && slots.iter().any(|&s| s != u16::MAX) {
            self.fs.param_slots = slots;
        }
    }
    /// Separate variables of the body when the parameters have expressions: a `var` with the name of a parameter
    /// begins with its value.
    fn open_body_vars(&mut self, scope: u32) -> CResult {
        let mut found = Vec::new();
        for d in self.ast.scopes[scope as usize].decls.clone() {
            if d.kind == DeclKind::Var && self.fs.scopes.last().is_some_and(|s| s.find(d.name).is_some()) {
                let r = self.tmp()?;
                let (res, _) = self.lookup(d.name, false);
                self.load_res(res, d.name, r, false);
                found.push((d.name, r));
            }
        }
        self.open(&[scope], true, false)?;
        for (name, r) in found {
            let (res, _) = self.lookup(name, false);
            self.store_res(res, name, r, true);
        }
        Ok(())
    }
    /// Tying `arguments[i]` to a parameter is needed only when somebody could notice it. Ordinary reads and
    /// `f.apply(x, arguments)` do without.
    fn needs_mapped_args(&self, f: &Func) -> bool {
        let params = &self.ast.scopes[f.param_scope as usize].decls;
        if f.has_eval || params.iter().any(|d| d.kind == DeclKind::Param && d.captured) {
            return true;
        }
        let is_args = |n: NodeId| matches!(self.ast.nodes[n as usize], Node::Ident(a) if a == atoms::arguments);
        let mut uses = 0i32;
        for node in &self.ast.nodes {
            match *node {
                Node::Ident(a) if a == atoms::arguments => uses += 1,
                Node::Member { obj, name, .. } if name == atoms::length && is_args(obj) => uses -= 1,
                Node::Index { obj, .. } if is_args(obj) => uses -= 1,
                Node::Call { callee, args, .. } => {
                    if let [_, last] = self.ast.items(args)
                        && is_args(*last)
                        && matches!(self.ast.nodes[callee as usize], Node::Member { name, .. } if name == atoms::apply)
                    {
                        uses -= 1;
                    }
                }
                Node::ForIn { .. } | Node::Unary { op: Tok::Delete, .. } => return true,
                _ => {}
            }
        }
        uses != 0
            || self.ast.writes.iter().any(|&w| {
                let (Node::Assign { target, .. } | Node::Update { arg: target, .. }) = self.ast.nodes[w as usize] else {
                    return false;
                };
                match self.ast.nodes[target as usize] {
                    Node::Ident(name) => params.iter().any(|d| d.name == name),
                    Node::Index { obj, .. } | Node::Member { obj, .. } => is_args(obj),
                    _ => true,
                }
            })
    }

    /// Whether the body does nothing with `arguments` but read the length and elements, so nobody can see the object.
    fn only_reads_args(&self, f: &Func) -> bool {
        if !f.simple || f.has_eval || f.is_async || f.is_gen || matches!(f.kind, FnKind::Ctor | FnKind::DerivedCtor) {
            return false;
        }
        let named = |s: u32| self.ast.scopes[s as usize].decls.iter().filter(|d| d.name == atoms::arguments);
        if named(f.param_scope).chain(named(f.body_scope)).any(|d| d.captured || d.kind != DeclKind::Pseudo) {
            return false;
        }
        let node = |n: NodeId| self.ast.nodes[n as usize];
        let is_args = |n: NodeId| matches!(node(n), Node::Ident(a) if a == atoms::arguments);
        // `arguments[0] = x` and `arguments[0]()` need the object itself, and a pattern may hide the first.
        let unsafe_place = |mut n: NodeId| {
            while let Node::Paren(x) = node(n) {
                n = x;
            }
            match node(n) {
                Node::Member { obj, .. } | Node::Index { obj, .. } => is_args(obj),
                Node::ArrayPat(_) | Node::ObjectPat(_) => true,
                _ => false,
            }
        };
        let mut other = 0i32;
        for n in &self.ast.nodes {
            match *n {
                Node::Ident(a) if a == atoms::arguments => other += 1,
                Node::Member { obj, name, .. } if name == atoms::length && is_args(obj) => other -= 1,
                Node::Index { obj, .. } if is_args(obj) => other -= 1,
                Node::Assign { target: x, .. }
                | Node::Update { arg: x, .. }
                | Node::Call { callee: x, .. }
                | Node::Tagged { tag: x, .. }
                | Node::OptChain(x)
                    if unsafe_place(x) =>
                {
                    return false;
                }
                Node::ForIn { x, .. } if unsafe_place(self.ast.lists[x as usize]) => return false,
                Node::Unary { op: Tok::Delete, .. } | Node::With { .. } => return false,
                _ => {}
            }
        }
        other == 0
    }
    /// The register with the number of arguments, when the node is `arguments` that has no object.
    fn loose_args(&self, n: NodeId) -> Option<R> {
        let is_args = matches!(self.ast.nodes[n as usize], Node::Ident(a) if a == atoms::arguments);
        if self.fs.loose_args && is_args { self.fs.args_reg } else { None }
    }

    fn template(&mut self, func: u32, name: PropKey) -> CResult<u32> {
        let mut f = self.ast.funcs[func as usize];
        if f.name == PropKey::NONE {
            f.name = name;
        }
        let ctx = match f.kind {
            FnKind::Arrow => Ctx { strict: f.strict, ..self.fs.ctx },
            k => Ctx {
                strict: f.strict,
                super_prop: k != FnKind::Normal,
                super_call: k == FnKind::DerivedCtor,
                new_target: true,
                ..Ctx::default()
            },
        };
        let mut t = Template::new(self.script.clone(), f, f.name, self.cur_info());
        t.ctx = ctx;
        t.is_class = matches!(f.kind, FnKind::Ctor | FnKind::DerivedCtor);
        if f.eager {
            self.guard()?;
            let code = self.nested(f, ctx, |c| c.function_body())?;
            *t.code.get_mut() = Some(Rc::new(code));
        }
        self.fs.funcs.push(Rc::new(t));
        Ok(self.fs.funcs.len() as u32 - 1)
    }
    fn nested(&mut self, f: Func, ctx: Ctx, go: impl FnOnce(&mut Self) -> CResult) -> CResult<Code> {
        let inner = FnState::new(f, ctx, self.cur_info());
        let saved = std::mem::replace(&mut self.fs, inner);
        go(self)?;
        let code = self.finish()?;
        self.fs = saved;
        Ok(code)
    }
    fn closure(&mut self, func: u32, name: PropKey, dst: R) -> CResult {
        let f = self.template(func, name)?;
        self.emit(Op::Closure { dst, f });
        Ok(())
    }
    /// Declarations of functions work from the beginning of their block.
    fn hoist_functions(&mut self, body: &[NodeId], top: bool) -> CResult {
        for &n in body {
            let mut n = n;
            while let Node::Labeled { body, .. } = self.ast.nodes[n as usize] {
                n = body;
            }
            let Node::FuncDecl { func, .. } = self.ast.nodes[n as usize] else { continue };
            let mut name = self.ast.funcs[func as usize].name;
            if self.script.is_module && name == atoms::default {
                name = atoms::default_export;
            }
            let s = self.fs.next;
            let r = self.tmp()?;
            self.at(n);
            self.closure(func, name, r)?;
            let (res, dynamic) = self.lookup(name, false);
            if !dynamic.is_empty() && matches!(res, Res::Global) {
                self.assign_name(name, r)?;
            } else if top && matches!(res, Res::Global) {
                let k = self.key_const(name);
                self.emit(Op::DefGlobalFn { src: r, k });
            } else {
                self.store_res(res, name, r, true);
            }
            self.fs.next = s;
        }
        Ok(())
    }

    // ----- instrukcje -----

    fn statements(&mut self, body: &[NodeId]) -> CResult {
        for &n in body {
            self.statement(n)?;
        }
        Ok(())
    }
    /// A hidden variable with the list of `using` resources of the current block.
    fn using_name(&mut self) -> PropKey {
        Parser::hidden_name(self.heap, "%using", PropKey::index(0))
    }
    fn add_resource(&mut self, kind: DeclKind, val: R) {
        if !matches!(kind, DeclKind::Using | DeclKind::AwaitUsing) {
            return;
        }
        let name = self.using_name();
        if let (Res::Reg(list, ..), _) = self.lookup(name, false) {
            self.emit(Op::AddResource { is_async: kind == DeclKind::AwaitUsing, list, val });
        }
    }
    /// Runs `body` and in the end releases the `using` resources of the scope.
    fn with_dispose(&mut self, scope: u32, body: impl FnOnce(&mut Self) -> CResult) -> CResult {
        let has = |k: DeclKind| scope != NONE && self.ast.scopes[scope as usize].decls.iter().any(|d| d.kind == k);
        let is_async = has(DeclKind::AwaitUsing);
        if !is_async && !has(DeclKind::Using) {
            return body(self);
        }
        let list = self.tmp()?;
        self.emit(Op::NewArray { dst: list, first: 0, n: 0 });
        let name = self.using_name();
        self.set_local(list);
        if let Some(s) = self.fs.scopes.last_mut() {
            s.add(Bind { name, loc: Loc::Reg(list), kind: DeclKind::Private, tdz: false });
        }
        self.finally(body, |c, kind, val| {
            let s = c.fs.next;
            let (head, end) = (c.label(), c.label());
            let dst = c.tmp()?;
            let err = c.tmp()?;
            c.bind(head);
            let start = c.pc();
            c.emit(Op::DisposeNext { dst, list });
            c.jump(end);
            if is_async {
                c.emit(Op::Await { dst, src: dst });
            }
            c.jump(head);
            let stop = c.pc();
            let envs = c.fs.envs;
            c.fs.handlers.push(Handler { start, end: stop, target: stop, reg: err, envs });
            c.emit(Op::Suppress { err, kind, val });
            c.jump(head);
            c.bind(end);
            c.fs.next = s;
            Ok(())
        })
    }

    fn push_ctl(&mut self, kind: CtlKind) {
        let labels = match &kind {
            CtlKind::Target { .. } => std::mem::take(&mut self.fs.pending_labels),
            _ => Vec::new(),
        };
        let start = self.pc();
        self.fs.ctl.push(Ctl { kind, labels, envs: self.fs.envs, start, gaps: Vec::new() });
    }
    /// Ends a protected region: adds entries of exception handling, leaving out the gaps.
    fn end_region(&mut self, reg: R) -> Option<Ctl> {
        let c = self.fs.ctl.pop()?;
        let end = self.pc();
        let mut from = c.start;
        for &(a, b) in c.gaps.iter().chain(&[(end, end)]) {
            if a > from {
                self.fs.handlers.push(Handler { start: from, end: a, target: end, reg, envs: c.envs });
            }
            from = from.max(b);
        }
        Some(c)
    }
    /// Leaving nested constructions: `break`, `continue`, `return`.
    fn exit(&mut self, e: Exit) -> CResult {
        let target = match e {
            Exit::Break(i) | Exit::Continue(i) => i as isize,
            Exit::Return(_) => -1,
        };
        let (s, envs_now) = (self.fs.next, self.fs.envs);
        let mut left: Vec<(usize, u32)> = Vec::new();
        let mut done = false;
        for i in (0..self.fs.ctl.len()).rev() {
            if i as isize <= target {
                break;
            }
            left.push((i, self.pc()));
            let envs = self.fs.ctl[i].envs;
            match &mut self.fs.ctl[i].kind {
                CtlKind::Iter { it, is_async } => {
                    let (it, is_async) = (*it, *is_async);
                    // `continue` of a loop itself does not close its iterator.
                    if matches!(e, Exit::Continue(t) if t + 1 == i) {
                        continue;
                    }
                    self.pop_envs(envs);
                    self.iter_close(it, is_async, false)?;
                }
                CtlKind::Finally { kind, val, label, exits } => {
                    let (kind, val, label) = (*kind, *val, *label);
                    exits.push(match e {
                        Exit::Return(_) => Exit::Return(val),
                        e => e,
                    });
                    let v = exits.len() as i32 - 1;
                    self.pop_envs(envs);
                    if let Exit::Return(r) = e {
                        self.mov(val, r);
                    }
                    self.emit(Op::LoadInt { dst: kind, v });
                    self.jump(label);
                    done = true;
                    break;
                }
                _ => {}
            }
        }
        if !done {
            match e {
                Exit::Return(r) => self.do_return(r),
                Exit::Break(i) | Exit::Continue(i) => {
                    let envs = self.fs.ctl[i].envs;
                    self.pop_envs(envs);
                    if let CtlKind::Target { brk, cont, .. } = self.fs.ctl[i].kind {
                        self.jump(if matches!(e, Exit::Continue(_)) { cont.unwrap_or(brk) } else { brk });
                    }
                }
            }
        }
        let end = self.pc();
        for (i, from) in left {
            self.fs.ctl[i].gaps.push((from, end));
        }
        self.fs.envs = envs_now;
        self.fs.next = s;
        Ok(())
    }
    fn pop_envs(&mut self, to: u16) {
        if self.fs.envs > to {
            self.emit(Op::PopEnv { n: self.fs.envs - to });
            self.fs.envs = to;
        }
    }
    fn do_return(&mut self, r: R) {
        if self.fs.func.kind == FnKind::DerivedCtor {
            let l = self.label();
            self.jump_op(Op::JumpNotUndef { c: r, to: 0 }, l);
            let s = self.fs.next;
            if let Ok(t) = self.tmp() {
                self.this(t);
                self.emit(Op::Return { src: t });
            }
            self.fs.next = s;
            self.bind(l);
        }
        self.emit(Op::Return { src: r });
    }
    fn iter_close(&mut self, it: R, is_async: bool, quiet: bool) -> CResult {
        if !is_async {
            self.emit(Op::IterClose { quiet, it });
            return Ok(());
        }
        let s = self.fs.next;
        let r = self.tmp()?;
        let end = self.label();
        let start = self.pc();
        self.emit(Op::IterReturn { quiet, dst: r, it });
        self.jump_op(Op::JumpUndef { c: r, to: 0 }, end);
        self.emit(Op::Await { dst: r, src: r });
        if quiet {
            let stop = self.pc();
            let envs = self.fs.envs;
            self.fs.handlers.push(Handler { start, end: stop, target: stop, reg: r, envs });
        } else {
            self.emit(Op::CheckObject { src: r });
        }
        self.bind(end);
        self.fs.next = s;
        Ok(())
    }
    /// `try { body } finally { fin }`; `fin` gets the registers of the state and the value.
    fn finally(
        &mut self,
        body: impl FnOnce(&mut Self) -> CResult,
        fin: impl FnOnce(&mut Self, R, R) -> CResult,
    ) -> CResult {
        let s = self.fs.next;
        let kind = self.tmp()?;
        let val = self.tmp()?;
        let label = self.label();
        self.push_ctl(CtlKind::Finally { kind, val, label, exits: Vec::new() });
        body(self)?;
        self.emit(Op::LoadInt { dst: kind, v: VAL_NORMAL });
        self.jump(label);
        let Some(Ctl { kind: CtlKind::Finally { exits, .. }, .. }) = self.end_region(val) else { return Ok(()) };
        self.emit(Op::LoadInt { dst: kind, v: VAL_THROW });
        self.bind(label);
        // A normal end of `finally` does not change the value of the program.
        let mut saved = None;
        if let Some(c) = self.fs.completion {
            let t = self.tmp()?;
            self.mov(t, c);
            self.undef(c);
            saved = Some((t, c));
        }
        fin(self, kind, val)?;
        if let Some((t, c)) = saved {
            self.mov(c, t);
        }
        let t = self.tmp()?;
        for (i, e) in exits.into_iter().enumerate() {
            let next = self.when_kind(kind, t, i as i32);
            self.exit(e)?;
            self.bind(next);
        }
        let next = self.when_kind(kind, t, VAL_THROW);
        self.emit(Op::Throw { src: val });
        self.bind(next);
        self.fs.next = s;
        Ok(())
    }
    /// Skips the following code when the register `kind` does not have the value `v`.
    fn when_kind(&mut self, kind: R, tmp: R, v: i32) -> Label {
        let next = self.label();
        match i16::try_from(v) {
            Ok(i) => self.emit(Op::CmpJumpI { op: Cond::STRICT_NE, a: kind, i }),
            Err(_) => {
                self.emit(Op::LoadInt { dst: tmp, v });
                self.emit(Op::CmpJump { op: Cond::STRICT_NE, a: kind, b: tmp })
            }
        };
        self.jump(next);
        next
    }

    fn statement(&mut self, n: NodeId) -> CResult {
        self.guard()?;
        self.at(n);
        let s = self.fs.next;
        match self.ast.nodes[n as usize] {
            Node::Empty => {}
            Node::Expr(e) => match self.fs.completion {
                Some(c) => {
                    // The result goes to a temporary register first: an exception must not change it.
                    let r = self.expr_any(e)?;
                    self.mov(c, r);
                }
                None => self.effect(e)?,
            },
            Node::Var { kind, decls } => {
                for i in 0..decls.len {
                    let d = self.ast.lists[(decls.start + i) as usize];
                    self.declarator(d, kind)?;
                }
            }
            Node::FuncDecl { func, hoist } => {
                if hoist {
                    self.hoisted_copy(func)?;
                }
            }
            Node::ClassDecl(c) => {
                let r = self.tmp()?;
                let name = self.ast.classes[c as usize].name;
                let anonymous = name == PropKey::NONE;
                self.class(c, if anonymous { atoms::default } else { name }, r)?;
                self.init_name(if anonymous { atoms::default_export } else { name }, r, DeclKind::Class)?;
            }
            Node::ExportDefault(e) => {
                let r = self.tmp()?;
                self.named_expr(e, atoms::default, r)?;
                self.init_name(atoms::default_export, r, DeclKind::Let)?;
            }
            Node::Block { scope, body } => {
                self.open_block(scope)?;
                let body = self.ast.items(body).to_vec();
                self.with_dispose(scope, |c| {
                    c.hoist_functions(&body, false)?;
                    c.statements(&body)
                })?;
                self.close();
            }
            Node::If { test, yes, no } => {
                self.reset_completion();
                let (else_, end) = (self.label(), self.label());
                self.cond_jump(test, else_, false)?;
                self.statement(yes)?;
                if no != 0 {
                    self.jump(end);
                }
                self.bind(else_);
                if no != 0 {
                    self.statement(no)?;
                }
                self.bind(end);
            }
            Node::For(x) => self.for_loop(x)?,
            Node::ForIn { kind, x } => self.for_in(kind, x)?,
            // The condition sits at the end, so a turn takes one jump instead of two.
            x @ (Node::While { test, body } | Node::DoWhile { test, body }) => {
                self.reset_completion();
                let (top, cont, end) = (self.label(), self.label(), self.label());
                if matches!(x, Node::While { .. }) {
                    self.jump(cont);
                }
                self.push_ctl(CtlKind::Target { brk: end, cont: Some(cont), plain: true });
                self.bind(top);
                self.statement(body)?;
                self.bind(cont);
                self.cond_jump(test, top, true)?;
                self.bind(end);
                self.fs.ctl.pop();
            }
            Node::Return(e) => {
                let r = self.tmp()?;
                if e == 0 {
                    self.undef(r);
                } else {
                    self.expr(e, r)?;
                    if self.fs.func.is_async && self.fs.func.is_gen {
                        self.emit(Op::Await { dst: r, src: r });
                    }
                }
                self.exit(Exit::Return(r))?;
            }
            Node::Break(label) => {
                let i = self.fs.ctl.iter().rposition(|c| match c.kind {
                    CtlKind::Target { plain, .. } if label == PropKey::NONE => plain,
                    CtlKind::Target { .. } => c.labels.contains(&label),
                    _ => false,
                });
                if let Some(i) = i {
                    self.exit(Exit::Break(i))?;
                }
            }
            Node::Continue(label) => {
                let i = self.fs.ctl.iter().rposition(|c| {
                    matches!(c.kind, CtlKind::Target { cont: Some(_), .. })
                        && (label == PropKey::NONE || c.labels.contains(&label))
                });
                if let Some(i) = i {
                    self.exit(Exit::Continue(i))?;
                }
            }
            Node::Throw(e) => {
                let r = self.expr_any(e)?;
                self.at(n);
                self.emit(Op::Throw { src: r });
            }
            Node::Try(x) => self.try_stmt(x)?,
            Node::Switch { disc, x, n } => self.switch(disc, x, n)?,
            Node::Labeled { label, body } => {
                self.fs.pending_labels.push(label);
                let mut b = body;
                while let Node::Labeled { body, .. } = self.ast.nodes[b as usize] {
                    b = body;
                }
                if matches!(
                    self.ast.nodes[b as usize],
                    Node::For(_) | Node::ForIn { .. } | Node::While { .. } | Node::DoWhile { .. }
                ) {
                    self.statement(body)?;
                } else {
                    let end = self.label();
                    self.push_ctl(CtlKind::Target { brk: end, cont: None, plain: false });
                    self.statement(body)?;
                    self.fs.ctl.pop();
                    self.bind(end);
                }
            }
            Node::With { obj, body } => {
                self.reset_completion();
                let r = self.expr_any(obj)?;
                self.at(obj);
                self.emit(Op::PushWith { obj: r });
                self.push_dynamic(EnvKind::With);
                self.statement(body)?;
                self.close();
            }
            _ => return self.err("Unexpected statement"),
        }
        self.fs.next = s;
        Ok(())
    }
    fn reset_completion(&mut self) {
        if let Some(c) = self.fs.completion {
            self.undef(c);
        }
    }
    /// Annex B: running a function declaration in a block copies it to the variable of the function.
    fn hoisted_copy(&mut self, func: u32) -> CResult {
        let name = self.ast.funcs[func as usize].name;
        let r = self.tmp()?;
        let (res, _) = self.lookup(name, false);
        self.load_res(res, name, r, false);
        let (res, dynamic) = self.lookup(name, true);
        match (res, dynamic.last()) {
            // The variable lies in the `eval` object of the nearest function.
            (Res::Global, Some(&d)) => {
                let o = self.dynamic_ref(name, &[d])?;
                self.either(o, |c| c.dynamic_set(o, name, r), |c| c.store_res(res, name, r, false))
            }
            _ => {
                self.store_res(res, name, r, false);
                Ok(())
            }
        }
    }

    fn declarator(&mut self, d: NodeId, kind: DeclKind) -> CResult {
        let Node::Declarator { target, init } = self.ast.nodes[d as usize] else { return Ok(()) };
        let s = self.fs.next;
        self.at(target);
        let Node::Ident(name) = self.ast.nodes[target as usize] else {
            // The pattern may write the variable it reads from, as in `var { a: e, b } = e`, so it works on a copy.
            let r = self.tmp()?;
            self.expr(init, r)?;
            self.pattern(target, r, Some(kind))?;
            self.fs.next = s;
            return Ok(());
        };
        if init == 0 {
            if kind != DeclKind::Var {
                let r = self.tmp()?;
                self.undef(r);
                self.init_name(name, r, kind)?;
            }
            self.fs.next = s;
            return Ok(());
        }
        let (res, dynamic) = self.lookup(name, false);
        if kind == DeclKind::Var && !dynamic.is_empty() {
            // The place to write to is settled before the value is computed.
            let o = self.dynamic_ref(name, &dynamic)?;
            let r = self.tmp()?;
            self.named_expr(init, name, r)?;
            self.either(o, |c| c.dynamic_set(o, name, r), |c| c.store_res(res, name, r, false))?;
            self.fs.next = s;
            return Ok(());
        }
        if let Res::Reg(r, _, false) = res
            && self.is_direct(init)
            && !matches!(kind, DeclKind::Using | DeclKind::AwaitUsing)
        {
            self.named_expr(init, name, r)?;
            self.fs.next = s;
            return Ok(());
        }
        let r = self.tmp()?;
        self.named_expr(init, name, r)?;
        self.at(target);
        self.add_resource(kind, r);
        self.init_name(name, r, kind)?;
        self.fs.next = s;
        Ok(())
    }
    /// Whether the result of an expression can be written straight to the variable: the write is then the last thing
    /// that happens.
    fn is_direct(&self, n: NodeId) -> bool {
        match self.ast.nodes[n as usize] {
            Node::Num(_)
            | Node::Str { .. }
            | Node::Null
            | Node::True
            | Node::False
            | Node::Ident(_)
            | Node::This
            | Node::Function(_)
            | Node::Regex { .. }
            | Node::Data { .. }
            | Node::Member { opt: false, .. }
            | Node::Index { opt: false, .. }
            | Node::Call { opt: false, .. }
            | Node::New { .. } => true,
            Node::Binary { op, .. } => !is_logical(op),
            Node::Object(l) | Node::Array { items: l, .. } => l.len == 0,
            _ => false,
        }
    }

    fn for_loop(&mut self, x: u32) -> CResult {
        let [init, test, update, body, scope] = self.extra(x);
        self.reset_completion();
        // Labels belong to the loop, not to a construction in its initialisation.
        let labels = std::mem::take(&mut self.fs.pending_labels);
        self.open_block(scope)?;
        self.with_dispose(scope, |c| {
            if matches!(c.ast.nodes[init as usize], Node::Var { .. }) {
                c.statement(init)?;
            } else if init != 0 {
                c.effect(init)?;
            }
            // Every turn has its own copies of variables, but only when something captures them.
            let copies = c.fs.scopes.last().is_some_and(|s| s.info.is_some());
            if copies {
                c.emit(Op::CopyEnv);
            }
            let (top, cont, check, end) = (c.label(), c.label(), c.label(), c.label());
            c.fs.pending_labels = labels;
            c.push_ctl(CtlKind::Target { brk: end, cont: Some(cont), plain: true });
            // The condition sits at the end, so a turn takes one jump instead of two.
            if test != 0 {
                c.jump(check);
            }
            c.bind(top);
            c.statement(body)?;
            c.bind(cont);
            if copies {
                c.emit(Op::CopyEnv);
            }
            if update != 0 {
                c.effect(update)?;
            }
            c.bind(check);
            if test != 0 {
                c.cond_jump(test, top, true)?;
            } else {
                c.jump(top);
            }
            c.bind(end);
            c.fs.ctl.pop();
            Ok(())
        })?;
        self.close();
        Ok(())
    }
    fn extra<const N: usize>(&self, x: u32) -> [NodeId; N] {
        std::array::from_fn(|i| self.ast.lists[x as usize + i])
    }

    fn for_in(&mut self, kind: LoopKind, x: u32) -> CResult {
        let [left, right, body, scope] = self.extra(x);
        self.reset_completion();
        let labels = std::mem::take(&mut self.fs.pending_labels);
        let it = self.regs(3)?;
        let is_async = kind == LoopKind::AwaitOf;
        // `for (var a = 1 in obj)`: old syntax with an initial value.
        if let Node::Var { decls, kind: DeclKind::Var } = self.ast.nodes[left as usize] {
            let d = self.ast.items(decls)[0];
            if matches!(self.ast.nodes[d as usize], Node::Declarator { init, .. } if init != 0) {
                self.declarator(d, DeclKind::Var)?;
            }
        }
        // The right side sees the variables of the loop as not initialised.
        let tdz = self.ast.scopes[scope as usize].decls.iter().any(|d| d.tdz || d.captured);
        if tdz {
            self.open_block(scope)?;
        }
        let s = self.fs.next;
        let r = self.expr_any(right)?;
        self.at(right);
        self.emit(match kind {
            LoopKind::In => Op::ForInStart { dst: it, src: r },
            _ => Op::GetIter { is_async, it, src: r },
        });
        self.fs.next = s;
        if tdz {
            self.close();
        }
        let (head, end) = (self.label(), self.label());
        self.fs.pending_labels = labels;
        self.push_ctl(CtlKind::Target { brk: end, cont: Some(head), plain: true });
        let val = self.tmp()?;
        self.bind(head);
        self.at(right);
        match kind {
            LoopKind::In => {
                self.emit(Op::ForInNext { dst: val, it });
            }
            LoopKind::Of => {
                self.emit(Op::IterNext { dst: val, it });
            }
            LoopKind::AwaitOf => {
                self.emit(Op::IterCall { dst: val, it });
                self.emit(Op::Await { dst: val, src: val });
                self.emit(Op::IterUnpack { dst: val, src: val, it });
            }
        }
        self.jump(end);
        let closes = kind != LoopKind::In;
        if closes {
            self.push_ctl(CtlKind::Iter { it, is_async });
        }
        self.open_block(scope)?;
        self.with_dispose(scope, |c| {
            match c.ast.nodes[left as usize] {
                Node::Var { decls, kind } => {
                    let d = c.ast.items(decls)[0];
                    if let Node::Declarator { target, .. } = c.ast.nodes[d as usize] {
                        c.add_resource(kind, val);
                        c.pattern(target, val, Some(kind))?;
                    }
                }
                _ => c.pattern(left, val, None)?,
            }
            c.statement(body)
        })?;
        self.close();
        self.jump(head);
        if closes {
            let e = self.tmp()?;
            self.end_region(e);
            self.iter_close(it, is_async, true)?;
            self.emit(Op::Throw { src: e });
        }
        self.bind(end);
        self.fs.ctl.pop();
        Ok(())
    }

    fn try_stmt(&mut self, x: u32) -> CResult {
        let [block, param, handler, finalizer, scope] = self.extra(x);
        self.reset_completion();
        if finalizer == 0 {
            return self.try_catch(block, param, handler, scope);
        }
        self.finally(
            |c| if handler != 0 { c.try_catch(block, param, handler, scope) } else { c.statement(block) },
            |c, _, _| c.statement(finalizer),
        )
    }
    fn try_catch(&mut self, block: NodeId, param: NodeId, handler: NodeId, scope: u32) -> CResult {
        let s = self.fs.next;
        let e = self.tmp()?;
        let end = self.label();
        self.push_ctl(CtlKind::Catch);
        self.statement(block)?;
        self.jump(end);
        self.end_region(e);
        self.reset_completion();
        self.open_block(scope)?;
        if param != 0 {
            self.pattern(param, e, Some(DeclKind::CatchParam))?;
        }
        self.statement(handler)?;
        self.close();
        self.bind(end);
        self.fs.next = s;
        Ok(())
    }
    fn switch(&mut self, disc: NodeId, x: u32, n: u32) -> CResult {
        self.reset_completion();
        let d = self.tmp()?;
        self.expr(disc, d)?;
        let scope = self.ast.lists[x as usize];
        let cases: Vec<(NodeId, List)> = self.ast.lists[x as usize + 1..(x + 1 + n) as usize]
            .iter()
            .filter_map(|&k| match self.ast.nodes[k as usize] {
                Node::Case { test, body } => Some((test, body)),
                _ => None,
            })
            .collect();
        self.open_block(scope)?;
        // `break` takes off only the environments made inside, so the scope is closed behind the label of the end.
        let end = self.label();
        self.push_ctl(CtlKind::Target { brk: end, cont: None, plain: true });
        self.with_dispose(scope, |c| {
            for &(_, body) in &cases {
                let body = c.ast.items(body).to_vec();
                c.hoist_functions(&body, false)?;
            }
            let after = c.label();
            let mut default = after;
            let mut labels = Vec::new();
            for &(test, _) in &cases {
                let l = c.label();
                labels.push(l);
                if test == 0 {
                    default = l;
                    continue;
                }
                c.compare_jump(Cond::STRICT_EQ, d, test, test, l)?;
            }
            c.jump(default);
            for (&(_, body), l) in cases.iter().zip(labels) {
                c.bind(l);
                let body = c.ast.items(body).to_vec();
                c.statements(&body)?;
            }
            c.bind(after);
            Ok(())
        })?;
        self.fs.ctl.pop();
        self.bind(end);
        self.close();
        Ok(())
    }

    // ----- wzorce -----

    /// Przypisuje `src` do celu lub wzorca; `decl` to rodzaj deklaracji.
    fn pattern(&mut self, n: NodeId, src: R, decl: Option<DeclKind>) -> CResult {
        self.guard()?;
        self.at(n);
        let s = self.fs.next;
        match self.ast.nodes[n as usize] {
            Node::Default { target, value } => {
                let t = self.target_ref(target, decl)?;
                let r = self.tmp()?;
                self.mov(r, src);
                self.default(r, value, target)?;
                self.store_target(target, t, r, decl)?;
            }
            Node::ArrayPat(items) => {
                let it = self.regs(3)?;
                self.emit(Op::GetIter { is_async: false, it, src });
                self.push_ctl(CtlKind::Iter { it, is_async: false });
                for i in 0..items.len {
                    let x = self.ast.lists[(items.start + i) as usize];
                    let s = self.fs.next;
                    let node = self.ast.nodes[x as usize];
                    let (target, value) = match node {
                        Node::Default { target, value } => (target, value),
                        Node::Rest(t) => (t, 0),
                        _ => (x, 0),
                    };
                    let elision = matches!(node, Node::Elision);
                    let t = if elision { None } else { self.target_ref(target, decl)? };
                    let r = self.tmp()?;
                    self.at(x);
                    if matches!(node, Node::Rest(_)) {
                        self.emit(Op::IterRest { dst: r, it });
                    } else {
                        self.emit(Op::IterNext { dst: r, it });
                        // After the end `r` holds undefined and we go on.
                        let l = self.label();
                        self.jump(l);
                        self.bind(l);
                    }
                    if value != 0 {
                        self.default(r, value, target)?;
                    }
                    if !elision {
                        self.store_target(target, t, r, decl)?;
                    }
                    self.fs.next = s;
                }
                let end = self.label();
                self.jump(end);
                let e = self.tmp()?;
                self.end_region(e);
                self.emit(Op::IterClose { quiet: true, it });
                self.emit(Op::Throw { src: e });
                self.bind(end);
                self.emit(Op::IterClose { quiet: false, it });
            }
            Node::ObjectPat(items) => self.object_pattern(items, src, decl)?,
            _ => {
                let t = self.target_ref(n, decl)?;
                self.store_target(n, t, src, decl)?;
            }
        }
        self.fs.next = s;
        Ok(())
    }
    fn object_pattern(&mut self, items: List, src: R, decl: Option<DeclKind>) -> CResult {
        self.emit(Op::RequireObj { src });
        let list = self.ast.items(items).to_vec();
        let has_rest = list.last().is_some_and(|&l| matches!(self.ast.nodes[l as usize], Node::Rest(_)));
        // Keys left out of the rest have to lie next to each other.
        let keys = if has_rest { self.regs(items.len - 1)? } else { 0 };
        for (i, &x) in list.iter().enumerate() {
            let s = self.fs.next;
            self.at(x);
            match self.ast.nodes[x as usize] {
                Node::Rest(t) => {
                    let tr = self.target_ref(t, decl)?;
                    let r = self.tmp()?;
                    self.emit(Op::RestObj { dst: r, src, first: keys });
                    self.emit(Op::Ext(items.len - 1));
                    self.store_target(t, tr, r, decl)?;
                }
                Node::Prop { computed, key, value, .. } => {
                    let mut name = None;
                    let mut kr = keys + i as R;
                    match self.ast.nodes[key as usize] {
                        Node::Ident(k) if !computed => {
                            name = Some(k);
                            if has_rest {
                                self.load_key(kr, k);
                            }
                        }
                        _ => {
                            if !has_rest {
                                kr = self.tmp()?;
                            }
                            self.expr(key, kr)?;
                            self.emit(Op::ToKey { dst: kr, src: kr });
                        }
                    }
                    let (target, default) = match self.ast.nodes[value as usize] {
                        Node::Default { target, value } => (target, value),
                        _ => (value, 0),
                    };
                    let tr = self.target_ref(target, decl)?;
                    let r = self.tmp()?;
                    self.at(x);
                    match name {
                        Some(k) => self.get_prop(r, src, k)?,
                        None => {
                            self.emit(Op::GetElem { dst: r, obj: src, key: kr });
                        }
                    }
                    if default != 0 {
                        self.default(r, default, target)?;
                    }
                    self.store_target(target, tr, r, decl)?;
                }
                _ => {}
            }
            self.fs.next = s;
        }
        Ok(())
    }
    fn default(&mut self, r: R, value: NodeId, target: NodeId) -> CResult {
        let l = self.label();
        self.jump_op(Op::JumpNotUndef { c: r, to: 0 }, l);
        match self.ast.nodes[target as usize] {
            Node::Ident(name) => self.named_expr(value, name, r)?,
            _ => self.expr(value, r)?,
        }
        self.bind(l);
        Ok(())
    }
    /// Computes the parts of a target (object and key) before the value comes to be.
    fn target_ref(&mut self, n: NodeId, decl: Option<DeclKind>) -> CResult<Option<(R, R)>> {
        self.at(n);
        Ok(match self.ast.nodes[n as usize] {
            Node::Paren(x) => return self.target_ref(x, decl),
            Node::Member { obj, .. } => {
                let o = self.tmp()?;
                self.expr(obj, o)?;
                Some((o, 0))
            }
            Node::Private { obj, name, .. } => {
                let o = self.tmp()?;
                self.expr(obj, o)?;
                let k = self.tmp()?;
                self.load_name(name, k, false)?;
                Some((o, k))
            }
            Node::Index { obj, idx, .. } => {
                let o = self.tmp()?;
                self.expr(obj, o)?;
                let k = self.tmp()?;
                self.expr(idx, k)?;
                Some((o, k))
            }
            Node::SuperMember(_) | Node::SuperIndex(_) => {
                let o = self.tmp()?;
                self.this(o);
                let k = self.tmp()?;
                match self.ast.nodes[n as usize] {
                    Node::SuperIndex(idx) => self.expr(idx, k)?,
                    Node::SuperMember(name) => self.load_key(k, name),
                    _ => {}
                }
                Some((o, k))
            }
            Node::Ident(name) if decl.is_none() || decl == Some(DeclKind::Var) => {
                let (_, dynamic) = self.lookup(name, false);
                if dynamic.is_empty() { None } else { Some((self.dynamic_ref(name, &dynamic)?, 0)) }
            }
            Node::Call { .. } => {
                // Allowed in old code: `f() = 1` calls `f` and only then throws.
                let r = self.tmp()?;
                self.expr(n, r)?;
                let k = self.constant(Value::UNDEFINED);
                self.emit(Op::ThrowError { kind: ErrKind::Reference, k });
                None
            }
            _ => None,
        })
    }
    fn store_target(&mut self, n: NodeId, t: Option<(R, R)>, src: R, decl: Option<DeclKind>) -> CResult {
        self.at(n);
        match (self.ast.nodes[n as usize], t) {
            (Node::Paren(x), t) => return self.store_target(x, t, src, decl),
            (Node::Ident(name), None) => {
                return match decl {
                    Some(k) => self.init_name(name, src, k),
                    None => self.assign_name(name, src),
                };
            }
            (Node::Ident(name), Some((o, _))) => {
                let (res, _) = self.lookup(name, false);
                return self.either(o, |c| c.dynamic_set(o, name, src), |c| c.store_res(res, name, src, false));
            }
            (Node::Member { name, .. }, Some((o, _))) => return self.set_prop(o, name, src),
            (Node::Private { .. }, Some((obj, key))) => self.emit(Op::SetPrivate { obj, key, val: src }),
            (Node::Index { .. }, Some((obj, key))) => self.emit(Op::SetElem { obj, key, val: src }),
            (Node::SuperMember(_) | Node::SuperIndex(_), Some((this, key))) => {
                self.emit(Op::SetSuper { this, key, val: src })
            }
            (Node::ArrayPat(_) | Node::ObjectPat(_) | Node::Default { .. }, _) => return self.pattern(n, src, decl),
            _ => 0,
        };
        Ok(())
    }
    /// The current value of a target whose parts are already in registers.
    fn load_target(&mut self, n: NodeId, t: Option<(R, R)>, dst: R) -> CResult {
        self.at(n);
        match (self.ast.nodes[n as usize], t) {
            (Node::Paren(x), t) => return self.load_target(x, t, dst),
            (Node::Ident(name), None) => return self.load_name(name, dst, false),
            (Node::Ident(name), Some((o, _))) => {
                let (res, _) = self.lookup(name, false);
                return self.either(o, |c| c.dynamic_get(dst, o, name), |c| c.load_res(res, name, dst, false));
            }
            (Node::Member { name, .. }, Some((o, _))) => return self.get_prop(dst, o, name),
            (Node::Private { .. }, Some((obj, key))) => self.emit(Op::GetPrivate { dst, obj, key }),
            (Node::Index { .. }, Some((obj, key))) => {
                self.emit(Op::RequireObj { src: obj });
                self.emit(Op::ToKey { dst: key, src: key });
                self.emit(Op::GetElem { dst, obj, key })
            }
            (Node::SuperMember(_) | Node::SuperIndex(_), Some((this, key))) => {
                self.emit(Op::ToKey { dst: key, src: key });
                self.emit(Op::GetSuper { dst, this, key })
            }
            _ => 0,
        };
        Ok(())
    }

    // ----- expressions -----

    /// The result in any register: local variables are read without copying.
    fn expr_any(&mut self, n: NodeId) -> CResult<R> {
        if let Some(r) = self.local_reg(n) {
            return Ok(r);
        }
        let r = self.tmp()?;
        self.expr(n, r)?;
        Ok(r)
    }
    /// Like `expr_any`, but safe when an expression up to the node `until` changes the variable.
    fn operand(&mut self, n: NodeId, until: NodeId) -> CResult<R> {
        if let Some(r) = self.local_reg(n)
            && !self.ast.writes_between(n, until)
        {
            return Ok(r);
        }
        let r = self.tmp()?;
        self.expr(n, r)?;
        Ok(r)
    }
    /// Only the side effects.
    fn effect(&mut self, n: NodeId) -> CResult {
        let s = self.fs.next;
        match self.ast.nodes[n as usize] {
            Node::Update { op, arg, .. } => {
                // The result is not used, so `x++` is a cheaper `++x`.
                let r = self.unused_result(arg)?;
                self.at(n);
                self.update(op, true, arg, r)?;
            }
            Node::Seq(l) => {
                for i in 0..l.len {
                    self.effect(self.ast.lists[(l.start + i) as usize])?;
                }
            }
            Node::Paren(x) => self.effect(x)?,
            Node::Assign { target, .. } => {
                let r = self.unused_result(target)?;
                self.expr(n, r)?;
            }
            Node::Binary { op: op @ (Tok::LogAnd | Tok::LogOr), l, r } => {
                let end = self.label();
                self.cond_jump(l, end, op == Tok::LogOr)?;
                self.effect(r)?;
                self.bind(end);
            }
            _ => {
                self.expr_any(n)?;
            }
        }
        self.fs.next = s;
        Ok(())
    }
    /// A place for the unused result of an assignment: the variable itself when it lies in a register.
    fn unused_result(&mut self, target: NodeId) -> CResult<R> {
        match self.local_reg(target) {
            Some(r) => Ok(r),
            None => self.tmp(),
        }
    }
    /// Makes the last operation write straight to `to` instead of `from`.
    fn retarget(&mut self, from: R, to: R) -> bool {
        let pc = self.fs.ops.len() as u32;
        if self.fs.bound == pc {
            return false;
        }
        match self.fs.ops.last_mut() {
            Some(
                Op::Add { dst, .. }
                | Op::Sub { dst, .. }
                | Op::Mul { dst, .. }
                | Op::Div { dst, .. }
                | Op::Mod { dst, .. }
                | Op::BitAnd { dst, .. }
                | Op::BitOr { dst, .. }
                | Op::BitXor { dst, .. }
                | Op::Shl { dst, .. }
                | Op::Sar { dst, .. }
                | Op::Shr { dst, .. }
                | Op::AddI { dst, .. }
                | Op::SubI { dst, .. }
                | Op::MulI { dst, .. }
                | Op::ModI { dst, .. }
                | Op::BitAndI { dst, .. }
                | Op::BitOrI { dst, .. }
                | Op::ShlI { dst, .. }
                | Op::SarI { dst, .. }
                | Op::ShrI { dst, .. },
            ) if *dst == from => {
                *dst = to;
                true
            }
            _ => false,
        }
    }
    /// An expression that will give a name to an anonymous function or class.
    fn named_expr(&mut self, n: NodeId, name: PropKey, dst: R) -> CResult {
        match self.ast.nodes[n as usize] {
            Node::Function(f) => {
                self.at(n);
                self.closure(f, name, dst)
            }
            Node::Class(c) => {
                self.at(n);
                let own = self.ast.classes[c as usize].name;
                self.class(c, if own == PropKey::NONE { name } else { own }, dst)
            }
            Node::Paren(x) => self.named_expr(x, name, dst),
            _ => self.expr(n, dst),
        }
    }
    fn this(&mut self, dst: R) {
        self.pseudo(atoms::this, dst);
    }
    /// Where `this` or something like it lives. An ordinary function has its own; the parser doesn't make a variable
    /// of it when nothing captures it, and then the one from outside must not be found.
    fn pseudo_place(&self, name: PropKey) -> Res {
        let inherits = matches!(self.fs.func.kind, FnKind::Arrow | FnKind::Program);
        let own = inherits || self.fs.scopes.iter().any(|s| s.find(name).is_some());
        if own { self.lookup(name, false).0 } else { Res::Global }
    }
    fn pseudo(&mut self, name: PropKey, dst: R) {
        match self.pseudo_place(name) {
            Res::Env(depth, slot, _) => self.emit(Op::LoadEnv { dst, depth, slot }),
            _ if name == atoms::this => self.emit(Op::LoadThis { dst }),
            _ if name == atoms::new_target => self.emit(Op::LoadNewTarget { dst }),
            _ => self.emit(Op::LoadCallee { dst }),
        };
    }

    fn expr(&mut self, n: NodeId, dst: R) -> CResult {
        self.guard()?;
        self.at(n);
        let s = self.fs.next;
        match self.ast.nodes[n as usize] {
            Node::Num(f) => {
                let v = Value::num(f);
                match v.as_int() {
                    Some(v) => self.emit(Op::LoadInt { dst, v }),
                    None => {
                        let k = self.constant(v);
                        self.emit(Op::LoadConst { dst, k })
                    }
                };
            }
            Node::Str { start, end } => {
                let js = cook(&self.script.src[start as usize..end as usize]);
                let v = if js.len() <= 64 { self.heap.intern(js.view()) } else { self.heap.str_from(js) };
                let k = self.constant(Value::str(v));
                self.emit(Op::LoadConst { dst, k });
            }
            Node::BigInt { start, end } => match parse_bigint(&self.script.src[start as usize..end as usize]) {
                Some(b) => {
                    let v = self.heap.new_big(b);
                    let k = self.constant(v);
                    self.emit(Op::LoadConst { dst, k });
                }
                None => return self.err("Invalid BigInt syntax"),
            },
            Node::Regex { start, body, end } => {
                let pattern = raw_text(&self.script.src[start as usize..body as usize]);
                let flags = raw_text(&self.script.src[body as usize + 1..end as usize]);
                self.fs.regexes.push(RegexLit { pattern, flags, prog: OnceCell::new() });
                let k = self.fs.regexes.len() as u32 - 1;
                self.emit(Op::RegExp { dst, k });
            }
            Node::Data { start, end } => {
                self.emit(Op::Data { dst, start });
                self.emit(Op::Ext(end - start));
            }
            Node::Null => self.load(dst, Lit::Null),
            Node::True => self.load(dst, Lit::True),
            Node::False => self.load(dst, Lit::False),
            Node::Ident(name) => self.load_name(name, dst, false)?,
            Node::This => self.this(dst),
            Node::NewTarget => self.pseudo(atoms::new_target, dst),
            Node::ImportMeta => {
                self.emit(Op::ImportMeta { dst });
            }
            Node::Paren(x) => self.expr(x, dst)?,
            Node::Template { start, n: count } => {
                let first = self.regs(count * 2 + 1)?;
                let mut k = 0;
                for i in 0..=count {
                    let part = self.ast.lists[(start + i) as usize];
                    if let Node::TemplatePart { start, end, .. } = self.ast.nodes[part as usize]
                        && start < end
                    {
                        let js = cook(&self.script.src[start as usize..end as usize]);
                        let v = self.heap.str_from(js);
                        let c = self.constant(Value::str(v));
                        self.emit(Op::LoadConst { dst: first + k, k: c });
                        k += 1;
                    }
                    if i < count {
                        let e = self.ast.lists[(start + count + 1 + i) as usize];
                        self.expr(e, first + k)?;
                        self.emit(Op::ToText { dst: first + k, src: first + k });
                        k += 1;
                    }
                }
                self.at(n);
                self.emit(Op::Concat { dst, first, n: k });
            }
            Node::Tagged { tag, tmpl } => self.tagged(tag, tmpl, dst)?,
            Node::Array { items, .. } => self.array(items, dst)?,
            Node::Object(items) => self.object(items, dst)?,
            Node::Function(f) => self.closure(f, PropKey::NONE, dst)?,
            Node::Class(c) => {
                let name = self.ast.classes[c as usize].name;
                self.class(c, name, dst)?;
            }
            Node::Unary { op, arg } => self.unary(n, op, arg, dst)?,
            Node::Update { op, prefix, arg } => self.update(op, prefix, arg, dst)?,
            Node::Binary { op, l, r } if is_logical(op) => {
                let end = self.label();
                let c = if self.is_local(dst) { self.tmp()? } else { dst };
                self.expr(l, c)?;
                self.jump_op(short_circuit(op, c), end);
                self.expr(r, c)?;
                self.bind(end);
                self.mov(dst, c);
            }
            Node::Binary { .. } => self.binary(n, dst)?,
            Node::Assign { op: Tok::Assign, target, value } => self.assign(target, value, dst)?,
            Node::Assign { op, target, value } => self.assign_op(op, target, value, dst)?,
            Node::Cond { test, yes, no } => {
                let (else_, end) = (self.label(), self.label());
                self.cond_jump(test, else_, false)?;
                let t = if self.is_local(dst) { self.tmp()? } else { dst };
                self.expr(yes, t)?;
                self.jump(end);
                self.bind(else_);
                self.expr(no, t)?;
                self.bind(end);
                self.mov(dst, t);
            }
            Node::Call { opt, callee, args } => self.call(n, opt, callee, args, dst)?,
            Node::New { callee, args } => {
                let spread = self.has_spread(args);
                let base = self.regs(if spread { 3 } else { 2 + args.len })?;
                self.expr(callee, base)?;
                self.args(args, base, spread)?;
                self.at(n);
                self.emit(if spread {
                    Op::NewSpread { dst, base }
                } else {
                    Op::New { dst, base, argc: args.len as u16 }
                });
            }
            Node::SuperCall(args) => {
                let spread = self.has_spread(args);
                // The registers behind the arguments are taken over by the called function, so these two have to lie
                // before them.
                let (active, r) = (self.tmp()?, self.tmp()?);
                let base = self.regs(if spread { 3 } else { 2 + args.len })?;
                self.pseudo(atoms::active_fn, base);
                self.pseudo(atoms::new_target, base + 1);
                self.mov(active, base);
                self.args(args, base, spread)?;
                self.at(n);
                self.emit(if spread {
                    Op::SuperCallSpread { dst: r, base }
                } else {
                    Op::SuperCall { dst: r, base, argc: args.len as u16 }
                });
                match self.pseudo_place(atoms::this) {
                    Res::Env(depth, slot, _) => self.emit(Op::BindThisEnv { src: r, depth, slot }),
                    _ => self.emit(Op::BindThis { src: r }),
                };
                self.emit(Op::InitFields { this: r, func: active });
                self.mov(dst, r);
            }
            Node::ImportCall { spec, opts } => {
                let a = self.tmp()?;
                self.expr(spec, a)?;
                let b = self.tmp()?;
                if opts != 0 {
                    self.expr(opts, b)?;
                } else {
                    self.undef(b);
                }
                self.at(n);
                self.emit(Op::ImportCall { dst, spec: a, opts: b });
            }
            Node::Member { obj, .. } if let Some(args) = self.loose_args(obj) => self.mov(dst, args),
            Node::Index { obj, idx, .. } if let Some(args) = self.loose_args(obj) => {
                let key = self.expr_any(idx)?;
                self.at(n);
                self.emit(Op::GetArg { dst, args, key });
            }
            Node::Member { opt, obj, name } => {
                let o = self.expr_any(obj)?;
                self.opt_check(opt, o);
                self.at(n);
                self.get_prop(dst, o, name)?;
            }
            Node::Private { opt, obj, name } => {
                let o = self.expr_any(obj)?;
                self.opt_check(opt, o);
                let key = self.tmp()?;
                self.load_name(name, key, false)?;
                self.at(n);
                self.emit(Op::GetPrivate { dst, obj: o, key });
            }
            Node::Index { opt, obj, idx } => {
                let o = self.operand(obj, n)?;
                self.opt_check(opt, o);
                let key = self.expr_any(idx)?;
                self.at(n);
                self.emit(Op::GetElem { dst, obj: o, key });
            }
            Node::SuperMember(_) | Node::SuperIndex(_) => {
                let t = self.target_ref(n, None)?;
                if let Some((this, key)) = t {
                    self.emit(Op::GetSuper { dst, this, key });
                }
            }
            Node::OptChain(x) => self.opt_chain(|c| c.expr(x, dst), |c| c.undef(dst))?,
            Node::Seq(l) => {
                for i in 0..l.len {
                    let x = self.ast.lists[(l.start + i) as usize];
                    if i + 1 == l.len { self.expr(x, dst)? } else { self.effect(x)? }
                }
            }
            Node::Await(x) => {
                let r = self.expr_any(x)?;
                self.at(n);
                self.emit(Op::Await { dst, src: r });
            }
            Node::Yield { delegate, arg } => self.yield_(n, delegate, arg, dst)?,
            Node::PrivateIn { name, right } => {
                let key = self.tmp()?;
                self.load_name(name, key, false)?;
                let obj = self.expr_any(right)?;
                self.at(n);
                self.emit(Op::HasPrivate { dst, obj, key });
            }
            _ => return self.err("Unexpected expression"),
        }
        self.fs.next = s;
        Ok(())
    }
    /// Whether the register belongs to a variable: then intermediate results must not be written there.
    fn is_local(&self, r: R) -> bool {
        self.fs.locals.get(r as usize) == Some(&true)
    }
    fn set_local(&mut self, r: R) {
        let l = &mut self.fs.locals;
        l.resize(l.len().max(r as usize + 1), false);
        l[r as usize] = true;
    }
    fn opt_check(&mut self, opt: bool, c: R) {
        if opt && let Some(&l) = self.fs.chain.last() {
            self.jump_op(Op::JumpNullish { c, to: 0 }, l);
        }
    }
    fn opt_chain(
        &mut self,
        body: impl FnOnce(&mut Self) -> CResult,
        nullish: impl FnOnce(&mut Self),
    ) -> CResult {
        let (skip, end) = (self.label(), self.label());
        self.fs.chain.push(skip);
        body(self)?;
        self.fs.chain.pop();
        self.jump(end);
        self.bind(skip);
        nullish(self);
        self.bind(end);
        Ok(())
    }

    fn cond_op(t: Tok) -> Option<Cond> {
        Some(match t {
            Tok::Lt => Cond::LT,
            Tok::Le => Cond::LE,
            Tok::Gt => Cond::GT,
            Tok::Ge => Cond::GE,
            Tok::Eq => Cond::EQ,
            Tok::Ne => Cond::NE,
            Tok::StrictEq => Cond::STRICT_EQ,
            Tok::StrictNe => Cond::STRICT_NE,
            _ => return None,
        })
    }
    /// Jumps to `l` when the truth of the expression equals `when`.
    fn cond_jump(&mut self, n: NodeId, l: Label, when: bool) -> CResult {
        self.guard()?;
        let s = self.fs.next;
        match self.ast.nodes[n as usize] {
            Node::Paren(x) => self.cond_jump(x, l, when)?,
            Node::Unary { op: Tok::Not, arg } => self.cond_jump(arg, l, !when)?,
            Node::Binary { op: op @ (Tok::LogAnd | Tok::LogOr), l: a, r: b } => {
                if (op == Tok::LogOr) == when {
                    self.cond_jump(a, l, when)?;
                    self.cond_jump(b, l, when)?;
                } else {
                    let skip = self.label();
                    self.cond_jump(a, skip, !when)?;
                    self.cond_jump(b, l, when)?;
                    self.bind(skip);
                }
            }
            Node::Binary { op, l: a, r: b } if let Some(op) = Self::cond_op(op) => {
                let a = self.operand(a, n)?;
                self.compare_jump(if when { op } else { op.negate() }, a, b, n, l)?;
            }
            _ => {
                let c = self.expr_any(n)?;
                self.jump_op(if when { Op::JumpIf { c, to: 0 } } else { Op::JumpIfNot { c, to: 0 } }, l);
            }
        }
        self.fs.next = s;
        Ok(())
    }

    /// Jumps to `l` when register `a` compares with `b` as asked. Errors point at `at`.
    fn compare_jump(&mut self, op: Cond, a: R, b: NodeId, at: NodeId, l: Label) -> CResult {
        let s = self.fs.next;
        let op = match self.small_int(b) {
            Some(i) => Op::CmpJumpI { op, a, i },
            None => Op::CmpJump { op, a, b: self.expr_any(b)? },
        };
        self.at(at);
        self.emit(op);
        self.jump(l);
        self.fs.next = s;
        Ok(())
    }
    fn small_int(&self, n: NodeId) -> Option<i16> {
        match self.ast.nodes[n as usize] {
            Node::Num(f) if f == f.trunc() && f.abs() < 30000.0 => Some(f as i16),
            Node::Paren(x) => self.small_int(x),
            Node::Unary { op: Tok::Minus, arg } => match self.ast.nodes[arg as usize] {
                Node::Num(f) if f != 0.0 => self.small_int(arg).map(|i| -i),
                _ => None,
            },
            _ => None,
        }
    }
    fn binary(&mut self, n: NodeId, dst: R) -> CResult {
        // Long chains `a + b + c + ...` grow to the left; we go down them in a loop.
        let mut chain = vec![n];
        while let Node::Binary { l, .. } = self.ast.nodes[chain[chain.len() - 1] as usize]
            && matches!(self.ast.nodes[l as usize], Node::Binary { op, .. } if !is_logical(op))
        {
            chain.push(l);
        }
        let tmp = if chain.len() > 1 && self.is_local(dst) { self.tmp()? } else { dst };
        let mut acc = None;
        while let Some(x) = chain.pop() {
            let Node::Binary { op, l, r } = self.ast.nodes[x as usize] else { continue };
            let s = self.fs.next;
            let a = match acc {
                Some(a) => a,
                None => self.operand(l, x)?,
            };
            let out = if chain.is_empty() { dst } else { tmp };
            if let Some(op) = self.small_int(r).and_then(|i| bin_op_i(op, out, a, i)) {
                self.at(x);
                self.emit(op);
            } else {
                let b = self.expr_any(r)?;
                self.at(x);
                self.emit(bin_op(op, out, a, b));
            }
            acc = Some(out);
            self.fs.next = s;
        }
        Ok(())
    }
    fn unary(&mut self, n: NodeId, op: Tok, arg: NodeId, dst: R) -> CResult {
        match op {
            Tok::Typeof => {
                let mut x = arg;
                while let Node::Paren(y) = self.ast.nodes[x as usize] {
                    x = y;
                }
                let r = match self.ast.nodes[x as usize] {
                    Node::Ident(name) if self.local_reg(x).is_none() => {
                        let r = self.tmp()?;
                        self.load_name(name, r, true)?;
                        r
                    }
                    _ => self.expr_any(x)?,
                };
                self.emit(Op::Typeof { dst, src: r });
            }
            Tok::Void => {
                self.effect(arg)?;
                self.undef(dst);
            }
            Tok::Delete => self.delete(arg, dst)?,
            _ => {
                if let (Tok::Minus, Node::Num(f)) = (op, self.ast.nodes[arg as usize]) {
                    let k = self.constant(Value::num(-f));
                    self.emit(Op::LoadConst { dst, k });
                    return Ok(());
                }
                let src = self.expr_any(arg)?;
                self.at(n);
                self.emit(match op {
                    Tok::Not => Op::Not { dst, src },
                    Tok::Tilde => Op::BitNot { dst, src },
                    Tok::Plus => Op::ToNumber { dst, src },
                    _ => Op::Neg { dst, src },
                });
            }
        }
        Ok(())
    }
    fn delete(&mut self, n: NodeId, dst: R) -> CResult {
        self.at(n);
        match self.ast.nodes[n as usize] {
            Node::Paren(x) => self.delete(x, dst)?,
            Node::Member { opt, obj, name } => {
                let o = self.expr_any(obj)?;
                self.opt_check(opt, o);
                let key = self.tmp()?;
                self.load_key(key, name);
                self.at(n);
                self.emit(Op::Delete { dst, obj: o, key });
            }
            Node::Index { opt, obj, idx } => {
                let o = self.operand(obj, n)?;
                self.opt_check(opt, o);
                let key = self.expr_any(idx)?;
                self.at(n);
                self.emit(Op::Delete { dst, obj: o, key });
            }
            Node::SuperMember(_) | Node::SuperIndex(_) => {
                let r = self.tmp()?;
                self.this(r);
                if let Node::SuperIndex(i) = self.ast.nodes[n as usize] {
                    self.effect(i)?;
                }
                self.emit(Op::DeleteSuper);
            }
            Node::OptChain(x) => self.opt_chain(|c| c.delete(x, dst), |c| c.load(dst, Lit::True))?,
            Node::Ident(name) => {
                let (res, dynamic) = self.lookup(name, false);
                let k = self.key_const(name);
                let fixed = |c: &mut Self| {
                    if matches!(res, Res::Global) {
                        c.emit(Op::DeleteName { dst, k });
                    } else {
                        c.load(dst, Lit::False);
                    }
                };
                if dynamic.is_empty() {
                    fixed(self);
                    return Ok(());
                }
                let o = self.dynamic_ref(name, &dynamic)?;
                let key = self.tmp()?;
                self.load_key(key, name);
                let del = |c: &mut Self| {
                    c.emit(Op::Delete { dst, obj: o, key });
                    Ok(())
                };
                self.either(o, del, fixed)?;
            }
            _ => {
                self.effect(n)?;
                self.load(dst, Lit::True);
            }
        }
        Ok(())
    }
    fn update(&mut self, op: Tok, prefix: bool, arg: NodeId, dst: R) -> CResult {
        let step = |dst: R, src: R| if op == Tok::Inc { Op::Inc { dst, src } } else { Op::Dec { dst, src } };
        if let Node::Ident(name) = self.ast.nodes[arg as usize]
            && let (Res::Reg(r, kind, false), d) = self.lookup(name, false)
            && d.is_empty()
            && !kind.is_const()
        {
            if !prefix {
                self.emit(Op::ToNumeric { dst, src: r });
            }
            self.emit(step(r, r));
            if prefix {
                self.mov(dst, r);
            }
            return Ok(());
        }
        let t = self.target_ref(arg, None)?;
        let old = self.tmp()?;
        self.load_target(arg, t, old)?;
        if !prefix {
            self.emit(Op::ToNumeric { dst: old, src: old });
        }
        let new = if prefix { old } else { self.tmp()? };
        self.emit(step(new, old));
        self.store_target(arg, t, new, None)?;
        self.mov(dst, old);
        Ok(())
    }
    fn ident(&self, n: NodeId) -> Option<PropKey> {
        match self.ast.nodes[n as usize] {
            Node::Ident(name) => Some(name),
            _ => None,
        }
    }
    fn assign(&mut self, target: NodeId, value: NodeId, dst: R) -> CResult {
        if matches!(self.ast.nodes[target as usize], Node::ArrayPat(_) | Node::ObjectPat(_)) {
            let r = self.operand(value, value + 1)?;
            // A pattern can overwrite the variable it reads from, so we work on a copy.
            let src = self.tmp()?;
            self.mov(src, r);
            self.pattern(target, src, None)?;
            self.mov(dst, src);
            return Ok(());
        }
        let ident = self.ident(target);
        if let Some(name) = ident
            && let (res, dynamic) = self.lookup(name, false)
            && dynamic.is_empty()
        {
            // The common case: a variable in a register and a value computed straight into it.
            if let Res::Reg(r, k, false) = res
                && !k.is_const()
                && self.is_direct(value)
            {
                self.named_expr(value, name, r)?;
                self.mov(dst, r);
                return Ok(());
            }
            let literal = matches!(
                self.ast.nodes[value as usize],
                Node::Num(_) | Node::Str { .. } | Node::Null | Node::True | Node::False | Node::Function(_)
            );
            let mut had = None;
            if matches!(res, Res::Global) && self.fs.func.strict && !literal {
                // In strict mode it matters whether the name existed before the value was computed.
                let r = self.tmp()?;
                let k = self.key_const(name);
                self.emit(Op::HasGlobal { dst: r, k });
                had = Some(r);
            }
            let r = match self.local_reg(value) {
                Some(r) => r,
                None => {
                    let r = if self.is_local(dst) { self.tmp()? } else { dst };
                    self.named_expr(value, name, r)?;
                    if self.local_reg(target) == Some(dst) && !self.is_const(name) && self.retarget(r, dst) {
                        return Ok(());
                    }
                    r
                }
            };
            self.at(target);
            match (had, self.ic(name)) {
                (Some(had), Some(ic)) => {
                    self.emit(Op::StoreGlobalStrict { src: r, had, ic });
                }
                _ => self.store_res(res, name, r, false),
            }
            self.mov(dst, r);
            return Ok(());
        }
        // The target has to be computed before the value.
        let t = match self.ast.nodes[target as usize] {
            Node::Member { obj, .. } => Some((self.operand(obj, value)?, 0)),
            Node::Index { obj, idx, .. } => {
                let o = self.operand(obj, value)?;
                Some((o, self.operand(idx, value)?))
            }
            _ => self.target_ref(target, None)?,
        };
        let r = match self.local_reg(value) {
            Some(r) => r,
            None => {
                let r = self.tmp()?;
                match ident {
                    Some(name) => self.named_expr(value, name, r)?,
                    None => self.expr(value, r)?,
                }
                r
            }
        };
        self.store_target(target, t, r, None)?;
        self.mov(dst, r);
        Ok(())
    }
    fn assign_op(&mut self, op: Tok, target: NodeId, value: NodeId, dst: R) -> CResult {
        if let Some(v) = self.local_reg(target)
            && !self.ident(target).is_some_and(|n| self.is_const(n))
            && !matches!(op, Tok::LogAndAssign | Tok::LogOrAssign | Tok::CoalesceAssign)
        {
            let a = self.operand(target, value)?;
            self.arith(op, v, a, target, value)?;
            self.mov(dst, v);
            return Ok(());
        }
        let t = self.target_ref(target, None)?;
        let r = self.tmp()?;
        self.load_target(target, t, r)?;
        if let Tok::LogAndAssign | Tok::LogOrAssign | Tok::CoalesceAssign = op {
            let op = match op {
                Tok::LogAndAssign => Tok::LogAnd,
                Tok::LogOrAssign => Tok::LogOr,
                _ => Tok::Coalesce,
            };
            let end = self.label();
            self.jump_op(short_circuit(op, r), end);
            match self.ident(target) {
                Some(name) => self.named_expr(value, name, r)?,
                None => self.expr(value, r)?,
            }
            self.store_target(target, t, r, None)?;
            self.bind(end);
            self.mov(dst, r);
            return Ok(());
        }
        self.arith(op, r, r, target, value)?;
        self.store_target(target, t, r, None)?;
        self.mov(dst, r);
        Ok(())
    }
    fn is_const(&self, name: PropKey) -> bool {
        matches!(self.lookup(name, false).0, Res::Reg(_, k, _) if k.is_const())
    }
    /// The operation of a compound assignment: `dst = a op value`.
    fn arith(&mut self, op: Tok, dst: R, a: R, target: NodeId, value: NodeId) -> CResult {
        let op = match op {
            Tok::AddAssign => Tok::Plus,
            Tok::SubAssign => Tok::Minus,
            Tok::MulAssign => Tok::Star,
            Tok::DivAssign => Tok::Slash,
            Tok::ModAssign => Tok::Percent,
            Tok::ExpAssign => Tok::Exp,
            Tok::ShlAssign => Tok::Shl,
            Tok::SarAssign => Tok::Sar,
            Tok::ShrAssign => Tok::Shr,
            Tok::AndAssign => Tok::BitAnd,
            Tok::OrAssign => Tok::BitOr,
            _ => Tok::BitXor,
        };
        let op = match self.small_int(value).and_then(|i| bin_op_i(op, dst, a, i)) {
            Some(op) => op,
            None => bin_op(op, dst, a, self.expr_any(value)?),
        };
        self.at(target);
        self.emit(op);
        Ok(())
    }

    fn has_spread(&self, args: List) -> bool {
        self.ast.items(args).iter().any(|&a| matches!(self.ast.nodes[a as usize], Node::Spread(_)))
    }
    fn args(&mut self, args: List, base: R, spread: bool) -> CResult {
        if spread {
            return self.array(args, base + 2);
        }
        for i in 0..args.len {
            self.expr(self.ast.lists[(args.start + i) as usize], base + 2 + i as R)?;
        }
        Ok(())
    }
    /// The function to `base`, its `this` to `base + 1`.
    fn callee(&mut self, n: NodeId, base: R) -> CResult {
        self.guard()?;
        self.at(n);
        let this = base + 1;
        match self.ast.nodes[n as usize] {
            // `(a, b)()` loses `this`, but `(a.b)()` does not.
            Node::Paren(x)
                if matches!(
                    self.ast.nodes[x as usize],
                    Node::Member { .. }
                        | Node::Index { .. }
                        | Node::Private { .. }
                        | Node::OptChain(_)
                        | Node::Paren(_)
                        | Node::SuperMember(_)
                        | Node::SuperIndex(_)
                ) =>
            {
                self.callee(x, base)?;
            }
            Node::Member { opt, obj, name } => {
                self.expr(obj, this)?;
                self.opt_check(opt, this);
                self.at(n);
                self.get_prop(base, this, name)?;
            }
            Node::Private { opt, obj, name } => {
                self.expr(obj, this)?;
                self.opt_check(opt, this);
                self.load_name(name, base, false)?;
                self.at(n);
                self.emit(Op::GetPrivate { dst: base, obj: this, key: base });
            }
            Node::Index { opt, obj, idx } => {
                self.expr(obj, this)?;
                self.opt_check(opt, this);
                self.expr(idx, base)?;
                self.at(n);
                self.emit(Op::GetElem { dst: base, obj: this, key: base });
            }
            Node::SuperMember(_) | Node::SuperIndex(_) => {
                self.this(this);
                match self.ast.nodes[n as usize] {
                    Node::SuperIndex(idx) => self.expr(idx, base)?,
                    Node::SuperMember(name) => self.load_key(base, name),
                    _ => {}
                }
                self.emit(Op::GetSuper { dst: base, this, key: base });
            }
            Node::OptChain(x) => self.opt_chain(
                |c| c.callee(x, base),
                |c| {
                    c.undef(base);
                    c.undef(this);
                },
            )?,
            Node::Ident(name) => {
                let (res, dynamic) = self.lookup(name, false);
                if dynamic.is_empty() {
                    self.undef(this);
                    self.load_res(res, name, base, false);
                } else {
                    // A function found in the object of `with` gets it as `this`.
                    let s = self.fs.next;
                    let o = self.dynamic_ref(name, &dynamic)?;
                    self.mov(this, o);
                    self.either(o, |c| c.dynamic_get(base, o, name), |c| c.load_res(res, name, base, false))?;
                    // Variables from `eval` lie in a hidden object that nobody may see.
                    self.emit(Op::HideVarObj { r: this });
                    self.fs.next = s;
                }
            }
            _ => {
                self.expr(n, base)?;
                self.undef(this);
            }
        }
        Ok(())
    }
    fn call(&mut self, n: NodeId, opt: bool, callee: NodeId, args: List, dst: R) -> CResult {
        let spread = self.has_spread(args);
        if args.len > 60000 {
            return self.err("Too many arguments in function call");
        }
        let base = self.regs(if spread { 3 } else { 2 + args.len })?;
        self.callee(callee, base)?;
        self.opt_check(opt, base);
        self.args(args, base, spread)?;
        self.at(n);
        let is_eval = !opt && self.ident(callee) == Some(atoms::eval);
        if is_eval {
            let site = EvalSite { scope: self.cur_info(), ctx: Ctx { strict: self.fs.func.strict, in_params: self.fs.in_params, ..self.fs.ctx } };
            self.fs.evals.push(site);
            let argc = if spread { u16::MAX } else { args.len as u16 };
            self.emit(Op::CallEval { dst, base, argc });
            self.emit(Op::Ext(self.fs.evals.len() as u32 - 1));
        } else if spread {
            self.emit(Op::CallSpread { dst, base });
        } else {
            self.emit(Op::Call { dst, base, argc: args.len as u16 });
        }
        Ok(())
    }
    fn tagged(&mut self, tag: NodeId, tmpl: NodeId, dst: R) -> CResult {
        let Node::Template { start, n } = self.ast.nodes[tmpl as usize] else { return Ok(()) };
        let base = self.regs(3 + n)?;
        self.callee(tag, base)?;
        let mut lit = TemplateLit { cooked: Vec::new(), raw: Vec::new(), object: Cell::new(Value::EMPTY) };
        for i in 0..=n {
            let p = self.ast.lists[(start + i) as usize];
            if let Node::TemplatePart { bad, start, end } = self.ast.nodes[p as usize] {
                let text = &self.script.src[start as usize..end as usize];
                lit.raw.push(Value::str(self.heap.str_from(template_raw(text))));
                lit.cooked.push(if bad { Value::UNDEFINED } else { Value::str(self.heap.str_from(cook(text))) });
            }
        }
        self.fs.templates.push(lit);
        self.emit(Op::TemplateObj { dst: base + 2, k: self.fs.templates.len() as u32 - 1 });
        for i in 0..n {
            self.expr(self.ast.lists[(start + n + 1 + i) as usize], base + 3 + i as R)?;
        }
        self.at(tag);
        self.emit(Op::Call { dst, base, argc: n as u16 + 1 });
        Ok(())
    }

    fn array(&mut self, items: List, dst: R) -> CResult {
        let arr = if self.is_local(dst) { self.tmp()? } else { dst };
        let list = self.ast.items(items).to_vec();
        // The beginning without holes and spreads is created with one instruction.
        let plain = |&&x: &&NodeId| !matches!(self.ast.nodes[x as usize], Node::Spread(_) | Node::Elision);
        let lead = list.iter().take_while(plain).count().min(32);
        let s = self.fs.next;
        let first = self.regs(lead as u32)?;
        for (i, &x) in list[..lead].iter().enumerate() {
            self.expr(x, first + i as R)?;
        }
        self.emit(Op::NewArray { dst: arr, first, n: lead as u16 });
        self.fs.next = s;
        for &x in &list[lead..] {
            let s = self.fs.next;
            match self.ast.nodes[x as usize] {
                Node::Elision => {
                    self.emit(Op::ArrayHole { arr });
                }
                Node::Spread(e) => {
                    let src = self.expr_any(e)?;
                    self.at(e);
                    self.emit(Op::ArraySpread { arr, src });
                }
                _ => {
                    let val = self.expr_any(x)?;
                    self.emit(Op::ArrayPush { arr, val });
                }
            }
            self.fs.next = s;
        }
        self.mov(dst, arr);
        Ok(())
    }
    /// The name of an ordinary field of a literal that can be created together with the object.
    fn plain_field(&self, x: NodeId) -> Option<(PropKey, NodeId)> {
        let Node::Prop { kind: PropKind::Init, computed: false, shorthand, key, value } = self.ast.nodes[x as usize]
        else {
            return None;
        };
        let k = self.ident(key)?;
        (k.as_index().is_none() && (k != atoms::proto || shorthand)).then_some((k, value))
    }
    fn object(&mut self, items: List, dst: R) -> CResult {
        let obj = if self.is_local(dst) { self.tmp()? } else { dst };
        let list = self.ast.items(items).to_vec();
        // The first ordinary fields come at once, with a ready class of the object.
        let mut keys: Vec<PropKey> = Vec::new();
        for &x in list.iter().take(64) {
            match self.plain_field(x) {
                Some((k, _)) if !keys.contains(&k) => keys.push(k),
                _ => break,
            }
        }
        if self.fs.lits.len() >= u16::MAX as usize {
            keys.clear();
        }
        let lead = keys.len();
        if lead > 0 {
            let s = self.fs.next;
            let first = self.regs(lead as u32)?;
            for (i, &x) in list[..lead].iter().enumerate() {
                if let Some((k, value)) = self.plain_field(x) {
                    self.named_expr(value, k, first + i as R)?;
                }
            }
            self.fs.lits.push(ObjLit { keys, shape: Cell::new(NONE) });
            self.emit(Op::ObjLit { dst: obj, first, lit: self.fs.lits.len() as u16 - 1 });
            self.fs.next = s;
        } else {
            self.emit(Op::NewObject { dst: obj });
        }
        for &x in &list[lead..] {
            let s = self.fs.next;
            self.at(x);
            match self.ast.nodes[x as usize] {
                Node::Spread(e) => {
                    let src = self.expr_any(e)?;
                    self.at(e);
                    self.emit(Op::CopyProps { obj, src });
                }
                Node::Prop { kind: PropKind::Init, computed, shorthand, key, value } => match self.ident(key) {
                    Some(k) if !computed && k == atoms::proto && !shorthand => {
                        let val = self.expr_any(value)?;
                        self.emit(Op::SetProto { obj, val });
                    }
                    Some(k) if !computed => {
                        let val = self.tmp()?;
                        self.named_expr(value, k, val)?;
                        self.def_field(obj, k, val)?;
                    }
                    _ => {
                        let k = self.tmp()?;
                        self.expr(key, k)?;
                        self.emit(Op::ToKey { dst: k, src: k });
                        let val = self.tmp()?;
                        self.expr(value, val)?;
                        self.name_from_key(value, val, k);
                        self.emit(Op::DefElem { obj, key: k, val });
                    }
                },
                Node::Prop { kind, computed, key, value, .. } => self.method(obj, kind, computed, key, value, true)?,
                _ => {}
            }
            self.fs.next = s;
        }
        self.mov(dst, obj);
        Ok(())
    }
    /// An anonymous function under a computed key gets its name only at run time.
    fn name_from_key(&mut self, value: NodeId, func: R, key: R) {
        let anonymous = match self.ast.nodes[value as usize] {
            Node::Paren(x) => return self.name_from_key(x, func, key),
            Node::Function(f) => self.ast.funcs[f as usize].name == PropKey::NONE,
            Node::Class(c) => {
                let c = self.ast.classes[c as usize];
                c.name == PropKey::NONE && !self.ast.items(c.members).iter().any(|&m| self.is_static_name(m))
            }
            _ => false,
        };
        if anonymous {
            self.emit(Op::SetFnName { prefix: 0, func, key });
        }
    }
    fn is_static_name(&self, m: NodeId) -> bool {
        matches!(self.ast.nodes[m as usize], Node::ClassMember { is_static: true, computed: false, key, .. }
            if self.ident(key) == Some(atoms::name))
    }
    fn method(
        &mut self,
        obj: R,
        kind: PropKind,
        computed: bool,
        key: NodeId,
        value: NodeId,
        enumerable: bool,
    ) -> CResult {
        let Node::Function(f) = self.ast.nodes[value as usize] else { return Ok(()) };
        let k = self.tmp()?;
        let val = self.tmp()?;
        let code = method_code(kind);
        let prefix = code - 1;
        let name = self.ident(key).filter(|_| !computed);
        match name {
            Some(name) => self.load_key(k, name),
            None => {
                self.expr(key, k)?;
                self.emit(Op::ToKey { dst: k, src: k });
            }
        }
        self.closure(f, name.unwrap_or(PropKey::NONE), val)?;
        if prefix > 0 || name.is_none() {
            self.emit(Op::SetFnName { prefix, func: val, key: k });
        }
        self.at(key);
        self.emit(Op::DefMethod { kind: code | (enumerable as u8) << 4, obj, key: k, val });
        Ok(())
    }

    fn yield_(&mut self, n: NodeId, delegate: bool, arg: NodeId, dst: R) -> CResult {
        let is_async = self.fs.func.is_async;
        let r = self.tmp()?;
        if arg == 0 {
            self.undef(r);
        } else {
            self.expr(arg, r)?;
        }
        self.at(n);
        if delegate {
            return self.yield_star(r, is_async, dst);
        }
        if is_async {
            self.emit(Op::Await { dst: r, src: r });
        }
        let (ret, cont) = (self.label(), self.label());
        self.emit(Op::Yield { dst: r, src: r });
        self.jump(ret);
        self.jump(cont);
        self.bind(ret);
        if is_async {
            self.emit(Op::Await { dst: r, src: r });
        }
        self.exit(Exit::Return(r))?;
        self.bind(cont);
        self.mov(dst, r);
        Ok(())
    }
    fn yield_star(&mut self, r: R, is_async: bool, dst: R) -> CResult {
        let it = self.regs(3)?;
        let (mode, val) = (self.tmp()?, self.tmp()?);
        self.emit(Op::GetIter { is_async, it, src: r });
        self.emit(Op::LoadInt { dst: mode, v: 0 });
        self.undef(val);
        let (head, no_return, finish) = (self.label(), self.label(), self.label());
        self.bind(head);
        self.emit(Op::Delegate { it, mode, val });
        self.jump(no_return);
        if is_async {
            self.emit(Op::Await { dst: val, src: val });
        }
        self.emit(Op::CheckObject { src: val });
        self.get_prop(r, val, atoms::done)?;
        self.jump_op(Op::JumpIf { c: r, to: 0 }, finish);
        if is_async {
            self.get_prop(val, val, atoms::value)?;
        }
        self.emit(Op::YieldRaw { src: val, mode, val });
        if is_async {
            // The value from `return(x)` has to be awaited; a rejection turns the step into `throw`.
            let skip = self.when_kind(mode, r, 1);
            let start = self.pc();
            self.emit(Op::Await { dst: val, src: val });
            self.jump(skip);
            let stop = self.pc();
            let envs = self.fs.envs;
            self.fs.handlers.push(Handler { start, end: stop, target: stop, reg: val, envs });
            self.emit(Op::LoadInt { dst: mode, v: 2 });
            self.bind(skip);
        }
        self.jump(head);
        self.bind(no_return);
        if is_async {
            self.emit(Op::Await { dst: val, src: val });
        }
        self.exit(Exit::Return(val))?;
        self.bind(finish);
        self.get_prop(val, val, atoms::value)?;
        let cont = self.when_kind(mode, r, 1);
        self.exit(Exit::Return(val))?;
        self.bind(cont);
        self.mov(dst, val);
        Ok(())
    }

    // ----- klasy -----

    fn class(&mut self, c: u32, name: PropKey, dst: R) -> CResult {
        self.guard()?;
        let class = self.ast.classes[c as usize];
        let ctor = self.regs(2)?;
        let proto = ctor + 1;
        let strict = std::mem::replace(&mut self.fs.func.strict, true);
        self.open_block(class.scope)?;
        // Private names are fresh symbols at every run of the definition.
        self.fs.pos = class.start;
        for d in self.ast.scopes[class.scope as usize].decls.clone() {
            if d.kind == DeclKind::Private && self.heap.peek(d.name.str()).at(0) == b'#' as u16 {
                let t = self.tmp()?;
                let k = self.key_const(d.name);
                self.emit(Op::NewPrivate { dst: t, k });
                self.init_name(d.name, t, DeclKind::Private)?;
            }
        }
        let derived = class.heritage != 0;
        let mut heritage = 0;
        if derived {
            heritage = self.tmp()?;
            self.expr(class.heritage, heritage)?;
        }
        let func = self.ctor_template(&class, name, derived)?;
        self.fs.pos = class.start;
        self.emit(Op::ClassCreate { derived, dst: ctor, heritage });
        self.emit(Op::Ext(func));
        let members = self.ast.items(class.members).to_vec();
        let (mut has_fields, mut has_static) = (false, false);
        let mut keys = 0;
        for &m in &members {
            let Node::ClassMember { kind, is_static, computed, key, value, .. } = self.ast.nodes[m as usize] else {
                continue;
            };
            let s = self.fs.next;
            self.at(m);
            let private = match self.ast.nodes[key as usize] {
                Node::PrivateKey(k) => Some(k),
                _ => None,
            };
            let home = if is_static { ctor } else { proto };
            let is_method = matches!(kind, PropKind::Method | PropKind::Get | PropKind::Set);
            if is_method && private.is_none() {
                self.method(home, kind, computed, key, value, false)?;
                self.fs.next = s;
                continue;
            }
            has_fields |= !is_static;
            has_static |= is_static;
            if let (true, Some(name), Node::Function(f)) = (is_method, private, self.ast.nodes[value as usize]) {
                let h = Parser::hidden_name(self.heap, private_prefix(kind), name);
                let r = self.tmp()?;
                self.closure(f, name, r)?;
                if kind != PropKind::Method {
                    let k = self.tmp()?;
                    self.load_key(k, name);
                    self.emit(Op::SetFnName { prefix: method_code(kind) - 1, func: r, key: k });
                }
                self.emit(Op::SetHome { func: r, home });
                self.init_name(h, r, DeclKind::Private)?;
            } else if computed {
                // The key of a field is computed once, at the definition of the class.
                let h = Parser::hidden_name(self.heap, "%k", PropKey::index(keys));
                keys += 1;
                let r = self.tmp()?;
                self.expr(key, r)?;
                self.emit(Op::ToKey { dst: r, src: r });
                self.init_name(h, r, DeclKind::Private)?;
            }
            self.fs.next = s;
        }
        if class.name != PropKey::NONE {
            self.init_name(class.name, ctor, DeclKind::Const)?;
        }
        if has_fields {
            let r = self.tmp()?;
            self.fields_function(&members, false, r)?;
            self.emit(Op::SetHome { func: r, home: proto });
            self.emit(Op::SetFields { ctor, func: r });
        }
        if has_static {
            let base = self.regs(2)?;
            self.fields_function(&members, true, base)?;
            self.emit(Op::SetHome { func: base, home: ctor });
            self.mov(base + 1, ctor);
            self.emit(Op::Call { dst: base, base, argc: 0 });
        }
        self.close();
        self.fs.func.strict = strict;
        self.mov(dst, ctor);
        Ok(())
    }
    fn ctor_template(&mut self, class: &Class, name: PropKey, derived: bool) -> CResult<u32> {
        let kind = if derived { FnKind::DerivedCtor } else { FnKind::Ctor };
        let i = if class.ctor != u32::MAX {
            self.template(class.ctor, name)?
        } else {
            // The default constructor is written straight in bytecode.
            let f = self.synthetic(kind, name);
            let code = self.nested(f, Ctx::default(), |c| {
                let active = c.tmp()?;
                let base = c.regs(3)?;
                if derived {
                    c.fs.rest_reg = Some(base + 2);
                    c.emit(Op::LoadCallee { dst: base });
                    c.emit(Op::LoadNewTarget { dst: base + 1 });
                    c.mov(active, base);
                    c.emit(Op::SuperCallSpread { dst: base, base });
                    c.emit(Op::BindThis { src: base });
                    c.emit(Op::InitFields { this: base, func: active });
                }
                c.emit(Op::Return { src: base });
                Ok(())
            })?;
            self.pinned(f, code, Ctx::default())
        };
        // `toString` of a class shows the whole class, not just the constructor.
        if let Some(t) = Rc::get_mut(&mut self.fs.funcs[i as usize]) {
            t.func.start = class.start;
            t.func.end = class.end;
            t.func.kind = kind;
            t.name = name;
            t.is_class = true;
        }
        Ok(i)
    }
    fn synthetic(&self, kind: FnKind, name: PropKey) -> Func {
        Func {
            kind,
            name,
            strict: true,
            eager: true,
            is_async: false,
            is_gen: false,
            has_eval: false,
            length: 0,
            ..self.fs.func
        }
    }
    /// Adds a function whose code can't be made again from the source.
    fn pinned(&mut self, f: Func, code: Code, ctx: Ctx) -> u32 {
        let mut t = Template::new(self.script.clone(), f, f.name, self.cur_info());
        *t.code.get_mut() = Some(Rc::new(code));
        t.pinned = true;
        t.ctx = ctx;
        self.fs.funcs.push(Rc::new(t));
        self.fs.funcs.len() as u32 - 1
    }
    /// A function that puts fields on `this` (or runs the static part of a class).
    fn fields_function(&mut self, members: &[NodeId], statics: bool, dst: R) -> CResult {
        let f = self.synthetic(FnKind::Fields, if statics { atoms::static_init } else { atoms::fields });
        let ctx = Ctx { strict: true, super_prop: true, new_target: true, no_args: true, ..Ctx::default() };
        let code = self.nested(f, ctx, |c| {
            // Private methods exist before the first field begins.
            for &m in members {
                if let Node::ClassMember { kind, is_static, key, .. } = c.ast.nodes[m as usize]
                    && matches!(kind, PropKind::Method | PropKind::Get | PropKind::Set)
                    && is_static == statics
                    && let Node::PrivateKey(name) = c.ast.nodes[key as usize]
                {
                    let s = c.fs.next;
                    c.at(m);
                    let (obj, key, val) = (c.tmp()?, c.tmp()?, c.tmp()?);
                    c.emit(Op::LoadThis { dst: obj });
                    c.load_name(name, key, false)?;
                    let h = Parser::hidden_name(c.heap, private_prefix(kind), name);
                    c.load_name(h, val, false)?;
                    c.emit(Op::DefPrivate { kind: method_code(kind), obj, key, val });
                    c.fs.next = s;
                }
            }
            let mut keys = 0;
            for &m in members {
                let Node::ClassMember { kind, is_static, computed, key, value, scope } = c.ast.nodes[m as usize] else {
                    continue;
                };
                let index = keys;
                keys += (computed && kind == PropKind::Field) as u32;
                if is_static != statics || !matches!(kind, PropKind::Field | PropKind::StaticBlock) {
                    continue;
                }
                c.at(m);
                c.open(&[scope], true, false)?;
                c.store_pseudo()?;
                if kind == PropKind::StaticBlock {
                    c.static_block(value)?;
                } else {
                    c.field(m, computed, key, value, index)?;
                }
                c.close();
            }
            let r = c.tmp()?;
            c.undef(r);
            c.emit(Op::Return { src: r });
            Ok(())
        })?;
        let f = self.pinned(f, code, ctx);
        self.emit(Op::Closure { dst, f });
        Ok(())
    }
    fn field(&mut self, m: NodeId, computed: bool, key: NodeId, value: NodeId, index: u32) -> CResult {
        let (obj, val) = (self.tmp()?, self.tmp()?);
        self.emit(Op::LoadThis { dst: obj });
        let name = match self.ast.nodes[key as usize] {
            Node::PrivateKey(name) => Some(name),
            Node::Ident(name) if !computed => Some(name),
            _ => None,
        };
        match name {
            _ if value == 0 => self.undef(val),
            Some(name) => self.named_expr(value, name, val)?,
            None => self.expr(value, val)?,
        }
        self.at(m);
        match (name, self.ast.nodes[key as usize]) {
            (Some(name), Node::PrivateKey(_)) => {
                let key = self.tmp()?;
                self.load_name(name, key, false)?;
                self.emit(Op::DefPrivate { kind: 0, obj, key, val });
            }
            (Some(name), _) => self.def_field(obj, name, val)?,
            _ => {
                let key = self.tmp()?;
                let h = Parser::hidden_name(self.heap, "%k", PropKey::index(index));
                self.load_name(h, key, false)?;
                if value != 0 {
                    self.name_from_key(value, val, key);
                }
                self.emit(Op::DefElem { obj, key, val });
            }
        }
        Ok(())
    }
    fn static_block(&mut self, value: NodeId) -> CResult {
        let Node::Block { scope, body } = self.ast.nodes[value as usize] else { return Ok(()) };
        self.open(&[scope], true, false)?;
        let body = self.ast.items(body).to_vec();
        self.with_dispose(scope, |c| {
            c.hoist_functions(&body, false)?;
            c.statements(&body)
        })?;
        self.close();
        Ok(())
    }
}

fn method_code(kind: PropKind) -> u8 {
    match kind {
        PropKind::Get => 2,
        PropKind::Set => 3,
        _ => 1,
    }
}
fn private_prefix(kind: PropKind) -> &'static str {
    match kind {
        PropKind::Get => "%g",
        PropKind::Set => "%s",
        _ => "%m",
    }
}
/// A jump that skips the right side of a logical operator.
fn short_circuit(op: Tok, c: R) -> Op {
    match op {
        Tok::LogAnd => Op::JumpIfNot { c, to: 0 },
        Tok::LogOr => Op::JumpIf { c, to: 0 },
        _ => Op::JumpNotNullish { c, to: 0 },
    }
}
/// An operation with a small whole number on the right, if there is one of its own.
fn bin_op_i(op: Tok, dst: R, a: R, i: i16) -> Option<Op> {
    Some(match op {
        Tok::Plus => Op::AddI { dst, a, i },
        Tok::Minus => Op::SubI { dst, a, i },
        Tok::Star => Op::MulI { dst, a, i },
        Tok::Percent => Op::ModI { dst, a, i },
        Tok::BitAnd => Op::BitAndI { dst, a, i },
        Tok::BitOr => Op::BitOrI { dst, a, i },
        Tok::Shl => Op::ShlI { dst, a, i },
        Tok::Sar => Op::SarI { dst, a, i },
        Tok::Shr => Op::ShrI { dst, a, i },
        _ => return None,
    })
}
fn bin_op(op: Tok, dst: R, a: R, b: R) -> Op {
    match op {
        Tok::Plus => Op::Add { dst, a, b },
        Tok::Minus => Op::Sub { dst, a, b },
        Tok::Star => Op::Mul { dst, a, b },
        Tok::Slash => Op::Div { dst, a, b },
        Tok::Percent => Op::Mod { dst, a, b },
        Tok::Exp => Op::Exp { dst, a, b },
        Tok::BitAnd => Op::BitAnd { dst, a, b },
        Tok::BitOr => Op::BitOr { dst, a, b },
        Tok::BitXor => Op::BitXor { dst, a, b },
        Tok::Shl => Op::Shl { dst, a, b },
        Tok::Sar => Op::Sar { dst, a, b },
        Tok::Shr => Op::Shr { dst, a, b },
        Tok::Instanceof => Op::InstanceOf { dst, a, b },
        Tok::In => Op::In { dst, a, b },
        _ => Op::Cmp { op: Compiler::cond_op(op).unwrap_or(Cond::STRICT_EQ), dst, a, b },
    }
}
