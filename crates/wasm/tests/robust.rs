//! What the official tests don't ask for: that the interpreter needs no stack however long it runs, that a damaged
//! module never ends in a panic, and that a program can be stopped anywhere.

mod wat;

use rf_wasm::{Extern, ExternKind, GlobalType, Item, Module, NULL, Outcome, Store, slots};
use std::path::Path;
use std::sync::Arc;

const SAMPLE: &str = r#"(module
    (type $two (func (param i32 i32) (result i32)))
    (memory (export "memory") 1 4)
    (table funcref (elem $add $sub))
    (global $g (mut i64) (i64.const 7))
    (data (i32.const 16) "some bytes to begin with")
    (func $add (type $two) (i32.add (local.get 0) (local.get 1)))
    (func $sub (type $two) (i32.sub (local.get 0) (local.get 1)))
    (func $down (param i32) (result i32)
        (if (result i32) (i32.eqz (local.get 0))
            (then (i32.const 5))
            (else (return_call $down (i32.sub (local.get 0) (i32.const 1))))))
    (func $pair (param i32) (result i32 i64) (local.get 0) (i64.const 3))
    (func (export "work") (param $n i32) (result i32)
        (local $i i32) (local $x i32) (local $d f64) (local $f f32) (local $v v128) (local $w i64)
        (loop $again
            (local.set $x (call_indirect (type $two) (local.get $x) (local.get $i) (i32.and (local.get $i) (i32.const 1))))
            (local.set $x (call $add (local.get $x) (i32.load (i32.add (i32.and (local.get $i) (i32.const 63)) (i32.const 4)))))
            (i32.store offset=64 (i32.and (local.get $i) (i32.const 1023)) (local.get $x))
            (i32.store8 (i32.const 9) (i32.const 77))
            (local.set $d (f64.add (local.get $d) (f64.mul (f64.convert_i32_s (local.get $x)) (f64.const 0.5))))
            (local.set $f (f32.sqrt (f32.abs (f32.demote_f64 (local.get $d)))))
            (local.set $v (i32x4.add (local.get $v) (i32x4.splat (local.get $x))))
            (local.set $v (i8x16.shuffle 0 1 2 3 20 21 22 23 8 9 10 11 28 29 30 31 (local.get $v) (v128.load (i32.const 64))))
            (local.set $x (i32.xor (local.get $x) (i32x4.extract_lane 2 (local.get $v))))
            (local.set $x (i32.div_u (local.get $x) (i32.or (local.get $i) (i32.const 1))))
            (global.set $g (i64.rotl (i64.add (global.get $g) (i64.extend_i32_u (local.get $x))) (i64.const 9)))
            (call $pair (local.get $x))
            (local.set $w) (local.set $x)
            (block $c (block $b (block $a
                (br_table $a $b $c (i32.rem_u (local.get $i) (i32.const 5))))
                (local.set $x (i32.add (local.get $x) (i32.trunc_sat_f32_s (local.get $f)))))
                (local.set $x (select (local.get $x) (i32.const 11) (i64.gt_s (global.get $g) (local.get $w)))))
            (br_if $again (i32.lt_s (local.tee $i (i32.add (local.get $i) (i32.const 1))) (local.get $n))))
        (memory.fill (i32.const 0) (i32.const 1) (i32.const 8))
        (i32.add (local.get $x) (call $down (local.get $n)))))"#;

fn bytes(text: &str) -> Vec<u8> {
    wat::module(&wat::read(text).unwrap()[0]).unwrap()
}

/// Runs a call, `fuel` jumps at a time, and at most `pauses` times.
fn run(store: &mut Store, func: u64, args: &[u64], fuel: i32, pauses: usize) -> Option<Vec<u64>> {
    let call = store.begin(func, args).ok()?;
    let mut left = pauses;
    let done = loop {
        match store.resume(fuel) {
            Outcome::Done => break true,
            Outcome::Pause if left > 0 => left -= 1,
            Outcome::Host(h) => {
                let n = slots(&store.func_type(h.ty).results) as usize;
                store.give(&h, &vec![0; n]);
            }
            _ => break false,
        }
    };
    let out = done.then(|| store.results(&call).to_vec());
    store.finish(call);
    out
}

fn work(n: u64, fuel: i32) -> u32 {
    let module = Arc::new(Module::new(bytes(SAMPLE)).unwrap());
    let mut store = Store::default();
    let inst = store.instantiate(module.clone(), &[]).unwrap();
    let f = module.exports.iter().find(|e| *e.name == *"work").unwrap().index;
    let f = store.func(inst, f);
    run(&mut store, f, &[n], fuel, usize::MAX).unwrap()[0] as u32
}

#[test]
fn long_loops_need_no_stack() {
    // Millions of operations: one that kept only some bytes for each would run out of this stack at once.
    let t = std::thread::Builder::new().stack_size(128 << 10).spawn(|| work(200_000, i32::MAX)).unwrap();
    assert_eq!(t.join().unwrap(), work(200_000, 1000));
}

#[test]
fn stopping_anywhere_changes_nothing() {
    let want = work(40, i32::MAX);
    for fuel in 1..60 {
        assert_eq!(work(40, fuel), want, "with {fuel}");
    }
}

/// Instantiates a module with made-up imports and calls everything it exports.
fn try_out(module: Module) {
    let module = Arc::new(module);
    let mut store = Store::default();
    store.memory_limit = 1 << 22;
    let mut imports = Vec::new();
    for i in &module.imports {
        imports.push(match i.item {
            Item::Func(_) => Extern::Host(1),
            Item::Memory(m) => match store.new_memory(m) {
                Some(m) => Extern::Memory(m),
                None => return,
            },
            Item::Table(t) => match store.new_table(t, NULL) {
                Some(t) => Extern::Table(t),
                None => return,
            },
            Item::Global(GlobalType { ty, mutable }) => Extern::Global(store.new_global(GlobalType { ty, mutable }, if ty.is_ref() { [NULL, 0] } else { [1, 2] })),
            _ => return,
        });
    }
    let Ok(inst) = store.instantiate(module.clone(), &imports) else { return };
    let start = store.start(inst);
    let exported = module.exports.iter().filter(|e| e.kind == ExternKind::Func).map(|e| store.func(inst, e.index)).collect::<Vec<_>>();
    for f in start.into_iter().chain(exported) {
        if store.host_of(f).is_some() {
            continue;
        }
        let params = store.func_type(store.type_of(f)).params.clone();
        let args: Vec<u64> = params.iter().flat_map(|t| if t.is_ref() { vec![NULL] } else { vec![3; t.slots() as usize] }).collect();
        run(&mut store, f, &args, 500, 4);
    }
}

#[test]
fn damaged_modules_do_not_panic() {
    let mut modules = vec![bytes(SAMPLE)];
    // With the official tests at hand, all their modules too.
    if let Some(dir) = std::env::var_os("RUSTAFARI_WASM_SPEC") {
        collect(Path::new(&dir), &mut modules);
    }
    let rounds = std::env::var("RUSTAFARI_WASM_ROUNDS").map_or(if modules.len() > 1 { 40 } else { 4000 }, |n| n.parse().unwrap());
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as usize % n.max(1)
    };
    let (mut valid, mut refused) = (0, 0);
    for original in &modules {
        for _ in 0..rounds {
            let mut b = original.clone();
            for _ in 0..1 + random(3) {
                let at = random(b.len().saturating_sub(8)) + 8.min(b.len() - 1);
                match random(6) {
                    0 => b[at] = random(256) as u8,
                    1 => b[at] ^= 1 << random(8),
                    2 => b[at] = b[at].wrapping_add(1),
                    3 => {
                        b.remove(at);
                    }
                    4 => b.insert(at, random(256) as u8),
                    // Another byte of the same module is an operation that makes sense more often.
                    _ => b[at] = original[random(original.len())],
                }
            }
            match Module::new(b) {
                Ok(m) => {
                    valid += 1;
                    try_out(m);
                }
                Err(_) => refused += 1,
            }
        }
    }
    println!("{} modules: {valid} damaged ones were valid, {refused} refused", modules.len());
    assert!(valid > 0 && refused > 0);
}

fn collect(dir: &Path, out: &mut Vec<Vec<u8>>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|e| e == "wast")
            && let Ok(all) = wat::read(&String::from_utf8_lossy(&std::fs::read(&p).unwrap()))
        {
            let read = all.iter().filter(|s| s.head() == "module").filter_map(|m| std::panic::catch_unwind(|| wat::module(m)).ok()?.ok());
            out.extend(read.filter(|b| b.len() > 12).take(20));
        }
    }
}
