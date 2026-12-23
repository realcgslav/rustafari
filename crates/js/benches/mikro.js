// Mikrobenchmarki interpretera. Ten sam plik działa w Node:
//   cargo run --release -p rf-js --example js -- crates/js/benches/mikro.js
//   node --jitless crates/js/benches/mikro.js
const testy = {
  'pętla i liczby całkowite': () => { let s = 0; for (let i = 0; i < 5e6; i++) s = (s + i * 3) & 0xffffff; return s },
  'fib(27), wywołania': () => { const f = n => n < 2 ? n : f(n - 1) + f(n - 2); return f(27) },
  'pola i metody klasy': () => {
    class P { constructor(x) { this.x = x; this.y = 1 } krok() { this.x += this.y; return this } }
    const p = new P(0); for (let i = 0; i < 1e6; i++) p.krok(); return p.x
  },
  'nowe obiekty': () => { let l = null; for (let i = 0; i < 1e6; i++) l = { i, n: i % 100 ? l : null }; return l.i },
  'tablice: push, map, filter, reduce': () => {
    const a = []; for (let i = 0; i < 3e5; i++) a.push(i);
    return a.map(x => x * 2).filter(x => x % 3 == 0).reduce((s, x) => s + x, 0)
  },
  'sortowanie 1e5': () => { let r = 1; const a = Array.from({ length: 1e5 }, () => r = r * 16807 % 2147483647); a.sort((x, y) => x - y); return a[0] },
  'sklejanie napisów': () => { let s = ''; for (let i = 0; i < 5e5; i++) s += i; return s.length },
  'split, replace, indexOf': () => {
    const t = 'ala ma kota, a kot ma ale. '.repeat(4000); let n = 0;
    for (let i = 0; i < 5; i++) n += t.split(' ').length + t.replace(/k(\w+)/g, '<$1>').length + t.indexOf('niema'); return n
  },
  'RegExp na tekście': () => { const t = 'user@example.com, x.y+z@test.pl; '.repeat(3000); return t.match(/[\w.+-]+@[\w-]+\.[a-z]{2,}/g).length },
  'Map i Set': () => { const m = new Map; for (let i = 0; i < 3e5; i++) m.set('k' + i % 5000, i); return m.size + new Set(m.values()).size },
  'JSON': () => { const o = Array.from({ length: 2e4 }, (_, i) => ({ id: i, n: 'nazwa ' + i, t: [1, 2.5, null, true] })); return JSON.stringify(JSON.parse(JSON.stringify(o))).length },
  'domknięcia i destrukturyzacja': () => { let s = 0; for (let i = 0; i < 5e5; i++) { const { a, b: [c] } = { a: i, b: [1] }; s += (() => a + c)() } return s },
  'generatory i for-of': () => { function* g(n) { for (let i = 0; i < n; i++) yield i } let s = 0; for (const x of g(5e5)) s += x; return s },
  'Float64Array': () => { const a = new Float64Array(1e5); for (let k = 0; k < 10; k++) for (let i = 0; i < a.length; i++) a[i] = a[i] * 0.5 + i; return a[99] | 0 },
};
let suma = 0;
for (const [nazwa, f] of Object.entries(testy)) {
  let naj = Infinity, wynik;
  for (let i = 0; i < 5; i++) {
    const t = performance.now();
    wynik = f();
    naj = Math.min(naj, performance.now() - t);
  }
  suma += naj;
  console.log(naj.toFixed(1).padStart(8) + ' ms  ' + nazwa + '  (' + wynik + ')');
}
console.log(suma.toFixed(1).padStart(8) + ' ms  razem');
