//! Runs JavaScript files: `cargo run --release -p rf-js --example js -- file.js [-- arguments of the script]`.
//! Gives scripts `console.log`, `performance.now` and the functions of the JavaScriptCore shell that JetStream
//! needs. `--stats` adds memory, `--tables FILE` keeps what was learned about functions for the next run, and `--start` alone measures the cost of an empty realm.

use rf_js::{Args, Handle, JsResult, Value, Vm};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

/// Functions given to `setTimeout`, with the time when each is due.
type Timers = Rc<RefCell<Vec<(f64, Handle)>>>;

/// Memory of the process in kB: all of it and the private part.
fn memory() -> (i64, i64) {
    let s = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
    let get = |name: &str| -> i64 {
        let l = s.lines().filter(|l| l.starts_with(name));
        l.filter_map(|l| l.split_whitespace().nth(1)?.parse::<i64>().ok()).sum()
    };
    (get("Rss:"), get("Private_"))
}
/// `--start`: how long a realm takes to create and how much memory it takes.
fn startup() {
    let before = memory();
    let t = Instant::now();
    let first = Vm::new();
    let cold = t.elapsed();
    let after = memory();
    println!("first: {cold:?}, private +{} kB, {:?}", after.1 - before.1, first.stats());
    let mut times: Vec<_> = (0..200)
        .map(|_| {
            let t = Instant::now();
            let vm = Vm::new();
            let e = t.elapsed();
            drop(vm);
            e
        })
        .collect();
    times.sort();
    println!("next: median {:?}, fastest {:?}", times[100], times[0]);
    let before = memory();
    let many: Vec<Vm> = (0..100).map(|_| Vm::new()).collect();
    println!("100 machines: {} kB each", (memory().1 - before.1) / many.len() as i64);
    let mut vm = Vm::new();
    let before = memory();
    for _ in 0..100 {
        vm.new_realm();
    }
    println!("100 realms in one machine: {} kB each", (memory().1 - before.1) / 100);
}

fn read(vm: &mut Vm, a: Args) -> JsResult {
    let path = vm.to_text(a.at(vm, 0))?;
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => return Err(vm.type_error(&format!("{path}: {e}"))),
    };
    let binary = a.at(vm, 1);
    if !binary.is_undefined() && vm.to_text(binary)? == "binary" {
        return Ok(vm.array_buffer(bytes).into());
    }
    Ok(vm.string(&*String::from_utf8_lossy(&bytes)))
}
/// Adds to the current realm what the engine itself doesn't have.
fn install(vm: &mut Vm, start: Instant, timers: &Timers) {
    let g = vm.global();
    let console = vm.object();
    vm.define_value(g, "console", console.into(), true);
    let print = |vm: &mut Vm, a: Args| -> JsResult<String> {
        let mut out = Vec::new();
        for v in a.rest(vm, 0) {
            out.push(vm.to_text(v)?);
        }
        Ok(out.join(" "))
    };
    for (o, name) in [(console, "log"), (g, "print")] {
        vm.define_fn(o, name, 1, move |vm, a| {
            println!("{}", print(vm, a)?);
            Ok(Value::UNDEFINED)
        });
    }
    for (o, name) in [(console, "error"), (g, "printErr")] {
        vm.define_fn(o, name, 1, move |vm, a| {
            eprintln!("{}", print(vm, a)?);
            Ok(Value::UNDEFINED)
        });
    }
    let answer = |_: &mut Vm, v| Ok(v);
    let apart = |vm: &mut Vm, work: Box<dyn FnOnce() + Send>, done| {
        work();
        vm.queue_microtask(done, &[]);
    };
    let wasm = vm.web_assembly(rf_js::WasmHost { answer, apart });
    vm.define_value(g, "WebAssembly", wasm.into(), false);
    let perf = vm.object();
    vm.define_value(g, "performance", perf.into(), true);
    vm.define_fn(perf, "now", 0, move |_, _| Ok(Value::num(start.elapsed().as_secs_f64() * 1000.0)));
    vm.define_fn(g, "read", 1, read);
    vm.define_fn(g, "readFile", 1, read);
    vm.define_fn(g, "load", 1, |vm, a| {
        let path = vm.to_text(a.at(vm, 0))?;
        let src = read(vm, a)?;
        let src = vm.to_text(src)?;
        vm.eval(&src, &path)
    });
    vm.define_fn(g, "loadString", 1, |vm, a| {
        let src = vm.to_text(a.at(vm, 0))?;
        vm.eval(&src, "loadString")
    });
    let own = timers.clone();
    vm.define_fn(g, "setTimeout", 1, move |vm, a| {
        let wait = vm.to_number(a.at(vm, 1))?;
        let due = start.elapsed().as_secs_f64() * 1000.0 + wait.max(0.0);
        let f = vm.handle(a.at(vm, 0));
        let mut list = own.borrow_mut();
        let at = list.partition_point(|t| t.0 <= due);
        list.insert(at, (due, f));
        Ok(Value::UNDEFINED)
    });
    // Runs a text in a new realm and returns its global object.
    let timers = timers.clone();
    vm.define_fn(g, "runString", 1, move |vm, a| {
        let src = vm.to_text(a.at(vm, 0))?;
        let r = vm.new_realm();
        vm.in_realm(r, |vm| {
            install(vm, start, &timers);
            vm.eval(&src, "runString")?;
            Ok(vm.global().into())
        })
    });
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--start") {
        return startup();
    }
    let start = Instant::now();
    let mut vm = Vm::new();
    let ready = start.elapsed();
    let timers = Timers::default();
    install(&mut vm, start, &timers);
    let own = std::env::args().skip(1).skip_while(|a| a != "--").skip(1);
    let own = own.map(|a| vm.string(a.as_str())).collect();
    let (g, own) = (vm.global(), vm.array(own));
    vm.define_value(g, "arguments", own.into(), true);
    let mut stats = false;
    let mut tables = None;
    let mut code = 0;
    let mut files = std::env::args().skip(1).take_while(|a| a != "--");
    while let Some(f) = files.next() {
        if f == "--tables" {
            tables = files.next();
            continue;
        }
        if f == "--stats" {
            stats = true;
            continue;
        }
        let src = match std::fs::read(&f) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) => {
                eprintln!("{f}: {e}");
                std::process::exit(2);
            }
        };
        // With this option there is one file, so the table needs no key.
        let known = tables.as_ref().map(|t| rf_js::Known { key: [0; 32], table: std::fs::read(t).ok() });
        let mut r = vm.compile_known(&src, &f, known).and_then(|s| vm.run(&s)).and_then(|_| vm.run_microtasks());
        // Nothing else happens in this program, so timers run in their order without waiting for their time.
        while r.is_ok() && !timers.borrow().is_empty() {
            let f = timers.borrow_mut().remove(0).1.get(&vm);
            r = vm.call_function(f, Value::UNDEFINED, &[]).and_then(|_| vm.run_microtasks());
        }
        let mut errors: Vec<Value> = vm.take_errors().iter().map(|h| h.get(&vm)).collect();
        errors.extend(vm.take_rejections().iter().map(|r| r.1.get(&vm)));
        if let Err(e) = r {
            errors.insert(0, e.value());
        }
        for e in errors {
            let i = vm.describe(rf_js::Throw::new(e));
            eprintln!("{}:{}:{}: {}\n{}", i.file, i.line, i.column, i.message, i.stack);
            code = 1;
        }
    }
    if let (Some(t), Some((_, table))) = (tables, vm.take_learned(&[[0; 32]]).pop()) {
        std::fs::write(t, table).expect("the table is written");
    }
    if stats {
        let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let peak = s.lines().find(|l| l.starts_with("VmHWM")).unwrap_or_default();
        eprintln!("realm: {ready:?}, {:?}, longest pause: {:?}, {peak}", vm.stats(), vm.longest_pause());
    }
    std::process::exit(code);
}
