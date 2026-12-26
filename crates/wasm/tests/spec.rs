//! The official tests of WebAssembly (the folder `test/core` of the repository WebAssembly/spec). They aren't kept here:
//! `RUSTAFARI_WASM_SPEC` says where they are, and without it this test does nothing.
//!
//! `RUSTAFARI_WASM_ONLY` picks files whose names contain it, and then every failure is written out.

mod wat;

use rf_wasm::{Extern, ExternKind, GlobalType, Limits, Module, NULL, NewError, Outcome, Store, TableType, ValType, slots};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use wat::{Sx, int};

#[derive(Default)]
struct Score {
    passed: usize,
    failed: Vec<String>,
    /// Tests of the text form.
    text: usize,
    /// Modules that the parser of this test doesn't know, or that need something the engine doesn't have.
    unread: Vec<String>,
}

struct Bench {
    store: Store,
    /// The last module and those with names.
    current: Option<u32>,
    named: HashMap<String, u32>,
    defined: HashMap<String, Arc<Module>>,
    last_module: Option<Arc<Module>>,
    registered: HashMap<String, Source>,
}
#[derive(Clone)]
enum Source {
    Instance(u32),
    /// The module `spectest`, which the tests expect.
    Own(HashMap<&'static str, Extern>),
}

enum End {
    Values(Vec<(ValType, [u64; 2])>),
    Trap(String),
    Throw,
}

impl Bench {
    fn new() -> Bench {
        let mut store = Store::default();
        let mut own = HashMap::new();
        for (i, f) in ["print", "print_i32", "print_i64", "print_f32", "print_f64", "print_i32_f32", "print_f64_f64"].iter().enumerate() {
            own.insert(*f, Extern::Host(i as u64));
        }
        let g = |store: &mut Store, ty, v| Extern::Global(store.new_global(GlobalType { ty, mutable: false }, [v, 0]));
        own.insert("global_i32", g(&mut store, ValType::I32, 666));
        own.insert("global_i64", g(&mut store, ValType::I64, 666));
        own.insert("global_f32", g(&mut store, ValType::F32, 666.6f32.to_bits() as u64));
        own.insert("global_f64", g(&mut store, ValType::F64, 666.6f64.to_bits()));
        let table = TableType { elem: ValType::Func, limits: Limits { min: 10, max: Some(20) } };
        own.insert("table", Extern::Table(store.new_table(table, NULL).unwrap()));
        own.insert("memory", Extern::Memory(store.new_memory(Limits { min: 1, max: Some(2) }).unwrap()));
        let registered = [("spectest".to_string(), Source::Own(own))].into();
        Bench { store, current: None, named: HashMap::new(), defined: HashMap::new(), last_module: None, registered }
    }
    fn run(&mut self, func: u64, args: &[u64]) -> End {
        let call = match self.store.begin(func, args) {
            Ok(c) => c,
            Err(t) => return End::Trap(t.message().into()),
        };
        let end = loop {
            match self.store.resume(1 << 20) {
                Outcome::Done => {
                    let ty = self.store.func_type(self.store.type_of(func)).clone();
                    let mut at = 0;
                    let r = self.store.results(&call);
                    let mut out = Vec::new();
                    for &t in &ty.results {
                        let two = t == ValType::V128;
                        out.push((t, [r[at], if two { r[at + 1] } else { 0 }]));
                        at += t.slots() as usize;
                    }
                    break End::Values(out);
                }
                Outcome::Pause => {}
                Outcome::Memory(_) => unreachable!("nobody took a memory out of the store"),
                Outcome::Host(h) => self.store.give(&h, &[]),
                Outcome::Trap(t) => break End::Trap(t.message().into()),
                Outcome::Throw(_) => break End::Throw,
            }
        };
        self.store.finish(call);
        end
    }
    fn instantiate(&mut self, m: Arc<Module>) -> Result<u32, String> {
        let mut imports = Vec::new();
        for i in &m.imports {
            let found = match self.registered.get(&*i.module) {
                Some(Source::Own(o)) => o.get(&*i.name).copied(),
                Some(Source::Instance(n)) => {
                    let exports = self.store.module(*n).clone();
                    exports.exports.iter().find(|e| e.name == i.name).map(|e| self.store.export(*n, e.kind, e.index))
                }
                None => None,
            };
            match found {
                Some(Extern::Host(h)) => {
                    // Functions of `spectest` have types of their own.
                    use ValType::{F32, F64, I32, I64};
                    let want: &[ValType] = [&[][..], &[I32], &[I64], &[F32], &[F64], &[I32, F32], &[F64, F64]][h as usize];
                    let ok = match i.item {
                        rf_wasm::Item::Func(t) => *m.types[t as usize].params == *want && m.types[t as usize].results.is_empty(),
                        _ => false,
                    };
                    if !ok {
                        return Err("link: incompatible import type".into());
                    }
                    imports.push(Extern::Host(h));
                }
                Some(e) => imports.push(e),
                None => return Err("link: unknown import".into()),
            }
        }
        let id = self.store.instantiate(m, &imports).map_err(|e| match e {
            NewError::Link(l) => format!("link: {}", l.message),
            NewError::Trap(t) => format!("trap: {}", t.message()),
            NewError::Memory(m) => format!("memory: {m}"),
        })?;
        if let Some(f) = self.store.start(id)
            && let End::Trap(t) = self.run(f, &[])
        {
            return Err(format!("trap: {t}"));
        }
        Ok(id)
    }
    fn target(&self, l: &[Sx]) -> Option<(u32, usize)> {
        match l.get(1) {
            Some(s) if s.atom().starts_with('$') => Some((*self.named.get(s.atom())?, 2)),
            _ => Some((self.current?, 1)),
        }
    }
    /// `(invoke ..)` or `(get ..)`.
    fn action(&mut self, a: &Sx) -> Result<End, String> {
        let l = a.list();
        let (inst, at) = self.target(l).ok_or("no module")?;
        let name = l[at].text();
        let m = self.store.module(inst).clone();
        let e = m.exports.iter().find(|e| *e.name == *name).ok_or(format!("no export {name}"))?;
        let x = self.store.export(inst, e.kind, e.index);
        if a.head() == "get" {
            let Extern::Global(g) = x else { return Err("not a global".into()) };
            let (ty, v) = self.store.global(g);
            return Ok(End::Values(vec![(ty.ty, v)]));
        }
        let (Extern::Func(f), ExternKind::Func) = (x, e.kind) else { return Err("not a function".into()) };
        let mut args = Vec::new();
        for c in &l[at + 1..] {
            let v = constant(c)?;
            args.extend(&v.1[..v.0.slots() as usize]);
        }
        let want = slots(&self.store.func_type(self.store.type_of(f)).params) as usize;
        if want != args.len() {
            return Err("wrong number of arguments".into());
        }
        Ok(self.run(f, &args))
    }
}

/// References from outside are numbers of the test with a mark.
const HOST: u64 = 0x5555 << 48;

fn constant(c: &Sx) -> Result<(ValType, [u64; 2]), String> {
    let l = c.list();
    let arg = l.get(1).map_or("", |a| a.atom());
    Ok(match c.head() {
        "i32.const" => (ValType::I32, [int(arg)? as u32 as u64, 0]),
        "i64.const" => (ValType::I64, [int(arg)? as u64, 0]),
        "f32.const" => (ValType::F32, [wat::f32_bits(arg)? as u64, 0]),
        "f64.const" => (ValType::F64, [wat::f64_bits(arg)?, 0]),
        "v128.const" => {
            let b = u128::from_le_bytes(wat::v128(&l[1..])?.0);
            (ValType::V128, [b as u64, (b >> 64) as u64])
        }
        "ref.null" => (if arg == "func" { ValType::Func } else if arg == "exn" { ValType::Exn } else { ValType::Extern }, [NULL, 0]),
        "ref.extern" => (ValType::Extern, [HOST | int(arg)? as u64, 0]),
        h => return Err(format!("unknown constant {h}")),
    })
}
/// Whether a number of `bits` bits is what the test wants, which may be any NaN.
fn same(want: &str, bits: u32, have: u64) -> bool {
    let (m, e) = if bits == 32 { (23, 8) } else { (52, 11) };
    let top = ((1u64 << e) - 1) << m;
    let quiet = 1u64 << (m - 1);
    let have = if bits == 32 { have & 0xFFFF_FFFF } else { have };
    match want {
        "nan:canonical" => have & !(1 << (bits - 1)) == top | quiet,
        "nan:arithmetic" => have & (top | quiet) == top | quiet,
        w if bits == 32 => wat::f32_bits(w).is_ok_and(|w| w as u64 == have),
        w => wat::f64_bits(w) == Ok(have),
    }
}
fn matches(want: &Sx, have: &(ValType, [u64; 2])) -> bool {
    let l = want.list();
    let arg = l.get(1).map_or("", |a| a.atom());
    let v = have.1[0];
    match want.head() {
        "either" => l[1..].iter().any(|w| matches(w, have)),
        "f32.const" => have.0 == ValType::F32 && same(arg, 32, v),
        "f64.const" => have.0 == ValType::F64 && same(arg, 64, v),
        "i32.const" => have.0 == ValType::I32 && int(arg).is_ok_and(|w| w as u32 == v as u32),
        "v128.const" => {
            if have.0 != ValType::V128 {
                return false;
            }
            let all = (have.1[1] as u128) << 64 | v as u128;
            match arg {
                "f32x4" => (0..4).all(|i| same(l[i + 2].atom(), 32, (all >> (i * 32)) as u32 as u64)),
                "f64x2" => (0..2).all(|i| same(l[i + 2].atom(), 64, have.1[i])),
                _ => wat::v128(&l[1..]).is_ok_and(|b| u128::from_le_bytes(b.0) == all),
            }
        }
        "ref.func" => have.0 == ValType::Func && v != NULL,
        "ref.extern" if arg.is_empty() => have.0 == ValType::Extern && v != NULL,
        "ref.null" => have.0.is_ref() && v == NULL,
        _ => constant(want).is_ok_and(|w| w.0 == have.0 && w.1[0] == v),
    }
}

fn file(path: &Path, score: &mut Score) {
    let src = std::fs::read(path).unwrap();
    let src = String::from_utf8_lossy(&src);
    let name = path.file_stem().unwrap().to_string_lossy().into_owned();
    let cmds = match wat::read(&src) {
        // A file may be the inside of one module.
        Ok(c) if c.iter().all(|c| matches!(c.head(), "func" | "memory")) => vec![Sx::List([vec![Sx::Atom("module".into())], c].concat())],
        Ok(c) => c,
        Err(e) => return score.unread.push(format!("{name}: {e}")),
    };
    let mut b = Bench::new();
    for (n, c) in cmds.iter().enumerate() {
        let r = catch_unwind(AssertUnwindSafe(|| command(&mut b, c)));
        let what = || format!("{name} #{n} {}: ", describe(c));
        match r {
            Ok(Ok(true)) => score.passed += 1,
            Ok(Ok(false)) => {}
            Ok(Err(e)) if e == "text" => score.text += 1,
            Ok(Err(e)) => match e.strip_prefix("unread: ") {
                Some(e) => {
                    score.unread.push(what() + e);
                    b.current = None;
                }
                None => score.failed.push(what() + &e),
            },
            Err(_) => {
                score.failed.push(what() + "panicked");
                return;
            }
        }
    }
}
fn describe(c: &Sx) -> String {
    let what = c.list().get(1).map_or(String::new(), |a| {
        a.list().iter().skip(1).take(4).map(|x| if let Sx::Str(_) = x { x.text() } else if x.atom().is_empty() { format!("({} {})", x.head(), x.list().get(1).map_or("", |a| a.atom())) } else { x.atom().into() }).collect::<Vec<_>>().join(" ")
    });
    format!("{} {}", c.head(), what.chars().take(100).collect::<String>())
}

/// Runs one command. `Ok(false)`: it wasn't a test.
fn command(b: &mut Bench, c: &Sx) -> Result<bool, String> {
    let l = c.list();
    let bytes = |m: &Sx| wat::module(m).map_err(|e| format!("unread: {e}"));
    let is_text = |m: &Sx| m.list().iter().take(3).any(|s| s.atom() == "quote");
    match c.head() {
        "module" => {
            let id = l.iter().skip(1).take(3).find(|s| s.atom().starts_with('$')).map(|s| s.atom().to_string());
            if l.get(1).is_some_and(|s| s.atom() == "instance") {
                let from = l.get(3).and_then(|s| b.defined.get(s.atom())).or(b.last_module.as_ref()).cloned().ok_or("no definition")?;
                let i = b.instantiate(from)?;
                b.current = Some(i);
                b.named.extend(id.map(|id| (id, i)));
                return Ok(true);
            }
            b.current = None;
            let m = Module::new(bytes(c)?).map_err(|e| {
                if e.message.contains("multiple memories") || e.message.contains("limits flags") { format!("unread: {e}") } else { format!("valid module refused: {e}") }
            })?;
            let m = Arc::new(m);
            if l.get(1).is_some_and(|s| s.atom() == "definition") {
                b.last_module = Some(m.clone());
                b.defined.extend(id.map(|id| (id, m)));
                return Ok(true);
            }
            let i = b.instantiate(m)?;
            b.current = Some(i);
            b.named.extend(id.map(|id| (id, i)));
            Ok(true)
        }
        "register" => {
            let inst = match l.get(2) {
                Some(s) => b.named.get(s.atom()).copied(),
                None => b.current,
            };
            b.registered.insert(l[1].text(), Source::Instance(inst.ok_or("unread: register")?));
            Ok(false)
        }
        "invoke" | "get" => {
            if b.current.is_none() {
                return Err("unread: no module".into());
            }
            b.action(c).map(|_| false)
        }
        "assert_return" => {
            if b.target(l[1].list()).is_none() {
                return Err("unread: no module".into());
            }
            match b.action(&l[1])? {
                End::Values(v) if v.len() == l.len() - 2 && v.iter().zip(&l[2..]).all(|(v, w)| matches(w, v)) => Ok(true),
                End::Values(v) => Err(format!("got {:x?}", v)),
                End::Trap(t) => Err(format!("trapped: {t}")),
                End::Throw => Err("threw".into()),
            }
        }
        "assert_trap" | "assert_exhaustion" => {
            if l[1].head() == "module" {
                let m = Arc::new(Module::new(bytes(&l[1])?).map_err(|e| format!("valid module refused: {e}"))?);
                return match b.instantiate(m) {
                    Err(e) if e.starts_with("trap") => Ok(true),
                    Err(e) => Err(e),
                    Ok(_) => Err("no trap".into()),
                };
            }
            if b.target(l[1].list()).is_none() {
                return Err("unread: no module".into());
            }
            match b.action(&l[1])? {
                End::Trap(_) => Ok(true),
                _ => Err("no trap".into()),
            }
        }
        "assert_exception" => {
            if b.target(l[1].list()).is_none() {
                return Err("unread: no module".into());
            }
            match b.action(&l[1])? {
                End::Throw => Ok(true),
                _ => Err("no exception".into()),
            }
        }
        "assert_invalid" | "assert_malformed" => {
            if is_text(&l[1]) {
                return Err("text".into());
            }
            match Module::new(bytes(&l[1])?) {
                Err(_) => Ok(true),
                Ok(_) => Err(format!("accepted, but: {}", l.get(2).map_or(String::new(), |s| s.text()))),
            }
        }
        "assert_unlinkable" => {
            let m = Arc::new(Module::new(bytes(&l[1])?).map_err(|e| format!("valid module refused: {e}"))?);
            match b.instantiate(m) {
                Err(e) if e.starts_with("link") => Ok(true),
                Err(e) => Err(e),
                Ok(_) => Err("linked".into()),
            }
        }
        h => Err(format!("unread: command {h}")),
    }
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut all: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    all.sort();
    for p in all {
        if p.is_dir() {
            files(&p, out);
        } else if p.extension().is_some_and(|e| e == "wast") {
            out.push(p);
        }
    }
}

#[test]
fn official_tests() {
    let Some(dir) = std::env::var_os("RUSTAFARI_WASM_SPEC") else { return };
    let only = std::env::var("RUSTAFARI_WASM_ONLY").unwrap_or_default();
    let mut list = Vec::new();
    files(Path::new(&dir), &mut list);
    let mut all = Score::default();
    for p in &list {
        if !p.to_string_lossy().contains(&only) {
            continue;
        }
        let mut s = Score::default();
        file(p, &mut s);
        if !s.failed.is_empty() || !s.unread.is_empty() || !only.is_empty() {
            println!("{}: {} passed, {} failed, {} unread, {} of the text form", p.strip_prefix(&dir).unwrap().display(), s.passed, s.failed.len(), s.unread.len(), s.text);
            let most = if only.is_empty() { 3 } else { 50 };
            s.failed.iter().take(most).for_each(|f| println!("    failed {f}"));
            s.unread.iter().take(if only.is_empty() { 1 } else { 10 }).for_each(|f| println!("    unread {f}"));
        }
        all.passed += s.passed;
        all.text += s.text;
        all.failed.extend(s.failed);
        all.unread.extend(s.unread);
    }
    println!("{} passed, {} failed, {} unread, {} of the text form", all.passed, all.failed.len(), all.unread.len(), all.text);
    assert!(all.failed.is_empty(), "{} failed", all.failed.len());
}
