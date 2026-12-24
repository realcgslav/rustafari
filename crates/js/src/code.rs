//! Bajtkod maszyny rejestrowej i opisy funkcji.
//!
//! Instrukcja zajmuje 8 bajtów. Rejestry to okno na wspólnym stosie wartości:
//! najpierw parametry, potem zmienne lokalne i wartości pośrednie.

use crate::ast::{DeclKind, Func};
use crate::heap::{Heap, Marker, NONE};
use crate::parser::{Ctx, FnTable};
use crate::string::JsStr;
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
    /// Rzuca ReferenceError, gdy zmienna nie jest jeszcze zainicjalizowana.
    CheckInit { src: R },
    LoadEnv { dst: R, depth: u16, slot: u16 },
    StoreEnv { src: R, depth: u16, slot: u16 },
    StoreEnvChecked { src: R, depth: u16, slot: u16 },
    LoadImport { dst: R, depth: u16, slot: u16 },
    /// Nowe środowisko: `undef` zmiennych o wartości undefined, reszta (do `n`)
    /// jeszcze niezainicjalizowana.
    PushEnv { n: u16, undef: u16 },
    PopEnv { n: u16 },
    /// Świeża kopia środowiska na kolejny obieg pętli.
    CopyEnv,
    PushWith { obj: R },
    /// Obiekt na zmienne deklarowane przez `eval`.
    PushVarObj,
    /// Obiekt z `with`, który ma nazwę o danym kluczu, albo undefined.
    WithHas { dst: R, depth: u16, k: u16 },
    /// Ponowne pytanie o nazwę tuż przed użyciem; w trybie ścisłym brak to błąd.
    WithCheck { obj: R, k: u16 },
    /// Zamienia ukryty obiekt zmiennych `eval` na undefined (nie może być `this`).
    HideVarObj { r: R },
    LoadGlobal { dst: R, ic: u16 },
    LoadGlobalTypeof { dst: R, ic: u16 },
    StoreGlobal { src: R, ic: u16 },
    LoadGlobalK { typeof_: bool, dst: R, k: u32 },
    StoreGlobalK { src: R, k: u32 },
    /// Odwołanie do nazwy globalnej przed policzeniem wartości (tryb ścisły).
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
    /// Skleja `n` rejestrów zamienionych na napisy.
    /// Part of a template: an object becomes a string before the next part is computed. Other values can wait.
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

    /// Rejestry od `base`: funkcja, `this`, argumenty.
    Call { dst: R, base: R, argc: u16 },
    New { dst: R, base: R, argc: u16 },
    /// Argumenty w tablicy w `base + 2`.
    CallSpread { dst: R, base: R },
    NewSpread { dst: R, base: R },
    /// `base`: aktywna funkcja, `base + 1`: new.target.
    SuperCall { dst: R, base: R, argc: u16 },
    SuperCallSpread { dst: R, base: R },
    /// Inicjalizuje pola klasy `func` na świeżym `this`.
    InitFields { this: R, func: R },
    /// Pierwsze `super()` ustawia `this`, drugie jest błędem.
    BindThis { src: R },
    BindThisEnv { src: R, depth: u16, slot: u16 },
    /// Następna instrukcja to `Ext` z numerem miejsca w `Code::evals`.
    CallEval { dst: R, base: R, argc: u16 },
    Ext(u32),
    Throw { src: R },

    NewObject { dst: R },
    ObjLit { dst: R, first: R, lit: u16 },
    NewArray { dst: R, first: R, n: u16 },
    ArrayPush { arr: R, val: R },
    ArrayHole { arr: R },
    ArraySpread { arr: R, src: R },
    DefField { obj: R, val: R, ic: u16 },
    DefElem { obj: R, key: R, val: R },
    /// `kind` jak w `DefPrivate` (1-3); bit 4 oznacza właściwość wyliczalną.
    DefMethod { kind: u8, obj: R, key: R, val: R },
    SetProto { obj: R, val: R },
    CopyProps { obj: R, src: R },
    /// Reszta obiektu bez `n` kluczy (w `Ext`) z rejestrów od `first`.
    RestObj { dst: R, src: R, first: R },
    Closure { dst: R, f: u32 },
    SetHome { func: R, home: R },
    /// `prefix`: 0 brak, 1 get, 2 set.
    SetFnName { prefix: u8, func: R, key: R },
    /// Konstruktor w `dst`, prototyp w `dst + 1`; w `Ext` numer funkcji.
    ClassCreate { derived: bool, dst: R, heritage: R },
    SetFields { ctor: R, func: R },
    RegExp { dst: R, k: u32 },
    TemplateObj { dst: R, k: u32 },
    RequireObj { src: R },
    MapArgs { args: R },
    ImportMeta { dst: R },
    ImportCall { dst: R, spec: R, opts: R },

    /// Stan iteracji w trzech rejestrach: iterator, `next`, pozycja.
    GetIter { is_async: bool, it: R, src: R },
    /// Za nią stoi `Jump` wykonywany, gdy iterator się skończył.
    IterNext { dst: R, it: R },
    /// Samo wywołanie `next` w pętli `for await`.
    IterCall { dst: R, it: R },
    /// Rozpakowuje wynik iteratora; dalej `Jump` na koniec.
    IterUnpack { dst: R, src: R, it: R },
    /// Domyka iterator; `quiet` pomija błędy, bo trwa już inny wyjątek.
    IterClose { quiet: bool, it: R },
    /// Asynchroniczne domknięcie: wynik `return()` albo undefined.
    IterReturn { quiet: bool, dst: R, it: R },
    CheckObject { src: R },
    IterRest { dst: R, it: R },
    ForInStart { dst: R, src: R },
    ForInNext { dst: R, it: R },

    /// Koniec wstępu generatora (parametry) albo modułu (deklaracje funkcji):
    /// ramka zostaje wstrzymana do pierwszego wznowienia.
    GenStart,
    /// Za nią stoi `Jump` do ścieżki `return()`.
    Yield { dst: R, src: R },
    Await { dst: R, src: R },
    /// Krok `yield*`: wywołuje metodę iteratora zależnie od trybu (`mode`:
    /// 0 next, 1 return, 2 throw). Dalej `Jump` wykonywany, gdy iterator nie ma `return`.
    Delegate { it: R, mode: R, val: R },
    /// Oddaje gotowy wynik iteratora i czeka; ustawia tryb i wartość wznowienia.
    YieldRaw { src: R, mode: R, val: R },

    /// Zasoby `using`: `list` to tablica do zwolnienia.
    AddResource { is_async: bool, list: R, val: R },
    /// Zwalnia ostatni zasób listy. Dalej `Jump` wykonywany, gdy lista jest pusta.
    DisposeNext { dst: R, list: R },
    /// Wyjątek przy zwalnianiu: zastępuje stan `kind`/`val` bloku `finally`, a
    /// trwający już wyjątek trafia do środka SuppressedError.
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
}

/// Pamięć podręczna miejsca, które czyta lub pisze właściwość.
#[derive(Clone, Copy, Debug)]
pub struct Ic {
    pub key: PropKey,
    pub shape: u32,
    /// Obiekt z łańcucha prototypów trzymający wartość; brak oznacza sam obiekt.
    pub holder: ObjId,
    pub slot: u32,
    /// `Heap::proto_epoch`, przy którym sprawdzono łańcuch prototypów.
    pub epoch: u32,
    /// Przy zapisie: klasa po dodaniu pola.
    pub next: u32,
}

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
    /// Ile środowisk funkcji ma zostać.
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

/// Statyczny opis środowiska, potrzebny przy leniwej kompilacji funkcji wewnętrznych.
#[derive(Debug)]
pub struct ScopeInfo {
    pub parent: Option<Rc<ScopeInfo>>,
    pub kind: EnvKind,
    pub vars: Vec<VarInfo>,
    /// Środowisko należy do funkcji, w której `eval` deklaruje swoje `var`.
    pub is_fn: bool,
}

pub struct EvalSite {
    pub scope: Option<Rc<ScopeInfo>>,
    pub ctx: Ctx,
}

/// Literał obiektowy o stałych nazwach: klasę zapamiętujemy po pierwszym użyciu.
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
    /// Gotowy obiekt: to samo miejsce w kodzie zawsze dostaje ten sam.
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
    /// Pary (przyrost instrukcji, zygzak przyrostu pozycji w źródle).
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
    /// Program z `eval`: jego zmienne globalne można usuwać.
    pub is_eval: bool,
    /// Rejestr obiektu `arguments` i tablicy reszty parametrów.
    pub args_reg: Option<R>,
    pub rest_reg: Option<R>,
    pub param_slots: Vec<u16>,
    /// Zmienne najwyższego poziomu modułu.
    pub module_scope: Option<Rc<ScopeInfo>>,
    pub marked: Cell<u32>,
    /// Numer odśmiecania, przy którym funkcja ostatnio działała.
    pub used: Cell<u32>,
}

impl Code {
    /// Miejsce w źródle dla instrukcji `pc`.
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
            if ic.shape != NONE {
                m.obj(ic.holder);
            }
        }
        for t in &self.funcs {
            t.trace(m, h);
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
    while let Some(i) = s {
        i.vars.iter().for_each(|v| m.key(v.name));
        s = i.parent.as_ref();
    }
}

/// Tekst źródłowy z wiedzą zebraną przy pierwszym parsowaniu.
pub struct Script {
    pub name: String,
    pub src: Rc<[u8]>,
    pub table: FnTable,
    pub is_module: bool,
    /// Numer modułu dla `import.meta` i importów dynamicznych.
    pub module: Cell<u32>,
    lines: OnceCell<Vec<u32>>,
    /// Skrypt, z którego wywołano `eval`: względem niego działa `import()`.
    pub base: Option<String>,
    marked: Cell<u32>,
}

impl Script {
    pub fn new(name: String, src: Rc<[u8]>, table: FnTable, is_module: bool) -> Script {
        Script {
            name,
            src,
            table,
            is_module,
            module: Cell::new(NONE),
            lines: OnceCell::new(),
            base: None,
            marked: Cell::new(0),
        }
    }
    /// Wiersz i kolumna, liczone od 1.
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
        m.bytes += self.src.len() + self.table.infos.len() * 24 + self.table.free.len() * 4;
        self.table.free.iter().for_each(|&k| m.key(k));
    }
}

/// Funkcja jako fragment źródła: wspólna dla wszystkich domknięć z tego miejsca.
pub struct Template {
    pub script: Rc<Script>,
    pub func: Func,
    pub name: PropKey,
    pub scope: Option<Rc<ScopeInfo>>,
    pub code: RefCell<Option<Rc<Code>>>,
    /// Kodu nie da się odtworzyć ze źródła (pola klas, program, domyślny konstruktor).
    pub pinned: bool,
    /// Konstruktor klasy: nie wolno go wywołać bez `new`.
    pub is_class: bool,
    /// Co wolno `eval` wewnątrz tej funkcji (`super`, `new.target`).
    pub ctx: Ctx,
    marked: Cell<u32>,
}

/// Po tylu odśmiecaniach bez wywołania bajtkod funkcji jest wyrzucany.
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
    pub fn trace(&self, m: &mut Marker, h: &Heap) {
        if self.marked.replace(m.gc_id) == m.gc_id {
            return;
        }
        m.key(self.name);
        m.key(self.func.name);
        trace_scope(&self.scope, m);
        self.script.trace(m);
        let mut code = self.code.borrow_mut();
        if let Some(c) = &*code {
            // Kod działającej ramki ma dodatkowe odwołanie, więc zostaje.
            if !self.pinned && Rc::strong_count(c) == 1 && m.gc_id.wrapping_sub(c.used.get()) > FLUSH_AFTER {
                *code = None;
            } else {
                c.trace(m, h);
            }
        }
    }
}
