//! Drzewo składni w płaskich tablicach.
//!
//! Węzeł ma 16 bajtów, a odwołania to indeksy. Po sprawdzeniu ciała funkcji,
//! której jeszcze nikt nie wywołał, tablice skracamy do stanu sprzed niej,
//! więc duży skrypt nie buduje w pamięci całego drzewa.
//! Dzieci powstają przed rodzicem, dlatego poddrzewo to ciągły zakres indeksów.

use crate::lexer::Tok;
use crate::value::PropKey;

/// Indeks węzła; 0 oznacza brak.
pub type NodeId = u32;

#[derive(Clone, Copy, Debug)]
pub struct List {
    pub start: u32,
    pub len: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropKind {
    Init,
    Get,
    Set,
    Method,
    Field,
    StaticBlock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopKind {
    In,
    Of,
    AwaitOf,
}

#[derive(Clone, Copy, Debug)]
pub enum Node {
    Nil,
    // ----- wyrażenia -----
    Num(f64),
    Str { start: u32, end: u32 },
    BigInt { start: u32, end: u32 },
    Regex { start: u32, body: u32, end: u32 },
    /// `n` wyrażeń; w liście najpierw `n + 1` kawałków, potem wyrażenia.
    Template { start: u32, n: u32 },
    TemplatePart { bad: bool, start: u32, end: u32 },
    Tagged { tag: NodeId, tmpl: NodeId },
    Ident(PropKey),
    This,
    NewTarget,
    ImportMeta,
    Null,
    True,
    False,
    /// A long literal of nothing but data. Nobody looks inside before it is needed, see [`crate::builtins::json::data_end`].
    Data { start: u32, end: u32 },
    Array { rest_comma: bool, items: List },
    Elision,
    Spread(NodeId),
    Object(List),
    Prop { kind: PropKind, computed: bool, shorthand: bool, key: NodeId, value: NodeId },
    PrivateKey(PropKey),
    Function(u32),
    Class(u32),
    Unary { op: Tok, arg: NodeId },
    Update { op: Tok, prefix: bool, arg: NodeId },
    Binary { op: Tok, l: NodeId, r: NodeId },
    Assign { op: Tok, target: NodeId, value: NodeId },
    Cond { test: NodeId, yes: NodeId, no: NodeId },
    Call { opt: bool, callee: NodeId, args: List },
    New { callee: NodeId, args: List },
    SuperCall(List),
    ImportCall { spec: NodeId, opts: NodeId },
    Member { opt: bool, obj: NodeId, name: PropKey },
    Private { opt: bool, obj: NodeId, name: PropKey },
    Index { opt: bool, obj: NodeId, idx: NodeId },
    SuperMember(PropKey),
    SuperIndex(NodeId),
    OptChain(NodeId),
    Seq(List),
    Yield { delegate: bool, arg: NodeId },
    Await(NodeId),
    PrivateIn { name: PropKey, right: NodeId },
    Paren(NodeId),
    // ----- wzorce -----
    ArrayPat(List),
    ObjectPat(List),
    Default { target: NodeId, value: NodeId },
    Rest(NodeId),
    // ----- instrukcje -----
    Empty,
    Expr(NodeId),
    Var { kind: DeclKind, decls: List },
    Declarator { target: NodeId, init: NodeId },
    Block { scope: u32, body: List },
    If { test: NodeId, yes: NodeId, no: NodeId },
    /// Lista: init, test, update, body, scope.
    For(u32),
    /// Lista: left, right, body, scope.
    ForIn { kind: LoopKind, x: u32 },
    While { test: NodeId, body: NodeId },
    DoWhile { test: NodeId, body: NodeId },
    Return(NodeId),
    Break(PropKey),
    Continue(PropKey),
    Throw(NodeId),
    /// Lista: block, param, handler, finalizer, scope.
    Try(u32),
    /// Lista: scope, przypadki.
    Switch { disc: NodeId, x: u32, n: u32 },
    Case { test: NodeId, body: List },
    Labeled { label: PropKey, body: NodeId },
    With { obj: NodeId, body: NodeId },
    FuncDecl { func: u32, hoist: bool },
    ClassDecl(u32),
    ClassMember { kind: PropKind, is_static: bool, computed: bool, key: NodeId, value: NodeId, scope: u32 },
    ExportDefault(NodeId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclKind {
    Var,
    Let,
    Const,
    Using,
    AwaitUsing,
    Class,
    /// Deklaracja funkcji: w bloku leksykalna, w ciele jak `var`.
    Func,
    Param,
    CatchParam,
    /// Własna nazwa wyrażenia funkcyjnego.
    FnName,
    /// `this`, `arguments`, `new.target` albo aktywna funkcja, gdy używa ich domknięcie.
    Pseudo,
    Private,
    /// Zmienna importowana z innego modułu.
    Import,
}

impl DeclKind {
    pub fn is_lexical(self) -> bool {
        use DeclKind::*;
        matches!(self, Let | Const | Using | AwaitUsing | Class | Import)
    }
    pub fn is_const(self) -> bool {
        use DeclKind::*;
        matches!(self, Const | Using | AwaitUsing | Import)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Decl {
    pub name: PropKey,
    pub kind: DeclKind,
    /// Używa jej domknięcie, więc musi leżeć w środowisku, a nie w rejestrze.
    pub captured: bool,
    /// Możliwy odczyt przed inicjalizacją.
    pub tdz: bool,
    /// Koniec deklaracji w źródle.
    pub pos: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    Block,
    Params,
    Body,
    Catch,
    /// Catch z prostym parametrem: `var` o tej samej nazwie jest dozwolone.
    SimpleCatch,
    Switch,
    Class,
    With,
    Script,
}

#[derive(Debug)]
pub struct Scope {
    pub kind: ScopeKind,
    pub refs: u32,
    pub decls: Vec<Decl>,
    /// Nazwy `var`, które przeszły przez ten blok do zakresu funkcji.
    pub vars_through: Vec<PropKey>,
    pub eval: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FnKind {
    Normal,
    Arrow,
    Method,
    Getter,
    Setter,
    Ctor,
    DerivedCtor,
    /// Syntetyczna funkcja inicjalizująca pola klasy.
    Fields,
    /// Kod skryptu, modułu lub `eval`.
    Program,
}

#[derive(Clone, Copy, Debug)]
pub struct Func {
    pub name: PropKey,
    pub kind: FnKind,
    pub is_async: bool,
    pub is_gen: bool,
    pub strict: bool,
    /// Ciało zostało w drzewie i zostanie skompilowane od razu.
    pub eager: bool,
    pub simple: bool,
    /// Wartości domyślne lub wzorce w parametrach.
    pub param_exprs: bool,
    pub uses_args: bool,
    pub uses_this: bool,
    pub has_eval: bool,
    /// Wyrażenie funkcyjne z nazwą widoczną w swoim ciele.
    pub self_name: bool,
    /// Zakres tekstu dla `toString` i pozycja, od której parsujemy ponownie.
    pub start: u32,
    pub head: u32,
    pub end: u32,
    pub length: u32,
    pub params: List,
    pub body: List,
    /// Ciało strzałki będące wyrażeniem.
    pub expr: NodeId,
    pub param_scope: u32,
    pub body_scope: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Class {
    pub name: PropKey,
    pub heritage: NodeId,
    pub ctor: u32,
    pub members: List,
    pub scope: u32,
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Copy)]
pub struct Mark {
    nodes: usize,
    lists: usize,
    funcs: usize,
    classes: usize,
    scopes: usize,
    writes: usize,
}

impl Mark {
    /// How many scopes there were.
    pub fn scopes(&self) -> usize {
        self.scopes
    }
}

pub struct Ast {
    pub nodes: Vec<Node>,
    pub pos: Vec<u32>,
    pub lists: Vec<NodeId>,
    pub funcs: Vec<Func>,
    pub classes: Vec<Class>,
    pub scopes: Vec<Scope>,
    /// Węzły zmieniające zmienne, rosnąco. Dzięki ciągłości poddrzew sprawdzenie
    /// „czy to wyrażenie coś przypisuje” to jedno wyszukiwanie binarne.
    pub writes: Vec<NodeId>,
}

impl Ast {
    pub fn new() -> Ast {
        Ast {
            nodes: vec![Node::Nil],
            pos: vec![0],
            lists: Vec::new(),
            funcs: Vec::new(),
            classes: Vec::new(),
            scopes: Vec::new(),
            writes: Vec::new(),
        }
    }
    pub fn add(&mut self, n: Node, pos: u32) -> NodeId {
        self.nodes.push(n);
        self.pos.push(pos);
        let id = (self.nodes.len() - 1) as NodeId;
        if matches!(n, Node::Assign { .. } | Node::Update { .. } | Node::Yield { .. } | Node::Await(_)) {
            self.writes.push(id);
        }
        id
    }
    pub fn list(&mut self, items: &[NodeId]) -> List {
        let start = self.lists.len() as u32;
        self.lists.extend_from_slice(items);
        List { start, len: items.len() as u32 }
    }
    pub fn items(&self, l: List) -> &[NodeId] {
        &self.lists[l.start as usize..(l.start + l.len) as usize]
    }
    pub fn mark(&self) -> Mark {
        Mark {
            nodes: self.nodes.len(),
            lists: self.lists.len(),
            funcs: self.funcs.len(),
            classes: self.classes.len(),
            scopes: self.scopes.len(),
            writes: self.writes.len(),
        }
    }
    pub fn rollback(&mut self, m: Mark) {
        self.nodes.truncate(m.nodes);
        self.pos.truncate(m.nodes);
        self.lists.truncate(m.lists);
        self.funcs.truncate(m.funcs);
        self.classes.truncate(m.classes);
        self.scopes.truncate(m.scopes);
        self.writes.truncate(m.writes);
    }
    /// Czy węzły z przedziału (from, to] coś przypisują albo wstrzymują funkcję.
    pub fn writes_between(&self, from: NodeId, to: NodeId) -> bool {
        let i = self.writes.partition_point(|&w| w <= from);
        self.writes.get(i).is_some_and(|&w| w <= to)
    }
}
