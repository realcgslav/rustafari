"use strict";
import_: { let używane = /[a-z]{2,3}(?<n>\d+)|(?=x)\p{L}/gu; if ('ab12'.match(używane)) break import_; }
class Baza { static #ile = 0; #dane = new Map(); static get ile() { return Baza.#ile } constructor(...x) { Baza.#ile++; for (const [k, v = 1] of x) this.#dane.set(k, v); } *[Symbol.iterator]() { yield* this.#dane.entries(); } async pobierz(k) { await null; return this.#dane.get(k) ?? `brak ${k}`; } }
class Druga extends Baza { x = super.toString(); static { this.y = () => super.ile; } get [`a${1}`]() { return this.x?.length; } }
const { a1, x: [z, ...reszta], ...inne } = { ...new Druga(['a', 2]), a1: 0x1F, x: 'żółw', get b() { return 1_000n } };
function f({ p, q = p } = {}, [w] = [0], ...r) { switch (typeof p) { case 'number': { let p2 = p ** 2; return p2 } default: try { throw { p } } catch ({ p: e }) { return e } finally { r.length = 0 } } }
let suma = 0; petla: for (let i = 0, n = 10; i < n; i += 2) { do { if (i % 3 === 0) continue petla; suma += i } while (suma < 0); }
for (const k in { a: 1, b: 2 }) suma += k.charCodeAt(0); for (let v of [1, 2, , 3]) suma += v || 0;
const t = (async (a, b = async x => x) => { for await (const y of [1, b(2)]) suma += y; return `${a}${`${suma}`}` })('s');
var g = function* () { const u = yield 1; try { yield u } finally { yield 'koniec' } }(); g.next(); g.next(5); g.return(1);
[suma, inne.b] = [suma + 1, 2]; suma ||= 3; suma &&= suma | 0; delete inne.b; void 0, !0, -1 >>> 1, a1 << 2 ^ 3 & 1;
new Function('a', 'return a')(1) === f({ p: 1 }) && JSON.stringify([...new Druga(['k'])]) === '[["k",1]]' ? "ok" : "zle";
