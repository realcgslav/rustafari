//! Runs an exported function of a module: `run FILE NAME ARGUMENTS..`. Whole numbers are `i32` or `i64`, as the function
//! wants, and others `f64`. Without a name it only reads the module. The module may import `clock_ms`, and nothing else does anything.

use rf_wasm::{Extern, ExternKind, Module, Outcome, Store, ValType};
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bytes = std::fs::read(&args[0]).expect("a file");
    let start = Instant::now();
    let module = Arc::new(Module::new(bytes).unwrap_or_else(|e| panic!("{e}")));
    let read = start.elapsed();
    let Some(name) = args.get(1) else {
        println!("read in {read:?}, {} functions, {} KB", module.func_count(), module.memory_used() / 1024);
        return;
    };
    let mut store = Store::default();
    let mut imports = Vec::new();
    for (i, x) in module.imports.iter().enumerate() {
        imports.push(match x.item {
            rf_wasm::Item::Func(_) => Extern::Host(i as u64),
            rf_wasm::Item::Memory(m) => Extern::Memory(store.new_memory(m).expect("memory")),
            _ => panic!("import {}.{}", x.module, x.name),
        });
    }
    let inst = store.instantiate(module.clone(), &imports).unwrap_or_else(|e| panic!("{e:?}"));
    let e = module.exports.iter().find(|e| *e.name == **name && e.kind == ExternKind::Func).expect("an exported function");
    let f = store.func(inst, e.index);
    let ty = store.func_type(store.type_of(f)).clone();
    let values: Vec<u64> = ty
        .params
        .iter()
        .zip(&args[2..])
        .map(|(t, a)| match t {
            ValType::F64 => a.parse::<f64>().unwrap().to_bits(),
            ValType::F32 => a.parse::<f32>().unwrap().to_bits() as u64,
            _ => a.parse::<i64>().unwrap() as u64,
        })
        .collect();
    let start = Instant::now();
    let call = store.begin(f, &values).unwrap();
    loop {
        match store.resume(10_000) {
            Outcome::Done => break,
            Outcome::Pause => {}
            Outcome::Host(h) => {
                let ms = start.elapsed().as_millis() as u64;
                let n = store.func_type(h.ty).results.len();
                store.give(&h, &[ms][..n]);
            }
            other => panic!("{other:?}"),
        }
    }
    let took = start.elapsed();
    let shown: Vec<String> = store
        .results(&call)
        .iter()
        .zip(&ty.results)
        .map(|(&v, t)| match t {
            ValType::I32 => (v as i32).to_string(),
            ValType::F32 => f32::from_bits(v as u32).to_string(),
            ValType::F64 => f64::from_bits(v).to_string(),
            _ => (v as i64).to_string(),
        })
        .collect();
    println!("{} in {:.1} ms", shown.join(" "), took.as_secs_f64() * 1000.0);
    store.finish(call);
}
