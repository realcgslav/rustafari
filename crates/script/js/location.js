// Adresy: `URL`, `location`, `history` i mapy importów.
(function ($, window) {
  'use strict';
  const HREF = 0, ORIGIN = 1, SEARCH = 9, HASH = 10;
  const parts = ['href', 'origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash'];

  // --- URLSearchParams ---
  const form = (s) => {
    let out = '';
    for (const b of $.encode(s)) {
      if (b === 32) out += '+';
      else if (b >= 48 && b <= 57 || b >= 65 && b <= 90 || b >= 97 && b <= 122 || b === 42 || b === 45 || b === 46 || b === 95) out += String.fromCharCode(b);
      else out += '%' + (b < 16 ? '0' : '') + b.toString(16).toUpperCase();
    }
    return out;
  };
  const unform = (s) => {
    s = s.replaceAll('+', ' ');
    if (!s.includes('%')) return s;
    const src = $.encode(s), out = [];
    for (let i = 0; i < src.length; i++) {
      const hex = src[i] === 37 ? parseInt(String.fromCharCode(src[i + 1], src[i + 2]), 16) : NaN;
      if (hex >= 0 && /^[0-9a-f]{2}$/i.test(String.fromCharCode(src[i + 1], src[i + 2]))) { out.push(hex); i += 2; } else out.push(src[i]);
    }
    return $.decode(new Uint8Array(out), 'utf-8', false, true);
  };
  const split = (s) => s.split('&').filter(Boolean).map((p) => { const i = p.indexOf('='); return i < 0 ? [unform(p), ''] : [unform(p.slice(0, i)), unform(p.slice(i + 1))]; });
  class URLSearchParams {
    #list = []; #changed = null;
    constructor(init = '') {
      if (typeof init === 'object' && init !== null || typeof init === 'function') {
        const it = init[Symbol.iterator];
        if (it !== undefined && it !== null) {
          for (const p of init) {
            const a = [...p];
            if (a.length !== 2) throw new TypeError("Failed to construct 'URLSearchParams': Sequence initializer must only contain pair elements");
            this.#list.push([`${a[0]}`, `${a[1]}`]);
          }
        } else for (const k of Reflect.ownKeys(init)) if (Object.getOwnPropertyDescriptor(init, k)?.enumerable) this.#list.push([`${k}`, `${init[k]}`]);
      } else this.#list = split(`${init}`.replace(/^\?/, ''));
    }
    static bind(p, f) { p.#changed = f; return p; }
    static fill(p, s) { p.#list = split(s.replace(/^\?/, '')); }
    #tell() { this.#changed?.(this.toString()); }
    get size() { return this.#list.length; }
    append(k, v) { this.#list.push([`${k}`, `${v}`]); this.#tell(); }
    delete(k, v) { k = `${k}`; this.#list = this.#list.filter((e) => e[0] !== k || v !== undefined && e[1] !== `${v}`); this.#tell(); }
    get(k) { k = `${k}`; return this.#list.find((e) => e[0] === k)?.[1] ?? null; }
    getAll(k) { k = `${k}`; return this.#list.filter((e) => e[0] === k).map((e) => e[1]); }
    has(k, v) { k = `${k}`; return this.#list.some((e) => e[0] === k && (v === undefined || e[1] === `${v}`)); }
    set(k, v) {
      k = `${k}`; v = `${v}`;
      const i = this.#list.findIndex((e) => e[0] === k);
      if (i < 0) this.#list.push([k, v]);
      else { this.#list[i][1] = v; this.#list = this.#list.filter((e, j) => j <= i || e[0] !== k); }
      this.#tell();
    }
    sort() { this.#list.sort((a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0); this.#tell(); }
    forEach(f, that) { for (const [k, v] of this) f.call(that, v, k, this); }
    *entries() { for (let i = 0; i < this.#list.length; i++) yield [...this.#list[i]]; }
    *keys() { for (const [k] of this.entries()) yield k; }
    *values() { for (const [, v] of this.entries()) yield v; }
    toString() { return this.#list.map(([k, v]) => `${form(k)}=${form(v)}`).join('&'); }
  }
  const { bind, fill } = URLSearchParams;
  delete URLSearchParams.bind;
  delete URLSearchParams.fill;
  Object.defineProperty(URLSearchParams.prototype, Symbol.iterator, { value: URLSearchParams.prototype.entries, writable: true, configurable: true });

  // --- URL ---
  class URL {
    #p; #params = null;
    constructor(url, base) {
      this.#p = $.url(`${url}`, base === undefined ? null : `${base}`);
      if (!this.#p) throw new TypeError(`Failed to construct 'URL': Invalid URL`);
    }
    static canParse(url, base) { return $.url(`${url}`, base === undefined ? null : `${base}`) !== null; }
    static parse(url, base) { try { return new URL(url, base); } catch { return null; } }
    static read(u, i) { return u.#p[i]; }
    static write(u, i, v) {
      if (i === HREF) {
        const p = $.url(v, null);
        if (!p) throw new TypeError("Failed to set the 'href' property on 'URL': Invalid URL");
        u.#p = p;
      } else u.#p = $.urlSet(u.#p[HREF], parts[i], v);
      if (u.#params && (i === HREF || i === SEARCH)) fill(u.#params, u.#p[SEARCH]);
    }
    get searchParams() { return this.#params ??= bind(new URLSearchParams(this.#p[SEARCH]), (s) => { this.#p = $.urlSet(this.#p[HREF], 'search', s); }); }
    toString() { return this.#p[HREF]; }
    toJSON() { return this.#p[HREF]; }
  }
  const { read, write } = URL;
  delete URL.read;
  delete URL.write;
  parts.forEach((k, i) => Object.defineProperty(URL.prototype, k, { get() { return read(this, i); }, set: i === ORIGIN ? undefined : function (v) { write(this, i, `${v}`); }, enumerable: true, configurable: true }));
  const blobs = $.blobs = new Map();
  // Workers make addresses too, and all of them have to differ.
  const uuid = () => Array.from($.random(16), (x, i) => (i === 4 || i === 6 || i === 8 || i === 10 ? '-' : '') + (i === 6 ? x & 15 | 64 : i === 8 ? x & 63 | 128 : x).toString(16).padStart(2, '0')).join('');
  Object.defineProperties(URL, {
    createObjectURL: { value: function createObjectURL(b) { if (!(b instanceof EventTarget) && !(b instanceof $.use('Blob'))) throw new TypeError("Failed to execute 'createObjectURL' on 'URL': Overload resolution failed."); const u = `blob:${window.origin}/${uuid()}`; blobs.set(u, b); $.shareBlobs?.(u, b); return u; }, writable: true, enumerable: true, configurable: true },
    revokeObjectURL: { value: function revokeObjectURL(u) { $.revoking?.(`${u}`, blobs.get(`${u}`)); blobs.delete(`${u}`); $.shareBlobs?.(`${u}`); }, writable: true, enumerable: true, configurable: true }
  });

  // Części adresu odnośnika. Zły adres daje puste napisy.
  const hyperlink = (a, part, v) => {
    const raw = a.getAttribute('href');
    const p = raw === null ? null : $.url(raw, $.baseURL());
    if (v === undefined) return p ? p[parts.indexOf(part)] : part === 'protocol' ? ':' : '';
    if (p) a.setAttribute('href', $.urlSet(p[HREF], part, `${v}`)[HREF]);
  };

  // --- history ---
  // Wpisy z `pushState` należą do tej strony. Przeglądarka ma w historii ich odpowiedniki i to ona nas przesuwa.
  const entries = [{ url: $.pageURL(), state: null }];
  let at = 0;
  const bare = (u) => u.split('#')[0];
  const show = (scroll) => $.state(entries[at].url, true, scroll);
  const record = (url, state, replace, scroll) => {
    if (!replace) { entries.length = ++at; }
    entries[at] = { url, state };
    $.state(url, replace, scroll);
    // Without the words to find on the page.
    if (url.includes(':~:')) entries[at].url = $.pageURL();
  };
  const historyStep = (n) => {
    if (n === 0 || at + n < 0 || at + n >= entries.length) return false;
    const old = entries[at].url;
    at += n;
    show(true);
    $.fire(window, 'PopStateEvent', 'popstate', { state: entries[at].state });
    if (bare(old) === bare(entries[at].url) && old !== entries[at].url) $.fire(window, 'HashChangeEvent', 'hashchange', { oldURL: old, newURL: entries[at].url });
    return true;
  };
  class History {
    constructor(key) { if (key !== $) throw new TypeError('Illegal constructor'); }
    get length() { return $.historyLength() + entries.length - 1; }
    get state() { return this.#state(); }
    get scrollRestoration() { return 'auto'; }
    set scrollRestoration(v) {}
    // Every history has its own ones, because a page may use the functions of a frame's on its own.
    #state = () => entries[at].state;
    #change = (data, url, replace) => {
      let to = entries[at].url;
      if (url !== undefined && url !== null) {
        const p = $.url(`${url}`, $.baseURL()), here = $.url(to, null);
        const name = replace ? 'replaceState' : 'pushState';
        if (!p || p[ORIGIN] !== here[ORIGIN] || p[ORIGIN] === 'null' && bare(p[HREF]) !== bare(to)) {
          throw new ($.use('DOMException'))(`Failed to execute '${name}' on 'History': A history state object with URL '${p ? p[HREF] : url}' cannot be created in a document with origin '${here[ORIGIN]}' and URL '${to}'.`, 'SecurityError');
        }
        to = p[HREF];
      }
      record(to, data === null || typeof data !== 'object' ? data ?? null : $.cloneKept(data), replace, false);
    };
    pushState(data, unused, url) { this.#change(data, url, false); }
    replaceState(data, unused, url) { this.#change(data, url, true); }
    go(n = 0) { n |= 0; if (!n) $.reload(); else $.step(n); }
    back() { this.go(-1); }
    forward() { this.go(1); }
  }

  // --- location ---
  // Adres różniący się tylko częścią po # nie wczytuje strony. Tak działają też kliknięcia w odnośniki.
  const navigate = (url, replace) => {
    const old = entries[at].url;
    if (url.includes('#') && bare(url) === bare(old)) {
      record(url, null, replace || url === old, true);
      if (url !== old) $.task(() => {
        $.fire(window, 'PopStateEvent', 'popstate', { state: null });
        $.fire(window, 'HashChangeEvent', 'hashchange', { oldURL: old, newURL: url });
      });
      return true;
    }
    $.go(url, replace);
    return false;
  };
  const go = (v, replace) => {
    const p = $.url(`${v}`, $.baseURL());
    if (!p) throw new ($.use('DOMException'))(`Failed to set the 'href' property on 'Location': '${v}' is not a valid URL.`, 'SyntaxError');
    // Przejście w trakcie wczytywania nie zostawia śladu w historii.
    navigate(p[HREF], replace || document.readyState !== 'complete');
  };
  const here = (i) => $.url(entries[at].url, null)[i];
  class Location {
    constructor(key) { if (key !== $) throw new TypeError('Illegal constructor'); }
    get ancestorOrigins() { return []; }
    assign(url) { go(url, false); }
    replace(url) { go(url, true); }
    reload() { $.reload(); }
    toString() { return entries[at].url; }
  }
  parts.forEach((k, i) => {
    if (k === 'username' || k === 'password') return;
    const set = i === ORIGIN ? undefined : function (v) {
      if (i === HREF) return go(v, false);
      const next = $.urlSet(entries[at].url, k, `${v}`)[HREF];
      if (i !== HASH || next !== entries[at].url) go(next, false);
    };
    Object.defineProperty(Location.prototype, k, { get() { return here(i); }, set, enumerable: true, configurable: true });
  });

  // --- Mapy importów ---
  const importMap = (text, base) => {
    const m = JSON.parse(text);
    const table = (o) => Object.entries(o || {}).map(([k, v]) => [/^(\.{0,2}\/)/.test(k) ? $.url(k, base)?.[HREF] ?? k : $.url(k, null)?.[HREF] ?? k, typeof v === 'string' ? $.url(v, base)?.[HREF] ?? null : null])
      .sort((a, b) => a[0] < b[0] ? 1 : -1);
    return { imports: table(m.imports), scopes: Object.entries(m.scopes || {}).map(([k, v]) => [$.url(k, base)?.[HREF], table(v)]).sort((a, b) => a[0] < b[0] ? 1 : -1) };
  };
  const importResolve = (map, spec, referrer) => {
    const relative = /^\.{0,2}\//.test(spec);
    const key = (relative ? $.url(spec, referrer) : $.url(spec, null))?.[HREF] ?? spec;
    const look = (table) => {
      for (const [k, v] of table) {
        if (k === key) return v;
        if (k.endsWith('/') && key.startsWith(k) && v) return $.url(key.slice(k.length), v)?.[HREF];
      }
    };
    for (const [scope, table] of map.scopes) {
      if (scope === referrer || scope?.endsWith('/') && referrer.startsWith(scope)) { const r = look(table); if (r) return r; }
    }
    return look(map.imports) ?? null;
  };

  $.brand(URL, URLSearchParams, Location, History);
  return { uuid, URL, URLSearchParams, Location, History, location: new Location($), history: new History($), hyperlink, navigate, historyStep, importMap, importResolve };
})
