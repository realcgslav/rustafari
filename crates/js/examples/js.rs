//! Uruchamia pliki JavaScript: `cargo run --release -p rf-js --example js -- plik.js`.
//! Daje `console.log`, `print` i `performance.now`; `--stats` dopisuje pamięć.

use rf_js::{Value, Vm};
use std::time::Instant;

fn main() {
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
        eprintln!("realm: {ready:?}, {:?}", vm.stats());
    }
    std::process::exit(code);
}
