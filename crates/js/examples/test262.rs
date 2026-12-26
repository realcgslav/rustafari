//! Runs the official ECMAScript tests on the engine.
//!
//! ```text
//! cargo run --release -p rf-js --example test262 -- PATH [options] [prefix...]
//! gzip -dc test262.tar.gz | cargo run ... --example test262 -- - language/
//! ```
//!
//! PATH is a clone of https://github.com/tc39/test262 or `-`, a tar archive from the input. Prefixes (such as
//! `built-ins/Array`) narrow the set down. Options: `--fails` lists failed tests with the reason, `--threads N`,
//! `--stress` collects garbage at every occasion, `--ms N` is the time limit of a test, `--part K/N` takes every Nth
//! test. `--again` runs each test twice, the second time with what the first learned about its functions.

use rf_js::{Handle, Known, ModuleId, ObjId, RealmId, Throw, Value, Vm};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::Path;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

type Files = HashMap<String, Vec<u8>>;

thread_local! {
    /// What earlier runs learned, with `--again`.
    static LEARNED: RefCell<Option<HashMap<[u8; 32], Option<Vec<u8>>>>> = const { RefCell::new(None) };
}

fn known(src: &str, module: bool) -> Option<Known> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    LEARNED.with_borrow_mut(|l| {
        let mut h = DefaultHasher::new();
        (src, module).hash(&mut h);
        let mut key = [0; 32];
        key[..8].copy_from_slice(&h.finish().to_le_bytes());
        l.as_mut().map(|l| Known { key, table: l.entry(key).or_default().clone() })
    })
}

/// Proposals outside of the published standard and things that the engine does not have.
const SKIP: &[&str] = &[
    "Temporal",
    "ShadowRealm",
    "decorators",
    "source-phase-imports",
    "source-phase-imports-module-source",
    "import-defer",
    "export-defer",
    "import-text",
    "import-bytes",
    "immutable-arraybuffer",
    "nonextensible-applies-to-private",
    "await-dictionary",
    "error-stack-accessor",
    "Iterator.prototype.join",
    "regexp-buffer-boundaries",
    "tail-call-optimization",
    "Atomics.waitAsync",
    "IsHTMLDDA",
    "Intl.DurationFormat",
    "Intl.Locale-info",
    "Intl.Era-monthcode",
];

#[derive(Default)]
struct Meta {
    includes: Vec<String>,
    flags: Vec<String>,
    features: Vec<String>,
    /// Phase and type of the expected error.
    negative: Option<(String, String)>,
}
fn meta(src: &str) -> Meta {
    let mut m = Meta::default();
    let Some((_, r)) = src.split_once("/*---") else { return m };
    let Some((y, _)) = r.split_once("---*/") else { return m };
    let mut key = "";
    let (mut phase, mut kind) = (String::new(), String::new());
    for l in y.split(['\n', '\r']) {
        let indented = l.starts_with([' ', '\t']);
        let t = l.trim();
        let mut item = t.strip_prefix("- ");
        if !indented && item.is_none() {
            let Some((k, v)) = t.split_once(':') else { continue };
            key = k;
            item = Some(v.trim());
        }
        if key == "negative" {
            if let Some((k, v)) = t.split_once(':') {
                match k {
                    "phase" => phase = v.trim().into(),
                    "type" => kind = v.trim().into(),
                    _ => {}
                }
            }
            continue;
        }
        let Some(v) = item else { continue };
        let list = match key {
            "includes" => &mut m.includes,
            "flags" => &mut m.flags,
            "features" => &mut m.features,
            _ => continue,
        };
        list.extend(v.trim_matches(['[', ']']).split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()));
    }
    m.negative = (!kind.is_empty()).then_some((phase, kind));
    m
}

/// Reads only the directories `test` and `harness`.
fn wanted(p: &str) -> bool {
    p.starts_with("harness/") || p.starts_with("test/")
}
fn read_dir(root: &Path, dir: &str, out: &mut Files) {
    let Ok(list) = std::fs::read_dir(root.join(dir)) else { return };
    for e in list.flatten() {
        let name = format!("{dir}/{}", e.file_name().to_string_lossy());
        match e.file_type() {
            Ok(t) if t.is_dir() => read_dir(root, &name, out),
            Ok(t) if t.is_file() => {
                out.insert(name, std::fs::read(e.path()).unwrap_or_default());
            }
            _ => {}
        }
    }
}
/// Prosty odczyt archiwum tar: nazwy ustar i rozszerzenia pax.
fn read_tar(mut r: impl Read, out: &mut Files) {
    let mut long = None;
    let mut h = [0u8; 512];
    while r.read_exact(&mut h).is_ok() && h[0] != 0 {
        let text = |a: usize, b: usize| {
            let s = &h[a..b];
            String::from_utf8_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())]).into_owned()
        };
        let size = usize::from_str_radix(text(124, 136).trim(), 8).unwrap_or(0);
        let mut data = vec![0; size.div_ceil(512) * 512];
        if r.read_exact(&mut data).is_err() {
            break;
        }
        data.truncate(size);
        match h[156] {
            b'x' => {
                let s = String::from_utf8_lossy(&data).into_owned();
                long = s.lines().find_map(|l| l.split_once(" path=").map(|x| x.1.to_string()));
            }
            b'0' | 0 => {
                let prefix = text(345, 500);
                let short = if prefix.is_empty() { text(0, 100) } else { format!("{prefix}/{}", text(0, 100)) };
                let name = long.take().unwrap_or(short);
                if let Some((_, rest)) = name.split_once('/')
                    && wanted(rest)
                {
                    out.insert(rest.into(), data);
                }
            }
            _ => long = None,
        }
    }
}

struct Host {
    files: &'static Files,
    modules: RefCell<HashMap<String, ModuleId>>,
}
fn resolve(base: &str, spec: &str) -> String {
    let mut parts: Vec<&str> = base.split('/').collect();
    parts.pop();
    for p in spec.split('/') {
        match p {
            "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}
/// Loads a module with its whole graph of dependencies.
fn load(vm: &mut Vm, h: &Rc<Host>, path: &str, kind: &str) -> Result<ModuleId, Throw> {
    let key = format!("{kind}:{path}");
    if let Some(m) = h.modules.borrow().get(&key) {
        return Ok(*m);
    }
    let Some(src) = h.files.get(path) else { return Err(vm.type_error(&format!("Cannot find module {path}"))) };
    let src = String::from_utf8_lossy(src);
    if kind == "json" {
        let g = vm.global();
        let json = vm.key("JSON");
        let json = vm.get(g, json)?;
        let parse = vm.key("parse");
        let parse = vm.get_v(json, parse)?;
        let s = vm.string(&*src);
        let v = vm.call_function(parse, json, &[s])?;
        let m = vm.value_module(path, v);
        h.modules.borrow_mut().insert(key, m);
        return Ok(m);
    }
    let m = vm.compile_module_known(&src, path, known(&src, true))?;
    h.modules.borrow_mut().insert(key, m);
    let mut deps = Vec::new();
    for (spec, kind) in vm.module_requests(m) {
        deps.push(load(vm, h, &resolve(path, &spec), &kind)?);
    }
    vm.set_module_deps(m, &deps);
    Ok(m)
}

/// The object `$262` that the tests need.
fn install(vm: &mut Vm, realm: RealmId, out: &Rc<RefCell<Vec<String>>>) -> ObjId {
    let g = vm.global();
    let o = vm.object();
    vm.define_value(o, "global", g.into(), true);
    let printed = out.clone();
    vm.define_fn(g, "print", 1, move |vm, a| {
        let v = a.at(vm, 0);
        let s = vm.to_text(v)?;
        printed.borrow_mut().push(s);
        Ok(Value::UNDEFINED)
    });
    vm.define_fn(o, "evalScript", 1, move |vm, a| {
        let v = a.at(vm, 0);
        let s = vm.to_text(v)?;
        vm.in_realm(realm, |vm| vm.eval(&s, "evalScript"))
    });
    vm.define_fn(o, "detachArrayBuffer", 1, |vm, a| {
        if let Some(b) = a.at(vm, 0).as_obj() {
            vm.detach(b);
        }
        Ok(Value::NULL)
    });
    vm.define_fn(o, "gc", 0, |vm, _| {
        vm.collect_garbage();
        Ok(Value::UNDEFINED)
    });
    let printed = out.clone();
    vm.define_fn(o, "createRealm", 0, move |vm, _| {
        let r = vm.new_realm();
        Ok(vm.in_realm(r, |vm| install(vm, r, &printed)).into())
    });
    vm.define_value(g, "$262", o.into(), false);
    o
}

/// Runs a test in one mode. `Err` carries the reason of a failure.
fn run(files: &'static Files, path: &str, src: &str, m: &Meta, strict: bool, opt: &Opt) -> Result<(), String> {
    let flag = |f: &str| m.flags.iter().any(|x| x == f);
    let mut vm = Vm::new();
    vm.set_gc_stress(opt.stress);
    vm.set_memory_limit(400 << 20);
    vm.set_can_block(!flag("CanBlockIsFalse"));
    vm.set_limit(Some(Duration::from_millis(opt.ms)), || None);
    let out = Rc::new(RefCell::new(Vec::new()));
    let host = Rc::new(Host { files, modules: Default::default() });
    install(&mut vm, RealmId::default(), &out);
    let h = host.clone();
    vm.set_import_handler(move |vm, r| {
        let m = load(vm, &h, &resolve(&r.referrer, &r.specifier), &r.kind);
        let m = m.map_err(|e| e.value());
        let _ = vm.finish_import(&r.promise, m);
    });
    let fail = |vm: &mut Vm, e: Throw| vm.describe(e).message;
    if !flag("raw") {
        let mut inc = vec!["assert.js", "sta.js"];
        if flag("async") {
            inc.push("doneprintHandle.js");
        }
        inc.extend(m.includes.iter().map(|s| s.as_str()));
        for i in inc {
            let s = files.get(&format!("harness/{i}")).map(|b| String::from_utf8_lossy(b)).unwrap_or_default();
            if let Err(e) = vm.compile_known(&s, i, known(&s, false)).and_then(|s| vm.run(&s)) {
                return Err(format!("{i}: {}", fail(&mut vm, e)));
            }
        }
    }
    let mut phase = "parse";
    let mut promise: Option<Handle> = None;
    let r = if flag("module") {
        match load(&mut vm, &host, path, "") {
            Ok(m) => {
                phase = "resolution";
                let r = vm.run_module(m);
                if let Ok(p) = &r {
                    phase = "runtime";
                    promise = Some(vm.handle(*p));
                }
                r.map(Value::from)
            }
            Err(e) => Err(e),
        }
    } else {
        let text = if strict { format!("\"use strict\";\n{src}") } else { src.to_string() };
        vm.compile_known(&text, path, known(&text, false)).and_then(|s| {
            phase = "runtime";
            vm.run(&s)
        })
    };
    let mut r = r.map(|_| ());
    if r.is_ok() {
        r = vm.run_microtasks();
    }
    LEARNED.with_borrow_mut(|l| {
        if let Some(l) = l {
            let keys: Vec<_> = l.keys().copied().collect();
            l.extend(vm.take_learned(&keys).into_iter().map(|(k, t)| (k, Some(t))));
        }
    });
    if r.is_ok()
        && let Some(p) = &promise
        && let Some(p) = p.obj(&vm)
        && let Some(Err(e)) = vm.promise_result(p)
    {
        // A syntax error in a dependency comes out before running.
        r = Err(Throw::new(e));
    }
    match (&m.negative, r) {
        (None, Err(e)) => Err(fail(&mut vm, e)),
        (None, Ok(())) if flag("async") => {
            let o = out.borrow();
            if o.iter().any(|s| s == "Test262:AsyncTestComplete") {
                Ok(())
            } else {
                Err(o.last().cloned().unwrap_or("brak wywołania $DONE".into()))
            }
        }
        (None, Ok(())) => Ok(()),
        (Some((p, t)), Ok(())) => Err(format!("oczekiwano {t} ({p})")),
        (Some((p, t)), Err(e)) => {
            let msg = fail(&mut vm, e);
            if !msg.starts_with(t.as_str()) && msg != format!("#<{t}>") {
                Err(format!("oczekiwano {t}, jest {msg}"))
            } else if p != phase && !(p == "resolution" && phase == "parse") {
                Err(format!("{t} w fazie {phase} zamiast {p}"))
            } else {
                Ok(())
            }
        }
    }
}

struct Opt {
    stress: bool,
    again: bool,
    ms: u64,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut path, mut only, mut fails, mut threads, mut part) = (None, Vec::new(), false, 4, (0, 1));
    let mut opt = Opt { stress: false, again: false, ms: 10_000 };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--fails" => fails = true,
            "--stress" => opt.stress = true,
            "--again" => opt.again = true,
            "--threads" => threads = args.next().and_then(|n| n.parse().ok()).unwrap_or(4),
            "--ms" => opt.ms = args.next().and_then(|n| n.parse().ok()).unwrap_or(10_000),
            "--part" => {
                let s = args.next().unwrap_or_default();
                let (a, b) = s.split_once('/').unwrap_or(("0", "1"));
                part = (a.parse().unwrap_or(0), b.parse().unwrap_or(1).max(1));
            }
            _ if path.is_none() => path = Some(a),
            _ => only.push(format!("test/{a}")),
        }
    }
    let Some(path) = path else {
        eprintln!("Podaj ścieżkę do test262 albo `-` i archiwum tar na wejściu.");
        std::process::exit(2);
    };
    let mut files = Files::new();
    if path == "-" {
        read_tar(std::io::stdin().lock(), &mut files);
    } else {
        for d in ["harness", "test"] {
            read_dir(Path::new(&path), d, &mut files);
        }
    }
    let files: &'static Files = Box::leak(Box::new(files));
    let mut list: Vec<&'static String> = files
        .keys()
        .filter(|p| p.starts_with("test/") && p.ends_with(".js") && !p.contains("_FIXTURE"))
        .filter(|p| only.is_empty() || only.iter().any(|o| p.starts_with(o.as_str())))
        .collect();
    list.sort();
    let list: Vec<_> = list.into_iter().skip(part.0).step_by(part.1).collect();

    // A panic is a bug of the engine, so we only write down what it says.
    thread_local!(static PANIC: RefCell<String> = const { RefCell::new(String::new()) });
    std::panic::set_hook(Box::new(|i| PANIC.with(|p| *p.borrow_mut() = i.to_string().replace('\n', " "))));
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    let start = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            let work = || {
                while let Some(p) = list.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let src = String::from_utf8_lossy(&files[*p]);
                    let m = meta(&src);
                    let has = |f: &str| m.flags.iter().any(|x| x == f);
                    let skip = m.features.iter().find(|f| SKIP.contains(&f.as_str())).cloned();
                    let skip = skip.or(src.contains("$262.agent").then(|| "agenci (wątki)".into()));
                    let skip = skip.or(p.starts_with("test/staging").then(|| "staging".into()));
                    if let Some(s) = skip {
                        results.lock().unwrap().push((*p, None, s));
                        continue;
                    }
                    let both = !["module", "raw", "onlyStrict", "noStrict"].iter().any(|f| has(f));
                    let modes: &[bool] = if both { &[false, true] } else { &[has("onlyStrict")] };
                    let mut res = Ok(());
                    for &strict in modes {
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            if opt.again {
                                LEARNED.set(Some(HashMap::new()));
                                _ = run(files, p, &src, &m, strict, &opt);
                            }
                            run(files, p, &src, &m, strict, &opt)
                        }));
                        res = r.unwrap_or_else(|_| Err(format!("PANIKA: {}", PANIC.with(|p| p.borrow().clone()))));
                        if let Err(e) = &mut res {
                            if strict && both {
                                e.push_str(" [strict]");
                            }
                            break;
                        }
                    }
                    let (ok, why) = match res {
                        Ok(()) => (true, String::new()),
                        Err(e) => (false, e),
                    };
                    results.lock().unwrap().push((*p, Some(ok), why));
                }
            };
            std::thread::Builder::new().stack_size(8 << 20).spawn_scoped(s, work).unwrap();
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort();
    let mut dirs: BTreeMap<String, [usize; 3]> = BTreeMap::new();
    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    let mut total = [0; 3];
    for (p, ok, why) in &results {
        let k = match ok {
            Some(true) => 0,
            Some(false) => 1,
            None => 2,
        };
        let dir: Vec<&str> = p.split('/').skip(1).take(2).filter(|d| !d.ends_with(".js")).collect();
        dirs.entry(dir.join("/")).or_default()[k] += 1;
        total[k] += 1;
        if k == 2 {
            *skipped.entry(why.clone()).or_default() += 1;
        } else if k == 1 && fails {
            println!("- {}: {}", &p[5..], why.chars().take(300).collect::<String>());
        }
    }
    let line = |name: &str, [ok, bad, skip]: [usize; 3]| {
        let all = (ok + bad).max(1);
        println!("{name:36} {ok:6} {bad:6} {skip:6} {:7.2}%", ok as f64 * 100.0 / all as f64);
    };
    println!("{:36} {:>6} {:>6} {:>6} {:>8}", "katalog", "udane", "błędne", "pomin.", "udane");
    for (d, c) in &dirs {
        line(d, *c);
    }
    line("RAZEM", total);
    println!("pominięte: {skipped:?}");
    println!("czas: {:.1} s", start.elapsed().as_secs_f64());
}
