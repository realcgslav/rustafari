//! Bytecode of the register machine and descriptions of functions.
//!
//! An instruction takes 8 bytes. Registers are a window on a shared stack of values: parameters first, then local
//! variables and intermediate values.

use crate::ast::{DeclKind, Func};
use crate::heap::{Heap, Marker, NONE};
use crate::parser::Ctx;
use crate::string::JsStr;
use crate::table::FnTable;
use crate::value::{ObjId, PropKey, Value};
use std::cmp::Ordering;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

pub type R = u16;

#[derive(Clone, Copy, Debug)]
pub enum Op {
    LoadInt { dst: R, v: i32 },
    LoadConst { dst: R, k: u32 },
    Load { dst: R, v: Lit },
    Move { dst: R, src: R },
    LoadThis { dst: R },
    LoadCallee { dst: R },
    LoadNewTarget { dst: R },
    /// Throws a ReferenceError when the variable is not initialised yet.
    CheckInit { src: R },
    LoadEnv { dst: R, depth: u16, slot: u16 },
    StoreEnv { src: R, depth: u16, slot: u16 },
    StoreEnvChecked { src: R, depth: u16, slot: u16 },
    LoadImport { dst: R, depth: u16, slot: u16 },
    /// A new environment: `undef` variables with the value undefined, the rest (up to `n`) not initialised yet.
    PushEnv { n: u16, undef: u16 },
    PopEnv { n: u16 },
    /// A fresh copy of the environment for the next turn of a loop.
    CopyEnv,
    PushWith { obj: R },
    /// An object for variables declared by `eval`.
    PushVarObj,
    /// The object of `with` that has a name with the given key, or undefined.
    WithHas { dst: R, depth: u16, k: u16 },
    /// Asks for the name again just before use; in strict mode its absence is an error.
    WithCheck { obj: R, k: u16 },
    /// Turns the hidden object of `eval` variables into undefined (it can't be `this`).
    HideVarObj { r: R },
    LoadGlobal { dst: R, ic: u16 },
    LoadGlobalTypeof { dst: R, ic: u16 },
    StoreGlobal { src: R, ic: u16 },
    LoadGlobalK { typeof_: bool, dst: R, k: u32 },
    StoreGlobalK { src: R, k: u32 },
    /// A reference to a global name before the value is computed (strict mode).
    HasGlobal { dst: R, k: u32 },
    StoreGlobalStrict { src: R, had: R, ic: u16 },
    InitGlobalLex { src: R, k: u32 },
    DeclGlobals,
    DefGlobalFn { src: R, k: u32 },
    DeclEvalVar { k: u32 },
    DeleteName { dst: R, k: u32 },
    ThrowConst,
    ThrowError { kind: ErrKind, k: u32 },

    GetProp { dst: R, obj: R, ic: u16 },
    GetLength { dst: R, obj: R, ic: u16 },
    SetProp { obj: R, val: R, ic: u16 },
    GetElem { dst: R, obj: R, key: R },
    SetElem { obj: R, key: R, val: R },
    GetSuper { dst: R, this: R, key: R },
    SetSuper { this: R, key: R, val: R },
    GetPrivate { dst: R, obj: R, key: R },
    SetPrivate { obj: R, key: R, val: R },
    HasPrivate { dst: R, obj: R, key: R },
    /// `kind`: 0 pole, 1 metoda, 2 getter, 3 setter.
    DefPrivate { kind: u8, obj: R, key: R, val: R },
    NewPrivate { dst: R, k: u32 },
    Delete { dst: R, obj: R, key: R },
    DeleteSuper,
    ToKey { dst: R, src: R },

    Add { dst: R, a: R, b: R },
    AddI { dst: R, a: R, i: i16 },
    Sub { dst: R, a: R, b: R },
    SubI { dst: R, a: R, i: i16 },
    Mul { dst: R, a: R, b: R },
    MulI { dst: R, a: R, i: i16 },
    Div { dst: R, a: R, b: R },
    Mod { dst: R, a: R, b: R },
    ModI { dst: R, a: R, i: i16 },
    Exp { dst: R, a: R, b: R },
    BitAnd { dst: R, a: R, b: R },
    BitAndI { dst: R, a: R, i: i16 },
    BitOr { dst: R, a: R, b: R },
    BitOrI { dst: R, a: R, i: i16 },
    BitXor { dst: R, a: R, b: R },
    Shl { dst: R, a: R, b: R },
    ShlI { dst: R, a: R, i: i16 },
    Sar { dst: R, a: R, b: R },
    SarI { dst: R, a: R, i: i16 },
    Shr { dst: R, a: R, b: R },
    ShrI { dst: R, a: R, i: i16 },
    Cmp { op: Cond, dst: R, a: R, b: R },
    InstanceOf { dst: R, a: R, b: R },
    In { dst: R, a: R, b: R },
    Neg { dst: R, src: R },
    ToNumber { dst: R, src: R },
    ToNumeric { dst: R, src: R },
    Not { dst: R, src: R },
    BitNot { dst: R, src: R },
    Typeof { dst: R, src: R },
    Inc { dst: R, src: R },
    Dec { dst: R, src: R },
    /// Joins `n` registers that were turned into strings.
    ToText { dst: R, src: R },
    Concat { dst: R, first: R, n: u16 },

    /// A jump back is also the place where scripts can be interrupted and memory collected.
    Jump { to: u32 },
    JumpIf { c: R, to: u32 },
    JumpIfNot { c: R, to: u32 },
    JumpNullish { c: R, to: u32 },
    JumpNotNullish { c: R, to: u32 },
    JumpUndef { c: R, to: u32 },
    JumpNotUndef { c: R, to: u32 },
    /// A comparison with a jump: when it holds, the next operation (`Jump`) runs, otherwise it is skipped.
    CmpJump { op: Cond, a: R, b: R },
    CmpJumpI { op: Cond, a: R, i: i16 },

    /// Registers from `base`: the function, `this`, arguments.
    Call { dst: R, base: R, argc: u16 },
    New { dst: R, base: R, argc: u16 },
    /// Arguments in an array in `base + 2`.
    CallSpread { dst: R, base: R },
    NewSpread { dst: R, base: R },
    /// `base`: aktywna funkcja, `base + 1`: new.target.
    SuperCall { dst: R, base: R, argc: u16 },
    SuperCallSpread { dst: R, base: R },
    /// Initialises the fields of the class `func` on a fresh `this`.
    InitFields { this: R, func: R },
    /// The first `super()` sets `this`, a second one is an error.
    BindThis { src: R },
    BindThisEnv { src: R, depth: u16, slot: u16 },
    /// The next instruction is `Ext` with the number of the place in `Code::evals`.
    CallEval { dst: R, base: R, argc: u16 },
    Ext(u32),
    Throw { src: R },

    /// The object or array that the source describes from `start`; its length is in `Ext`.
    Data { dst: R, start: u32 },
    NewObject { dst: R },
    ObjLit { dst: R, first: R, lit: u16 },
    NewArray { dst: R, first: R, n: u16 },
    ArrayPush { arr: R, val: R },
    ArrayHole { arr: R },
    ArraySpread { arr: R, src: R },
    DefField { obj: R, val: R, ic: u16 },
    DefElem { obj: R, key: R, val: R },
    /// `kind` as in `DefPrivate` (1-3); bit 4 means an enumerable property.
    DefMethod { kind: u8, obj: R, key: R, val: R },
    SetProto { obj: R, val: R },
    CopyProps { obj: R, src: R },
    /// The rest of an object without `n` keys (in `Ext`) from the registers from `first`.
    RestObj { dst: R, src: R, first: R },
    Closure { dst: R, f: u32 },
    SetHome { func: R, home: R },
    /// `prefix`: 0 brak, 1 get, 2 set.
    SetFnName { prefix: u8, func: R, key: R },
    /// The constructor in `dst`, the prototype in `dst + 1`; the number of the function in `Ext`.
    ClassCreate { derived: bool, dst: R, heritage: R },
    SetFields { ctor: R, func: R },
    RegExp { dst: R, k: u32 },
    TemplateObj { dst: R, k: u32 },
    RequireObj { src: R },
    MapArgs { args: R },
    /// `arguments[key]` without the object: `args` holds the number of arguments (see `Code::loose_args`).
    GetArg { dst: R, args: R, key: R },
    ImportMeta { dst: R },
    ImportCall { dst: R, spec: R, opts: R },

    /// The state of an iteration in three registers: iterator, `next`, position.
    GetIter { is_async: bool, it: R, src: R },
    /// Behind it stands a `Jump` taken when the iterator has ended.
    IterNext { dst: R, it: R },
    /// Only the call of `next` in a `for await` loop.
    IterCall { dst: R, it: R },
    /// Unpacks the result of an iterator; then a `Jump` for the end.
    IterUnpack { dst: R, src: R, it: R },
    /// Closes the iterator; `quiet` ignores errors, because another exception is already on its way.
    IterClose { quiet: bool, it: R },
    /// Asynchronous closing: the result of `return()` or undefined.
    IterReturn { quiet: bool, dst: R, it: R },
    CheckObject { src: R },
    IterRest { dst: R, it: R },
    ForInStart { dst: R, src: R },
    ForInNext { dst: R, it: R },

    /// The end of the introduction of a generator (parameters) or a module (declarations of functions): the frame is
    /// suspended until it is resumed for the first time.
    GenStart,
    /// Behind it stands a `Jump` to the path of `return()`.
    Yield { dst: R, src: R },
    Await { dst: R, src: R },
    /// A step of `yield*`: calls a method of the iterator depending on the mode (`mode`: 0 next, 1 return, 2 throw).
    /// Then a `Jump` taken when the iterator has no `return`.
    Delegate { it: R, mode: R, val: R },
    /// Gives a finished result of an iterator and waits; sets the mode and value of the resumption.
    YieldRaw { src: R, mode: R, val: R },

    /// Zasoby `using`: `list` to tablica do zwolnienia.
    AddResource { is_async: bool, list: R, val: R },
    /// Releases the last resource of the list. Then a `Jump` taken when the list is empty.
    DisposeNext { dst: R, list: R },
    /// An exception while releasing: replaces the state `kind`/`val` of the `finally` block, and the exception already
    /// on its way goes inside of a SuppressedError.
    Suppress { err: R, kind: R, val: R },

    /// The last one belongs to the short loop: its jump table then covers every operation, with no range check.
    Return { src: R },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Lit {
    Undefined,
    Null,
    True,
    False,
    Empty,
}

/// A comparison as the set of outcomes it accepts: less, equal, greater and unordered (or simply unequal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cond(u8);

impl Cond {
    const EQUAL: u8 = 2;
    const UNORDERED: u8 = 8;
    const LOOSE_KIND: u8 = 16;
    const STRICT_KIND: u8 = 32;
    pub const LT: Cond = Cond(1);
    pub const LE: Cond = Cond(1 | 2);
    pub const GT: Cond = Cond(4);
    pub const GE: Cond = Cond(4 | 2);
    pub const EQ: Cond = Cond(Self::EQUAL | Self::LOOSE_KIND);
    pub const NE: Cond = Self::EQ.negate();
    pub const STRICT_EQ: Cond = Cond(Self::EQUAL | Self::STRICT_KIND);
    pub const STRICT_NE: Cond = Self::STRICT_EQ.negate();

    pub const fn negate(self) -> Cond {
        Cond(self.0 ^ 15)
    }
    pub fn is_loose(self) -> bool {
        self.0 & Self::LOOSE_KIND != 0
    }
    pub fn is_strict(self) -> bool {
        self.0 & Self::STRICT_KIND != 0
    }
    #[inline(always)]
    pub fn ints(self, x: i32, y: i32) -> bool {
        self.0 >> (x.cmp(&y) as i8 + 1) & 1 != 0
    }
    #[inline(always)]
    pub fn ordered(self, o: Option<Ordering>) -> bool {
        self.0 & o.map_or(Self::UNORDERED, |o| 1 << (o as i8 + 1)) != 0
    }
    /// The answer of `==` or `===` once it is known whether the values are equal.
    #[inline(always)]
    pub fn equal(self, same: bool) -> bool {
        self.0 & if same { Self::EQUAL } else { Self::UNORDERED } != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ErrKind {
    Error,
    Type,
    Range,
    Reference,
    Syntax,
    Eval,
    Uri,
    Aggregate,
    Suppressed,
    /// Errors of WebAssembly: `CompileError`, `LinkError` and `RuntimeError`.
    WasmCompile,
    WasmLink,
    WasmRuntime,
}

/// The cache of a place that reads or writes a property.
#[derive(Clone, Copy, Debug)]
pub struct Ic {
    pub key: PropKey,
    pub shape: u32,
    /// The object of the prototype chain that holds the value; none means the object itself, and [`ABSENT`] that no
    /// object has it.
    pub holder: ObjId,
    pub slot: u32,
    /// `Heap::proto_epoch` at which the prototype chain was checked.
    pub epoch: u32,
    /// When writing: the class after adding the field.
    pub next: u32,
}

/// See [`Ic::holder`].
pub const ABSENT: ObjId = ObjId(NONE - 1);

impl Ic {
    pub fn new(key: PropKey) -> Ic {
        Ic { key, shape: NONE, holder: ObjId::NONE, slot: 0, epoch: 0, next: NONE }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Handler {
    pub start: u32,
    pub end: u32,
    pub target: u32,
    pub reg: R,
    /// How many environments of the function should stay.
    pub envs: u16,
}

#[derive(Clone, Debug)]
pub struct VarInfo {
    pub name: PropKey,
    pub kind: DeclKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvKind {
    Vars,
    With,
    EvalVars,
}

/// A static description of the environment, needed for compiling inner functions lazily.
#[derive(Debug)]
pub struct ScopeInfo {
    pub parent: Option<Rc<ScopeInfo>>,
    pub kind: EnvKind,
    pub vars: Vec<VarInfo>,
    /// The environment belongs to the function in which `eval` declares its `var`.
    pub is_fn: bool,
    /// The last collection that saw it. Thousands of functions can share one scope with thousands of names.
    pub marked: Cell<u32>,
    /// Places of the variables in the order of names, made when somebody first looks for a name in a big scope.
    order: OnceCell<Box<[u16]>>,
}

impl ScopeInfo {
    pub fn new(parent: Option<Rc<ScopeInfo>>, kind: EnvKind, vars: Vec<VarInfo>, is_fn: bool) -> Rc<ScopeInfo> {
        Rc::new(ScopeInfo { parent, kind, vars, is_fn, marked: Cell::new(0), order: OnceCell::new() })
    }
    /// The place of a variable; of several with the same name, the last one. A bundle keeps thousands of names in one
    /// scope, and each of its thousands of functions looks for some of them.
    pub fn find(&self, name: PropKey) -> Option<usize> {
        if self.vars.len() <= 16 {
            return self.vars.iter().rposition(|v| v.name == name);
        }
        let order = self.order.get_or_init(|| {
            let mut o: Box<[u16]> = (0..self.vars.len() as u16).collect();
            // Stable, so equal names stay in their order.
            o.sort_by_key(|&i| self.vars[i as usize].name.0);
            o
        });
        let after = order.partition_point(|&i| self.vars[i as usize].name.0 <= name.0);
        let i = order[after.checked_sub(1)?] as usize;
        (self.vars[i].name == name).then_some(i)
    }
}

pub struct EvalSite {
    pub scope: Option<Rc<ScopeInfo>>,
    pub ctx: Ctx,
}

/// An object literal with constant names: the class is remembered after first use.
pub struct ObjLit {
    pub keys: Vec<PropKey>,
    pub shape: Cell<u32>,
}

pub struct RegexLit {
    pub pattern: JsStr,
    pub flags: JsStr,
    pub prog: OnceCell<Rc<crate::regexp::Program>>,
}

pub struct TemplateLit {
    pub cooked: Vec<Value>,
    pub raw: Vec<Value>,
    /// The finished object: the same place in the code always gets the same one.
    pub object: Cell<Value>,
}

#[derive(Default)]
pub struct Code {
    pub ops: Vec<Op>,
    pub consts: Vec<Value>,
    pub ics: Vec<Cell<Ic>>,
    pub funcs: Vec<Rc<Template>>,
    pub handlers: Vec<Handler>,
    pub evals: Vec<EvalSite>,
    pub lits: Vec<ObjLit>,
    pub regexes: Vec<RegexLit>,
    pub templates: Vec<TemplateLit>,
    pub globals: Vec<VarInfo>,
    /// Pairs (step of instructions, zigzag step of the position in the source).
    pub positions: Vec<u8>,
    pub nregs: u16,
    pub nparams: u16,
    pub strict: bool,
    pub derived: bool,
    pub is_async: bool,
    pub is_gen: bool,
    /// A function whose call only needs a frame: not a class, no `arguments` object and no rest parameter.
    pub plain: bool,
    /// When constructing: the number of the last collection, the prototype and the hidden class of its instances.
    pub instance: Cell<Option<(u32, ObjId, u32)>>,
    /// A program from `eval`: its global variables can be deleted.
    pub is_eval: bool,
    /// Registers of the `arguments` object and of the array of rest parameters.
    pub args_reg: Option<R>,
    /// The function only reads `arguments.length` and `arguments[i]`, so no object is made. The arguments stay on the
    /// stack before the frame, and the register holds their number.
    pub loose_args: bool,
    pub rest_reg: Option<R>,
    pub param_slots: Vec<u16>,
    /// Top level variables of the module.
    pub module_scope: Option<Rc<ScopeInfo>>,
    pub marked: Cell<u32>,
    /// The number of the collection at which the function last ran.
    pub used: Cell<u32>,
}

impl Code {
    /// The place in the source for the instruction `pc`.
    pub fn position(&self, pc: u32) -> u32 {
        let mut i = 0;
        let mut next = || {
            let (mut r, mut sh) = (0u32, 0);
            while let Some(&b) = self.positions.get(i) {
                i += 1;
                r |= ((b & 127) as u32) << sh;
                if b < 128 {
                    return Some(r);
                }
                sh += 7;
            }
            None
        };
        let (mut at, mut pos) = (0, 0i32);
        while let (Some(dp), Some(z)) = (next(), next()) {
            at += dp;
            if at > pc {
                break;
            }
            pos += (z >> 1) as i32 ^ -((z & 1) as i32);
        }
        pos as u32
    }
    pub fn bytes(&self) -> usize {
        self.ops.len() * 8
            + self.consts.len() * 8
            + self.ics.len() * size_of::<Ic>()
            + self.positions.len()
            + size_of::<Code>()
            + self.funcs.len() * size_of::<Template>()
    }
    pub fn trace(&self, m: &mut Marker, h: &Heap) {
        if self.marked.replace(m.gc_id) == m.gc_id {
            return;
        }
        m.bytes += self.bytes();
        m.values(&self.consts);
        for ic in &self.ics {
            let ic = ic.get();
            m.key(ic.key);
            m.shape(ic.shape, h);
            m.shape(ic.next, h);
        }
        for t in &self.funcs {
            t.trace(m);
        }
        for l in &self.lits {
            l.keys.iter().for_each(|&k| m.key(k));
            m.shape(l.shape.get(), h);
        }
        trace_scope(&self.module_scope, m);
        for t in &self.templates {
            m.values(&t.raw);
            m.values(&t.cooked);
            m.value(t.object.get());
        }
        for g in &self.globals {
            m.key(g.name);
        }
        for e in &self.evals {
            trace_scope(&e.scope, m);
        }
    }
}

pub fn trace_scope(s: &Option<Rc<ScopeInfo>>, m: &mut Marker) {
    let mut s = s.as_ref();
    while let Some(i) = s
        && i.marked.replace(m.gc_id) != m.gc_id
    {
        i.vars.iter().for_each(|v| m.key(v.name));
        s = i.parent.as_ref();
    }
}

/// Source text with what the first parse learned about it.
pub struct Script {
    pub name: String,
    pub src: Rc<[u8]>,
    pub table: RefCell<FnTable>,
    pub is_module: bool,
    /// The number of the module for `import.meta` and dynamic imports.
    pub module: Cell<u32>,
    lines: OnceCell<Vec<u32>>,
    /// The script that called `eval`: `import()` works relative to it.
    pub base: Option<String>,
    marked: Cell<u32>,
}

impl Script {
    pub fn new(name: String, src: Rc<[u8]>, table: FnTable, is_module: bool) -> Script {
        Script {
            name,
            src,
            table: table.into(),
            is_module,
            module: Cell::new(NONE),
            lines: OnceCell::new(),
            base: None,
            marked: Cell::new(0),
        }
    }
    /// Line and column, counted from 1.
    pub fn line_col(&self, pos: u32) -> (u32, u32) {
        let lines = self.lines.get_or_init(|| {
            let ends = self.src.iter().enumerate().filter(|(_, c)| **c == b'\n').map(|(i, _)| i as u32 + 1);
            std::iter::once(0).chain(ends).collect()
        });
        let l = lines.partition_point(|&s| s <= pos).max(1);
        (l as u32, pos - lines[l - 1] + 1)
    }
    pub fn trace(&self, m: &mut Marker) {
        if self.marked.replace(m.gc_id) == m.gc_id {
            return;
        }
        let table = self.table.borrow();
        m.bytes += self.src.len() + table.bytes();
        table.free.iter().for_each(|&k| m.key(k));
    }
}

/// A function as a piece of the source: shared by all closures from this place.
pub struct Template {
    pub script: Rc<Script>,
    pub func: Func,
    pub name: PropKey,
    pub scope: Option<Rc<ScopeInfo>>,
    pub code: RefCell<Option<Rc<Code>>>,
    /// The code can't be made again from the source (class fields, a program, a default constructor).
    pub pinned: bool,
    /// The constructor of a class: must not be called without `new`.
    pub is_class: bool,
    /// What `eval` may use inside of this function (`super`, `new.target`).
    pub ctx: Ctx,
    marked: Cell<u32>,
}

/// After that many collections without a call the bytecode of a function is thrown away.
const FLUSH_AFTER: u32 = 4;

impl Template {
    pub fn new(script: Rc<Script>, func: Func, name: PropKey, scope: Option<Rc<ScopeInfo>>) -> Template {
        Template {
            script,
            func,
            name,
            scope,
            code: RefCell::new(None),
            pinned: false,
            is_class: false,
            ctx: Ctx::default(),
            marked: Cell::new(0),
        }
    }
    pub fn trace(self: &Rc<Self>, m: &mut Marker) {
        // A script can have tens of thousands of functions, so each waits for its turn.
        if self.marked.replace(m.gc_id) != m.gc_id {
            m.templates.push(self.clone());
        }
    }
    pub fn look_inside(&self, m: &mut Marker, h: &Heap) {
        m.key(self.name);
        m.key(self.func.name);
        trace_scope(&self.scope, m);
        self.script.trace(m);
        let mut code = self.code.borrow_mut();
        if let Some(c) = &*code {
            // The code of a running frame has one more reference, so it stays.
            if !self.pinned && Rc::strong_count(c) == 1 && m.gc_count.wrapping_sub(c.used.get()) >= FLUSH_AFTER {
                *code = None;
            } else {
                c.trace(m, h);
            }
        }
    }
}
