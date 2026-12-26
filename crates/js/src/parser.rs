//! Parser ECMAScript z analizą zakresów w jednym przejściu.
//!
//! Użycia nazw trafiają na wspólną listę `refs`. Zamykany zakres zdejmuje z niej
//! nazwy, które sam deklaruje, a reszta zostaje dla zakresu nadrzędnego. Tak bez
//! drugiego przejścia wiadomo, które zmienne przechwytują domknięcia.
//!
//! Ciało zwykłej funkcji parser sprawdza i od razu wyrzuca z drzewa. Zostaje po nim
//! [`FnInfo`]: koniec ciała i nazwy z zewnątrz. Przy pierwszym wywołaniu parsujemy
//! funkcję ponownie, a jej funkcje wewnętrzne przeskakujemy dzięki tym wpisom.

use crate::ast::*;
use crate::atoms;
use crate::heap::{FxMap, Heap};
use crate::lexer::{Lexer, PResult, SyntaxError, Tok, Token, cook, is_strict_reserved, raw_text};
use crate::string::View;
use crate::table::{F_ARROW, F_ASYNC, F_EAGER, F_EVAL, F_GEN, F_STRICT, FnInfo, FnTable};
use crate::value::PropKey;

#[derive(Clone, Copy)]
struct Ref {
    name: PropKey,
    pos: u32,
    crossed: bool,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Ctx {
    pub strict: bool,
    pub is_async: bool,
    pub is_gen: bool,
    /// Wewnątrz parametrów `yield` i `await` są zabronione.
    pub in_params: bool,
    pub in_loop: bool,
    pub in_switch: bool,
    pub super_prop: bool,
    pub super_call: bool,
    pub new_target: bool,
    /// Pole klasy albo blok statyczny: `arguments` jest błędem.
    pub no_args: bool,
    pub static_block: bool,
    pub can_return: bool,
    pub no_in: bool,
    /// Funkcja ma wyrażenia w parametrach, więc `var` to osobne zmienne.
    pub param_exprs: bool,
    /// Ciało strzałki, która nie ma własnego `arguments`.
    pub arrow: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ImportEntry {
    pub request: u32,
    /// Nazwa w tamtym module; `star` oznacza całą przestrzeń nazw.
    pub name: PropKey,
    pub local: PropKey,
}

#[derive(Default, Debug)]
pub struct ModuleAst {
    /// Adres modułu i wartość atrybutu `type`.
    pub requests: Vec<(PropKey, PropKey)>,
    pub imports: Vec<ImportEntry>,
    pub locals: Vec<(PropKey, PropKey)>,
    /// Nazwa eksportu, moduł, nazwa w tamtym module.
    pub indirect: Vec<(PropKey, u32, PropKey)>,
    pub stars: Vec<u32>,
    pub has_await: bool,
}

pub struct Options<'a> {
    pub module: bool,
    pub eval: bool,
    pub ctx: Ctx,
    /// Nazwy prywatne widoczne na zewnątrz `eval`.
    pub private_names: &'a [PropKey],
    pub stack_limit: usize,
    /// What an earlier visit learned about this very source.
    pub known: Option<&'a FnTable>,
}

pub struct Parsed {
    pub ast: Ast,
    pub root: u32,
    pub table: FnTable,
    pub module: Option<ModuleAst>,
}

struct Hoist {
    name: PropKey,
    node: NodeId,
    scope: u32,
}

pub struct Parser<'a> {
    lx: Lexer<'a>,
    heap: &'a mut Heap,
    tok: Token,
    prev_end: u32,
    pub ast: Ast,
    refs: Vec<Ref>,
    /// Names that the function being closed has used already, by their number, with the number of that closing.
    seen: [(PropKey, u32); SEEN],
    round: u32,
    stack: Vec<u32>,
    /// Entries of the table right inside of the functions that are open now.
    kids: Vec<u32>,
    /// Names declared in the blocks of the function being closed.
    inner: Vec<PropKey>,
    /// See [`Parser::list`].
    items: Vec<NodeId>,
    hoists: Vec<Hoist>,
    hoist_marks: Vec<usize>,
    big_scopes: FxMap<(u32, PropKey), u32>,
    ctx: Ctx,
    labels: Vec<(PropKey, bool)>,
    /// From where to where several labels stand in a row, and whether there is a loop behind them.
    row: (usize, usize, bool),
    /// Miejsce konstrukcji dozwolonej tylko we wzorcu, np. `{a = 1}`.
    cover_err: u32,
    /// Ostatnie `yield`/`await`, zabronione w parametrach strzałki.
    last_await: u32,
    /// Ostatnie użycie `await` jako nazwy, zabronione w parametrach strzałki async.
    await_name: u32,
    /// Miejsca `...x` w obiektach, po których stał przecinek: nie mogą stać się wzorcem.
    rest_commas: Vec<u32>,
    pife: u32,
    /// How far literals of nothing but data were looked for, and the long ones found.
    looked: u32,
    long: Vec<(u32, u32)>,
    table: FnTable,
    /// Funkcje async i generatory w blokach: ich nazw nie wolno powtarzać.
    special_funcs: Vec<(u32, PropKey)>,
    known: Option<&'a FnTable>,
    /// This is one function that was already checked, read without what stood around it.
    again: bool,
    module: Option<ModuleAst>,
    is_module: bool,
    is_eval: bool,
    stack_limit: usize,
    /// Statements read so far.
    read: u32,
}

/// A big script takes a tenth of a second to parse. The host gets a word in every that many statements, some 50 µs.
const BREATH: u32 = 64;

const NO_POS: u32 = u32::MAX;

const SEEN: usize = 128;

/// `retain` that leaves everything before `from` alone.
trait RetainFrom<T> {
    fn retain_from(&mut self, from: usize, keep: impl FnMut(&T) -> bool);
}
impl<T: Copy> RetainFrom<T> for Vec<T> {
    #[inline]
    fn retain_from(&mut self, from: usize, mut keep: impl FnMut(&T) -> bool) {
        let mut w = from;
        for r in from..self.len() {
            let x = self[r];
            if keep(&x) {
                self[w] = x;
                w += 1;
            }
        }
        self.truncate(w);
    }
}

/// Adres bieżącej ramki stosu, tylko do porównań z limitem.
#[inline(always)]
pub fn stack_addr() -> usize {
    let x = 0u8;
    std::hint::black_box(&x) as *const u8 as usize
}

impl<'a> Parser<'a> {
    fn new(src: &'a [u8], heap: &'a mut Heap, pos: usize, module: bool, stack_limit: usize) -> Parser<'a> {
        let eof = Token {
            kind: Tok::Eof,
            nl: false,
            escaped: false,
            legacy_octal: false,
            tail: false,
            bad_escape: false,
            start: 0,
            end: 0,
            atom: PropKey::NONE,
            num: 0.0,
        };
        Parser {
            lx: Lexer::new(src, pos, module),
            heap,
            tok: eof,
            prev_end: pos as u32,
            ast: Ast::new(),
            refs: Vec::new(),
            seen: [(PropKey::NONE, 0); SEEN],
            round: 0,
            stack: Vec::new(),
            items: Vec::new(),
            hoists: Vec::new(),
            hoist_marks: Vec::new(),
            big_scopes: FxMap::default(),
            ctx: Ctx::default(),
            labels: Vec::new(),
            row: (0, 0, false),
            cover_err: NO_POS,
            last_await: 0,
            await_name: 0,
            rest_commas: Vec::new(),
            pife: NO_POS,
            looked: 0,
            long: Vec::new(),
            table: FnTable::default(),
            kids: Vec::new(),
            inner: Vec::new(),
            special_funcs: Vec::new(),
            known: None,
            again: false,
            module: None,
            is_module: module,
            is_eval: false,
            stack_limit,
            read: 0,
        }
    }

    /// Cały skrypt, moduł albo tekst `eval`.
    pub fn program(src: &'a [u8], heap: &'a mut Heap, opt: Options) -> PResult<Parsed> {
        let mut p = Parser::new(src, heap, 0, opt.module, opt.stack_limit);
        p.is_eval = opt.eval;
        p.known = opt.known;
        p.ctx = opt.ctx;
        if opt.module {
            p.module = Some(ModuleAst::default());
            p.ctx.strict = true;
            p.ctx.is_async = true;
        }
        p.skip()?;
        let scope = p.open(ScopeKind::Script);
        p.directives(None)?;
        let mut items = Vec::new();
        while p.tok.kind != Tok::Eof {
            items.push(if opt.module { p.module_item()? } else { p.statement(true)? });
        }
        if p.module.is_some() {
            p.check_exports()?;
            for d in &mut p.ast.scopes[scope as usize].decls {
                d.captured = true;
                d.tdz = true;
            }
        }
        p.settle_hoists(scope);
        let mut uses_this = false;
        let refs_from = p.ast.scopes[scope as usize].refs as usize;
        p.resolve(scope);
        let is_eval = p.ast.scopes[scope as usize].eval;
        for name in [atoms::this, atoms::new_target, atoms::active_fn] {
            let crossed = p.refs[refs_from..].iter().any(|r| r.name == name && r.crossed);
            // `eval` bierze te nazwy z otoczenia.
            if (crossed || is_eval) && !opt.eval && name == atoms::this {
                p.push_decl(scope, name, DeclKind::Pseudo, true);
            }
            uses_this |= name == atoms::this;
        }
        if let Some(r) = p.refs.iter().find(|r| p.is_private(r.name) && !opt.private_names.contains(&r.name)) {
            let name = p.heap.peek(r.name.str()).to_utf8();
            return p.error_at(&format!("Private field '{name}' must be declared in an enclosing class"), r.pos);
        }
        p.share_names(0, 0, [scope; 2]);
        let body = p.ast.list(&items);
        let end = src.len() as u32;
        let strict = p.ctx.strict;
        let has_await = p.module.as_ref().is_some_and(|m| m.has_await);
        p.ast.funcs.push(Func {
            name: PropKey::NONE,
            kind: FnKind::Program,
            is_async: has_await,
            is_gen: false,
            strict,
            eager: true,
            simple: true,
            param_exprs: false,
            uses_args: false,
            uses_this,
            has_eval: is_eval,
            self_name: false,
            start: 0,
            head: 0,
            end,
            length: 0,
            params: List { start: 0, len: 0 },
            body,
            expr: 0,
            param_scope: scope,
            body_scope: scope,
        });
        let root = p.ast.funcs.len() as u32 - 1;
        p.table.settle();
        Ok(Parsed { ast: p.ast, root, table: p.table, module: p.module })
    }

    /// Ponowne parsowanie jednej, już sprawdzonej funkcji.
    pub fn function(
        src: &'a [u8],
        heap: &'a mut Heap,
        known: &'a FnTable,
        f: Func,
        module: bool,
        stack_limit: usize,
    ) -> PResult<Parsed> {
        let mut p = Parser::new(src, heap, f.head as usize, module, stack_limit);
        p.known = Some(known);
        p.again = true;
        p.ctx = Ctx { strict: f.strict, super_prop: true, super_call: true, new_target: true, ..Ctx::default() };
        p.lx.pos = f.head as usize;
        p.skip()?;
        let root = if f.kind == FnKind::Arrow { p.arrow_direct(f)? } else { p.function_rest(Func { eager: true, ..f })? };
        p.table.settle();
        Ok(Parsed { ast: p.ast, root, table: p.table, module: None })
    }

    // ----- tokeny -----

    fn advance(&mut self) -> PResult<Token> {
        let t = self.tok;
        self.skip()?;
        Ok(t)
    }
    fn skip(&mut self) -> PResult<()> {
        self.prev_end = self.tok.end;
        self.lx.next(self.heap, &mut self.tok)
    }
    fn peek(&mut self) -> Token {
        let pos = self.lx.pos;
        let mut t = self.tok;
        if self.lx.next(self.heap, &mut t).is_err() {
            t.kind = Tok::Eof;
        }
        self.lx.pos = pos;
        t
    }
    /// Czy drugi token za bieżącym to `k` (`async of => ...` w nagłówku `for`).
    fn after_next(&mut self, k: Tok) -> bool {
        let pos = self.lx.pos;
        let mut t = self.tok;
        _ = self.lx.next(self.heap, &mut t);
        let ok = self.lx.next(self.heap, &mut t).is_ok();
        self.lx.pos = pos;
        ok && t.kind == k
    }
    fn eat(&mut self, k: Tok) -> PResult<bool> {
        let ok = self.tok.kind == k;
        if ok {
            self.skip()?;
        }
        Ok(ok)
    }
    fn expect(&mut self, k: Tok) -> PResult<()> {
        if self.tok.kind == k { self.skip() } else { self.unexpected() }
    }
    #[cold]
    fn error_at<T>(&self, msg: &str, pos: u32) -> PResult<T> {
        Err(Box::new(SyntaxError { msg: msg.into(), pos }))
    }
    fn error<T>(&self, msg: &str) -> PResult<T> {
        self.error_at(msg, self.tok.start)
    }
    #[cold]
    fn unexpected<T>(&self) -> PResult<T> {
        if self.tok.kind == Tok::Eof {
            return self.error("Unexpected end of input");
        }
        let text = raw_text(&self.lx.src[self.tok.start as usize..(self.tok.end as usize).min(self.lx.src.len())]);
        self.error(&match self.tok.kind {
            Tok::Str => "Unexpected string".into(),
            Tok::Num | Tok::BigInt => "Unexpected number".into(),
            Tok::Ident => format!("Unexpected identifier '{text}'"),
            Tok::Template => "Unexpected template string".into(),
            Tok::EscapedKeyword => "Keyword must not contain escaped characters".into(),
            _ => format!("Unexpected token '{text}'"),
        })
    }
    fn semicolon(&mut self) -> PResult<()> {
        match self.tok.kind {
            Tok::Semi => self.skip(),
            Tok::RBrace | Tok::Eof => Ok(()),
            _ if self.tok.nl => Ok(()),
            _ => self.unexpected(),
        }
    }
    fn guard(&self) -> PResult<()> {
        if stack_addr() < self.stack_limit {
            return self.error("Maximum call stack size exceeded");
        }
        Ok(())
    }
    /// Turns what `items` got since `from` into a list of the tree. Unfinished lists of all constructions around lie in one
    /// vector, so none of them needs an allocation.
    fn list(&mut self, from: usize) -> List {
        let l = self.ast.list(&self.items[from..]);
        self.items.truncate(from);
        l
    }
    fn add(&mut self, n: Node, pos: u32) -> NodeId {
        self.ast.add(n, pos)
    }

    // ----- zakresy -----

    fn open(&mut self, kind: ScopeKind) -> u32 {
        self.ast.scopes.push(Scope {
            kind,
            refs: self.refs.len() as u32,
            decls: Vec::new(),
            vars_through: Vec::new(),
            eval: false,
        });
        let id = self.ast.scopes.len() as u32 - 1;
        self.stack.push(id);
        self.hoist_marks.push(self.hoists.len());
        id
    }
    fn find_decl(&self, scope: u32, name: PropKey) -> Option<usize> {
        let d = &self.ast.scopes[scope as usize].decls;
        if d.len() <= 8 {
            return d.iter().position(|d| d.name == name);
        }
        self.big_scopes.get(&(scope, name)).map(|&i| i as usize)
    }
    fn push_decl(&mut self, scope: u32, name: PropKey, kind: DeclKind, captured: bool) {
        let pos = self.tok.start;
        let decls = &mut self.ast.scopes[scope as usize].decls;
        decls.push(Decl { name, kind, captured, tdz: false, pos });
        let n = decls.len();
        if n == 9 {
            self.big_scopes.extend(decls.iter().enumerate().rev().map(|(i, d)| ((scope, d.name), i as u32)));
        } else if n > 9 {
            self.big_scopes.entry((scope, name)).or_insert(n as u32 - 1);
        }
    }
    /// Matches uses with the declarations of the scope; those not found stay on the list.
    fn resolve(&mut self, scope: u32) {
        let s = &mut self.ast.scopes[scope as usize];
        let (from, eval, switch) = (s.refs as usize, s.eval, s.kind == ScopeKind::Switch);
        let mut decls = std::mem::take(&mut s.decls);
        if !decls.is_empty() {
            let big = &self.big_scopes;
            let small = decls.len() <= 8;
            self.refs.retain_from(from, |x| {
                let found = if small {
                    decls.iter_mut().find(|d| d.name == x.name)
                } else {
                    big.get(&(scope, x.name)).map(|&i| &mut decls[i as usize])
                };
                let Some(d) = found else { return true };
                d.captured |= x.crossed;
                d.tdz |= switch || x.pos < d.pos;
                false
            });
            if !small {
                for d in &decls {
                    self.big_scopes.remove(&(scope, d.name));
                }
            }
        }
        if eval {
            for d in &mut decls {
                d.captured = true;
                d.tdz = true;
            }
        }
        self.ast.scopes[scope as usize].decls = decls;
    }
    fn close(&mut self) {
        let Some(scope) = self.stack.pop() else { return };
        self.special_funcs.retain(|f| f.0 != scope);
        self.settle_hoists(scope);
        self.resolve(scope);
        if self.ast.scopes[scope as usize].eval
            && let Some(&up) = self.stack.last()
        {
            self.ast.scopes[up as usize].eval = true;
        }
    }
    /// Funkcje z bloków stają się też zmiennymi `var` (Annex B), o ile nic nie koliduje.
    fn settle_hoists(&mut self, scope: u32) {
        let from = self.hoist_marks.pop().unwrap_or(0);
        let kind = self.ast.scopes[scope as usize].kind;
        let top = matches!(kind, ScopeKind::Body | ScopeKind::Script);
        let mut i = from;
        while i < self.hoists.len() {
            let Hoist { name, node, scope: own } = self.hoists[i];
            let clash = own != scope
                && self.find_decl(scope, name).is_some_and(|d| {
                    let k = self.ast.scopes[scope as usize].decls[d].kind;
                    !matches!(k, DeclKind::Var) && !(top && k == DeclKind::Func) && kind != ScopeKind::SimpleCatch
                });
            if clash {
                self.hoists.swap_remove(i);
                continue;
            }
            if top {
                let params = self.stack.last().copied().filter(|_| kind == ScopeKind::Body);
                let is_param = params.is_some_and(|p| self.find_decl(p, name).is_some());
                if !is_param {
                    if self.find_decl(scope, name).is_none() {
                        if name == atoms::arguments && kind == ScopeKind::Body && !self.ctx.param_exprs && !self.ctx.arrow {
                            // Jak przy `var arguments`: to nadal obiekt argumentów.
                            self.use_name(name, 0);
                        } else {
                            self.push_decl(scope, name, DeclKind::Var, false);
                        }
                    }
                    // Zmienna istnieje od początku ciała.
                    if let Some(d) = self.find_decl(scope, name) {
                        self.ast.scopes[scope as usize].decls[d].pos = 0;
                    }
                    if let Node::FuncDecl { func, .. } = self.ast.nodes[node as usize] {
                        self.ast.nodes[node as usize] = Node::FuncDecl { func, hoist: true };
                    }
                }
            }
            i += 1;
        }
        if top {
            self.hoists.truncate(from);
        }
    }
    fn use_name(&mut self, name: PropKey, pos: u32) {
        if name == atoms::await_ {
            self.await_name = pos + 1;
        }
        self.refs.push(Ref { name, pos, crossed: false });
    }
    fn is_private(&self, name: PropKey) -> bool {
        let v = self.heap.peek(name.str());
        v.len() > 1 && v.at(0) == b'#' as u16
    }
    fn redeclared<T>(&self, name: PropKey, pos: u32) -> PResult<T> {
        let n = self.heap.peek(name.str()).to_utf8();
        self.error_at(&format!("Identifier '{n}' has already been declared"), pos)
    }
    fn declare(&mut self, name: PropKey, kind: DeclKind, pos: u32) -> PResult<()> {
        let Some(&scope) = self.stack.last() else { return Ok(()) };
        if kind == DeclKind::Var {
            return self.declare_var(name, pos);
        }
        let sk = self.ast.scopes[scope as usize].kind;
        let old = self.find_decl(scope, name);
        let old_kind = old.map(|i| self.ast.scopes[scope as usize].decls[i].kind);
        if matches!(kind, DeclKind::Param) {
            // Powtórzone parametry ocenia `function_rest`, znając już tryb ścisły.
            self.push_decl(scope, name, kind, false);
            return Ok(());
        }
        let top_func = kind == DeclKind::Func
            && (sk == ScopeKind::Body || sk == ScopeKind::Script && self.module.is_none());
        if top_func {
            match old_kind {
                Some(DeclKind::Var | DeclKind::Func) => {
                    if let Some(i) = old {
                        self.ast.scopes[scope as usize].decls[i].kind = DeclKind::Func;
                    }
                    return Ok(());
                }
                Some(_) => return self.redeclared(name, pos),
                None => {}
            }
        } else {
            let both_funcs = kind == DeclKind::Func
                && old_kind == Some(DeclKind::Func)
                && !self.ctx.strict
                && !self.special_funcs.contains(&(scope, name));
            if old_kind.is_some() && !both_funcs || self.ast.scopes[scope as usize].vars_through.contains(&name) {
                return self.redeclared(name, pos);
            }
            if both_funcs {
                return Ok(());
            }
            if sk == ScopeKind::Body
                && let [.., params, _] = self.stack[..]
                && self.find_decl(params, name).is_some()
            {
                return self.redeclared(name, pos);
            }
        }
        self.push_decl(scope, name, kind, false);
        if kind == DeclKind::Func
            && let Some(d) = self.ast.scopes[scope as usize].decls.last_mut()
        {
            d.pos = 0;
        }
        Ok(())
    }
    fn declare_var(&mut self, name: PropKey, pos: u32) -> PResult<()> {
        for i in (0..self.stack.len()).rev() {
            let id = self.stack[i];
            let kind = self.ast.scopes[id as usize].kind;
            let old = self.find_decl(id, name).map(|d| self.ast.scopes[id as usize].decls[d].kind);
            let top = matches!(kind, ScopeKind::Body | ScopeKind::Script);
            let clash = match old {
                None | Some(DeclKind::Var) => false,
                Some(DeclKind::Func) => !top || kind == ScopeKind::Script && self.module.is_some(),
                Some(_) => kind != ScopeKind::SimpleCatch,
            };
            if clash {
                return self.redeclared(name, pos);
            }
            if !top {
                self.ast.scopes[id as usize].vars_through.push(name);
                continue;
            }
            if old.is_some() {
                return Ok(());
            }
            if kind == ScopeKind::Body && i > 0 {
                let f = self.stack[i - 1];
                let shared = self.find_decl(f, name).is_some();
                // Bez wyrażeń w parametrach `var x` to po prostu parametr `x`.
                if shared && !self.ctx.param_exprs {
                    return Ok(());
                }
                if name == atoms::arguments && !shared && !self.ctx.arrow {
                    // Zwykłe `arguments`; wystarczy, że ktoś go użył.
                    self.use_name(name, pos);
                    if !self.ctx.param_exprs {
                        return Ok(());
                    }
                }
            }
            self.push_decl(id, name, DeclKind::Var, false);
            if let Some(d) = self.ast.scopes[id as usize].decls.last_mut() {
                d.pos = 0;
            }
            return Ok(());
        }
        Ok(())
    }

    // ----- funkcje -----

    /// Funkcja od nawiasu parametrów. `f` niesie to, co było przed nim.
    fn function_rest(&mut self, mut f: Func) -> PResult<u32> {
        self.guard()?;
        f.head = self.tok.start;
        if let Some(known) = self.known
            && !f.eager
            && let Some(&i) = known.get(f.head)
        {
            return self.skip_function(f, i, known);
        }
        let mark = self.ast.mark();
        let saved = self.ctx;
        self.ctx = Ctx {
            strict: saved.strict || f.strict,
            is_async: f.is_async,
            is_gen: f.is_gen,
            in_params: true,
            super_prop: !matches!(f.kind, FnKind::Normal) || self.again,
            super_call: f.kind == FnKind::DerivedCtor || self.again,
            new_target: true,
            can_return: true,
            ..Ctx::default()
        };
        self.expect(Tok::LParen)?;
        f.param_scope = self.open(ScopeKind::Params);
        let from = self.items.len();
        let mut open = true;
        while self.tok.kind != Tok::RParen {
            let pos = self.tok.start;
            if self.eat(Tok::Ellipsis)? {
                let t = self.binding_target(DeclKind::Param)?;
                let n = self.add(Node::Rest(t), pos);
                self.items.push(n);
                break;
            }
            let p = self.binding_element(DeclKind::Param)?;
            open &= !matches!(self.ast.nodes[p as usize], Node::Default { .. });
            f.length += open as u32;
            self.items.push(p);
            if self.tok.kind != Tok::RParen {
                self.expect(Tok::Comma)?;
            }
        }
        let ok = match f.kind {
            FnKind::Getter => self.items.len() == from,
            FnKind::Setter => matches!(self.items[from..], [p] if !matches!(self.ast.nodes[p as usize], Node::Rest(_))),
            _ => true,
        };
        if !ok {
            return self.error("Getter must not have any formal parameters, and setter must have exactly one");
        }
        self.expect(Tok::RParen)?;
        f.params = self.list(from);
        self.body(f, mark, saved)
    }

    /// Ciało funkcji od `{` i wszystko, co trzeba zrobić na jej końcu.
    fn body(&mut self, mut f: Func, mark: Mark, saved: Ctx) -> PResult<u32> {
        let params = self.ast.items(f.params);
        f.simple = params.iter().all(|&p| matches!(self.ast.nodes[p as usize], Node::Ident(_)));
        f.param_exprs = !params.iter().all(|&p| match self.ast.nodes[p as usize] {
            Node::Rest(r) => matches!(self.ast.nodes[r as usize], Node::Ident(_)),
            Node::Ident(_) => true,
            _ => false,
        });
        let labels = std::mem::take(&mut self.labels);
        // An `await` in here doesn't belong to the parameters which this function may stand in.
        let awaits = (self.last_await, self.await_name);
        self.ctx.in_params = false;
        self.ctx.param_exprs = f.param_exprs;
        f.body_scope = self.open(ScopeKind::Body);
        if f.kind == FnKind::Arrow && self.tok.kind != Tok::LBrace {
            self.ctx.no_in = saved.no_in;
            f.expr = self.assign()?;
            f.end = self.prev_end;
        } else {
            self.expect(Tok::LBrace)?;
            self.directives(Some(&f))?;
            let from = self.items.len();
            while self.tok.kind != Tok::RBrace {
                let n = self.statement(true)?;
                self.items.push(n);
            }
            f.end = self.tok.end;
            f.body = self.list(from);
        }
        f.strict = self.ctx.strict;
        self.close();
        self.check_params(&f)?;
        self.close_params(&mut f);
        self.labels = labels;
        self.ctx = saved;
        (self.last_await, self.await_name) = awaits;
        // Kolejny token czytamy już w kontekście otaczającego kodu.
        if f.expr == 0 {
            self.skip()?;
        }
        if !f.param_exprs {
            self.share_names(f.head, mark.scopes(), [f.param_scope, f.body_scope]);
        }
        while self.kids.last().is_some_and(|&k| self.table.infos[k as usize].head >= f.head) {
            self.kids.pop();
        }
        if self.known.is_none_or(|k| k.get(f.head).is_none()) {
            self.kids.push(self.table.infos.len() as u32);
            let free = self.table.free.len() as u32;
            let from = self.ast.scopes[f.param_scope as usize].refs as usize;
            self.table.free.extend(self.refs[from..].iter().map(|r| r.name));
            let flag = |b: bool, v: u16| if b { v } else { 0 };
            self.table.infos.push(FnInfo {
                head: f.head,
                end: f.end,
                free,
                nfree: self.table.free.len() as u32 - free,
                length: f.length,
                flags: flag(f.is_async, F_ASYNC)
                    | flag(f.is_gen, F_GEN)
                    | flag(f.strict, F_STRICT)
                    | flag(f.kind == FnKind::Arrow, F_ARROW)
                    | flag(f.has_eval, F_EVAL)
                    | flag(f.eager, F_EAGER),
            });
        }
        if f.eager {
            self.ast.funcs.push(f);
        } else {
            self.ast.rollback(mark);
            self.ast.funcs.push(f);
        }
        Ok(self.ast.funcs.len() as u32 - 1)
    }

    /// Outer names matter only for the function around: whatever is used by a function inside has to outlive a call. So of
    /// the functions right inside of the one at `head` only the first has to name them, unless a block between them
    /// declares the same name and they may mean different variables. Lists get about four times shorter. The function's
    /// own scopes are `own`, and those since `from` lie inside.
    fn share_names(&mut self, head: u32, from: usize, own: [u32; 2]) {
        let kids = self.kids.iter().rposition(|&k| self.table.infos[k as usize].head < head).map_or(0, |i| i + 1);
        if self.kids.len() - kids < 2 {
            return;
        }
        self.inner.clear();
        for (i, s) in self.ast.scopes.iter().enumerate().skip(from) {
            if !own.contains(&(i as u32)) {
                self.inner.extend(s.decls.iter().map(|d| d.name));
            }
        }
        self.inner.sort_unstable_by_key(|n| n.0);
        self.round += 1;
        // So many functions have more names than the small table has places.
        let mut many = (self.kids.len() - kids > SEEN / 2).then(FxMap::default);
        for &k in &self.kids[kids..] {
            let i = &mut self.table.infos[k as usize];
            let all = i.free as usize..(i.free + i.nfree) as usize;
            i.nfree = 0;
            for j in all {
                let name = self.table.free[j];
                let again = match &mut many {
                    Some(m) => m.insert(name, ()).is_some(),
                    None => std::mem::replace(&mut self.seen[name.0 as usize % SEEN], (name, self.round)) == (name, self.round),
                };
                if again && self.inner.binary_search_by_key(&name.0, |n| n.0).is_err() {
                    continue;
                }
                self.table.free[(i.free + i.nfree) as usize] = name;
                i.nfree += 1;
            }
        }
    }

    fn check_params(&mut self, f: &Func) -> PResult<()> {
        let decls = &self.ast.scopes[f.param_scope as usize].decls;
        let unique = f.strict || !f.simple || !matches!(f.kind, FnKind::Normal);
        for (i, d) in decls.iter().enumerate() {
            if f.strict && (is_strict_reserved(d.name) || d.name == atoms::eval || d.name == atoms::arguments) {
                return self.error_at("Unexpected eval or arguments in strict mode", f.head);
            }
            if unique && self.find_decl(f.param_scope, d.name).is_some_and(|j| j < i) {
                return self.error_at("Duplicate parameter name not allowed in this context", f.head);
            }
        }
        let n = f.name;
        // Przy ponownym parsowaniu nazwa może pochodzić z przypisania, a nie z kodu.
        if f.strict
            && !self.again
            && f.kind == FnKind::Normal
            && (n == atoms::eval || n == atoms::arguments || is_strict_reserved(n))
        {
            return self.error_at("Unexpected eval or arguments in strict mode", f.start);
        }
        Ok(())
    }

    /// Zamyka zakres parametrów i dodaje nazwy, które funkcja ma sama z siebie.
    fn close_params(&mut self, f: &mut Func) {
        let Some(scope) = self.stack.pop() else { return };
        self.hoist_marks.pop();
        let eval = self.ast.scopes[scope as usize].eval;
        f.has_eval = eval;
        let from = self.ast.scopes[scope as usize].refs as usize;
        if f.kind != FnKind::Arrow {
            // Four names that every function has, and perhaps its own one.
            let args = if f.kind == FnKind::Fields { PropKey::NONE } else { atoms::arguments };
            let itself = if f.self_name { f.name } else { PropKey::NONE };
            let own = [atoms::this, atoms::new_target, atoms::active_fn, args, itself];
            let (mut used, mut crossed) = ([eval; 5], [eval; 5]);
            for r in &self.refs[from..] {
                if let Some(i) = own.iter().position(|&n| n == r.name) {
                    used[i] = true;
                    crossed[i] |= r.crossed;
                }
            }
            let mut direct = [PropKey::NONE; 3];
            for (i, name) in own.into_iter().enumerate() {
                if name == PropKey::NONE || !used[i] || self.find_decl(scope, name).is_some() {
                    continue;
                }
                f.uses_this |= name == atoms::this;
                f.uses_args |= name == atoms::arguments;
                if i < 3 && !crossed[i] {
                    // Code reads an ordinary `this` straight from the frame, with no variable.
                    direct[i] = name;
                    continue;
                }
                let kind = if f.self_name && name == f.name { DeclKind::FnName } else { DeclKind::Pseudo };
                self.push_decl(scope, name, kind, crossed[i]);
                if let Some(d) = self.ast.scopes[scope as usize].decls.last_mut() {
                    d.pos = 0;
                }
            }
            if direct != [PropKey::NONE; 3] {
                self.refs.retain_from(from, |r| !direct.contains(&r.name));
            }
        }
        self.resolve(scope);
        if eval && let Some(&up) = self.stack.last() {
            self.ast.scopes[up as usize].eval = true;
        }
        self.cross(from);
    }
    /// The remaining uses go beyond the function: marks them and removes repeated ones.
    fn cross(&mut self, from: usize) {
        // So many names would keep taking each other's places in the small table.
        if self.refs.len() - from > 16 * SEEN {
            let mut all = FxMap::default();
            self.refs.retain_from(from, |x| all.insert(x.name, ()).is_none());
            self.refs[from..].iter_mut().for_each(|r| r.crossed = true);
            return;
        }
        self.round += 1;
        let (round, seen) = (self.round, &mut self.seen);
        let mut w = from;
        for r in from..self.refs.len() {
            let x = self.refs[r];
            let place = &mut seen[x.name.0 as usize % SEEN];
            // Another name in this place hides whether this one was here before.
            let known = place.1 == round && (place.0 == x.name || self.refs[from..w].iter().any(|y| y.name == x.name));
            if !known {
                *place = (x.name, round);
                self.refs[w] = Ref { crossed: true, ..x };
                w += 1;
            }
        }
        self.refs.truncate(w);
    }

    fn skip_function(&mut self, mut f: Func, i: FnInfo, known: &'a FnTable) -> PResult<u32> {
        let pos = f.head;
        for &name in known.names(&i) {
            self.refs.push(Ref { name, pos, crossed: true });
        }
        f.end = i.end;
        f.length = i.length;
        f.strict = i.flags & F_STRICT != 0;
        f.is_async = i.flags & F_ASYNC != 0;
        f.is_gen = i.flags & F_GEN != 0;
        f.has_eval = i.flags & F_EVAL != 0;
        if f.has_eval
            && let Some(&s) = self.stack.last()
        {
            self.ast.scopes[s as usize].eval = true;
        }
        self.lx.pos = i.end as usize;
        self.tok.end = i.end;
        self.skip()?;
        self.ast.funcs.push(f);
        Ok(self.ast.funcs.len() as u32 - 1)
    }

    fn new_func(&self, kind: FnKind, name: PropKey, start: u32) -> Func {
        Func {
            name,
            kind,
            is_async: false,
            is_gen: false,
            strict: self.ctx.strict,
            eager: false,
            simple: true,
            param_exprs: false,
            uses_args: false,
            uses_this: false,
            has_eval: false,
            self_name: false,
            start,
            head: start,
            end: start,
            length: 0,
            params: List { start: 0, len: 0 },
            body: List { start: 0, len: 0 },
            expr: 0,
            param_scope: 0,
            body_scope: 0,
        }
    }

    /// `function` lub `async function`, deklaracja albo wyrażenie.
    fn parse_function(&mut self, decl: bool, default: bool) -> PResult<(u32, PropKey, u32)> {
        let start = self.tok.start;
        let eager = self.pife == start && !decl;
        let is_async = self.tok.is(atoms::async_);
        if is_async {
            self.skip()?;
        }
        self.expect(Tok::Function)?;
        let is_gen = self.eat(Tok::Star)?;
        let mut name = PropKey::NONE;
        let name_pos = self.tok.start;
        if self.tok.kind != Tok::LParen {
            let saved = self.ctx;
            if !decl {
                // Nazwa wyrażenia podlega regułom samej funkcji.
                self.ctx.is_async = is_async;
                self.ctx.is_gen = is_gen;
                self.ctx.static_block = false;
            }
            name = self.binding_name()?;
            self.ctx = saved;
        } else if decl && !default {
            return self.unexpected();
        }
        let f = Func {
            is_async,
            is_gen,
            eager,
            self_name: !decl && name != PropKey::NONE,
            ..self.new_func(FnKind::Normal, name, start)
        };
        Ok((self.function_rest(f)?, name, name_pos))
    }

    /// An arrow function whose parameters, `items` from `from`, were already read as expressions.
    fn arrow(&mut self, from: usize, start: u32, is_async: bool, mark: Mark, refs: usize) -> PResult<NodeId> {
        if self.tok.nl {
            return self.unexpected();
        }
        if self.last_await > start || is_async && self.await_name > start {
            return self.error_at("Illegal await or yield expression in formal parameters of arrow function", self.last_await);
        }
        let mut f = Func {
            is_async,
            eager: self.pife == start,
            ..self.new_func(FnKind::Arrow, PropKey::NONE, start)
        };
        let saved = self.ctx;
        f.param_scope = self.open(ScopeKind::Params);
        self.ast.scopes[f.param_scope as usize].refs = refs as u32;
        if is_async {
            self.ctx.is_async = true;
        }
        let mut open = true;
        for i in from..self.items.len() {
            let p = self.items[i];
            self.to_pattern(p, Some(DeclKind::Param))?;
            open &= !matches!(self.ast.nodes[p as usize], Node::Default { .. } | Node::Rest(_));
            f.length += open as u32;
        }
        self.cover_err = NO_POS;
        f.params = self.list(from);
        self.arrow_body(f, mark, saved)
    }
    fn arrow_body(&mut self, f: Func, mark: Mark, saved: Ctx) -> PResult<NodeId> {
        self.expect(Tok::Arrow)?;
        self.ctx = Ctx {
            strict: saved.strict,
            is_async: f.is_async,
            is_gen: false,
            super_prop: saved.super_prop,
            super_call: saved.super_call,
            new_target: saved.new_target,
            no_args: saved.no_args,
            arrow: true,
            can_return: true,
            ..Ctx::default()
        };
        let start = f.start;
        let i = self.body(f, mark, saved)?;
        Ok(self.add(Node::Function(i), start))
    }
    /// Ponowne parsowanie strzałki: wiadomo, że to ona, więc parametry czytamy wprost.
    fn arrow_direct(&mut self, f: Func) -> PResult<u32> {
        let mark = self.ast.mark();
        let start = self.tok.start;
        let mut f = Func { eager: true, start, length: 0, ..f };
        if f.is_async {
            self.skip()?;
        }
        f.param_scope = self.open(ScopeKind::Params);
        let from = self.items.len();
        if self.eat(Tok::LParen)? {
            while self.tok.kind != Tok::RParen {
                let pos = self.tok.start;
                if self.eat(Tok::Ellipsis)? {
                    let t = self.binding_target(DeclKind::Param)?;
                    let n = self.add(Node::Rest(t), pos);
                    self.items.push(n);
                } else {
                    let n = self.binding_element(DeclKind::Param)?;
                    self.items.push(n);
                }
                if self.tok.kind != Tok::RParen {
                    self.expect(Tok::Comma)?;
                }
            }
            self.skip()?;
        } else {
            let n = self.binding_target(DeclKind::Param)?;
            self.items.push(n);
        }
        f.params = self.list(from);
        let saved = self.ctx;
        let n = self.arrow_body(f, mark, saved)?;
        match self.ast.nodes[n as usize] {
            Node::Function(i) => Ok(i),
            _ => self.unexpected(),
        }
    }

    fn directives(&mut self, f: Option<&Func>) -> PResult<()> {
        let mut octal = None;
        // Dyrektywy parsujemy jak zwykłe wyrażenia; tu tylko podglądamy ich treść.
        let (pos, tok, prev) = (self.lx.pos, self.tok, self.prev_end);
        while self.tok.kind == Tok::Str {
            let t = self.advance()?;
            if t.legacy_octal {
                octal = Some(t.start);
            }
            let ends = self.tok.kind == Tok::Semi
                || self.tok.kind == Tok::RBrace
                || self.tok.kind == Tok::Eof
                || self.tok.nl && !matches!(self.tok.kind, k if continues_expr(k));
            if !ends {
                break;
            }
            let text = &self.lx.src[t.start as usize + 1..t.end as usize - 1];
            if text == b"use strict" {
                if f.is_some_and(|f| !f.simple) {
                    return self.error_at(
                        "Illegal 'use strict' directive in function with non-simple parameter list",
                        t.start,
                    );
                }
                self.ctx.strict = true;
            }
            self.eat(Tok::Semi)?;
        }
        if self.ctx.strict
            && let Some(p) = octal
        {
            return self.error_at("Octal escape sequences are not allowed in strict mode.", p);
        }
        self.lx.pos = pos;
        self.tok = tok;
        self.prev_end = prev;
        Ok(())
    }

    // ----- nazwy i wzorce -----

    fn check_name(&self, t: &Token) -> PResult<PropKey> {
        let a = t.atom;
        if t.kind != Tok::Ident {
            return self.unexpected();
        }
        let c = &self.ctx;
        let bad = a == atoms::await_ && (c.is_async || self.is_module || c.static_block)
            || a == atoms::yield_ && (c.is_gen || c.strict)
            || c.strict && is_strict_reserved(a);
        if bad {
            return self.error_at("Unexpected reserved word", t.start);
        }
        if a == atoms::arguments && c.no_args {
            return self.error_at("'arguments' is not allowed in class field initializer or static initialization block", t.start);
        }
        Ok(a)
    }
    /// Etykieta nie jest użyciem zmiennej, więc `arguments` jest zawsze dozwolone.
    fn label_name(&self) -> PResult<PropKey> {
        if self.tok.is(atoms::arguments) { Ok(atoms::arguments) } else { self.check_name(&self.tok) }
    }
    fn binding_name(&mut self) -> PResult<PropKey> {
        let a = self.check_name(&self.tok)?;
        if self.ctx.strict && (a == atoms::eval || a == atoms::arguments) {
            return self.error("Unexpected eval or arguments in strict mode");
        }
        self.skip()?;
        Ok(a)
    }
    fn declare_binding(&mut self, name: PropKey, kind: DeclKind, pos: u32) -> PResult<()> {
        if name == atoms::let_ && kind.is_lexical() {
            return self.error_at("let is disallowed as a lexically bound name", pos);
        }
        self.declare(name, kind, pos)
    }
    fn binding_target(&mut self, kind: DeclKind) -> PResult<NodeId> {
        self.guard()?;
        let pos = self.tok.start;
        match self.tok.kind {
            Tok::LBracket => {
                self.skip()?;
                let from = self.items.len();
                loop {
                    let pos = self.tok.start;
                    match self.tok.kind {
                        Tok::RBracket => break,
                        Tok::Comma => {
                            self.skip()?;
                            let n = self.add(Node::Elision, pos);
                            self.items.push(n);
                            continue;
                        }
                        Tok::Ellipsis => {
                            self.skip()?;
                            let t = self.binding_target(kind)?;
                            let n = self.add(Node::Rest(t), pos);
                            self.items.push(n);
                            break;
                        }
                        _ => {
                            let n = self.binding_element(kind)?;
                            self.items.push(n);
                        }
                    }
                    if self.tok.kind != Tok::RBracket {
                        self.expect(Tok::Comma)?;
                    }
                }
                self.expect(Tok::RBracket)?;
                let l = self.list(from);
                Ok(self.add(Node::ArrayPat(l), pos))
            }
            Tok::LBrace => {
                self.skip()?;
                let from = self.items.len();
                while self.tok.kind != Tok::RBrace {
                    let pos = self.tok.start;
                    if self.eat(Tok::Ellipsis)? {
                        let npos = self.tok.start;
                        let name = self.binding_name()?;
                        self.declare_binding(name, kind, npos)?;
                        let t = self.add(Node::Ident(name), npos);
                        let n = self.add(Node::Rest(t), pos);
                        self.items.push(n);
                        break;
                    }
                    let first = self.tok;
                    let (key, computed) = self.prop_name()?;
                    let shorthand = !computed && first.kind == Tok::Ident && self.tok.kind != Tok::Colon;
                    let value = if shorthand {
                        let name = self.check_name(&first)?;
                        if self.ctx.strict && (name == atoms::eval || name == atoms::arguments) {
                            return self.error_at("Unexpected eval or arguments in strict mode", pos);
                        }
                        self.declare_binding(name, kind, pos)?;
                        let t = self.add(Node::Ident(name), pos);
                        self.default_value(t, pos)?
                    } else {
                        self.expect(Tok::Colon)?;
                        self.binding_element(kind)?
                    };
                    let n = self.add(Node::Prop { kind: PropKind::Init, computed, shorthand, key, value }, pos);
                    self.items.push(n);
                    if self.tok.kind != Tok::RBrace {
                        self.expect(Tok::Comma)?;
                    }
                }
                self.expect(Tok::RBrace)?;
                let l = self.list(from);
                Ok(self.add(Node::ObjectPat(l), pos))
            }
            _ => {
                let name = self.binding_name()?;
                self.declare_binding(name, kind, pos)?;
                Ok(self.add(Node::Ident(name), pos))
            }
        }
    }
    fn default_value(&mut self, target: NodeId, pos: u32) -> PResult<NodeId> {
        if !self.eat(Tok::Assign)? {
            return Ok(target);
        }
        let no_in = std::mem::replace(&mut self.ctx.no_in, false);
        let value = self.assign()?;
        self.ctx.no_in = no_in;
        Ok(self.add(Node::Default { target, value }, pos))
    }
    fn binding_element(&mut self, kind: DeclKind) -> PResult<NodeId> {
        let pos = self.tok.start;
        let before = self.stack.last().map_or(0, |&s| self.ast.scopes[s as usize].decls.len());
        let t = self.binding_target(kind)?;
        let r = self.default_value(t, pos)?;
        self.set_decl_pos(before);
        Ok(r)
    }

    /// Zamienia sparsowane wyrażenie na cel przypisania. `bind` to rodzaj
    /// deklaracji przy parametrach strzałki.
    fn to_pattern(&mut self, n: NodeId, bind: Option<DeclKind>) -> PResult<()> {
        self.guard()?;
        let pos = self.ast.pos[n as usize];
        let node = self.ast.nodes[n as usize];
        let bad = |s: &Self| s.error_at("Invalid destructuring assignment target", pos);
        match node {
            Node::Ident(name) => {
                if self.ctx.strict && (name == atoms::eval || name == atoms::arguments) {
                    return self.error_at("Unexpected eval or arguments in strict mode", pos);
                }
                if let Some(k) = bind {
                    if name == atoms::await_ && (self.ctx.is_async || self.ctx.static_block)
                        || name == atoms::yield_ && self.ctx.is_gen
                    {
                        return self.error_at("Unexpected reserved word", pos);
                    }
                    self.declare(name, k, pos)?;
                }
                Ok(())
            }
            Node::Member { opt: false, .. }
            | Node::Index { opt: false, .. }
            | Node::Private { opt: false, .. }
            | Node::SuperMember(_)
            | Node::SuperIndex(_)
                if bind.is_none() =>
            {
                Ok(())
            }
            Node::Paren(x) if bind.is_none() => match self.ast.nodes[x as usize] {
                Node::ArrayPat(_) | Node::ObjectPat(_) | Node::Array { .. } | Node::Object(_) => bad(self),
                _ => self.simple_target(x, false),
            },
            Node::Assign { op: Tok::Assign, target, value } => {
                if matches!(self.ast.nodes[target as usize], Node::Paren(_)) && bind.is_some() {
                    return bad(self);
                }
                self.to_pattern(target, bind)?;
                self.ast.nodes[n as usize] = Node::Default { target, value };
                Ok(())
            }
            Node::Default { target, .. } => self.to_pattern(target, bind),
            Node::Array { rest_comma, items } => {
                if rest_comma {
                    return self.error_at("Rest element must be last element", pos);
                }
                for i in 0..items.len {
                    let x = self.ast.lists[(items.start + i) as usize];
                    match self.ast.nodes[x as usize] {
                        Node::Spread(t) => {
                            if i + 1 != items.len {
                                return self.error_at("Rest element must be last element", pos);
                            }
                            if matches!(self.ast.nodes[t as usize], Node::Assign { .. } | Node::Default { .. }) {
                                return bad(self);
                            }
                            self.to_pattern(t, bind)?;
                            self.ast.nodes[x as usize] = Node::Rest(t);
                        }
                        Node::Elision => {}
                        _ => self.to_pattern(x, bind)?,
                    }
                }
                self.ast.nodes[n as usize] = Node::ArrayPat(items);
                Ok(())
            }
            Node::Object(items) => {
                for i in 0..items.len {
                    let x = self.ast.lists[(items.start + i) as usize];
                    match self.ast.nodes[x as usize] {
                        Node::Spread(t) => {
                            if i + 1 != items.len || self.rest_commas.contains(&self.ast.pos[x as usize]) {
                                return self.error_at("Rest element must be last element", pos);
                            }
                            match self.ast.nodes[t as usize] {
                                Node::Ident(_) => self.to_pattern(t, bind)?,
                                _ if bind.is_none() => self.simple_target(t, false)?,
                                _ => return bad(self),
                            }
                            self.ast.nodes[x as usize] = Node::Rest(t);
                        }
                        Node::Prop { kind: PropKind::Init, value, .. } => self.to_pattern(value, bind)?,
                        _ => return bad(self),
                    }
                }
                self.ast.nodes[n as usize] = Node::ObjectPat(items);
                Ok(())
            }
            // Wcześniej przekształcone przez zagnieżdżone `=`.
            Node::ArrayPat(items) | Node::ObjectPat(items) => {
                if bind.is_none() {
                    return Ok(());
                }
                for i in 0..items.len {
                    let x = self.ast.lists[(items.start + i) as usize];
                    match self.ast.nodes[x as usize] {
                        Node::Elision => {}
                        Node::Rest(t) => self.to_pattern(t, bind)?,
                        Node::Prop { value, .. } => self.to_pattern(value, bind)?,
                        _ => self.to_pattern(x, bind)?,
                    }
                }
                Ok(())
            }
            Node::Spread(t) if bind.is_some() => {
                if matches!(self.ast.nodes[t as usize], Node::Assign { .. }) {
                    return bad(self);
                }
                self.to_pattern(t, bind)?;
                self.ast.nodes[n as usize] = Node::Rest(t);
                Ok(())
            }
            _ => bad(self),
        }
    }
    /// Cel `x++`, `x += 1` i podobnych.
    fn simple_target(&mut self, n: NodeId, web_call: bool) -> PResult<()> {
        match self.ast.nodes[n as usize] {
            Node::Paren(x) => self.simple_target(x, web_call),
            Node::Ident(name) if self.ctx.strict && (name == atoms::eval || name == atoms::arguments) => {
                self.error_at("Unexpected eval or arguments in strict mode", self.ast.pos[n as usize])
            }
            Node::Ident(_)
            | Node::Member { opt: false, .. }
            | Node::Index { opt: false, .. }
            | Node::Private { opt: false, .. }
            | Node::SuperMember(_)
            | Node::SuperIndex(_) => Ok(()),
            // Stare strony: `f() = 1` to błąd dopiero w czasie wykonania.
            Node::Call { opt: false, .. } if web_call && !self.ctx.strict => Ok(()),
            _ => self.error_at("Invalid left-hand side in assignment", self.ast.pos[n as usize]),
        }
    }

    // ----- wyrażenia -----

    fn expression(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        let first = self.assign()?;
        if self.tok.kind != Tok::Comma {
            return Ok(first);
        }
        let from = self.items.len();
        self.items.push(first);
        while self.eat(Tok::Comma)? {
            let n = self.assign()?;
            self.items.push(n);
        }
        let l = self.list(from);
        Ok(self.add(Node::Seq(l), pos))
    }
    /// Wyrażenie w nawiasach lub klamrach: `in` znów jest operatorem.
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        let no_in = std::mem::replace(&mut self.ctx.no_in, false);
        let r = f(self);
        self.ctx.no_in = no_in;
        r
    }
    fn assign(&mut self) -> PResult<NodeId> {
        let saved = std::mem::replace(&mut self.cover_err, NO_POS);
        let n = self.assign_cover()?;
        if self.cover_err != NO_POS {
            return self.error_at("Invalid shorthand property initializer", self.cover_err);
        }
        self.cover_err = saved;
        Ok(n)
    }
    /// Wyrażenie, które może się jeszcze okazać wzorcem: błędy odkłada `cover_err`.
    fn assign_cover(&mut self) -> PResult<NodeId> {
        // Odłożony błąd wcześniejszego elementu nie może zepsuć następnego: `({ a = 1, ...b } = c)`.
        let earlier = std::mem::replace(&mut self.cover_err, NO_POS);
        let n = self.assign_or_pattern()?;
        if earlier != NO_POS {
            self.cover_err = earlier;
        }
        Ok(n)
    }
    fn assign_or_pattern(&mut self) -> PResult<NodeId> {
        self.guard()?;
        let start = self.tok.start;
        if let Some(known) = self.known
            && self.pife != start
            && let Some(&i) = known.get(start)
            && i.flags & F_ARROW != 0
        {
            let f = self.new_func(FnKind::Arrow, PropKey::NONE, start);
            let i = self.skip_function(f, i, known)?;
            return Ok(self.add(Node::Function(i), start));
        }
        if self.tok.is(atoms::yield_) && self.ctx.is_gen {
            return self.yield_expr();
        }
        let (mark, refs) = (self.ast.mark(), self.refs.len());
        let first = self.tok;
        let lhs = self.conditional()?;
        let k = self.tok.kind;
        if k == Tok::Arrow && first.kind == Tok::Ident && self.prev_end == first.end {
            let from = self.items.len();
            self.items.push(lhs);
            return self.arrow(from, start, false, mark, refs);
        }
        let is_lit = matches!(self.ast.nodes[lhs as usize], Node::Array { .. } | Node::Object(_));
        if !is_lit && self.cover_err != NO_POS {
            return self.error_at("Invalid shorthand property initializer", self.cover_err);
        }
        if (k as u8) < Tok::Assign as u8 || k as u8 > Tok::CoalesceAssign as u8 {
            return Ok(lhs);
        }
        if k == Tok::Assign && is_lit {
            self.to_pattern(lhs, None)?;
            self.cover_err = NO_POS;
        } else {
            let logical = matches!(k, Tok::LogAndAssign | Tok::LogOrAssign | Tok::CoalesceAssign);
            self.simple_target(lhs, !logical)?;
        }
        self.skip()?;
        let value = self.assign()?;
        Ok(self.add(Node::Assign { op: k, target: lhs, value }, start))
    }
    fn yield_expr(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        if self.ctx.in_params {
            return self.error("Yield expression not allowed in formal parameter");
        }
        self.last_await = pos + 1;
        self.skip()?;
        let mut delegate = false;
        let mut arg = 0;
        if !self.tok.nl {
            delegate = self.eat(Tok::Star)?;
            let ends = matches!(
                self.tok.kind,
                Tok::RParen | Tok::RBracket | Tok::RBrace | Tok::Comma | Tok::Semi | Tok::Colon | Tok::Eof | Tok::In
            ) || self.tok.is(atoms::of) && self.ctx.no_in;
            if delegate || !ends {
                arg = self.assign()?;
            }
        }
        Ok(self.add(Node::Yield { delegate, arg }, pos))
    }
    fn conditional(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        let test = self.binary(0)?;
        if self.tok.kind != Tok::Question {
            return Ok(test);
        }
        self.skip()?;
        let yes = self.nested(|p| p.assign())?;
        self.expect(Tok::Colon)?;
        let no = self.assign()?;
        Ok(self.add(Node::Cond { test, yes, no }, pos))
    }
    fn precedence(&self) -> u8 {
        use Tok::*;
        match self.tok.kind {
            Coalesce => 1,
            LogOr => 2,
            LogAnd => 3,
            BitOr => 4,
            BitXor => 5,
            BitAnd => 6,
            Eq | Ne | StrictEq | StrictNe => 7,
            Lt | Gt | Le | Ge | Instanceof => 8,
            In if !self.ctx.no_in => 8,
            Shl | Sar | Shr => 9,
            Plus | Minus => 10,
            Star | Slash | Percent => 11,
            Exp => 12,
            _ => 0,
        }
    }
    fn binary(&mut self, min: u8) -> PResult<NodeId> {
        let pos = self.tok.start;
        let mut l;
        if self.tok.kind == Tok::PrivateName {
            let name = self.advance()?.atom;
            if self.tok.kind != Tok::In || self.ctx.no_in || min >= 8 {
                return self.unexpected();
            }
            self.skip()?;
            self.use_name(name, pos);
            let rpos = self.tok.start;
            let right = self.binary(8)?;
            if matches!(self.ast.nodes[right as usize], Node::Function(f) if self.ast.funcs[f as usize].kind == FnKind::Arrow) {
                return self.error_at("Malformed arrow function parameter list", rpos);
            }
            l = self.add(Node::PrivateIn { name, right }, pos);
        } else {
            l = self.unary()?;
        }
        // Mieszanie `??` z `||` i `&&` bez nawiasów jest błędem.
        let mut seen = 0;
        loop {
            let prec = self.precedence();
            if prec <= min {
                return Ok(l);
            }
            let op = self.advance()?.kind;
            let r = if op == Tok::Exp { self.binary(prec - 1)? } else { self.binary(prec)? };
            let kind = match op {
                Tok::Coalesce => 1,
                Tok::LogOr | Tok::LogAnd => 2,
                _ => 0,
            };
            let inner = |n: NodeId| match self.ast.nodes[n as usize] {
                Node::Binary { op: Tok::Coalesce, .. } => 1,
                Node::Binary { op: Tok::LogOr | Tok::LogAnd, .. } => 2,
                _ => 0,
            };
            if kind != 0 {
                seen |= kind | inner(l) | inner(r);
                if seen == 3 {
                    return self.unexpected();
                }
            }
            l = self.add(Node::Binary { op, l, r }, pos);
        }
    }
    fn unary(&mut self) -> PResult<NodeId> {
        self.guard()?;
        let pos = self.tok.start;
        let op = self.tok.kind;
        match op {
            Tok::Not | Tok::Tilde | Tok::Plus | Tok::Minus | Tok::Typeof | Tok::Void | Tok::Delete => {
                self.skip()?;
                if op == Tok::Not {
                    self.pife = self.tok.start;
                }
                let arg = self.unary()?;
                if op == Tok::Delete {
                    let mut x = arg;
                    while let Node::Paren(y) = self.ast.nodes[x as usize] {
                        x = y;
                    }
                    match self.ast.nodes[x as usize] {
                        Node::Ident(_) if self.ctx.strict => {
                            return self.error_at("Delete of an unqualified identifier in strict mode.", pos);
                        }
                        Node::Private { .. } => return self.error_at("Private fields can not be deleted", pos),
                        Node::OptChain(c) if matches!(self.ast.nodes[c as usize], Node::Private { .. }) => {
                            return self.error_at("Private fields can not be deleted", pos);
                        }
                        _ => {}
                    }
                }
                if self.tok.kind == Tok::Exp {
                    return self.error("Unary operator used immediately before exponentiation expression. Parenthesis must be used to disambiguate operator precedence");
                }
                Ok(self.add(Node::Unary { op, arg }, pos))
            }
            Tok::Inc | Tok::Dec => {
                self.skip()?;
                let arg = self.unary()?;
                self.simple_target(arg, true)?;
                Ok(self.add(Node::Update { op, prefix: true, arg }, pos))
            }
            Tok::Ident if self.tok.is(atoms::await_) && self.can_await() => {
                if self.ctx.in_params {
                    return self.error("Illegal await-expression in formal parameters of async function");
                }
                if let Some(m) = &mut self.module
                    && self.stack.iter().all(|&s| self.ast.scopes[s as usize].kind != ScopeKind::Body)
                {
                    m.has_await = true;
                }
                self.last_await = pos + 1;
                self.skip()?;
                let arg = self.unary()?;
                if self.tok.kind == Tok::Exp {
                    return self.unexpected();
                }
                Ok(self.add(Node::Await(arg), pos))
            }
            _ => {
                let n = self.left_hand_side()?;
                if matches!(self.tok.kind, Tok::Inc | Tok::Dec) && !self.tok.nl {
                    self.simple_target(n, true)?;
                    let op = self.advance()?.kind;
                    return Ok(self.add(Node::Update { op, prefix: false, arg: n }, pos));
                }
                Ok(n)
            }
        }
    }
    fn can_await(&self) -> bool {
        self.ctx.is_async && !self.ctx.static_block
    }

    fn arguments(&mut self) -> PResult<List> {
        self.expect(Tok::LParen)?;
        let from = self.items.len();
        self.nested(|p| {
            while p.tok.kind != Tok::RParen {
                let pos = p.tok.start;
                if p.eat(Tok::Ellipsis)? {
                    let a = p.assign()?;
                    let n = p.add(Node::Spread(a), pos);
                    p.items.push(n);
                } else {
                    let n = p.assign()?;
                    p.items.push(n);
                }
                if p.tok.kind != Tok::RParen {
                    p.expect(Tok::Comma)?;
                }
            }
            Ok(())
        })?;
        self.expect(Tok::RParen)?;
        Ok(self.list(from))
    }

    fn left_hand_side(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        let (mark, refs) = (self.ast.mark(), self.refs.len());
        let mut n = match self.tok.kind {
            Tok::New => self.new_expr()?,
            Tok::Super => self.super_expr()?,
            Tok::Import => self.import_expr()?,
            // `async x => ...` i `async (...) => ...`
            Tok::Ident if self.tok.is(atoms::async_) => {
                let next = self.peek();
                if next.nl {
                    self.primary()?
                } else if next.kind == Tok::Ident && !(next.is(atoms::of) && self.ctx.no_in && !self.after_next(Tok::Arrow)) {
                    self.skip()?;
                    let t = self.tok;
                    if t.is(atoms::await_) {
                        return self.unexpected();
                    }
                    let name = self.check_name(&t)?;
                    self.skip()?;
                    if self.tok.kind != Tok::Arrow {
                        return self.unexpected();
                    }
                    let id = self.add(Node::Ident(name), t.start);
                    let from = self.items.len();
                    self.items.push(id);
                    return self.arrow(from, pos, true, mark, refs);
                } else if next.kind == Tok::LParen {
                    self.skip()?;
                    match self.async_call(pos, mark, refs)? {
                        (n, true) => return Ok(n),
                        (n, false) => n,
                    }
                } else {
                    self.primary()?
                }
            }
            _ => self.primary()?,
        };
        // Strzałka to całe wyrażenie, nie da się jej wywołać bez nawiasów.
        if let Node::Function(f) = self.ast.nodes[n as usize]
            && self.ast.funcs[f as usize].kind == FnKind::Arrow
        {
            return Ok(n);
        }
        let mut chain = false;
        loop {
            let opt = self.tok.kind == Tok::OptDot;
            if opt {
                self.skip()?;
                chain = true;
            }
            n = match self.tok.kind {
                Tok::Dot if !opt => {
                    self.skip()?;
                    self.member(n, false, pos)?
                }
                Tok::LBracket => {
                    self.skip()?;
                    let idx = self.nested(|p| p.expression())?;
                    self.expect(Tok::RBracket)?;
                    self.index(opt, n, idx, pos)
                }
                Tok::LParen => {
                    let at = self.tok.start;
                    if !opt && matches!(self.ast.nodes[n as usize], Node::Ident(a) if a == atoms::eval) {
                        self.mark_eval();
                    }
                    let args = self.arguments()?;
                    self.add(Node::Call { opt, callee: n, args }, at)
                }
                Tok::Template => {
                    if chain {
                        return self.error("Invalid tagged template on optional chain");
                    }
                    let tmpl = self.template(true)?;
                    self.add(Node::Tagged { tag: n, tmpl }, pos)
                }
                _ if opt => self.member(n, true, pos)?,
                _ => break,
            };
        }
        if chain {
            n = self.add(Node::OptChain(n), pos);
        }
        Ok(n)
    }
    /// Bezpośrednie `eval(...)` widzi wszystkie zmienne, więc wszystkie muszą
    /// trafić do środowisk.
    fn mark_eval(&mut self) {
        if let Some(&s) = self.stack.last() {
            self.ast.scopes[s as usize].eval = true;
        }
    }
    /// `x[idx]`. A text known in advance is a name like the one after a dot, and only those have a cache. A text that can be a
    /// number isn't one: typed arrays have nothing under `"-0"` or `"1.5"`, whatever their prototypes say.
    fn index(&mut self, opt: bool, obj: NodeId, idx: NodeId, pos: u32) -> NodeId {
        if let Node::Str { start, end } = self.ast.nodes[idx as usize] {
            let s = cook(&self.lx.src[start as usize..end as usize]);
            let v = s.view();
            let number = v.len() > 0 && matches!(v.at(0), 0x2D | 0x30..=0x39) || matches!(v, View::L(b"NaN" | b"Infinity"));
            if !number {
                let id = self.heap.intern(v);
                let name = self.heap.key_of(id);
                return self.add(Node::Member { opt, obj, name }, pos);
            }
        }
        self.add(Node::Index { opt, obj, idx }, pos)
    }
    /// The name after a dot.
    fn member(&mut self, obj: NodeId, opt: bool, pos: u32) -> PResult<NodeId> {
        let t = self.tok;
        if t.kind == Tok::PrivateName {
            self.skip()?;
            self.use_name(t.atom, t.start);
            return Ok(self.add(Node::Private { opt, obj, name: t.atom }, pos));
        }
        if t.atom == PropKey::NONE {
            return self.unexpected();
        }
        self.skip()?;
        // Pozycją dostępu jest nazwa: tak błędy wskazują właściwe miejsce łańcucha.
        Ok(self.add(Node::Member { opt, obj, name: t.atom }, t.start))
    }
    /// `async(...)`: wywołanie albo strzałka (wtedy `true`).
    fn async_call(&mut self, pos: u32, mark: Mark, refs: usize) -> PResult<(NodeId, bool)> {
        let at = self.tok.start;
        let saved = std::mem::replace(&mut self.cover_err, NO_POS);
        // Gdyby to było wywołanie, `async` jest zwykłą nazwą.
        self.expect(Tok::LParen)?;
        let from = self.items.len();
        let mut rest_last = true;
        self.nested(|p| {
            while p.tok.kind != Tok::RParen {
                let pos = p.tok.start;
                if p.eat(Tok::Ellipsis)? {
                    let a = p.assign_cover()?;
                    let n = p.add(Node::Spread(a), pos);
                    p.items.push(n);
                    rest_last = p.tok.kind == Tok::RParen;
                } else {
                    let n = p.assign_cover()?;
                    p.items.push(n);
                }
                if p.tok.kind != Tok::RParen {
                    p.expect(Tok::Comma)?;
                }
            }
            Ok(())
        })?;
        self.expect(Tok::RParen)?;
        if self.tok.kind == Tok::Arrow {
            if !rest_last {
                return self.error("Rest parameter must be last formal parameter");
            }
            self.cover_err = saved;
            return Ok((self.arrow(from, pos, true, mark, refs)?, true));
        }
        if self.cover_err != NO_POS {
            return self.error_at("Invalid shorthand property initializer", self.cover_err);
        }
        self.cover_err = saved;
        self.use_name(atoms::async_, pos);
        // Rodzic musi powstać po dzieciach, ale nazwa nie ma skutków ubocznych.
        let callee = self.add(Node::Ident(atoms::async_), pos);
        let args = self.list(from);
        Ok((self.add(Node::Call { opt: false, callee, args }, at), false))
    }
    fn new_expr(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        self.guard()?;
        self.skip()?;
        if self.eat(Tok::Dot)? {
            if !self.tok.is(atoms::target) {
                return self.unexpected();
            }
            if !self.ctx.new_target {
                return self.error("new.target expression is not allowed here");
            }
            self.skip()?;
            self.use_name(atoms::new_target, pos);
            return Ok(self.add(Node::NewTarget, pos));
        }
        let at = self.tok.start;
        let mut callee = match self.tok.kind {
            Tok::New => self.new_expr()?,
            Tok::Super => self.super_expr()?,
            Tok::Import => {
                let n = self.import_expr()?;
                if matches!(self.ast.nodes[n as usize], Node::ImportCall { .. }) {
                    return self.error_at("Cannot use new with import", at);
                }
                n
            }
            _ => self.primary()?,
        };
        if let Node::Function(f) = self.ast.nodes[callee as usize]
            && self.ast.funcs[f as usize].kind == FnKind::Arrow
        {
            return self.unexpected();
        }
        loop {
            callee = match self.tok.kind {
                Tok::Dot => {
                    self.skip()?;
                    self.member(callee, false, at)?
                }
                Tok::LBracket => {
                    self.skip()?;
                    let idx = self.nested(|p| p.expression())?;
                    self.expect(Tok::RBracket)?;
                    self.index(false, callee, idx, at)
                }
                Tok::Template => {
                    let tmpl = self.template(true)?;
                    self.add(Node::Tagged { tag: callee, tmpl }, at)
                }
                Tok::OptDot => return self.error("Invalid optional chain from new expression"),
                _ => break,
            };
        }
        let args =
            if self.tok.kind == Tok::LParen { self.arguments()? } else { List { start: 0, len: 0 } };
        Ok(self.add(Node::New { callee, args }, pos))
    }
    fn super_expr(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        self.skip()?;
        match self.tok.kind {
            Tok::LParen if self.ctx.super_call => {
                for a in [atoms::this, atoms::new_target, atoms::active_fn] {
                    self.use_name(a, pos);
                }
                let args = self.arguments()?;
                Ok(self.add(Node::SuperCall(args), pos))
            }
            Tok::Dot if self.ctx.super_prop => {
                self.use_name(atoms::this, pos);
                self.skip()?;
                if self.tok.atom == PropKey::NONE || self.tok.kind == Tok::PrivateName {
                    return self.unexpected();
                }
                let name = self.advance()?.atom;
                Ok(self.add(Node::SuperMember(name), pos))
            }
            Tok::LBracket if self.ctx.super_prop => {
                self.use_name(atoms::this, pos);
                self.skip()?;
                let i = self.nested(|p| p.expression())?;
                self.expect(Tok::RBracket)?;
                Ok(self.add(Node::SuperIndex(i), pos))
            }
            _ => self.error_at("'super' keyword unexpected here", pos),
        }
    }
    fn import_expr(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        self.skip()?;
        if self.eat(Tok::Dot)? {
            if !self.tok.is(atoms::meta) || !self.is_module {
                return self.error("Cannot use 'import.meta' outside a module");
            }
            self.skip()?;
            return Ok(self.add(Node::ImportMeta, pos));
        }
        self.expect(Tok::LParen)?;
        let (spec, opts) = self.nested(|p| {
            let spec = p.assign()?;
            let mut opts = 0;
            if p.eat(Tok::Comma)? && p.tok.kind != Tok::RParen {
                opts = p.assign()?;
                p.eat(Tok::Comma)?;
            }
            Ok((spec, opts))
        })?;
        self.expect(Tok::RParen)?;
        Ok(self.add(Node::ImportCall { spec, opts }, pos))
    }

    fn template(&mut self, tagged: bool) -> PResult<NodeId> {
        let pos = self.tok.start;
        let mut parts = Vec::new();
        let first = self.items.len();
        let mut t = self.tok;
        let mut from = t.start + 1;
        loop {
            if t.bad_escape && !tagged {
                return self.error_at("Invalid escape sequence in template", t.start);
            }
            let end = t.end - if t.tail { 1 } else { 2 };
            parts.push(self.add(Node::TemplatePart { bad: t.bad_escape, start: from, end }, from));
            if t.tail {
                self.tok = t;
                self.skip()?;
                break;
            }
            self.tok = t;
            self.skip()?;
            let n = self.nested(|p| p.expression())?;
            self.items.push(n);
            if self.tok.kind != Tok::RBrace {
                return self.unexpected();
            }
            // Za `}` lekser ma czytać dalszy ciąg szablonu, a nie zwykły token.
            from = self.tok.end;
            self.lx.pos = self.tok.end as usize;
            t = Token { bad_escape: false, escaped: false, tail: false, ..self.tok };
            self.lx.template(&mut t)?;
        }
        let n = (self.items.len() - first) as u32;
        parts.extend(self.items.drain(first..));
        let l = self.ast.list(&parts);
        Ok(self.add(Node::Template { start: l.start, n }, pos))
    }

    fn primary(&mut self) -> PResult<NodeId> {
        let t = self.tok;
        let pos = t.start;
        let node = match t.kind {
            Tok::Ident => {
                if t.is(atoms::async_) {
                    let next = self.peek();
                    if next.kind == Tok::Function && !next.nl {
                        let (f, ..) = self.parse_function(false, false)?;
                        return Ok(self.add(Node::Function(f), pos));
                    }
                }
                let name = self.check_name(&t)?;
                self.use_name(name, pos);
                Node::Ident(name)
            }
            Tok::Num => {
                if t.legacy_octal && self.ctx.strict {
                    return self.error("Octal literals are not allowed in strict mode.");
                }
                Node::Num(t.num)
            }
            Tok::Str => {
                if t.legacy_octal && self.ctx.strict {
                    return self.error("Octal escape sequences are not allowed in strict mode.");
                }
                Node::Str { start: t.start + 1, end: t.end - 1 }
            }
            Tok::BigInt => Node::BigInt { start: t.start, end: t.end - 1 },
            Tok::This => {
                self.use_name(atoms::this, pos);
                Node::This
            }
            Tok::Null => Node::Null,
            Tok::True => Node::True,
            Tok::False => Node::False,
            Tok::Slash | Tok::DivAssign => {
                let (body, end) = self.lx.regex(pos as usize)?;
                if self.known.is_none() {
                    let pat = raw_text(&self.lx.src[pos as usize + 1..body]);
                    let flags = raw_text(&self.lx.src[body + 1..end]);
                    if let Err(e) = crate::regexp::check(pat.view(), flags.view()) {
                        return self.error_at(&e, pos);
                    }
                }
                self.tok.end = end as u32;
                Node::Regex { start: pos + 1, body: body as u32, end: end as u32 }
            }
            Tok::Template => return self.template(false),
            Tok::Function => {
                let (f, ..) = self.parse_function(false, false)?;
                return Ok(self.add(Node::Function(f), pos));
            }
            Tok::Class => {
                let (c, _) = self.class(false, false)?;
                return Ok(self.add(Node::Class(c), pos));
            }
            Tok::LParen => return self.paren(),
            Tok::LBracket | Tok::LBrace => match self.data(pos) {
                Some(end) => {
                    self.lx.pos = end;
                    self.tok.end = end as u32;
                    Node::Data { start: pos, end: end as u32 }
                }
                None if t.kind == Tok::LBrace => return self.object(),
                None => return self.array(),
            },
            _ => return self.unexpected(),
        };
        self.skip()?;
        Ok(self.add(node, pos))
    }

    /// The end of a literal of nothing but data that is worth keeping as text. Pages carry whole databases like that, and
    /// making each of their numbers a node, then an instruction and only then a value costs many times more than reading them once.
    fn data(&mut self, start: u32) -> Option<usize> {
        if start >= self.looked {
            // Code of a function may run many times, and then ready instructions win unless there would be very many.
            let least = if self.again { 4096 } else { 256 };
            self.long.clear();
            // What stopped this look would stop those that begin before it too, so nothing is looked at twice.
            let (Ok(at) | Err(at)) = crate::builtins::json::data_end(self.lx.src, start as usize, least, &mut self.long);
            self.looked = at as u32;
        }
        let i = self.long.binary_search_by_key(&start, |x| x.0).ok()?;
        Some(self.long[i].1 as usize)
    }

    fn paren(&mut self) -> PResult<NodeId> {
        let start = self.tok.start;
        let (mark, refs) = (self.ast.mark(), self.refs.len());
        let was_pife = self.pife == start;
        let saved = std::mem::replace(&mut self.cover_err, NO_POS);
        self.skip()?;
        self.pife = self.tok.start;
        let from = self.items.len();
        // Końcowy przecinek i reszta są dozwolone tylko w parametrach strzałki.
        let mut only_arrow = self.tok.kind == Tok::RParen;
        self.nested(|p| {
            while p.tok.kind != Tok::RParen {
                let pos = p.tok.start;
                if p.eat(Tok::Ellipsis)? {
                    let t = p.binding_target_expr()?;
                    let n = p.add(Node::Spread(t), pos);
                    p.items.push(n);
                    only_arrow = true;
                    if p.tok.kind != Tok::RParen {
                        return p.unexpected();
                    }
                    break;
                }
                let n = p.assign_cover()?;
                p.items.push(n);
                if p.tok.kind != Tok::RParen {
                    p.expect(Tok::Comma)?;
                    only_arrow |= p.tok.kind == Tok::RParen;
                }
            }
            Ok(())
        })?;
        self.expect(Tok::RParen)?;
        if self.tok.kind == Tok::Arrow && !self.tok.nl {
            self.cover_err = saved;
            self.pife = if was_pife { start } else { NO_POS };
            return self.arrow(from, start, false, mark, refs);
        }
        if only_arrow {
            return self.unexpected();
        }
        if self.cover_err != NO_POS {
            return self.error_at("Invalid shorthand property initializer", self.cover_err);
        }
        self.cover_err = saved;
        let inner = if let [one] = self.items[from..] {
            self.items.truncate(from);
            one
        } else {
            let l = self.list(from);
            self.add(Node::Seq(l), start)
        };
        Ok(self.add(Node::Paren(inner), start))
    }
    /// Cel po `...` w parametrach strzałki.
    fn binding_target_expr(&mut self) -> PResult<NodeId> {
        match self.tok.kind {
            Tok::LBracket => self.array(),
            Tok::LBrace => self.object(),
            _ => {
                let pos = self.tok.start;
                let name = self.binding_name()?;
                if name == atoms::await_ {
                    self.await_name = pos + 1;
                }
                Ok(self.add(Node::Ident(name), pos))
            }
        }
    }
    fn array(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        self.skip()?;
        let from = self.items.len();
        let mut rest_comma = false;
        self.nested(|p| {
            loop {
                let pos = p.tok.start;
                match p.tok.kind {
                    Tok::RBracket => return Ok(()),
                    Tok::Comma => {
                        p.skip()?;
                        let n = p.add(Node::Elision, pos);
                        p.items.push(n);
                        continue;
                    }
                    Tok::Ellipsis => {
                        p.skip()?;
                        let a = p.assign_cover()?;
                        let n = p.add(Node::Spread(a), pos);
                        p.items.push(n);
                        rest_comma |= p.tok.kind == Tok::Comma;
                    }
                    _ => {
                        let n = p.assign_cover()?;
                        p.items.push(n);
                    }
                }
                if p.tok.kind != Tok::RBracket {
                    p.expect(Tok::Comma)?;
                }
            }
        })?;
        self.expect(Tok::RBracket)?;
        let items = self.list(from);
        Ok(self.add(Node::Array { rest_comma, items }, pos))
    }

    /// Nazwa właściwości; drugi element mówi, czy jest obliczana w `[]`.
    fn prop_name(&mut self) -> PResult<(NodeId, bool)> {
        let t = self.tok;
        let node = match t.kind {
            Tok::LBracket => {
                self.skip()?;
                let n = self.nested(|p| p.assign())?;
                self.expect(Tok::RBracket)?;
                return Ok((n, true));
            }
            Tok::Str => {
                if t.legacy_octal && self.ctx.strict {
                    return self.error("Octal escape sequences are not allowed in strict mode.");
                }
                let s = cook(&self.lx.src[t.start as usize + 1..t.end as usize - 1]);
                let id = self.heap.intern(s.view());
                Node::Ident(self.heap.key_of(id))
            }
            Tok::Num => {
                if t.legacy_octal && self.ctx.strict {
                    return self.error("Octal literals are not allowed in strict mode.");
                }
                let s = crate::number::to_string(t.num);
                Node::Ident(self.heap.key(&s))
            }
            Tok::BigInt => {
                let b = parse_bigint(&self.lx.src[t.start as usize..t.end as usize - 1]);
                match b {
                    Some(b) => Node::Ident(self.heap.key(&b.to_string_radix(10))),
                    None => return self.error("Invalid BigInt syntax"),
                }
            }
            Tok::PrivateName => return self.unexpected(),
            _ if t.atom != PropKey::NONE => Node::Ident(t.atom),
            _ => return self.unexpected(),
        };
        self.skip()?;
        Ok((self.add(node, t.start), false))
    }

    fn object(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        self.skip()?;
        let from = self.items.len();
        let mut has_proto = false;
        self.nested(|p| {
            while p.tok.kind != Tok::RBrace {
                let pos = p.tok.start;
                if p.eat(Tok::Ellipsis)? {
                    let a = p.assign_cover()?;
                    let n = p.add(Node::Spread(a), pos);
                    p.items.push(n);
                    if p.tok.kind == Tok::Comma {
                        p.rest_commas.push(pos);
                    }
                } else {
                    let n = p.property(&mut has_proto)?;
                    p.items.push(n);
                }
                if p.tok.kind != Tok::RBrace {
                    p.expect(Tok::Comma)?;
                }
            }
            Ok(())
        })?;
        self.expect(Tok::RBrace)?;
        let l = self.list(from);
        Ok(self.add(Node::Object(l), pos))
    }
    /// Czy bieżący token kończy nazwę, czyli `get`/`async`/... był zwykłą nazwą.
    fn ends_name(t: &Token) -> bool {
        matches!(
            t.kind,
            Tok::Comma | Tok::Colon | Tok::LParen | Tok::RBrace | Tok::Assign | Tok::Semi | Tok::Eof
        )
    }
    fn property(&mut self, has_proto: &mut bool) -> PResult<NodeId> {
        let pos = self.tok.start;
        let first = self.tok;
        let mut f = self.new_func(FnKind::Method, PropKey::NONE, pos);
        let mut kind = PropKind::Init;
        if matches!(first.kind, Tok::Ident) && [atoms::get, atoms::set, atoms::async_].iter().any(|&a| first.is(a)) {
            let next = self.peek();
            if !Self::ends_name(&next) && !(first.is(atoms::async_) && next.nl) {
                self.skip()?;
                (kind, f.kind) = match first.atom {
                    atoms::get => (PropKind::Get, FnKind::Getter),
                    atoms::set => (PropKind::Set, FnKind::Setter),
                    _ => (PropKind::Method, FnKind::Method),
                };
                f.is_async = kind == PropKind::Method;
            }
        }
        if (kind == PropKind::Init || f.is_async) && self.eat(Tok::Star)? {
            f.is_gen = true;
            kind = PropKind::Method;
        }
        let name_tok = self.tok;
        let (key, computed) = self.prop_name()?;
        if kind == PropKind::Init && self.tok.kind == Tok::LParen {
            kind = PropKind::Method;
        }
        if kind != PropKind::Init {
            if let (false, Node::Ident(n)) = (computed, self.ast.nodes[key as usize]) {
                f.name = n;
            }
            let i = self.function_rest(f)?;
            let value = self.add(Node::Function(i), pos);
            return Ok(self.add(Node::Prop { kind, computed, shorthand: false, key, value }, pos));
        }
        if self.eat(Tok::Colon)? {
            let is_proto = !computed && matches!(self.ast.nodes[key as usize], Node::Ident(n) if n == atoms::proto);
            let value = self.assign_cover()?;
            if is_proto {
                if *has_proto && self.cover_err == NO_POS {
                    self.cover_err = pos;
                }
                *has_proto = true;
            }
            return Ok(self.add(Node::Prop { kind, computed, shorthand: false, key, value }, pos));
        }
        if computed {
            return self.unexpected();
        }
        let name = self.check_name(&name_tok)?;
        self.use_name(name, pos);
        let mut value = self.add(Node::Ident(name), pos);
        if self.tok.kind == Tok::Assign {
            if self.cover_err == NO_POS {
                self.cover_err = self.tok.start;
            }
            self.skip()?;
            if self.ctx.strict && (name == atoms::eval || name == atoms::arguments) {
                return self.error_at("Unexpected eval or arguments in strict mode", pos);
            }
            let v = self.assign()?;
            value = self.add(Node::Assign { op: Tok::Assign, target: value, value: v }, pos);
        }
        Ok(self.add(Node::Prop { kind, computed, shorthand: true, key, value }, pos))
    }

    // ----- klasy -----

    fn class(&mut self, decl: bool, default: bool) -> PResult<(u32, PropKey)> {
        self.guard()?;
        let start = self.tok.start;
        let saved = self.ctx;
        self.ctx.strict = true;
        self.expect(Tok::Class)?;
        let mut name = PropKey::NONE;
        if self.tok.kind != Tok::LBrace && self.tok.kind != Tok::Extends {
            name = self.binding_name()?;
        } else if decl && !default {
            return self.unexpected();
        }
        let scope = self.open(ScopeKind::Class);
        if name != PropKey::NONE {
            self.push_decl(scope, name, DeclKind::Const, false);
        }
        let mut heritage = 0;
        // Nazwy prywatne z `extends` pochodzą z otoczenia, a nie z tej klasy.
        let mut outer_private = Vec::new();
        if self.eat(Tok::Extends)? {
            let refs = self.refs.len();
            heritage = self.left_hand_side()?;
            for r in refs..self.refs.len() {
                if self.is_private(self.refs[r].name) {
                    outer_private.push(self.refs[r]);
                }
            }
            if matches!(self.ast.nodes[heritage as usize], Node::Function(f) if self.ast.funcs[f as usize].kind == FnKind::Arrow)
            {
                return self.unexpected();
            }
        }
        self.expect(Tok::LBrace)?;
        let mut ctor = u32::MAX;
        let mut members = Vec::new();
        let mut private: Vec<(PropKey, PropKind, bool)> = Vec::new();
        let mut keys = 0;
        while self.tok.kind != Tok::RBrace {
            if self.eat(Tok::Semi)? {
                continue;
            }
            self.class_member(scope, heritage != 0, &mut ctor, &mut members, &mut private, &mut keys)?;
        }
        let end = self.tok.end;
        // Nazwa klasy jest zainicjalizowana dopiero za jej ciałem.
        if let Some(d) = self.ast.scopes[scope as usize].decls.first_mut()
            && name != PropKey::NONE
        {
            d.pos = end;
        }
        if let Some(r) = outer_private.iter().find(|r| self.find_decl(scope, r.name).is_some()) {
            return self.error_at("Private field must be declared in an enclosing class", r.pos);
        }
        self.close();
        self.ctx = saved;
        self.skip()?;
        let members = self.ast.list(&members);
        self.ast.classes.push(Class { name, heritage, ctor, members, scope, start, end });
        Ok((self.ast.classes.len() as u32 - 1, name))
    }
    /// Nazwa ukrytej zmiennej klasy, niemożliwa do zapisania w kodzie.
    pub fn hidden_name(heap: &mut Heap, prefix: &str, name: PropKey) -> PropKey {
        let mut s = crate::string::StrBuf::new();
        s.push_str(prefix);
        if let Some(i) = name.as_index() {
            s.push_str(&i.to_string());
        } else {
            s.push_view(heap.peek(name.str()));
        }
        PropKey(heap.intern(s.finish().view()).0)
    }
    fn class_member(
        &mut self,
        scope: u32,
        derived: bool,
        ctor: &mut u32,
        members: &mut Vec<NodeId>,
        private: &mut Vec<(PropKey, PropKind, bool)>,
        keys: &mut u32,
    ) -> PResult<()> {
        let mut pos = self.tok.start;
        let mut is_static = false;
        if self.tok.is(atoms::static_) && !Self::ends_name(&self.peek()) {
            self.skip()?;
            is_static = true;
            pos = self.tok.start;
            if self.tok.kind == Tok::LBrace {
                members.push(self.static_block(pos)?);
                return Ok(());
            }
        }
        let mut f = self.new_func(FnKind::Method, PropKey::NONE, pos);
        let mut kind = PropKind::Field;
        let first = self.tok;
        if [atoms::get, atoms::set, atoms::async_].iter().any(|&a| first.is(a)) {
            let next = self.peek();
            let line_break = next.nl && first.is(atoms::async_);
            if !Self::ends_name(&next) && !line_break && !(next.kind == Tok::Star && !first.is(atoms::async_)) {
                self.skip()?;
                (kind, f.kind) = match first.atom {
                    atoms::get => (PropKind::Get, FnKind::Getter),
                    atoms::set => (PropKind::Set, FnKind::Setter),
                    _ => (PropKind::Method, FnKind::Method),
                };
                f.is_async = kind == PropKind::Method;
            }
        }
        if (kind == PropKind::Field || f.is_async) && self.eat(Tok::Star)? {
            f.is_gen = true;
            kind = PropKind::Method;
        }
        let kt = self.tok;
        let (key, computed) = if kt.kind == Tok::PrivateName {
            self.skip()?;
            (self.add(Node::PrivateKey(kt.atom), kt.start), false)
        } else {
            self.prop_name()?
        };
        if kind == PropKind::Field && self.tok.kind == Tok::LParen {
            kind = PropKind::Method;
        }
        let plain = match self.ast.nodes[key as usize] {
            Node::Ident(n) if !computed => Some(n),
            _ => None,
        };
        if let Some(n) = plain {
            if n == atoms::constructor && !is_static {
                if kind == PropKind::Method && !f.is_async && !f.is_gen {
                    if *ctor != u32::MAX {
                        return self.error_at("A class may only have one constructor", kt.start);
                    }
                    f.kind = if derived { FnKind::DerivedCtor } else { FnKind::Ctor };
                    f.name = PropKey::NONE;
                    *ctor = self.function_rest(f)?;
                    return Ok(());
                }
                return self.error_at("Class constructor may not be a accessor, generator, async or field", kt.start);
            }
            if n == atoms::constructor && kind == PropKind::Field {
                return self.error_at("Classes may not have a field named 'constructor'", kt.start);
            }
            if n == atoms::prototype && is_static {
                return self.error_at("Classes may not have a static property named 'prototype'", kt.start);
            }
            f.name = n;
        }
        if kt.kind == Tok::PrivateName {
            f.name = kt.atom;
            if self.heap.peek(kt.atom.str()).eq_ascii("#constructor") {
                return self.error_at("Classes may not have a private field named '#constructor'", kt.start);
            }
            let clash = private.iter().any(|&(n, k, s)| {
                n == kt.atom
                    && !(s == is_static
                        && matches!((k, kind), (PropKind::Get, PropKind::Set) | (PropKind::Set, PropKind::Get)))
            });
            if clash {
                return self.redeclared(kt.atom, kt.start);
            }
            if !private.iter().any(|p| p.0 == kt.atom) {
                self.push_decl(scope, kt.atom, DeclKind::Private, true);
            }
            private.push((kt.atom, kind, is_static));
            // Metody prywatne instancji czekają w zmiennych klasy na jej tworzenie.
            if matches!(kind, PropKind::Method | PropKind::Get | PropKind::Set) {
                let p = ["%m", "%g", "%s"][match kind {
                    PropKind::Get => 1,
                    PropKind::Set => 2,
                    _ => 0,
                }];
                let h = Self::hidden_name(self.heap, p, kt.atom);
                self.push_decl(scope, h, DeclKind::Private, true);
            }
        }
        if kind != PropKind::Field {
            let i = self.function_rest(f)?;
            let value = self.add(Node::Function(i), pos);
            members.push(self.add(Node::ClassMember { kind, is_static, computed, key, value, scope: 0 }, pos));
            return Ok(());
        }
        if computed {
            let h = Self::hidden_name(self.heap, "%k", PropKey::index(*keys));
            *keys += 1;
            self.push_decl(scope, h, DeclKind::Private, true);
        }
        let saved = self.ctx;
        self.ctx = Ctx { strict: true, super_prop: true, new_target: true, no_args: true, ..Ctx::default() };
        let fs = self.open(ScopeKind::Params);
        let mut value = 0;
        if self.eat(Tok::Assign)? {
            value = self.assign()?;
        }
        self.semicolon()?;
        self.close_initializer(fs);
        self.ctx = saved;
        members.push(self.add(Node::ClassMember { kind, is_static, computed, key, value, scope: fs }, pos));
        Ok(())
    }
    fn static_block(&mut self, pos: u32) -> PResult<NodeId> {
        self.expect(Tok::LBrace)?;
        let saved = self.ctx;
        let labels = std::mem::take(&mut self.labels);
        self.ctx =
            Ctx { strict: true, super_prop: true, new_target: true, no_args: true, static_block: true, ..Ctx::default() };
        let fs = self.open(ScopeKind::Params);
        let body = self.open(ScopeKind::Body);
        let from = self.items.len();
        while self.tok.kind != Tok::RBrace {
            let n = self.statement(true)?;
            self.items.push(n);
        }
        self.close();
        let l = self.list(from);
        let value = self.add(Node::Block { scope: body, body: l }, pos);
        self.close_initializer(fs);
        self.ctx = saved;
        self.labels = labels;
        self.skip()?;
        Ok(self.add(
            Node::ClassMember { kind: PropKind::StaticBlock, is_static: true, computed: false, key: 0, value, scope: fs },
            pos,
        ))
    }
    /// Inicjalizator pola działa jak funkcja: własne `this`, reszta przechwycona.
    fn close_initializer(&mut self, scope: u32) {
        let mut f = self.new_func(FnKind::Fields, PropKey::NONE, 0);
        f.param_scope = scope;
        self.close_params(&mut f);
    }

    // ----- instrukcje -----

    /// `list`: miejsce, w którym wolno deklarować (nie samotne ciało `if`).
    fn statement(&mut self, list: bool) -> PResult<NodeId> {
        self.guard()?;
        self.read += 1;
        if self.read.is_multiple_of(BREATH) {
            self.heap.pause.map(|f| f());
        }
        let pos = self.tok.start;
        let node = match self.tok.kind {
            Tok::LBrace => return self.block(),
            Tok::Semi => {
                self.skip()?;
                Node::Empty
            }
            Tok::Var => {
                self.skip()?;
                let decls = self.var_decls(DeclKind::Var)?;
                self.semicolon()?;
                Node::Var { kind: DeclKind::Var, decls }
            }
            Tok::Const => {
                if !list {
                    return self.unexpected();
                }
                self.skip()?;
                let decls = self.var_decls(DeclKind::Const)?;
                self.semicolon()?;
                Node::Var { kind: DeclKind::Const, decls }
            }
            Tok::Function => {
                if !list {
                    return self.error("In sloppy mode code, functions can only be declared at top level, inside a block, or as the body of an if statement.");
                }
                return self.function_decl(false);
            }
            Tok::Class => {
                if !list {
                    return self.unexpected();
                }
                let npos = self.tok.start;
                let (c, name) = self.class(true, false)?;
                self.declare_binding(name, DeclKind::Class, npos)?;
                Node::ClassDecl(c)
            }
            Tok::If => {
                self.skip()?;
                let test = self.paren_expr()?;
                let yes = self.if_body()?;
                let no = if self.eat(Tok::Else)? { self.if_body()? } else { 0 };
                Node::If { test, yes, no }
            }
            Tok::For => return self.for_stmt(),
            Tok::While => {
                self.skip()?;
                let test = self.paren_expr()?;
                let body = self.loop_body()?;
                Node::While { test, body }
            }
            Tok::Do => {
                self.skip()?;
                let body = self.loop_body()?;
                self.expect(Tok::While)?;
                let test = self.paren_expr()?;
                self.eat(Tok::Semi)?;
                Node::DoWhile { test, body }
            }
            Tok::Return => {
                if !self.ctx.can_return {
                    return self.error("Illegal return statement");
                }
                self.skip()?;
                let mut arg = 0;
                if !matches!(self.tok.kind, Tok::Semi | Tok::RBrace | Tok::Eof) && !self.tok.nl {
                    arg = self.expression()?;
                }
                self.semicolon()?;
                Node::Return(arg)
            }
            Tok::Break | Tok::Continue => {
                let is_break = self.advance()?.kind == Tok::Break;
                let mut label = PropKey::NONE;
                if self.tok.kind == Tok::Ident && !self.tok.nl {
                    label = self.label_name()?;
                    let l = self.labels.iter().rev().find(|l| l.0 == label);
                    if !l.is_some_and(|l| is_break || l.1) {
                        return self.error("Undefined label");
                    }
                    self.skip()?;
                } else if !(self.ctx.in_loop || is_break && self.ctx.in_switch) {
                    return self.error_at(
                        if is_break { "Illegal break statement" } else { "Illegal continue statement: no surrounding iteration statement" },
                        pos,
                    );
                }
                self.semicolon()?;
                if is_break { Node::Break(label) } else { Node::Continue(label) }
            }
            Tok::Throw => {
                self.skip()?;
                if self.tok.nl {
                    return self.error("Illegal newline after throw");
                }
                let arg = self.expression()?;
                self.semicolon()?;
                Node::Throw(arg)
            }
            Tok::Try => return self.try_stmt(),
            Tok::Switch => return self.switch_stmt(),
            Tok::With => {
                if self.ctx.strict {
                    return self.error("Strict mode code may not include a with statement");
                }
                self.skip()?;
                let obj = self.paren_expr()?;
                self.open(ScopeKind::With);
                let body = self.statement(false)?;
                let body = self.no_labeled_function(body)?;
                // Funkcje wewnątrz `with` szukają nazw przez środowisko z obiektem.
                self.close();
                Node::With { obj, body }
            }
            Tok::Debugger => {
                self.skip()?;
                self.semicolon()?;
                Node::Empty
            }
            Tok::Ident => {
                if self.tok.is(atoms::async_) {
                    let next = self.peek();
                    if next.kind == Tok::Function && !next.nl {
                        if !list {
                            return self.error("Async functions can only be declared at the top level or inside a block.");
                        }
                        return self.function_decl(false);
                    }
                }
                if self.tok.is(atoms::let_) && self.is_let(list)? {
                    self.skip()?;
                    let decls = self.var_decls(DeclKind::Let)?;
                    self.semicolon()?;
                    return Ok(self.add(Node::Var { kind: DeclKind::Let, decls }, pos));
                }
                if let Some(kind) = self.is_using() {
                    let bare = self.stack.last().is_some_and(|&s| self.ast.scopes[s as usize].kind == ScopeKind::Switch);
                    if !list || bare || self.stack.len() == 1 && self.module.is_none() {
                        return self.unexpected();
                    }
                    self.skip()?;
                    if kind == DeclKind::AwaitUsing {
                        self.skip()?;
                    }
                    let decls = self.var_decls(kind)?;
                    self.semicolon()?;
                    return Ok(self.add(Node::Var { kind, decls }, pos));
                }
                if self.peek().kind == Tok::Colon {
                    let label = self.label_name()?;
                    self.skip()?;
                    self.skip()?;
                    return self.labeled(label, pos, list);
                }
                return self.expr_stmt();
            }
            _ => return self.expr_stmt(),
        };
        Ok(self.add(node, pos))
    }
    fn expr_stmt(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        let e = self.expression()?;
        self.semicolon()?;
        Ok(self.add(Node::Expr(e), pos))
    }
    fn is_let(&mut self, list: bool) -> PResult<bool> {
        let next = self.peek();
        let r = match next.kind {
            Tok::LBracket => true,
            Tok::LBrace | Tok::Ident | Tok::EscapedKeyword => list || !next.nl,
            _ => false,
        };
        if r && !list {
            return self.error("Lexical declaration cannot appear in a single-statement context");
        }
        Ok(r)
    }
    /// `using x` i `await using x` w tym samym wierszu.
    fn is_using(&mut self) -> Option<DeclKind> {
        let (pos, tok, prev) = (self.lx.pos, self.tok, self.prev_end);
        let mut kind = DeclKind::Using;
        if self.tok.is(atoms::await_) && self.can_await() {
            kind = DeclKind::AwaitUsing;
            let next = self.peek();
            if !next.is(atoms::using) || next.nl {
                return None;
            }
            self.advance().ok()?;
        } else if !self.tok.is(atoms::using) {
            return None;
        }
        let next = self.peek();
        self.lx.pos = pos;
        self.tok = tok;
        self.prev_end = prev;
        // `for (using of x)` to pętla po zmiennej o nazwie `using`.
        let head = kind == DeclKind::Using && next.is(atoms::of) && self.ctx.no_in && !self.after_next(Tok::Assign);
        let ok = next.kind == Tok::Ident && !next.nl && !head;
        if !ok {
            return None;
        }
        if kind == DeclKind::AwaitUsing
            && let Some(m) = &mut self.module
            && self.stack.iter().all(|&s| self.ast.scopes[s as usize].kind != ScopeKind::Body)
        {
            m.has_await = true;
        }
        Some(kind)
    }
    fn paren_expr(&mut self) -> PResult<NodeId> {
        self.expect(Tok::LParen)?;
        let e = self.expression()?;
        self.expect(Tok::RParen)?;
        Ok(e)
    }
    fn if_body(&mut self) -> PResult<NodeId> {
        if self.tok.kind == Tok::Function && !self.ctx.strict {
            // Annex B: jak gdyby funkcja stała w bloku.
            let pos = self.tok.start;
            let scope = self.open(ScopeKind::Block);
            let f = self.function_decl(true)?;
            self.close();
            let body = self.ast.list(&[f]);
            return Ok(self.add(Node::Block { scope, body }, pos));
        }
        let b = self.statement(false)?;
        self.no_labeled_function(b)
    }
    fn loop_body(&mut self) -> PResult<NodeId> {
        let (l, s) = (self.ctx.in_loop, self.ctx.in_switch);
        self.ctx.in_loop = true;
        let b = self.statement(false)?;
        self.ctx.in_loop = l;
        self.ctx.in_switch = s;
        self.no_labeled_function(b)
    }
    fn no_labeled_function(&mut self, b: NodeId) -> PResult<NodeId> {
        if self.is_labeled_function(b) {
            return self.error_at("In sloppy mode code, functions can only be declared at top level, inside a block, or as the body of an if statement.", self.ast.pos[b as usize]);
        }
        Ok(b)
    }
    fn is_labeled_function(&self, mut n: NodeId) -> bool {
        while let Node::Labeled { body, .. } = self.ast.nodes[n as usize] {
            n = body;
            if matches!(self.ast.nodes[n as usize], Node::FuncDecl { .. }) {
                return true;
            }
        }
        false
    }
    fn block_items(&mut self) -> PResult<List> {
        self.expect(Tok::LBrace)?;
        let from = self.items.len();
        while self.tok.kind != Tok::RBrace {
            let n = self.statement(true)?;
            self.items.push(n);
        }
        Ok(self.list(from))
    }
    fn block(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        let scope = self.open(ScopeKind::Block);
        let body = self.block_items()?;
        self.close();
        self.skip()?;
        Ok(self.add(Node::Block { scope, body }, pos))
    }
    fn function_decl(&mut self, plain_only: bool) -> PResult<NodeId> {
        let pos = self.tok.start;
        if plain_only && self.peek().kind == Tok::Star {
            return self.unexpected();
        }
        let (func, name, npos) = self.parse_function(true, false)?;
        // Węzeł deklaracji musi wskazać zakres, który istniał przed ciałem funkcji.
        let f = self.ast.funcs[func as usize];
        if let Some(&scope) = self.stack.last()
            && (f.is_async || f.is_gen)
        {
            self.special_funcs.push((scope, name));
        }
        self.declare(name, DeclKind::Func, npos)?;
        let node = self.add(Node::FuncDecl { func, hoist: false }, pos);
        if let Some(&scope) = self.stack.last() {
            let top = matches!(self.ast.scopes[scope as usize].kind, ScopeKind::Body | ScopeKind::Script);
            if !top && !self.ctx.strict && !f.is_async && !f.is_gen {
                self.hoists.push(Hoist { name, node, scope });
            }
        }
        Ok(node)
    }
    fn var_decls(&mut self, kind: DeclKind) -> PResult<List> {
        let from = self.items.len();
        loop {
            let pos = self.tok.start;
            if matches!(kind, DeclKind::Using | DeclKind::AwaitUsing) && self.tok.kind != Tok::Ident {
                return self.unexpected();
            }
            let before = self.stack.last().map_or(0, |&s| self.ast.scopes[s as usize].decls.len());
            let target = self.binding_target(kind)?;
            let mut init = 0;
            if self.eat(Tok::Assign)? {
                init = self.assign()?;
            } else {
                let is_name = matches!(self.ast.nodes[target as usize], Node::Ident(_));
                let head = self.ctx.no_in && (self.tok.kind == Tok::In || self.tok.is(atoms::of)) && self.items.len() == from;
                if !head && (!is_name || kind.is_const()) {
                    return self.error(if is_name {
                        "Missing initializer in const declaration"
                    } else {
                        "Missing initializer in destructuring declaration"
                    });
                }
            }
            if kind != DeclKind::Var {
                self.set_decl_pos(before);
            }
            let n = self.add(Node::Declarator { target, init }, pos);
            self.items.push(n);
            if !self.eat(Tok::Comma)? {
                break;
            }
        }
        Ok(self.list(from))
    }
    /// Deklaracje od `from` są gotowe dopiero w tym miejscu źródła.
    fn set_decl_pos(&mut self, from: usize) {
        let pos = self.prev_end;
        if let Some(&s) = self.stack.last() {
            self.ast.scopes[s as usize].decls[from..].iter_mut().for_each(|d| d.pos = pos);
        }
    }

    fn for_stmt(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        self.skip()?;
        let mut is_await = false;
        if self.tok.is(atoms::await_) && self.can_await() {
            if let Some(m) = &mut self.module
                && self.stack.iter().all(|&s| self.ast.scopes[s as usize].kind != ScopeKind::Body)
            {
                m.has_await = true;
            }
            self.skip()?;
            is_await = true;
        }
        self.expect(Tok::LParen)?;
        let scope = self.open(ScopeKind::Block);
        let ipos = self.tok.start;
        let mut init = 0;
        let saved_no_in = std::mem::replace(&mut self.ctx.no_in, true);
        let mut is_expr = false;
        let first = self.tok;
        let decl = match self.tok.kind {
            Tok::Var => Some(DeclKind::Var),
            Tok::Const => Some(DeclKind::Const),
            Tok::Ident if self.tok.is(atoms::let_) => {
                let n = self.peek();
                matches!(n.kind, Tok::Ident | Tok::LBracket | Tok::LBrace | Tok::EscapedKeyword)
                    .then_some(DeclKind::Let)
            }
            Tok::Ident => self.is_using(),
            _ => None,
        };
        let async_of = first.is(atoms::async_) && self.peek().is(atoms::of);
        if let Some(kind) = decl {
            self.skip()?;
            if kind == DeclKind::AwaitUsing {
                self.skip()?;
            }
            let decls = self.var_decls(kind)?;
            init = self.add(Node::Var { kind, decls }, ipos);
        } else if self.tok.kind != Tok::Semi {
            is_expr = true;
            let saved = std::mem::replace(&mut self.cover_err, NO_POS);
            init = self.assign_cover()?;
            let is_loop = self.tok.kind == Tok::In || self.tok.is(atoms::of);
            if !is_loop && self.cover_err != NO_POS {
                return self.error_at("Invalid shorthand property initializer", self.cover_err);
            }
            self.cover_err = saved;
            if self.tok.kind == Tok::Comma {
                let from = self.items.len();
                self.items.push(init);
                while self.eat(Tok::Comma)? {
                    let n = self.assign()?;
                    self.items.push(n);
                }
                let l = self.list(from);
                init = self.add(Node::Seq(l), ipos);
            }
        }
        self.ctx.no_in = saved_no_in;
        let is_in = self.tok.kind == Tok::In && !is_await;
        if init != 0 && (is_in || self.tok.is(atoms::of)) {
            if is_expr {
                if !is_in && !is_await && (async_of || first.is(atoms::let_)) {
                    return self.error("The left-hand side of a for-of loop may not be 'async' or 'let'.");
                }
                match self.ast.nodes[init as usize] {
                    Node::Array { .. } | Node::Object(_) => self.to_pattern(init, None)?,
                    _ => self.simple_target(init, true)?,
                }
            } else if let Node::Var { decls, kind } = self.ast.nodes[init as usize] {
                let d = self.ast.items(decls)[0];
                let Node::Declarator { target, init: value } = self.ast.nodes[d as usize] else {
                    return self.unexpected();
                };
                let legacy = is_in
                    && !self.ctx.strict
                    && kind == DeclKind::Var
                    && matches!(self.ast.nodes[target as usize], Node::Ident(_));
                if decls.len != 1 || value != 0 && !legacy || is_in && matches!(kind, DeclKind::Using | DeclKind::AwaitUsing) {
                    return self.error("Invalid left-hand side in for-loop: Must have a single binding.");
                }
            }
            self.skip()?;
            let right = if is_in { self.expression()? } else { self.assign()? };
            self.set_decl_pos(0);
            self.expect(Tok::RParen)?;
            let body = self.loop_body()?;
            self.check_loop_vars(scope)?;
            self.close();
            let kind = match (is_in, is_await) {
                (true, _) => LoopKind::In,
                (_, true) => LoopKind::AwaitOf,
                _ => LoopKind::Of,
            };
            let x = self.ast.list(&[init, right, body, scope]).start;
            return Ok(self.add(Node::ForIn { kind, x }, pos));
        }
        if is_await {
            return self.unexpected();
        }
        if let (Node::Var { decls, kind }, false) = (self.ast.nodes[init as usize], is_expr) {
            // Dopiero tu wiadomo, że to zwykła pętla, w której wzorzec i stała
            // muszą mieć wartość.
            for &d in self.ast.items(decls) {
                if let Node::Declarator { target, init: 0 } = self.ast.nodes[d as usize]
                    && (kind.is_const() || !matches!(self.ast.nodes[target as usize], Node::Ident(_)))
                {
                    return self.error("Missing initializer in declaration");
                }
            }
        }
        self.expect(Tok::Semi)?;
        let test = if self.tok.kind == Tok::Semi { 0 } else { self.expression()? };
        self.expect(Tok::Semi)?;
        let update = if self.tok.kind == Tok::RParen { 0 } else { self.expression()? };
        self.expect(Tok::RParen)?;
        let body = self.loop_body()?;
        self.check_loop_vars(scope)?;
        self.close();
        let x = self.ast.list(&[init, test, update, body, scope]).start;
        Ok(self.add(Node::For(x), pos))
    }
    /// `for (let x of y) { var x }` to błąd, a kolejność deklaracji go ukrywa.
    fn check_loop_vars(&mut self, scope: u32) -> PResult<()> {
        let s = &self.ast.scopes[scope as usize];
        for d in &s.decls {
            if d.kind.is_lexical() && s.vars_through.contains(&d.name) {
                return self.redeclared(d.name, d.pos);
            }
        }
        Ok(())
    }
    fn labeled(&mut self, label: PropKey, pos: u32, list: bool) -> PResult<NodeId> {
        if self.labels.iter().any(|l| l.0 == label) {
            return self.error_at("Label has already been declared", pos);
        }
        // Etykieta pętli może stać za innymi etykietami.
        let mut is_loop = matches!(self.tok.kind, Tok::For | Tok::While | Tok::Do);
        if (self.row.0..self.row.1).contains(&self.lx.pos) {
            is_loop = self.row.2;
        } else if self.tok.kind == Tok::Ident {
            let (p, t, e) = (self.lx.pos, self.tok, self.prev_end);
            while self.tok.kind == Tok::Ident && self.peek().kind == Tok::Colon {
                self.skip()?;
                self.skip()?;
            }
            is_loop = matches!(self.tok.kind, Tok::For | Tok::While | Tok::Do);
            self.row = (p, self.lx.pos, is_loop);
            self.lx.pos = p;
            self.tok = t;
            self.prev_end = e;
        }
        self.labels.push((label, is_loop));
        let body = if self.tok.kind == Tok::Function && !self.ctx.strict {
            if self.peek().kind == Tok::Star {
                return self.error("Generators can only be declared in a block or at top level");
            }
            let _ = list;
            self.function_decl(true)?
        } else {
            self.statement(false)?
        };
        self.labels.pop();
        Ok(self.add(Node::Labeled { label, body }, pos))
    }
    fn try_stmt(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        self.skip()?;
        let block = self.block()?;
        let (mut param, mut handler, mut finalizer, mut scope) = (0, 0, 0, u32::MAX);
        if self.eat(Tok::Catch)? {
            let simple = self.tok.kind == Tok::LParen && self.peek().kind == Tok::Ident;
            scope = self.open(if simple { ScopeKind::SimpleCatch } else { ScopeKind::Catch });
            if self.eat(Tok::LParen)? {
                param = self.binding_target(DeclKind::CatchParam)?;
                self.set_decl_pos(0);
                self.expect(Tok::RParen)?;
            }
            handler = self.block()?;
            if let Node::Block { scope: b, .. } = self.ast.nodes[handler as usize] {
                for d in &self.ast.scopes[b as usize].decls {
                    if self.find_decl(scope, d.name).is_some() {
                        return self.redeclared(d.name, d.pos);
                    }
                }
            }
            self.close();
        }
        if self.eat(Tok::Finally)? {
            finalizer = self.block()?;
        }
        if handler == 0 && finalizer == 0 {
            return self.error("Missing catch or finally after try");
        }
        let x = self.ast.list(&[block, param, handler, finalizer, scope]).start;
        Ok(self.add(Node::Try(x), pos))
    }
    fn switch_stmt(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        self.skip()?;
        let disc = self.paren_expr()?;
        self.expect(Tok::LBrace)?;
        let scope = self.open(ScopeKind::Switch);
        let saved = std::mem::replace(&mut self.ctx.in_switch, true);
        let from = self.items.len();
        self.items.push(scope);
        let mut default = false;
        while self.tok.kind != Tok::RBrace {
            let pos = self.tok.start;
            let test = if self.eat(Tok::Case)? {
                self.expression()?
            } else {
                self.expect(Tok::Default)?;
                if std::mem::replace(&mut default, true) {
                    return self.error_at("More than one default clause in switch statement", pos);
                }
                0
            };
            self.expect(Tok::Colon)?;
            let inner = self.items.len();
            while !matches!(self.tok.kind, Tok::Case | Tok::Default | Tok::RBrace) {
                let n = self.statement(true)?;
                self.items.push(n);
            }
            let body = self.list(inner);
            let n = self.add(Node::Case { test, body }, pos);
            self.items.push(n);
        }
        self.ctx.in_switch = saved;
        self.close();
        self.skip()?;
        let l = self.list(from);
        Ok(self.add(Node::Switch { disc, x: l.start, n: l.len - 1 }, pos))
    }

    // ----- moduły -----

    fn module_item(&mut self) -> PResult<NodeId> {
        match self.tok.kind {
            Tok::Import => {
                if matches!(self.peek().kind, Tok::LParen | Tok::Dot) {
                    return self.statement(true);
                }
                self.import_decl()
            }
            Tok::Export => self.export_decl(),
            _ => self.statement(true),
        }
    }
    fn str_atom(&mut self, t: Token) -> PropKey {
        let s = cook(&self.lx.src[t.start as usize + 1..t.end as usize - 1]);
        PropKey(self.heap.intern(s.view()).0)
    }
    /// Nazwa w `import {x}` i `export {x}`: identyfikator albo napis.
    fn module_name(&mut self) -> PResult<(PropKey, Token)> {
        let t = self.tok;
        let name = if t.kind == Tok::Str {
            let s = cook(&self.lx.src[t.start as usize + 1..t.end as usize - 1]);
            if s.view().code_points().any(|c| (0xD800..0xE000).contains(&c)) {
                return self.error("Invalid module export name: contains unpaired surrogate character");
            }
            let name = self.str_atom(t);
            self.heap.key_of(name.str())
        } else if t.atom != PropKey::NONE && t.kind != Tok::PrivateName {
            t.atom
        } else {
            return self.unexpected();
        };
        self.skip()?;
        Ok((name, t))
    }
    fn from_clause(&mut self) -> PResult<u32> {
        let t = self.tok;
        self.expect(Tok::Str)?;
        let spec = self.str_atom(t);
        let mut kind = PropKey::NONE;
        if self.eat(Tok::With)? {
            self.expect(Tok::LBrace)?;
            let mut seen = Vec::new();
            while self.tok.kind != Tok::RBrace {
                let k = self.tok;
                let key = if k.kind == Tok::Str {
                    self.str_atom(k)
                } else if k.atom != PropKey::NONE {
                    k.atom
                } else {
                    return self.unexpected();
                };
                if seen.contains(&key) {
                    return self.error("Import attributes has a duplicate key");
                }
                seen.push(key);
                self.skip()?;
                self.expect(Tok::Colon)?;
                let v = self.tok;
                self.expect(Tok::Str)?;
                if !self.heap.peek(key.str()).eq_ascii("type") {
                    return self.error_at("Import attribute is not supported", k.start);
                }
                kind = self.str_atom(v);
                if self.tok.kind != Tok::RBrace {
                    self.expect(Tok::Comma)?;
                }
            }
            self.skip()?;
        }
        let Some(m) = &mut self.module else { return self.unexpected() };
        let r = (spec, kind);
        Ok(match m.requests.iter().position(|x| *x == r) {
            Some(i) => i as u32,
            None => {
                m.requests.push(r);
                m.requests.len() as u32 - 1
            }
        })
    }
    fn import_decl(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        self.skip()?;
        let mut found: Vec<(PropKey, PropKey)> = Vec::new();
        if self.tok.kind != Tok::Str {
            let mut more = true;
            if self.tok.kind == Tok::Ident {
                let p = self.tok.start;
                let local = self.binding_name()?;
                self.declare_binding(local, DeclKind::Import, p)?;
                found.push((atoms::default, local));
                more = self.eat(Tok::Comma)?;
            }
            if more && self.eat(Tok::Star)? {
                if !self.tok.is(atoms::as_) {
                    return self.unexpected();
                }
                self.skip()?;
                let p = self.tok.start;
                let local = self.binding_name()?;
                self.declare_binding(local, DeclKind::Const, p)?;
                found.push((atoms::star, local));
            } else if more {
                self.expect(Tok::LBrace)?;
                while self.tok.kind != Tok::RBrace {
                    let (name, t) = self.module_name()?;
                    let mut local = name;
                    let mut p = t.start;
                    if self.tok.is(atoms::as_) {
                        self.skip()?;
                        p = self.tok.start;
                        local = self.binding_name()?;
                    } else {
                        self.check_name(&t)?;
                        if name == atoms::eval || name == atoms::arguments {
                            return self.error_at("Unexpected eval or arguments in strict mode", p);
                        }
                    }
                    self.declare_binding(local, DeclKind::Import, p)?;
                    found.push((name, local));
                    if self.tok.kind != Tok::RBrace {
                        self.expect(Tok::Comma)?;
                    }
                }
                self.skip()?;
            }
            if !self.tok.is(atoms::from) {
                return self.unexpected();
            }
            self.skip()?;
        }
        let request = self.from_clause()?;
        self.semicolon()?;
        if let Some(m) = &mut self.module {
            m.imports.extend(found.into_iter().map(|(name, local)| ImportEntry { request, name, local }));
        }
        Ok(self.add(Node::Empty, pos))
    }
    fn export_decl(&mut self) -> PResult<NodeId> {
        let pos = self.tok.start;
        self.skip()?;
        let from = self.stack.last().copied().unwrap_or(0) as usize;
        let node = match self.tok.kind {
            Tok::Default => {
                self.skip()?;
                let is_async_fn = self.tok.is(atoms::async_) && {
                    let n = self.peek();
                    n.kind == Tok::Function && !n.nl
                };
                let p = self.tok.start;
                let mut local = atoms::default_export;
                let n = if self.tok.kind == Tok::Function || is_async_fn {
                    let (func, name, np) = self.parse_function(true, true)?;
                    if name != PropKey::NONE {
                        local = name;
                    } else {
                        self.ast.funcs[func as usize].name = atoms::default;
                    }
                    self.declare(local, DeclKind::Func, np)?;
                    self.add(Node::FuncDecl { func, hoist: false }, p)
                } else if self.tok.kind == Tok::Class {
                    let (c, name) = self.class(true, true)?;
                    if name != PropKey::NONE {
                        local = name;
                    }
                    self.declare(local, DeclKind::Class, p)?;
                    self.add(Node::ClassDecl(c), p)
                } else {
                    let e = self.assign()?;
                    self.semicolon()?;
                    self.declare(local, DeclKind::Let, p)?;
                    self.add(Node::ExportDefault(e), p)
                };
                self.add_export(atoms::default, local, p)?;
                return Ok(n);
            }
            Tok::Star => {
                self.skip()?;
                let mut name = None;
                if self.tok.is(atoms::as_) {
                    self.skip()?;
                    name = Some(self.module_name()?.0);
                }
                if !self.tok.is(atoms::from) {
                    return self.unexpected();
                }
                self.skip()?;
                let r = self.from_clause()?;
                self.semicolon()?;
                if let Some(n) = name {
                    self.check_export(n, pos)?;
                }
                if let Some(m) = &mut self.module {
                    match name {
                        Some(n) => m.indirect.push((n, r, atoms::star)),
                        None => m.stars.push(r),
                    }
                }
                Node::Empty
            }
            Tok::LBrace => {
                self.skip()?;
                let mut names = Vec::new();
                while self.tok.kind != Tok::RBrace {
                    let (local, t) = self.module_name()?;
                    let mut out = local;
                    if self.tok.is(atoms::as_) {
                        self.skip()?;
                        out = self.module_name()?.0;
                    }
                    names.push((out, local, t));
                    if self.tok.kind != Tok::RBrace {
                        self.expect(Tok::Comma)?;
                    }
                }
                self.skip()?;
                if self.tok.is(atoms::from) {
                    self.skip()?;
                    let r = self.from_clause()?;
                    for (out, name, t) in names {
                        self.check_export(out, t.start)?;
                        if let Some(m) = &mut self.module {
                            m.indirect.push((out, r, name));
                        }
                    }
                } else {
                    for (out, local, t) in names {
                        self.check_name(&t)?;
                        self.use_name(local, t.start);
                        self.add_export(out, local, t.start)?;
                    }
                }
                self.semicolon()?;
                Node::Empty
            }
            _ => {
                let before = self.ast.scopes[from].decls.len();
                let k = self.tok.kind;
                let is_decl = matches!(k, Tok::Var | Tok::Const | Tok::Function | Tok::Class)
                    || self.tok.is(atoms::let_)
                    || self.tok.is(atoms::async_) && self.peek().kind == Tok::Function;
                if !is_decl {
                    return self.unexpected();
                }
                let n = self.statement(true)?;
                let mut names: Vec<PropKey> = self.ast.scopes[from].decls[before..].iter().map(|d| d.name).collect();
                // `var` mogło być zadeklarowane wcześniej, wtedy nazwy bierzemy z drzewa.
                if let Node::Var { decls, kind: DeclKind::Var } = self.ast.nodes[n as usize] {
                    names.clear();
                    for d in self.ast.items(decls).to_vec() {
                        if let Node::Declarator { target, .. } = self.ast.nodes[d as usize] {
                            self.pattern_names(target, &mut names);
                        }
                    }
                }
                for name in names {
                    self.add_export(name, name, pos)?;
                }
                return Ok(n);
            }
        };
        Ok(self.add(node, pos))
    }
    fn pattern_names(&self, n: NodeId, out: &mut Vec<PropKey>) {
        match self.ast.nodes[n as usize] {
            Node::Ident(a) => out.push(a),
            Node::Default { target, .. } | Node::Rest(target) => self.pattern_names(target, out),
            Node::Prop { value, .. } => self.pattern_names(value, out),
            Node::ArrayPat(l) | Node::ObjectPat(l) => self.ast.items(l).iter().for_each(|&x| self.pattern_names(x, out)),
            _ => {}
        }
    }
    fn check_export(&self, name: PropKey, pos: u32) -> PResult<()> {
        let Some(m) = &self.module else { return Ok(()) };
        if m.locals.iter().any(|e| e.0 == name) || m.indirect.iter().any(|e| e.0 == name) {
            let n = self.heap.peek(name.str()).to_utf8();
            return self.error_at(&format!("Duplicate export of '{n}'"), pos);
        }
        Ok(())
    }
    fn add_export(&mut self, name: PropKey, local: PropKey, pos: u32) -> PResult<()> {
        self.check_export(name, pos)?;
        if let Some(m) = &mut self.module {
            m.locals.push((name, local));
        }
        Ok(())
    }
    /// Eksportowane nazwy muszą istnieć, a eksport importu to przekierowanie.
    fn check_exports(&mut self) -> PResult<()> {
        let scope = self.stack[0];
        let Some(mut m) = self.module.take() else { return Ok(()) };
        let mut locals = Vec::new();
        for (name, local) in std::mem::take(&mut m.locals) {
            if self.find_decl(scope, local).is_none() {
                let n = self.heap.peek(local.str()).to_utf8();
                return self.error_at(&format!("Export '{n}' is not defined in module"), 0);
            }
            match m.imports.iter().find(|i| i.local == local) {
                Some(i) => m.indirect.push((name, i.request, i.name)),
                None => locals.push((name, local)),
            }
        }
        m.locals = locals;
        self.module = Some(m);
        Ok(())
    }
}

/// Token, który po napisie w nowym wierszu kontynuuje wyrażenie.
fn continues_expr(k: Tok) -> bool {
    use Tok::*;
    matches!(k, Dot | OptDot | LParen | LBracket | Template | Question | Comma | In | Instanceof)
        || (k as u8 >= Assign as u8 && k as u8 <= Exp as u8)
}

/// Literał BigInt bez końcowego `n`.
pub fn parse_bigint(src: &[u8]) -> Option<crate::bigint::BigInt> {
    let d: Vec<u8> = src.iter().copied().filter(|&c| c != b'_').collect();
    let radix = match d.get(1).map(|c| c | 32) {
        Some(b'x') => 16,
        Some(b'o') => 8,
        Some(b'b') => 2,
        _ => return crate::bigint::BigInt::parse(&d, 10),
    };
    crate::bigint::BigInt::parse(&d[2..], radix)
}
