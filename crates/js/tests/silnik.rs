//! Szybkie testy silnika: język, obiekty wbudowane, API gospodarza i wrogie wejście.
//! Pełną zgodność mierzy `examples/test262.rs`.

use rf_js::{HostClass, JsResult, ObjId, PropKey, Value, Vm};
use std::rc::Rc;
use std::time::{Duration, Instant};

fn run(src: &str) -> String {
    let mut vm = Vm::new();
    vm.set_limit(Some(Duration::from_secs(90)), || None);
    // Gęste odśmiecanie wykrywa wartości, o których zapomniał silnik.
    vm.set_gc_stress(true);
    text(&mut vm, src)
}
fn text(vm: &mut Vm, src: &str) -> String {
    let r = vm.eval(src, "t.js").and_then(|v| {
        let h = vm.handle(v);
        vm.run_microtasks()?;
        vm.to_text(h.get(vm))
    });
    r.unwrap_or_else(|e| vm.describe(e).message)
}
#[track_caller]
fn check(list: &[(&str, &str)]) {
    for (src, want) in list {
        assert_eq!(run(src), *want, "{src}");
    }
}

/// `super()` used to bind the `this` that an arrow function had captured in the function around the class.
#[test]
fn super_inside_a_function_with_a_captured_this() {
    check(&[("(function () { let g = () => this; class A {} class B extends A { constructor() { super(); this.x = 1 } } return new B().x + new B().x })()", "2")]);
}

/// Minified code reuses a parameter's name for a part of it.
#[test]
fn a_pattern_overwrites_its_own_source() {
    check(&[
        ("(function (e) { var { a: e, b: t } = e; return e + t })({ a: 1, b: 2 })", "3"),
        ("(function (e) { var { a: e = 5, ...t } = e; return e + t.b })({ b: 2 })", "7"),
        ("(function (e) { let { a = (e = null, 1), b } = e; return a + b })({ b: 2 })", "3"),
    ]);
}

/// A page that rejects a promise with a blank error used to take the whole browser down.
#[test]
fn errors_without_name_and_message() {
    check(&[
        ("const e = new Error; e.name = ''; throw e", "Error"),
        ("const e = new Error; Object.setPrototypeOf(e, null); throw e", "Error"),
        ("const e = new Error; e.name = e; e.message = e; throw e", "Error"),
        ("const e = new Error; e.name = ''; try { null.x = e; Symbol() + e } catch (x) { x.name }", "TypeError"),
        ("const e = new Error; e.name = ''; try { e() } catch (x) { x.name }", "TypeError"),
    ]);
}

#[test]
fn skladnia() {
    check(&[
        ("let {a, b: [c = 5, ...d], ...r} = {a: 1, b: [, 2, 3], x: 7, y: 8}; [a, c, d, JSON.stringify(r)].join('|')", "1|5|2,3|{\"x\":7,\"y\":8}"),
        ("class A { #x = 1; static n = 0; get x() { return this.#x } set x(v) { this.#x = v } static { A.n = 4 } } let a = new A; a.x += 2; a.x + A.n", "7"),
        ("class A { f() { return 'A' } } class B extends A { f() { return super.f() + 'B' } } new B().f()", "AB"),
        ("function* g() { const x = yield 1; yield x * 2 } const i = g(); i.next(); i.next(21).value", "42"),
        ("let s = ''; for (const [k, v] of new Map([['a', 1], ['b', 2]])) s += k + v; s", "a1b2"),
        ("let f = []; for (let i = 0; i < 3; i++) f.push(() => i); f.map(g => g()).join()", "0,1,2"),
        ("let o = null; `${o?.a.b.c} ${o ?? 'brak'} ${2 ** 10} ${10n ** 20n}`", "undefined brak 1024 100000000000000000000"),
        ("a: for (let i = 0; ; i++) { for (;;) { if (i > 2) break a; continue a } } 'ok'", "ok"),
        ("function f() { try { return 'a' } finally { f.x = 'b' } } f() + f.x", "ab"),
        ("typeof niema + (() => { try { x; let x } catch (e) { return e.name } })()", "undefinedReferenceError"),
        ("(function () { return typeof this }).call(1) + (function () { 'use strict'; return typeof this }).call(1)", "objectnumber"),
        ("var x = 1; { function x2() {} } typeof x2 + eval('var y = 3; x + y')", "function4"),
        ("let l = []; { using a = { [Symbol.dispose]() { l.push('a') } }; l.push('b') } l.join()", "b,a"),
        ("class P { #m() { return 1 } t() { return eval('this.#m()') } } new P().t()", "1"),
        ("((a, b = a, ...c) => a + b + c.length)(1, undefined, 2, 3)", "4"),
        ("x = 1 +;", "SyntaxError: Unexpected token ';'"),
    ]);
}

/// Small built-in functions called over and over take a shorter way, which has to give up on anything unusual.
#[test]
fn the_short_way_into_small_functions() {
    check(&[
        ("[NaN, -1, 1.5, 9, '1', undefined].map(i => 'abc'.charCodeAt(i)).join()", "97,NaN,98,NaN,98,97"),
        ("[-1, 1, 3].map(i => 'abc'.charAt(i) + '|' + 'abc'.at(i)).join()", "|c,b|b,|undefined"),
        ("'abcd'.slice(1, 3) + 'abcd'.slice(-2) + 'abcd'.substring(3, 1) + 'abcd'.slice(2, 9) + 'abcd'.slice(3, 1)", "bccdbccd"),
        ("'a1b'.includes(1) + '|' + 'aa'.indexOf('a', 1) + '|' + 'ab'.startsWith('b', 1) + '|' + 'ab'.endsWith('a', 1)", "true|1|true|true"),
        ("let r = 'x'.repeat(30); (r + 'żółw').includes('żó') + '|' + (r + r).indexOf(r + 'x')", "true|0"),
        ("try { 'a'.includes(/a/) } catch (e) { e.name }", "TypeError"),
        ("(300).toString() + (300).toString(16) + (-300).toString() + (3.5).toString() + (300).toString()", "30012c-3003.5300"),
        ("[Math.max(-0, 0), Math.min(0, -0)].map(v => 1 / v).join() + Math.max(1, NaN) + Math.max('3', 2) + Math.min(1.5, 2)", "Infinity,-InfinityNaN31.5"),
        ("const m = new Map([[1, 'a'], ['k', 'b'], [NaN, 'c'], [0, 'd']]); m.get(1) + m.get('k') + m.get(NaN) + m.get(-0) + m.get(2) + m.has('k') + m.has()", "abcdundefinedtruefalse"),
        ("try { Map.prototype.get.call(new Set, 1) } catch (e) { e.name }", "TypeError"),
        ("const w = new WeakMap, k = {}; w.set(k, 5); w.get(k) + '|' + w.get({}) + '|' + w.has(1)", "5|undefined|false"),
        ("const o = { a: 1, 7: 1 }; [o.hasOwnProperty('a'), o.hasOwnProperty('b'), o.hasOwnProperty('7'), o.hasOwnProperty(7), [1].hasOwnProperty('length')].join()", "true,false,true,true,true"),
        ("[Array.isArray([]), Array.isArray(new Proxy([], {})), Array.isArray(), Array.isArray({})].join()", "true,true,false,false"),
        // A text of a number has to survive collections and be right for numbers that share a place.
        ("let t = 0; for (let i = 0; i < 200000; i++) { const s = i.toString() + ':' + (i % 512).toString(); if (s !== `${i}:${i % 512}`) t++; } t", "0"),
    ]);
}

#[test]
fn wbudowane() {
    check(&[
        ("[3, 1, 10, 2].sort() + '|' + [3, 1, 10].sort((a, b) => a - b)", "1,10,2,3|1,3,10"),
        ("Object.entries({b: 1, a: 2, 1: 3}).join(';')", "1,3;b,1;a,2"),
        ("JSON.stringify({a: [1, {b: undefined}], d: new Date(0), t: 'ż\\n'}, null, 1)", "{\n \"a\": [\n  1,\n  {}\n ],\n \"d\": \"1970-01-01T00:00:00.000Z\",\n \"t\": \"ż\\n\"\n}"),
        ("JSON.parse('{\"a\": [1, 2, {\"b\": null}]}').a[2].b", "null"),
        ("'2024-05-17'.replace(/(?<r>\\d+)-(?<m>\\d+)-(?<d>\\d+)/u, '$<d>.$<m>.$<r>')", "17.05.2024"),
        ("[...'aXbXc'.matchAll(/x/gi)].map(m => m.index).join()", "1,3"),
        ("/(?<=\\$)\\d+(?!\\.)/.exec('cena $42 zł')[0]", "42"),
        ("'zażółć'.toUpperCase().normalize('NFD').length", "9"),
        ("(0.1 + 0.2) + ' ' + (1234.5678).toFixed(2) + ' ' + (255).toString(16) + ' ' + 1e21", "0.30000000000000004 1234.57 ff 1e+21"),
        ("new Uint8Array(new Uint16Array([0x1234]).buffer).join() + new Float32Array([0.1])[0]", "52,180.10000000149011612"),
        ("new Proxy({}, { get: (t, k) => k + '!' }).abc", "abc!"),
        ("Reflect.ownKeys({b: 1, [Symbol.iterator]: 2, 0: 3}).length", "3"),
        ("structured = Object.groupBy([1, 2, 3], x => x % 2 ? 'n' : 'p'); structured.n.join()", "1,3"),
        ("let w = new WeakMap, k = {}; w.set(k, 5); w.get(k) + [...new Set([1, 1, 2])].length", "7"),
        ("new Intl.NumberFormat('pl-PL', {style: 'currency', currency: 'PLN'}).format(1234567.5)", "1\u{a0}234\u{a0}567,50\u{a0}zł"),
        ("new Date(Date.UTC(2024, 1, 29, 12)).toISOString()", "2024-02-29T12:00:00.000Z"),
        ("Symbol('x').toString() + Symbol.for('a').description", "Symbol(x)a"),
    ]);
}

/// `await` in the body of a function that is a default value belongs to that function, not to the parameters.
#[test]
fn names_of_languages_regions_and_currencies() {
    let of = |lang: &str, kind: &str, code: &str| format!("new Intl.DisplayNames('{lang}', {{type: '{kind}'}}).of('{code}')");
    check(&[
        (&of("pl", "language", "en-US"), "angielski amerykański"),
        (&of("pl", "language", "zh-Hant-TW"), "chiński tradycyjny (Tajwan)"),
        (&of("cs", "language", "cs"), "čeština"),
        (&of("en", "region", "pl"), "Poland"),
        (&of("de", "currency", "PLN"), "Polnischer Złoty"),
        (&of("en", "dateTimeField", "era"), "era"),
        (&of("en", "region", "QQ"), "QQ"),
        ("new Intl.DisplayNames('en', {type: 'region', fallback: 'none'}).of('QQ') === undefined", "true"),
        ("let n = new Intl.DisplayNames('en', {type: 'currency', fallback: 'none'}), c = Intl.supportedValuesOf('currency'); c.includes('SEK') && c.every(x => n.of(x))", "true"),
        ("try { new Intl.DisplayNames('en', {type: 'region'}).of(2 ** 50) } catch (e) { e.name }", "RangeError"),
        ("try { Intl.DisplayNames.prototype.resolvedOptions.call(new Intl.ListFormat()) } catch (e) { e.name }", "TypeError"),
    ]);
}

#[test]
fn await_in_parameters() {
    let mut vm = Vm::new();
    vm.eval("var out; (async (a, b = async () => { await 1; return a + 1; }, c = async function () { await 2; return 3; }) => { out = [await b(), await c()].join(); })(1)", "t.js").unwrap();
    vm.run_microtasks().unwrap();
    assert_eq!(text(&mut vm, "out"), "2,3");
    for bad in ["async (a = await 1) => a", "async (a = () => { await 1; }) => a", "async (a = async () => { await 1; }, b = await 2) => a"] {
        assert!(vm.eval(bad, "t.js").is_err(), "{bad}");
    }
}

#[test]
fn obietnice() {
    let mut vm = Vm::new();
    vm.set_gc_stress(true);
    let src = "var l = [];
        (async () => { l.push(1); await null; l.push(4); try { await Promise.reject(new Error('x')) } catch (e) { l.push(e.message) } })();
        Promise.resolve().then(() => l.push(5));
        l.push(2);
        Promise.all([1, Promise.resolve(2)]).then(v => l.push('w' + v));
        (async () => { for await (const x of (async function* () { yield 7 })()) l.push(x) })();
        l.push(3);";
    vm.eval(src, "t.js").unwrap();
    vm.run_microtasks().unwrap();
    let mut l = text(&mut vm, "l.sort().join()");
    assert_eq!(l, "1,2,3,4,5,7,w1,2,x");
    vm.eval("Promise.reject(new RangeError('nikt nie łapie')); 0", "t.js").unwrap();
    vm.run_microtasks().unwrap();
    let lost = vm.take_rejections();
    assert_eq!(lost.len(), 1);
    let v = lost[0].1.get(&vm);
    l = vm.to_text(v).unwrap();
    assert_eq!(l, "RangeError: nikt nie łapie");
}

#[test]
fn moduly() {
    let mut vm = Vm::new();
    let a = vm.compile_module("import def, { n, inc } from './b.js'; inc(); globalThis.w = def + n; export * from './b.js';", "a.js").unwrap();
    assert_eq!(vm.module_requests(a), [("./b.js".to_string(), String::new())]);
    let b = vm.compile_module("export let n = 1; export function inc() { n++ } export default 'd'", "b.js").unwrap();
    vm.set_module_deps(a, &[b]);
    let p = vm.run_module(a).unwrap();
    vm.run_microtasks().unwrap();
    assert!(matches!(vm.promise_result(p), Some(Ok(_))));
    assert_eq!(text(&mut vm, "w"), "d2");
}

/// Lista jak `NodeList`: indeksy, `length` i nazwy.
struct Lista;
impl HostClass for Lista {
    fn exotic(&self) -> bool {
        true
    }
    fn get(&self, vm: &mut Vm, this: ObjId, key: PropKey) -> JsResult<Option<Value>> {
        let list = vm.host_data::<Vec<String>>(this).cloned().unwrap_or_default();
        let hit = match key.as_index() {
            Some(i) => list.get(i as usize).cloned(),
            None => {
                let name = vm.key_text(key);
                list.into_iter().find(|x| *x == name)
            }
        };
        Ok(hit.map(|s| vm.string(s)))
    }
    fn set(&self, vm: &mut Vm, this: ObjId, key: PropKey, value: Value) -> JsResult<bool> {
        let s = vm.to_text(value)?;
        match (key.as_index(), vm.host_data_mut::<Vec<String>>(this)) {
            (Some(i), Some(list)) if (i as usize) < list.len() => list[i as usize] = s,
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn keys(&self, vm: &mut Vm, this: ObjId) -> JsResult<Vec<PropKey>> {
        let n = vm.host_data::<Vec<String>>(this).map_or(0, |l| l.len());
        Ok((0..n as u32).map(PropKey::index).collect())
    }
    fn writable(&self) -> bool {
        true
    }
}

#[test]
fn obiekty_gospodarza() {
    let mut vm = Vm::new();
    vm.set_gc_stress(true);
    let (_, proto) = vm.define_class("Lista", 0, None, |vm, _| Err(vm.type_error("Illegal constructor")));
    vm.define_accessor(proto, "length", |vm, a| Ok(Value::int(vm.host_data::<Vec<String>>(a.this).map_or(0, |l| l.len()) as i32)), None);
    let o = vm.new_host_object(Rc::new(Lista), proto, Box::new(vec!["a".to_string(), "b".to_string()]));
    let g = vm.global();
    vm.define_value(g, "lista", o.into(), true);
    for (src, want) in [
        ("lista.length + lista[0] + lista.b + lista[5]", "2abundefined"),
        ("lista[1] = 'c'; [].map.call(lista, x => x + x).join()", "aa,cc"),
        ("Object.keys(lista).join() + (1 in lista) + (2 in lista)", "0,1truefalse"),
        ("lista.inne = 5; lista.inne + ' ' + (lista instanceof Lista) + ' ' + lista", "5 true [object Lista]"),
        ("new Lista()", "TypeError: Illegal constructor"),
        ("let s = 0; for (let i = 0; i < 100; i++) s += lista[i % 2].length; s", "100"),
    ] {
        assert_eq!(text(&mut vm, src), want, "{src}");
    }
}

#[test]
fn uchwyty_i_pamiec() {
    let mut vm = Vm::new();
    let v = vm.eval("({ a: 1, cykl: null })", "t.js").unwrap();
    let h = vm.handle(v);
    let w = vm.weak_handle(v.as_obj().unwrap());
    vm.scope(|vm| vm.collect_garbage());
    assert!(w.get(&vm).is_some());
    drop(h);
    // Wartości z końca `eval` żyją do końca zakresu gospodarza.
    let w = vm.scope(|vm| {
        let o = vm.object();
        vm.weak_handle(o)
    });
    vm.collect_garbage();
    assert!(w.get(&vm).is_none());
    // Cykle i domknięcia nie mogą zostawać.
    let make = "for (let i = 0; i < 20000; i++) { let a = { t: [i] }, b = { a, f: () => a }; a.b = b }";
    vm.scope(|vm| vm.eval(make, "t.js").map(|_| ()).unwrap());
    vm.collect_garbage();
    let one = vm.stats();
    for _ in 0..5 {
        vm.scope(|vm| vm.eval(make, "t.js").map(|_| ()).unwrap());
    }
    vm.collect_garbage();
    let many = vm.stats();
    assert!(many.objects <= one.objects + 16, "{one:?} {many:?}");
    assert!(many.envs <= one.envs + 16, "{one:?} {many:?}");
}

/// Objects read from a `WeakRef` live until the end of the job, but reading them again must cost nothing.
#[test]
fn reading_a_weak_reference_again_takes_no_memory() {
    let mut vm = Vm::new();
    vm.set_memory_limit(24 << 20);
    let v = vm.eval("const r = new WeakRef({ n: 1 }), all = []; let s = 0; for (let i = 0; i < 3e6; i++) { s += r.deref().n; if (i % 8 === 0) all[i % 5000] = [i]; } s", "t.js").ok().expect("the limit of memory");
    assert_eq!(v.as_num(), Some(3e6));
    assert!(vm.stats().bytes < 16 << 20, "{} bytes", vm.stats().bytes);
}

/// The limit of memory counts what is alive, and not the garbage waiting for the collector.
#[test]
fn garbage_does_not_reach_the_limit_of_memory() {
    let mut vm = Vm::new();
    // An array counts twice in the estimate, by its contents and by its capacity.
    vm.set_memory_limit(64 << 20);
    let v = vm.eval("const held = new Array(3e6).fill(1.5); let n = 0; for (let i = 0; i < 200; i++) n += new Array(1e5).fill(i).length; n + held.length", "t.js");
    assert_eq!(v.ok().expect("the limit of memory").as_num(), Some(23e6));
    assert!(vm.eval("const more = []; while (true) more.push([1, 2, 3]);", "t.js").is_err());
}

/// Weak collections lose entries at the very end of a collection, which must not cost them their own mark.
#[test]
fn weak_collections_survive_their_dead_entries() {
    check(&[(
        "let m = new WeakMap(), s = new WeakSet(), r = new WeakRef({}), f = new FinalizationRegistry(() => 0), k = {};
        for (let i = 0; i < 3000; i++) { const o = {}; m.set(o, [i]); s.add(o); f.register(o, i, o); m.set(k, { v: i }); }
        [typeof m.set, m.get(k).v, s.has(k), typeof r.deref, typeof f.register].join()",
        "function,2999,false,function,function",
    )]);
}

/// Long lists are looked through in parts between which scripts change them. The check that comes with every collection
/// finds what was missed.
#[test]
fn long_lists_change_while_they_are_marked() {
    check(&[(
        "const N = 3000, a = [], d = {}, m = new Map, s = new Set, w = new WeakMap, keys = [];
        for (let i = 0; i < N; i++) { a.push({ i }); d['k' + i] = { i }; m.set({ i }, [i]); s.add('s' + i); keys.push({ i }); w.set(keys[i], { i }); }
        let sum = 0;
        for (let i = 0; i < 1500; i++) {
            // From the part that waits to the part that was seen, and the other way round.
            a.push(a.shift()); a[i] = { i: a[i].i, n: [i] }; a.push({ i: a.pop().i });
            a.splice(i, 1, { i: 0 }); if (i % 100 == 0) a.reverse();
            d['n' + i] = [i]; delete d['k' + i]; d['k' + (N - 1 - i)] = { i };
            const k = m.keys().next().value; m.delete(k); m.set({ i: k.i }, [k.i]);
            s.delete('s' + i); s.add('t' + i);
            const old = keys[i]; keys[i] = { i }; w.set(keys[i], { i: w.get(old).i }); w.set(keys[N - 1 - i], [i]);
        }
        for (const x of a) sum += x.i >= 0;
        for (const x in d) sum += d[x] !== undefined;
        for (const [k, v] of m) sum += k.i === v[0];
        for (const x of s) sum += x.length > 1;
        for (const k of keys) sum += typeof w.get(k) == 'object';
        [sum, a.length, m.size, s.size].join()",
        "15000,3000,3000,3000",
    )]);
    // One kind of change at a time, because another one would have the whole list looked through again.
    check(&[
        (
            "const q = []; for (let i = 0; i < 30000; i++) q.push({ i }); for (let i = 0; i < 9000; i++) { q.shift(); q.push({ i }); }
            let sum = 0; for (const x of q) sum += x.i >= 0; sum",
            "30000",
        ),
        (
            "const d = {}; for (let i = 0; i < 9000; i++) d['name' + i] = i; let sum = 0; for (const k in d) sum += k == 'name' + d[k]; sum",
            "9000",
        ),
        // A new object must not find what a dead one with the same number has left.
        (
            "const w = new WeakMap; let found = 0;
            for (let i = 0; i < 40000; i++) { const o = {}; found += w.has(o); if (i % 20000 < 9000) w.set(o, i); } found",
            "0",
        ),
    ]);
}

#[test]
fn bledy_ze_stosem() {
    let mut vm = Vm::new();
    let e = vm.eval("function a() {\n  null.x;\n}\nfunction b() { a() }\nb();", "s.js").unwrap_err();
    let i = vm.describe(e);
    assert_eq!(i.message, "TypeError: Cannot read properties of null (reading 'x')");
    assert_eq!((i.file.as_str(), i.line), ("s.js", 2));
    assert!(i.stack.contains("at a (s.js:2:") && i.stack.contains("at b (s.js:4:"), "{}", i.stack);
    let cb = vm.eval("(x) => { throw x }", "s.js").unwrap();
    let e = vm.call_function(cb, Value::UNDEFINED, &[Value::int(5)]).unwrap_err();
    assert_eq!(e.value().as_int(), Some(5));
}

/// Kod, który nigdy sam nie wróci albo chce zająć wszystko.
#[test]
fn limity() {
    let mut vm = Vm::new();
    vm.set_memory_limit(64 << 20);
    for src in [
        "for (;;);",
        "try { for (;;); } catch { } finally { for (;;); }",
        "while (true) { try { for (;;) [].concat([1]) } catch (e) {} }",
        "/(a*)*b/.test('a'.repeat(50)) ; for (;;);",
        "let a = []; for (;;) a.push({ a: [1, 2, 3] })",
        "let s = 'x'; for (;;) s += s + 'y'",
        "Array.from({ length: 1e15 })",
        "new Array(4e9).fill(1).join()",
        "[].sort.call({ length: 2 ** 53 - 1 })",
        "'x'.repeat(2 ** 28).padEnd(2 ** 29).split('')",
        "10n ** 10n ** 10n",
        "function f() { f() } f()",
        "let p = {}; for (let i = 0; i < 1e5; i++) p = [p]; JSON.stringify(p)",
        "let q = []; for (let i = 0; i < 1e5; i++) q = [q]; q.flat(Infinity); String(q)",
        "let o = {}; o.toString = () => '' + o; '' + o",
        "new Proxy({}, new Proxy({}, { get(t, k, r) { return r[k] } })).x",
        "let r = Promise.resolve(); (function f() { r.then(f) })()",
        "new RegExp('(?:' .repeat(1e5) + ')'.repeat(1e5))",
        "eval('['.repeat(1e6))",
        "eval('a?'.repeat(1e5))",
        "eval('x' + '=>x'.repeat(1e5))",
        "eval('-'.repeat(1e6) + '1')",
        "eval('1' + '+1'.repeat(1e6))",
        "eval('`${'.repeat(1e5))",
        "eval('if(1)'.repeat(1e5) + ';')",
        "eval('class A extends '.repeat(1e4))",
    ] {
        let start = Instant::now();
        vm.set_limit(Some(Duration::from_millis(300)), || None);
        let r = vm.scope(|vm| vm.eval(src, "zly.js").map(|_| ()).and_then(|_| vm.run_microtasks().map(|_| ())));
        vm.set_limit(None, || None);
        if let Err(e) = r {
            vm.describe(e);
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{:?} {}", start.elapsed(), &src[..src.len().min(60)]);
        vm.collect_garbage();
        // Po przerwaniu silnik dalej działa.
        assert_eq!(text(&mut vm, "1 + 1"), "2");
        let mut fresh = Vm::new();
        std::mem::swap(&mut vm, &mut fresh);
        vm.set_memory_limit(64 << 20);
    }
}

/// Przerwanie opróżnia kolejkę: inaczej łańcuch mikrozadań bez końca wróciłby
/// przy następnym zadaniu gospodarza.
#[test]
fn przerwane_mikrozadania() {
    let mut vm = Vm::new();
    let src = "var n = 0, r = Promise.resolve(); for (let i = 0; i < 3; i++) r.then(function f() { n++; r.then(f) })";
    vm.eval(src, "t.js").unwrap();
    vm.set_limit(Some(Duration::ZERO), || None);
    assert!(vm.run_microtasks().is_err_and(|e| e.is_termination()));
    assert!(!vm.has_microtasks());
    vm.set_limit(None, || None);
    assert_eq!(text(&mut vm, "let m = n; r.then(() => n = 'ok'); m < 3"), "true");
    assert_eq!(text(&mut vm, "n"), "ok");
}

/// Ile rund losowych prób; `RF_JS_PROBY` wydłuża je przy ręcznym sprawdzaniu.
fn rounds(n: usize) -> usize {
    std::env::var("RF_JS_PROBY").ok().and_then(|s| s.parse().ok()).unwrap_or(n)
}

/// Losowe wzorce, napisy JSON, daty i liczby.
#[test]
fn losowe_dane() {
    const BITS: &[&str] = &[
        "a", "b", "(", ")", "(?:", "(?=", "(?<!", "(?<n>", "\\k<n>", "\\1", "[", "]", "[^", "-", "&&", "--", "\\q{ab|c}", "\\p{L}", "\\b", "\\d",
        "*", "+?", "{2,}", "{0,3}?", "|", "^", "$", ".", "\\u{1F600}", "\\ud83d", "\\", "/", "ż", "\u{1F600}", "{", "}", "\"", ":", ",", "1e9", "0", "-1",
        "true", "null", "2024-", "T", "Z", "+01:00", " ", "GMT", "Jan", ".5", "\n",
    ];
    let src = "s => { let n = 0;
        for (const f of ['', 'i', 'gu', 'v', 'msy', 'iu']) try { 'aabab żŻ1\\u{1F600}\\ud83d'.replace(new RegExp(s, f), '$&$1$<n>'); n++ } catch (e) { if (!(e instanceof SyntaxError)) throw e }
        try { JSON.parse(s) } catch (e) { if (!(e instanceof SyntaxError)) throw e }
        Date.parse(s); Number(s); parseFloat(s); parseInt(s, 36); s.normalize('NFKD').localeCompare(s); encodeURIComponent(s.toWellFormed()); s.split(/(?:)/u); return n }";
    let mut vm = Vm::new();
    let f = vm.eval(src, "los.js").unwrap();
    let f = vm.handle(f);
    let mut seed = 0xD1B54A32D192ED03u64;
    for _ in 0..rounds(3000) {
        let mut s = String::new();
        for _ in 0..1 + seed % 12 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            s += BITS[(seed >> 8) as usize % BITS.len()];
        }
        vm.set_limit(Some(Duration::from_millis(200)), || None);
        vm.scope(|vm| {
            let (f, a) = (f.get(vm), vm.string(s.as_str()));
            if let Err(e) = vm.call_function(f, Value::UNDEFINED, &[a])
                && !e.is_termination()
            {
                panic!("{s:?}: {}", vm.describe(e).message);
            }
        });
    }
}

/// Ucięte i przestawione źródła: błąd składni tak, panika nie.
#[test]
fn uszkodzone_zrodla() {
    let src = include_str!("silnik.js");
    let mut vm = Vm::new();
    assert_eq!(text(&mut vm, src), "ok");
    let mut seed = 0x9E3779B97F4A7C15u64;
    let mut rnd = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let b = src.as_bytes();
    for i in 0..rounds(3000) {
        let mut s = b.to_vec();
        match i % 4 {
            0 => s.truncate(rnd(b.len())),
            1 => {
                let (x, y) = (rnd(b.len()), rnd(b.len()));
                s.drain(x.min(y)..x.max(y));
            }
            2 => {
                let (x, n, at) = (rnd(b.len()), rnd(40), rnd(b.len()));
                let part = b[x..(x + n).min(b.len())].to_vec();
                s.splice(at..at, part);
            }
            _ => {
                for _ in 0..3 {
                    let (x, y) = (rnd(b.len()), rnd(b.len()));
                    s[x] = b[y];
                }
            }
        }
        let s = String::from_utf8_lossy(&s);
        vm.set_limit(Some(Duration::from_millis(50)), || None);
        vm.scope(|vm| {
            let _ = vm.eval(&s, "u.js").map_err(|e| vm.describe(e));
            let _ = vm.run_microtasks();
        });
        if i % 50 == 0 {
            vm = Vm::new();
        }
    }
}


/// Błędy znalezione na prawdziwych stronach.
#[test]
fn przechwycone_this_z_argumentami_i_wzorce() {
    let src = r#"
        const wołaj = (f) => f();
        const obiekt = {
            argumenty() { return wołaj(() => this.x + arguments.length); },
            reszta(a, ...r) { return wołaj(() => this.x) + r.length; },
            obie(...r) { return wołaj(() => this.x + arguments.length) + r.length; },
            x: 10
        };
        let a, b, c, d;
        ({ a = 1, b, ...c } = { b: 2, z: 3 });
        const wzorzec = [a, b, c.z];
        [{ a = 5 }, d] = [{}, 6];
        [obiekt.argumenty(1, 2), obiekt.reszta(1, 2, 3), obiekt.obie(1, 2, 3), ...wzorzec, a, d].join();
    "#;
    check(&[(src, "12,12,16,1,2,3,5,6")]);
}

#[test]
fn kopia_do_innego_realmu() {
    let mut vm = Vm::new();
    vm.set_gc_stress(true);
    let home = vm.current_realm();
    let away = vm.new_realm();
    let src = "const o = { s: 'x', n: [1, , 3], m: new Map([[{ k: 1 }, new Set(['z'])]]), d: new Date(5), r: /a/gi, e: new RangeError('zle', { cause: 7 }), t: new Uint16Array([1, 500]), b: Object(4) };
        o.self = o; Object.defineProperty(o, 'g', { get() { return 'g' + this.s }, enumerable: true }); Object.defineProperty(o, 'ukryte', { value: 1 }); o[Symbol('q')] = 2; o";
    let v = vm.eval(src, "t.js").unwrap();
    let p = vm.pack(v, &[], &mut |_, _| Ok(None)).unwrap();
    vm.in_realm(away, |vm| {
        let v = vm.unpack(p, &mut |_, _| unreachable!()).unwrap();
        let g = vm.global();
        vm.define_value(g, "o", v, true);
        let test = "const [k, s] = [...o.m][0]; [o instanceof Object, o.self === o, o.s, o.g, o.n.length, 1 in o.n, k.k, s instanceof Set && s.has('z'), +o.d, o.r.source + o.r.flags, o.e instanceof RangeError, o.e.message, o.e.cause,
            o.t instanceof Uint16Array, o.t[1], o.b + 1, 'ukryte' in o, Object.getOwnPropertySymbols(o).length].join()";
        assert_eq!(text(vm, test), "true,true,x,gx,3,false,1,true,5,agi,true,zle,7,true,500,5,false,0");
    });
    for bad in ["() => 1", "Symbol()", "({ f() {} })", "new WeakMap", "new Proxy({}, {})", "globalThis"] {
        let v = vm.eval(&format!("({bad})"), "t.js").unwrap();
        // Bez gospodarza okno jest zwykłym obiektem, ale i tak ma w sobie funkcje.
        assert!(vm.pack(v, &[], &mut |_, _| Ok(None)).is_err() || bad == "globalThis", "{bad}");
    }
    assert!(vm.current_realm() == home);
}

/// Ramka zmienia strony, a jej okno zostaje pod tym samym numerem. Poprzednia strona ma zniknąć z pamięci.
#[test]
fn stara_strona_ramki_znika() {
    let mut vm = Vm::new();
    let mut page = vm.new_realm();
    let window = vm.in_realm(page, |vm| vm.global());
    let kept = vm.handle(window);
    for _ in 0..5 {
        let next = vm.renew_realm(window);
        vm.in_realm(next, |vm| vm.scope(|vm| vm.eval("var big = new Array(1000).fill({})", "a.js").map(drop))).ok().unwrap();
        vm.release_realm(page);
        page = next;
    }
    vm.collect_garbage();
    assert_eq!((vm.realms_alive(), kept.obj(&vm)), (2, Some(window)));
}

/// Nothing but reading the text of a big script takes a tenth of a second, and the host has something to do meanwhile.
#[test]
fn the_host_gets_a_word_while_a_script_is_parsed() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static ASKED: AtomicU32 = AtomicU32::new(0);
    let mut vm = Vm::new();
    vm.set_pause(Some(|| ASKED.fetch_add(1, Ordering::Relaxed) == u32::MAX));
    // Without a deadline a running script asks nobody, so only the parser is left.
    let src = format!("function big() {{ {} }} 7", "if (a) { b(function () { c = 1; }); }".repeat(1000));
    assert_eq!(text(&mut vm, &src), "7");
    assert!(ASKED.load(Ordering::Relaxed) >= 40, "{ASKED:?}");
}

/// The short way of lower-casing gives the same as the full one, for every letter alone and next to others.
#[test]
fn lower_case_by_units() {
    let mut vm = Vm::new();
    let src = "let bad = []; for (let c = 0x80; c < 0x10000; c++) { const t = String.fromCharCode(c); \
        const alone = t.toLowerCase(), long = ('Zażółć ' + t + ' GĘŚLĄ').toLowerCase(), pair = ('Zażółć ' + t + ' GĘŚLĄ \\u{1F600}').toLowerCase(); \
        if (long != 'zażółć ' + alone + ' gęślą' || pair != long + ' \\u{1F600}') bad.push(c.toString(16)) } \
        [bad.join(), 'ΑΣ ΣΑΣ'.toLowerCase(), 'İŻ'.toLowerCase().length, 'ŻÓŁĆ'.toLowerCase()].join('|')";
    assert_eq!(text(&mut vm, src), "|ας σας|3|żółć");
}

/// Inside a function `var` may repeat the name of a function, in a module as well. Only at the top of a module it may not.
#[test]
fn var_and_function_of_one_name_in_a_module() {
    let mut vm = Vm::new();
    assert!(vm.compile_module("export function f(t) { var r = t; function t() {} var t = 1; return r }", "a.js").is_ok());
    assert!(vm.compile_module("function t() {} var t = 1", "b.js").is_err());
}

/// Callbacks of array methods run turn after turn in one frame, which must not show.
#[test]
fn array_methods_that_stay_in_one_frame() {
    check(&[
        // The array changes under the loop: it shrinks, grows, gets holes and stops being dense.
        ("const a = [1, 2, 3, 4, 5], seen = []; a.forEach((x, i) => { seen.push(x); if (i == 1) a.length = 3; if (i == 2) a.push(9, 9); }); seen.join()", "1,2,3,9,9"),
        ("const a = [1, 2, 3, 4], seen = []; a.forEach((x, i, all) => { seen.push(i + ':' + x); if (i == 0) delete all[2]; }); seen.join()", "0:1,1:2,3:4"),
        ("const a = [1, 2, 3, 4]; [a.find((x, i) => { if (i == 0) delete a[1]; return i == 1; }), a.findIndex(x => x === undefined)].join()", ",1"),
        ("const a = [1, 2, 3]; a.map((x, i) => { if (i == 0) Object.defineProperty(a, 1, { get: () => 'g' }); return x; }).join()", "1,g,3"),
        // The parameter, `this` and the element are not lost when the callback overwrites them.
        ("const a = [{ n: 1 }, { n: 2 }, { n: 3 }]; const o = a.find(function (x, i, all) { const n = x.n; x = i = all = null; a[1] = { n: 7 }; return n == 7; }); o.n", "7"),
        ("[1, 2, 3].map(function (x) { 'use strict'; const t = this.k; return t + x; }, { k: 10 }).join()", "11,12,13"),
        // Variables start afresh in every turn, and closures keep their own.
        ("[1, 2, 3].map(x => { var v; const old = v; v = x; let w = x * 2; return () => [old, v, w].join('/'); }).map(f => f()).join()", "/1/2,/2/4,/3/6"),
        ("[1, 2, 3, 4].map(x => { for (let i = 0; i < 3; i++) { let f = () => i + x; if (i == x) return f(); } return -1; }).join()", "2,4,-1,-1"),
        // Loops in loops, exceptions out of them and a result that ends them.
        ("[1, 2].map(x => [1, 2, 3].filter(y => [x, y].some(z => z == 2 && y > 1)).map(y => x * y).join('+')).join()", "2,4+6"),
        ("const seen = []; for (let r = 0; r < 3; r++) try { [1, 2, 3].forEach(x => { [1, 2].forEach(y => { seen.push(x * y); if (x * y == 4) throw 0; }); }); } catch {} seen.join()", "1,2,2,4,1,2,2,4,1,2,2,4"),
        ("[[1, 2, 3].every(x => x < 3), [1, 2, 3].every(x => x), [0, 0].some(x => x), [0, 5].findLast(x => x)].join()", "false,true,false,5"),
        ("let n = 0; [1, 2, 3].forEach(async x => { n += x; await 0; n += 100; }); n", "6"),
        ("(function () { return [1, 2].map(function () { return arguments.length + ':' + arguments[1]; }).join(); })()", "3:0,3:1"),
        // The longest loop outlives many collections.
        ("const a = Array.from({ length: 20000 }, (_, i) => i); const b = a.map(x => ({ x, s: 'n' + x })); let sum = 0; b.forEach(o => { sum += o.s == 'n' + o.x; }); sum", "20000"),
        ("const a = Array.from({ length: 3000 }, (_, i) => i + ':false'), t = 2999; let n = 0; for (let r = 0; r < 20; r++) n += a.findIndex(e => e.includes(t.toString() + ':true') || e.includes(t.toString() + ':false')); n", "59980"),
    ]);
}

/// Shortcuts for the usual shapes of objects give way as soon as something unusual can be seen.
#[test]
fn shortcuts_notice_changed_prototypes() {
    check(&[
        ("const f = o => o.extra, a = { x: 1 }, r = [f(a), f(a), f(a)]; Object.prototype.extra = 5; r.push(f(a)); delete Object.prototype.extra; r.push(f(a)); a.extra = 1; r.push(f(a)); r.join()", ",,,5,,1"),
        ("class A {} const f = o => o.late, a = new A, r = [f(a), f(a)]; A.prototype.late = 3; r.push(f(a)); Object.setPrototypeOf(a, { late: 4 }); r.push(f(a)); r.join()", ",,3,4"),
        ("const d = () => Object.getOwnPropertyDescriptor(Object.defineProperty({}, 'k', { value: 1 }), 'k').enumerable; const r = [d()]; Object.prototype.enumerable = true; r.push(d()); delete Object.prototype.enumerable; r.push(d()); r.join()", "false,true,false"),
        ("try { Object.defineProperty({}, 'k', { get: 1 }) } catch (e) { e.message }", "Getter must be a function: 1"),
        ("try { Object.defineProperty({}, 'k', { get() {}, value: 1 }); 'no' } catch (e) { e.name }", "TypeError"),
        ("const o = {}; Object.prototype.__defineSetter__('s1', function (v) { this.got = v; }); o['s' + 1] = 7; const r = [o.got, Object.keys(o).join()]; Object.assign(o, { s1: 8, z: 1 }); r.push(o.got, o.z); delete Object.prototype.s1; r.join()", "7,got,8,1"),
        ("const o = Object.freeze({ a: 1 }); const k = 'a', n = 'b'; o[k] = 2; o[n] = 2; Object.assign({}, o); [o.a, o.b, 'a' in o, 'b' in o, 'toString' in o].join()", "1,,true,false,true"),
        ("const o = { a: 1, b: 2, c: 3 }, seen = []; for (const k in o) { seen.push(k); if (k == 'a') { delete o.b; o.d = 1; } } seen.join()", "a,c"),
        ("function f(a) { a = 9; arguments[1] = 8; const r = [arguments[0], arguments.length, arguments[1], arguments[5]]; arguments.length = 1; r.push(arguments.length); return r.join(); } f(1, 2)", "9,2,8,,1"),
        ("function f() { 'use strict'; return arguments; } let r; try { f().callee } catch (e) { r = e.name } [r, [...f(1, 2)].join('+'), Object.getOwnPropertyDescriptor(f(), 'callee').get === Object.getOwnPropertyDescriptor(f(), 'callee').set].join()", "TypeError,1+2,true"),
        ("class L extends Array {} const l = L.from([1, 2, 3]); [l.slice(1) instanceof L, Array.from([1, , 3]).hasOwnProperty(1), [1, , 3].slice(0).hasOwnProperty(1), Array.from('ab', (c, i) => c + i).join()].join()", "true,true,false,a0,b1"),
        ("let s = ''; for (let i = 0; i < 300; i++) { const a = 'k' + i % 20, b = a + ':' + i % 7; s = b; } s", "k19:5"),
        ("var top1 = 1; for (var i = 0; i < 10; i++) top1 += i; const c = 1; let e = ''; try { c = 2 } catch (x) { e = x.name } top1 + e + globalThis.top1", "46TypeError46"),
    ]);
}

/// Functions that only read `arguments.length` and `arguments[i]` get no object, which nobody may notice.
#[test]
fn arguments_without_an_object() {
    check(&[
        ("function f(a, b) { const o = []; for (let i = 0; i < arguments.length; i++) o.push(arguments[i]); return o.join('+'); } [f(), f(1), f(1, 2, 3, 4)].join()", ",1,1+2+3+4"),
        // In a sloppy function an element is the parameter, also one that a closure has taken.
        ("function f(a, b) { a = 5; b = 6; return [arguments[0], arguments[1], arguments.length].join('/'); } [f(1), f(1, 2)].join()", "5//1,5/6/2"),
        ("function f(a) { const set = v => { a = v; }; { let x = 1; const g = () => x; set(7); return arguments[0] + g(); } } f(1)", "8"),
        ("function f(a, a) { return [arguments[0], a].join(); } f(1, 2)", "1,2"),
        ("function f(a) { 'use strict'; a = 5; return arguments[0]; } f(1)", "1"),
        // Keys that are not the number of an argument.
        ("function f(a) { return [arguments['0'], arguments[1.5], arguments[-1], arguments[3], arguments['length'], typeof arguments[Symbol.iterator], typeof arguments['toString']].join(); } f(4)", "4,,,,1,function,function"),
        ("Object.prototype[2] = 'p'; function f() { return arguments[2]; } const r = f(1); delete Object.prototype[2]; r", "p"),
        ("let n = 0; function f(a) { return arguments[{ toString() { n++; return '0'; } }] + n; } f(4)", "5"),
        // What needs the object itself.
        ("function f(a) { arguments[0] = 9; return a; } f(1)", "9"),
        ("function f(a) { return arguments[0](); } f(function () { return this.length + ':' + this[1]; }, 3)", "2:3"),
        ("function f(a) { return (arguments[0])(); } f(function () { return this.length; }, 3)", "2"),
        ("function f() { return arguments[0]`x`; } f(function () { return this.length; }, 3)", "2"),
        ("function f() { return arguments?.[0]?.(); } f(function () { return this.length; }, 3)", "2"),
        ("function f(a) { [arguments[0]] = [8]; return a; } f(1)", "8"),
        ("function f(a) { for (arguments[0] of [1, 2]); for (arguments[0] in { q: 1 }); return a; } f(0)", "q"),
        ("function f(a) { delete arguments[0]; return typeof arguments[0]; } f(1)", "undefined"),
        ("function f(a) { arguments[0]++; arguments.length = 7; return a + arguments.length; } f(1)", "9"),
        ("function f() { return (() => arguments[0] + arguments.length)(); } f(1)", "2"),
        ("function f() { return eval('arguments[0]'); } f(3)", "3"),
        ("function f(arguments) { return arguments[0]; } f('xy')", "x"),
        ("function* f() { yield arguments[0]; yield arguments.length; } [...f(5, 6)].join()", "5,2"),
        // As a constructor, a callback, through `call` and `apply`, deep and with an exception out of it.
        ("function F(a) { this.v = arguments[0] + arguments.length; } new F(4).v + [7, 8].map(function () { return arguments.length + arguments[0]; }).join()", "510,11"),
        ("function f(a) { return this.k + arguments[1] + arguments.length; } f.call({ k: 1 }, 2, 3) + f.apply({ k: 1 }, [2, 3])", "12"),
        ("function f(n) { return n ? arguments[1] + f(n - 1, 1, 2) : 0; } f(3000, 1)", "3000"),
        ("function f(a) { try { if (arguments[0]) throw arguments[1]; } catch (e) { return e + arguments.length; } } f(1, 'e', 0)", "e3"),
        ("function f() { return f(arguments[0], 1, 2, 3); } try { f(1) } catch (e) { e.name }", "RangeError"),
    ]);
}

/// An ordinary object is copied as a whole. Whatever makes a difference to that has to be noticed.
#[test]
fn copies_of_ordinary_objects() {
    check(&[
        ("var a = { x: 1, y: 2 }, b = Object.assign({}, a); b.x = 5; b.z = 3; JSON.stringify([a, b])", r#"[{"x":1,"y":2},{"x":5,"y":2,"z":3}]"#),
        ("var seen = 0; Object.defineProperty(Object.prototype, 'q', { set() { seen++ }, configurable: true }); var o = Object.assign({}, { q: 1 }); delete Object.prototype.q; seen + ',' + ('q' in o)", "1,false"),
        ("var t = Object.freeze({}); try { Object.assign(t, { a: 1 }) } catch (e) { e.name + ('a' in t) }", "TypeErrorfalse"),
        ("var n = 0; var s = { get a() { n++; return 7 }, b: 1 }; var o = Object.assign({}, s); o.a + ',' + n + ',' + typeof Object.getOwnPropertyDescriptor(o, 'a').value", "7,1,number"),
        ("var d = Object.getOwnPropertyDescriptors({ a: 1, get b() { return 2 } }); JSON.stringify(d.a) + typeof d.b.get + String(d.b.set) + Object.keys(d)", r#"{"value":1,"writable":true,"enumerable":true,"configurable":true}functionundefineda,b"#),
        ("var d = Object.getOwnPropertyDescriptors({ a: 1, b: [] }); d.a.value = 3; JSON.stringify(Object.defineProperties({}, d))", r#"{"a":3,"b":[]}"#),
        ("var log = []; var p = new Proxy({ a: { value: 1 } }, { getOwnPropertyDescriptor(t, k) { log.push('d'); return Reflect.getOwnPropertyDescriptor(t, k) }, get(t, k) { log.push('g'); return t[k] } }); Object.defineProperties({}, p).a + log.join('')", "1dg"),
    ]);
}

/// On a busy computer a script waits for its turn, and that isn't its fault.
#[test]
fn only_work_counts_to_the_limit() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static CLOCK: AtomicU64 = AtomicU64::new(0);
    let clock = || Some(Duration::from_millis(CLOCK.load(Ordering::Relaxed)));
    let mut vm = Vm::new();
    let src = "let n = 0; for (let i = 0; i < 1e5; i++) n += i; n";
    vm.set_limit(Some(Duration::from_millis(1)), clock);
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(text(&mut vm, src), "4999950000");
    vm.set_limit(Some(Duration::from_millis(1)), clock);
    CLOCK.store(1, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(5));
    assert!(vm.eval("for (;;);", "a.js").is_err());
}

/// Long literals of nothing but data are read straight from the source, and nobody may see any difference.
#[test]
fn long_data() {
    let pad = format!("'pad':\"{}\"", "p".repeat(300)).replace('\'', "\"");
    let long = |s: &str| s.replace("PAD", &pad);
    let cases = [
        // All kinds of values, names without quotes and numbers as names.
        (r#"const o = {PAD, a: 1, "b c": [-0, 1.5e3, "x\n\u0041", !0, !1, null, true, false, {}, []], $_1: {}, 7: "s", "3": "t"}; [Object.keys(o).join(), Object.is(o["b c"][0], -0), JSON.stringify(o["b c"]), o[7] + o[3]].join("|")"#,
            "3,7,pad,a,b c,$_1|true|[0,1500,\"x\\nA\",true,false,null,true,false,{},[]]|st"),
        (r#"const o = {PAD, a: "żółw \u{1F981}", "ключ": "値"}; [o.a, o["ключ"], o.a.length].join()"#, "żółw 🦁,値,7"),
        (r#"const o = {PAD, a: "żółw", "ключ": "値"}; [o.a, o["ключ"]].join()"#, "żółw,値"),
        // The same name twice, and names that mean something else in a script than in JSON.
        (r#"const o = {PAD, a: 1, b: 2, a: 3}; Object.keys(o).join() + o.a"#, "pad,a,b3"),
        (r#"const o = {PAD, "__proto__": {"q": 5}}; [o.q, Object.keys(o).join()].join()"#, "5,pad"),
        (r#"const o = {PAD, "__\u0070roto__": {"q": 5}}; [o.q, Object.keys(o).join()].join()"#, "5,pad"),
        // Every run gives a new object with the prototypes of the page.
        (r#"const f = () => ({PAD, l: [1, 2]}); const a = f(), b = f(); a.l.push(3); [a !== b, b.l.length, Object.getPrototypeOf(a) === Object.prototype, a.l instanceof Array].join()"#, "true,2,true,true"),
        (r#"let n = 0; for (let i = 0; i < 50; i++) { const o = [{PAD, k: 1}, {PAD, k: 2}]; n += o[0].k + o[1].k; } n"#, "150"),
        // What comes after it, and data inside of code.
        (r#"[{PAD}, 1].length / 2 + {PAD, a: [4]}.a[0] / 1"#, "5"),
        (r#"const x = 6, o = {x, m() { return x; }, d: {PAD, a: [1, 2]}, e: [x, {PAD, b: 3},], }; [o.m(), o.d.a[1], o.e[1].b, o.e.length].join()"#, "6,2,3,2"),
        (r#"const o = {PAD, a: 1 + 1, b: 0x10, c: 'q', d: .5, e: 1_0, f: 010}; [o.a, o.b, o.c, o.d, o.e, o.f].join()"#, "2,16,q,0.5,10,8"),
        (r#"function f(a = {PAD, z: 1}) { return a.z; } class C { static p = {PAD, z: 2}; } f() + C.p.z"#, "3"),
        (r#"const f = () => {PAD: 1}; typeof f()"#, "undefined"),
    ];
    for (src, want) in cases {
        let src = if want == "undefined" { src.replace("PAD", "pad") } else { long(src) };
        assert_eq!(run(&src), want, "{src}");
        // Also in a function, which is compiled when it is called, and with a longer piece of data.
        let src = src.replace(&"p".repeat(300), &"p".repeat(5000));
        assert_eq!(run(&format!("(function () {{ return eval({src:?}); }})()")), want);
    }
    let mut vm = Vm::new();
    // Lists that hold nothing may be the target of an assignment, and wrong ones are still errors.
    let holes = "[],".repeat(200);
    assert_eq!(text(&mut vm, &format!("[{holes}{{}}] = Array(201).fill([]); 'ok'")), "ok");
    for bad in ["{PAD, a}}", "{PAD} = 1", "[{PAD}, 01x]", "{PAD, \"a\nb\": 1}", "{PAD, a: 1 b: 2}", "[{PAD]}", "{PAD, a: \"\\u12\"}"] {
        let src = long(&format!("({bad})"));
        assert_eq!(text(&mut vm, &format!("try {{ (0, eval)({src:?}); 'fine' }} catch (e) {{ e.name }}")), "SyntaxError", "{src}");
    }
}

/// The text of a function has to be the body of one function by itself, not only together with what is put around it.
#[test]
fn functions_made_of_text() {
    let mut vm = Vm::new();
    text(&mut vm, "var ran = 0; var bad = (...a) => { try { Function(...a); return 'made'; } catch (e) { return e.name; } }");
    let bad = [
        r#""}),(function(){""#,
        r#""}), ran++, (function () {""#,
        r#""}); ran++; (function () {""#,
        r#""}); function q() {} (function () {""#,
        r#""})(function () {""#,
        r#""} + function () {""#,
        r#""a", "}),(function(){""#,
        r#""){}),(function(", """#,
        r#""a", "}, function () {""#,
        r#""/*", "*/){""#,
        r#""}""#,
        r#""/*""#,
    ];
    for args in bad {
        assert_eq!(text(&mut vm, &format!("bad({args}) + ran")), "SyntaxError0", "{args}");
    }
    let good = [
        (r#"Function("return (function () { return 1; })() + 1")()"#, "2"),
        (r#"Function("function q() { return 3; } return q()")()"#, "3"),
        (r#"Function("a", "b = () => { return 2; }", "return a + b() // end")(1)"#, "3"),
        (r#"Function()() + ''"#, "undefined"),
        (r#"[...(function* () {}).constructor("yield 1; yield 2")()].join()"#, "1,2"),
        (r#"typeof (async () => {}).constructor("await 1")().then"#, "function"),
        (r#"Function("a", "return a").toString()"#, "function anonymous(a\n) {\nreturn a\n}"),
    ];
    for (src, want) in good {
        assert_eq!(text(&mut vm, src), want, "{src}");
    }
}

/// `x["name"]` is the same as `x.name`, also with letters written as escapes, and numbers in quotes are still indices.
#[test]
fn names_in_brackets() {
    check(&[
        (r##"const o = {a: 1, "b c": 2, "#p": 3, "": 4}; o["d"] = 5; o["d"]++; [o["a"], o["b c"], o["#p"], o[""], o["\x61"], o["\u{64}"], delete o["a"], "a" in o].join()"##, "1,2,3,4,1,6,true,false"),
        (r##"const a = [1, 2, 3]; a["1"] = 7; a["length"] = 2; a["01"] = 8; [a["0"], a[1], a["01"], a["length"], "xyz"["length"], "xyz"["1"], a["-0"], a["1.0"]].join()"##, "1,7,8,2,3,y,,"),
        (r##"const p = Object.getPrototypeOf(Int8Array.prototype); p["-0"] = p["1.1"] = p["2"] = p["NaN"] = p["Infinity"] = p["x"] = 9; const t = new Int8Array([4]); [t["-0"], t["1.1"], t["2"], t["NaN"], t["Infinity"], t["x"], t["0"]].join()"##, ",,,,,9,4"),
        (r##"const o = {f() { return this === o; }}; [o["f"](), o?.["f"](), null?.["f"]["g"], o["g"]?.()].join()"##, "true,true,,"),
        (r##"class A { get v() { return this.w; } m() { return "m"; } } class B extends A { w = 4; t() { return super["v"] + super["m"](); } } new B().t()"##, "4m"),
        (r##"class P { #p = 1; t() { this["#p"] = 2; return this.#p + this["#p"]; } } new P().t()"##, "3"),
        (r##"let x = {}; [x["a"], x["b"]] = [1, 2]; ({ q: x["c"] = 3 } = {}); for (x["d"] of [4]); JSON.stringify(x)"##, r##"{"a":1,"b":2,"c":3,"d":4}"##),
        (r##"function f(a) { return arguments["length"] + arguments["0"]; } f(5, 6)"##, "7"),
        (r##"const o = {}; o["__proto__"] = {z: 1}; [o.z, Object.keys(o).length].join()"##, "1,0"),
        (r##"try { undefined["abc"] } catch (e) { e.message }"##, "Cannot read properties of undefined (reading 'abc')"),
        (r##"try { ({})["abc"]() } catch (e) { e.name }"##, "TypeError"),
        (r##""use strict"; try { Object.freeze({a: 1})["a"] = 2; } catch (e) { e.name }"##, "TypeError"),
    ]);
}

/// Functions of every kind, with some that never run and some that run only when asked.
const LEARNED: &str = r#"
var out = [], żółw = 3, later;
function plain(a, b = 2) { function deep() { return function () { return żółw + a; }; } return deep()() + b; }
function never() { function inside() { return [1, 2].map(x => x * 7); } class C { #p = 1; m() { return this.#p; } } return inside(); }
(function () { var self = this; out.push(typeof self, plain(1)); later = () => never().join(); })();
class A { #x = 5; static s = (() => 'st')(); get x() { return this.#x; } set x(v) { this.#x = v; } *gen() { yield this.#x; yield* [1]; } async run() { await 0; return arguments.length; } }
class B extends A { constructor() { super(); this.f = () => super.x + 1; } ['comp' + 1]() { return new.target === undefined; } }
var b = new B(); b.x = 9; out.push(A.s, b.x, [...b.gen()].join('-'), b.f(), b.comp1());
var o = { m() { return eval('żółw + 1'); }, get g() { return (a => a + this.k)(1); }, k: 4, 'use': function named() { return typeof named; } };
out.push(o.m(), o.g, o.use(), (async x => { 'use strict'; return x; })(1) instanceof Promise, ((a, ...r) => r.length)(1, 2, 3));
function strict() { 'use strict'; return this === undefined && (function () { return this; })() === undefined; }
out.push(strict(), /[/}]/.test('}'), `${(() => `in${plain(2)}`)()}`, plain.length, (function (a, b, c) { }).length);
out.join('|')"#;

fn learn(vm: &mut Vm, table: Option<Vec<u8>>, ask: bool) -> (Result<String, String>, Option<Vec<u8>>) {
    let made = vm.compile_known(LEARNED, "l", Some(rf_js::Known { key: [7; 32], table })).and_then(|s| {
        let v = vm.run(&s)?;
        let v = if ask { vm.eval("later()", "ask")? } else { v };
        vm.to_text(v)
    });
    let r = made.map_err(|e| vm.describe(e).message);
    (r, vm.take_learned(&[[7; 32]]).pop().map(|t| t.1))
}

/// A script gives the same with what an earlier visit learned as without it, also when it now does what it didn't then.
#[test]
fn functions_known_from_an_earlier_visit() {
    let (want, table) = learn(&mut Vm::new(), None, false);
    assert_eq!(want.as_deref(), Ok("object|6|st|9|9-1|10|true|4|5|function|true|2|true|true|in7|1|3"));
    let first = table.unwrap();
    let (got, same) = learn(&mut Vm::new(), Some(first.clone()), false);
    assert_eq!((got, same), (want.clone(), None));
    // A function that never ran before brings what is inside of it to the table.
    let (got, more) = learn(&mut Vm::new(), Some(first.clone()), true);
    assert_eq!(got.as_deref(), Ok("7,14"));
    let more = more.unwrap();
    assert!(more.len() > first.len(), "{} {}", more.len(), first.len());
    let (got, same) = learn(&mut Vm::new(), Some(more), true);
    assert_eq!((got.as_deref(), same), (Ok("7,14"), None));
    // The collector must not take names that only the table knows.
    let mut vm = Vm::new();
    vm.set_gc_stress(true);
    assert_eq!(learn(&mut vm, Some(first), true).0.as_deref(), Ok("7,14"));
}

/// Whoever keeps the tables checks them, but a wrong one may still not break anything outside of its script.
#[test]
fn damaged_tables() {
    let good = learn(&mut Vm::new(), None, true).1.unwrap();
    let mut x = 88172645463325252u64;
    let mut next = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    let mut same = 0;
    for _ in 0..std::env::var("SEEDS").map_or(400, |s| s.parse().unwrap()) {
        let mut t = good.clone();
        for _ in 0..1 + next(3) {
            let i = next(t.len());
            match next(5) {
                0 => t[i] = next(256) as u8,
                1 => t[i] ^= 1 << next(8),
                2 => t.truncate(i.max(1)),
                3 => t[i] = t[i].wrapping_add(1),
                _ => t.insert(i, next(256) as u8),
            }
        }
        let mut vm = Vm::new();
        vm.set_limit(Some(std::time::Duration::from_secs(2)), || None);
        same += learn(&mut vm, Some(t), true).0.is_ok() as u32;
    }
    assert!(same > 0);
}

/// Functions next to each other don't repeat outer names in the table, but a block between them may give a name another
/// meaning, and so may parameters. Each `ran` compiles again a function whose inner ones are skipped.
#[test]
fn names_shared_by_functions() {
    check(&[
        ("function f() { let a = 1, r = [() => a]; { let a = 2; r.push(() => a); { let b = a; r.push(() => a + b); } } a = 5; r.push(() => a); return r.map(g => g()).join(); } f()", "5,2,4,5"),
        ("function f(x, g = () => x) { var h = () => x; var x = 7; return [g(), h()].join(); } f(3)", "3,7"),
        ("function f(x) { var g = () => x, h = () => x; var x = 7; return [g(), h()].join(); } f(3)", "7,7"),
        ("function f() { var x = 1, a = () => x, b = ((x, g = () => x) => { x = 9; return g(); })(4); return [a(), b].join(); } f()", "1,9"),
        ("function f() { var r = []; for (let i = 0; i < 3; i++) { r.push(() => i); r.push(() => i * 2); } for (var i = 5; i < 6; i++) r.push(() => i); return r.map(g => g()).join(); } f()", "0,0,1,2,2,4,6"),
        ("function f() { const e = 1; const a = () => e; try { throw 2 } catch (e) { var b = () => e, c = () => e; } return [a(), b(), c()].join(); } f()", "1,2,2"),
        ("function f() { class A { #p = 1; a() { return this.#p; } } class B { #p = 2; a() { return this.#p; } b() { return this.#p; } } return [new A().a(), new B().a(), new B().b()].join(); } f()", "1,2,2"),
        ("function f() { switch (1) { case 0: let z = 3; case 1: var g = () => z, h = () => z; } try { return g(); } catch (e) { return e.name; } } f()", "ReferenceError"),
        ("function f(n) { var self = () => this.v + arguments.length, two = () => this.v + arguments[0]; return self() + two(); } f.call({v: 1}, 5)", "8"),
        ("(function () { var x = 1; function a() { return x; } function b() { return x; } var c = function x() { return typeof x; }; x = 2; return [a(), b(), c()].join(); })()", "2,2,function"),
    ]);
}
