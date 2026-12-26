//! WebAssembly as scripts see it: values both ways, memories, exceptions, collections in the middle of calls, and limits.
//! The details of the interface are tested by web-platform-tests.

#[path = "../../wasm/tests/wat/mod.rs"]
mod wat;

use rf_js::{Value, Vm, WasmHost};
use std::time::{Duration, Instant};

const HOST: WasmHost = WasmHost {
    answer: |_, v| Ok(v),
    apart: |vm, work, done| {
        work();
        vm.call(done, Value::UNDEFINED, &[]).unwrap();
    },
};

/// An engine in which `bytes` is the module.
fn engine(module: &str) -> Vm {
    let mut vm = Vm::new();
    let (ns, g) = (vm.web_assembly(HOST), vm.global());
    vm.define_value(g, "WebAssembly", ns.into(), false);
    let bytes = wat::module(&wat::read(module).unwrap()[0]).unwrap();
    let list = bytes.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
    vm.eval(&format!("const bytes = new Uint8Array([{list}])"), "bytes").unwrap();
    vm
}
fn eval(vm: &mut Vm, script: &str) -> Value {
    vm.eval(script, "test.js").unwrap_or_else(|e| panic!("{}", vm.describe(e).message))
}
/// Runs a script twice, the second time with a collection every few steps, each of them checked.
fn gives(module: &str, script: &str, want: &str) {
    for stress in [false, true] {
        let mut vm = engine(module);
        vm.set_gc_stress(stress);
        let r = vm.eval(script, "test.js").and_then(|_| vm.run_microtasks()).and_then(|_| vm.eval("String(globalThis.out)", "out"));
        let text = match r {
            Ok(v) => vm.to_text(v).unwrap(),
            Err(e) => vm.describe(e).message,
        };
        assert_eq!(text, want, "stress {stress}");
    }
}

#[test]
fn values_go_both_ways() {
    gives(
        r#"(module (import "m" "f" (func $f (param i32 i64 f32 f64 externref) (result f64)))
            (func (export "g") (param i32 i64 f32 f64 externref) (result f64)
                local.get 0 local.get 1 local.get 2 local.get 3 local.get 4 call $f)
            (func (export "two") (result i64 externref) i64.const -1 ref.null extern)
            (func (export "id") (param externref) (result externref) local.get 0))"#,
        "const seen = [];
         const m = { f(...a) { seen.push(...a.map(x => typeof x + ':' + String(x))); return '2.5'; } };
         const { g, two, id } = new WebAssembly.Instance(new WebAssembly.Module(bytes), { m }).exports;
         seen.push(g(2 ** 32 + 5, -3n, 0.1, '1e3', 'text'), ...two(), id(undefined), id(null), id(m) === m, g.name, g.length);
         try { g(1, 2) } catch (e) { seen.push(e.name) }
         out = seen.join()",
        "number:5,bigint:-3,number:0.10000000149011612,number:1000,string:text,2.5,-1,,,,true,1,5,TypeError",
    );
}

#[test]
fn memory_grows_under_the_page() {
    gives(
        r#"(module (memory (export "mem") 1 4)
            (func (export "grow") (param i32) (result i32) local.get 0 memory.grow)
            (func (export "put") (param i32 i32) local.get 0 local.get 1 i32.store8)
            (func (export "get") (param i32) (result i32) local.get 0 i32.load8_u))"#,
        "const { mem, grow, put, get } = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;
         const old = mem.buffer, l = [old === mem.buffer, old.byteLength];
         new Uint8Array(old)[7] = 42;
         l.push(get(7), grow(1), old.byteLength, mem.buffer.byteLength, new Uint8Array(mem.buffer)[7]);
         put(65536, 9);
         l.push(new Uint8Array(mem.buffer)[65536], grow(9), mem.grow(1), get(65536), mem.buffer.byteLength);
         try { mem.buffer.transfer() } catch (e) { l.push(e.name) }
         const b = mem.toResizableBuffer();
         l.push(grow(1), b.byteLength, b === mem.buffer);
         try { get(1 << 20) } catch (e) { l.push(e.constructor === WebAssembly.RuntimeError, e.message) }
         out = l.join()",
        "true,65536,42,1,0,131072,42,9,-1,2,9,196608,TypeError,3,262144,true,true,memory access out of bounds",
    );
}

#[test]
fn everything_lives_as_long_as_needed() {
    gives(
        r#"(module (import "m" "make" (func $make (result externref))) (import "m" "check" (func $check (param externref)))
            (table (export "t") 2 funcref) (table $x 3 externref) (elem (i32.const 0) $loop)
            (func $loop (export "loop") (param i32) (local externref)
                (loop $l call $make local.set 1 i32.const 1 local.get 1 table.set $x
                    call $make drop
                    local.get 1 call $check i32.const 1 table.get $x call $check
                    local.get 0 i32.const 1 i32.sub local.tee 0 br_if $l)))"#,
        "let n = 0, bad = 0;
         const m = { make: () => ({ id: ++n, text: 'x' + n }), check: o => { if (o.text !== 'x' + o.id) bad++ } };
         // Only the table is kept, and through it the function, the instance and the imports.
         const t = new WebAssembly.Instance(new WebAssembly.Module(bytes), { m }).exports.t;
         t.get(0).mark = 'kept';
         t.get(0)(50);
         for (let i = 0; i < 300; i++) ({ i });
         t.get(0)(50);
         out = [n, bad, t.get(0).mark, t.get(0) === t.get(0), t.get(1)].join()",
        "200,0,kept,true,",
    );
}

#[test]
fn exceptions_cross() {
    gives(
        r#"(module (import "m" "f" (func $f)) (tag $t (export "t") (param i32 externref))
            (func (export "throw") (param externref) i32.const 7 local.get 0 throw $t)
            (func (export "pass") call $f)
            (func (export "catch") (result i32 externref)
                (block $b (result i32 externref) (try_table (catch $t $b) call $f) i32.const 0 ref.null extern)))"#,
        "let g;
         const m = { f() { g() } };
         const { t, throw: thrower, pass, catch: catcher } = new WebAssembly.Instance(new WebAssembly.Module(bytes), { m }).exports;
         const l = [], o = {}, error = new Error('mine');
         g = () => { throw error };
         try { pass() } catch (e) { l.push(e === error) }
         try { catcher() } catch (e) { l.push(e === error) }
         g = () => thrower(o);
         try { pass() } catch (e) { l.push(e instanceof WebAssembly.Exception, e.is(t), e.getArg(t, 0), e.getArg(t, 1) === o) }
         l.push(catcher()[1] === o);
         const own = new WebAssembly.Exception(t, [8, o]);
         g = () => { throw own };
         try { pass() } catch (e) { l.push(e === own) }
         l.push(catcher()[0]);
         out = l.join()",
        "true,true,true,true,7,true,true,true,8",
    );
}

#[test]
fn promises_and_errors() {
    gives(
        r#"(module (import "m" "x" (global i32)) (func (export "x") (result i32) global.get 0))"#,
        "const l = [];
         const add = p => p.then(v => l.push(v), e => l.push(e.name + (e instanceof WebAssembly.LinkError)));
         add(WebAssembly.instantiate(bytes, { m: { x: 6 } }).then(r => r.instance.exports.x()));
         add(WebAssembly.compile(bytes).then(m => WebAssembly.instantiate(m, { m: { x: 7 } })).then(i => i.exports.x()));
         add(WebAssembly.instantiate(bytes, { m: { x: '6' } }));
         add(WebAssembly.compile(new Uint8Array(3)));
         out = [WebAssembly.validate(bytes), WebAssembly.validate(bytes.slice(1)), l]",
        "true,false,CompileErrorfalse,LinkErrortrue,6,7",
    );
}

#[test]
fn a_page_cannot_freeze_or_fill_the_tab() {
    let loops = r#"(module (memory (export "mem") 1) (func (export "f") (loop br 0))
        (func (export "fill") (loop i32.const 0 i32.const 1 i32.const 65536 memory.fill br 0))
        (func $deep (export "deep") call $deep)
        (func (export "grow") (loop i32.const 16 memory.grow i32.const -1 i32.ne br_if 0)))"#;
    for f in ["f", "fill"] {
        let mut vm = engine(loops);
        eval(&mut vm, "const x = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports");
        vm.set_limit(Some(Duration::from_millis(50)), || None);
        let start = Instant::now();
        let e = vm.eval(&format!("try {{ x.{f}() }} catch {{ }}"), "").unwrap_err();
        assert!(e.is_termination());
        assert!(start.elapsed() < Duration::from_secs(5), "{f}");
        // The engine works on.
        vm.set_limit(None, || None);
        assert!(eval(&mut vm, "x.mem.buffer.byteLength === 65536").is_bool());
        // The same from another thread.
        let flag = vm.interrupter();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        assert!(vm.eval(&format!("x.{f}()"), "").unwrap_err().is_termination());
    }
    let mut vm = engine(loops);
    vm.set_memory_limit(64 << 20);
    // Garbage makes room: a hundred memories of 25 MB, of which at most two are alive at a time.
    let v = eval(&mut vm, "for (let i = 0; i < 100; i++) new WebAssembly.Memory({ initial: 400 }); 'fits'");
    assert_eq!(vm.to_text(v).unwrap(), "fits");
    let v = eval(&mut vm, "const x = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports; x.grow(); x.mem.buffer.byteLength >> 20");
    let mb = v.as_num().unwrap();
    assert!((40.0..=64.0).contains(&mb), "{mb} MB");
    let v = eval(&mut vm, "try { new WebAssembly.Memory({ initial: 2000 }) } catch (e) { e.name }");
    assert_eq!(vm.to_text(v).unwrap(), "RangeError");
    let v = eval(&mut vm, "try { x.deep() } catch (e) { e.name }");
    assert_eq!(vm.to_text(v).unwrap(), "RangeError");
}
