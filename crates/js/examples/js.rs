//! Uruchamia pliki JavaScript: `cargo run --release -p rf-js --example js -- plik.js`.
//! Daje `console.log`, `print` i `performance.now`; `--stats` dopisuje pamięć,
//! a samo `--start` mierzy koszt pustego realmu.

use rf_js::{Value, Vm};
use std::time::Instant;

/// Pamięć procesu w kB: razem i część prywatna.
fn memory() -> (i64, i64) {
    let s = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
    let get = |name: &str| -> i64 {
        let l = s.lines().filter(|l| l.starts_with(name));
        l.filter_map(|l| l.split_whitespace().nth(1)?.parse::<i64>().ok()).sum()
    };
    (get("Rss:"), get("Private_"))
}
/// `--start`: czas utworzenia realmu i pamięć, jaką zajmuje.
fn startup() {
    let before = memory();
    let t = Instant::now();
    let first = Vm::new();
    let cold = t.elapsed();
    let after = memory();
    println!("pierwszy: {cold:?}, prywatnie +{} kB, {:?}", after.1 - before.1, first.stats());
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
    println!("kolejne: mediana {:?}, najszybszy {:?}", times[100], times[0]);
    let before = memory();
    let many: Vec<Vm> = (0..100).map(|_| Vm::new()).collect();
    println!("100 maszyn: {} kB na sztukę", (memory().1 - before.1) / many.len() as i64);
    let mut vm = Vm::new();
    let before = memory();
    for _ in 0..100 {
        vm.new_realm();
    }
    println!("100 realmów w jednej maszynie: {} kB na sztukę", (memory().1 - before.1) / 100);
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--start") {
        return startup();
    }
    let start = Instant::now();
    let mut vm = Vm::new();
    let ready = start.elapsed();
    let g = vm.global();
    let console = vm.object();
    vm.define_value(g, "console", console.into(), true);
    for (o, name) in [(console, "log"), (console, "error"), (g, "print")] {
        vm.define_fn(o, name, 1, |vm, a| {
            let mut out = Vec::new();
            for v in a.rest(vm, 0) {
                out.push(vm.to_text(v)?);
            }
            println!("{}", out.join(" "));
            Ok(Value::UNDEFINED)
        });
    }
    let perf = vm.object();
    vm.define_value(g, "performance", perf.into(), true);
    vm.define_fn(perf, "now", 0, move |_, _| Ok(Value::num(start.elapsed().as_secs_f64() * 1000.0)));
    let mut stats = false;
    let mut code = 0;
    for f in std::env::args().skip(1) {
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
        let r = vm.eval(&src, &f).and_then(|_| vm.run_microtasks());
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
    if stats {
        let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let peak = s.lines().find(|l| l.starts_with("VmHWM")).unwrap_or_default();
        eprintln!("realm: {ready:?}, {:?}, {peak}", vm.stats());
    }
    std::process::exit(code);
}
