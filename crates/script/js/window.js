// Drobne interfejsy okna: navigator, performance, crypto, matchMedia, wiadomości i kopiowanie struktur.
(function ($, window) {
  'use strict';
  const only = (key) => { if (key !== $) throw new TypeError('Illegal constructor'); };
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);

  // --- structuredClone ---
  const structuredClone = (value, options) => {
    const seen = new Map(), moved = new Set(options?.transfer || []);
    const fail = (v) => { throw err(`Failed to execute 'structuredClone' on 'Window': ${typeof v === 'function' ? v : Object.prototype.toString.call(v)} could not be cloned.`, 'DataCloneError'); };
    const copy = (v) => {
      if (typeof v === 'symbol' || typeof v === 'function') fail(v);
      if (typeof v !== 'object' || v === null) return v;
      if (seen.has(v)) return seen.get(v);
      if (moved.has(v) && v instanceof MessagePort) return v;
      const kind = Object.prototype.toString.call(v).slice(8, -1);
      const keep = (o) => { seen.set(v, o); return o; };
      const fill = (o) => { for (const k of Object.keys(v)) o[k] = copy(v[k]); return o; };
      if (Array.isArray(v)) { const o = keep([]); o.length = v.length; return fill(o); }
      if (ArrayBuffer.isView(v)) {
        const buf = copy(v.buffer);
        return keep(v instanceof DataView ? new DataView(buf, v.byteOffset, v.byteLength) : new v.constructor(buf, v.byteOffset, v.length));
      }
      if (v instanceof ArrayBuffer) return keep(moved.has(v) && v.transfer ? v.transfer() : v.slice(0));
      if (v instanceof Date) return keep(new Date(+v));
      if (v instanceof RegExp) return keep(new RegExp(v.source, v.flags));
      if (v instanceof Map) { const o = keep(new Map()); for (const [k, x] of [...v]) o.set(copy(k), copy(x)); return o; }
      if (v instanceof Set) { const o = keep(new Set()); for (const x of [...v]) o.add(copy(x)); return o; }
      if (v instanceof Error) {
        const C = { EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError }[v.name] || Error;
        const o = keep(Object.create(C.prototype));
        for (const k of ['message', 'stack', 'cause']) if (Object.hasOwn(v, k)) Object.defineProperty(o, k, { value: k === 'cause' ? copy(v[k]) : `${v[k]}`, writable: true, configurable: true });
        return o;
      }
      if (v instanceof Boolean || v instanceof Number || v instanceof String || v instanceof BigInt) return keep(Object(v.valueOf()));
      if (kind === 'Blob' || kind === 'File' || kind === 'FileList') return v;
      if (v instanceof $.use('DOMRectReadOnly')) return keep(new v.constructor(v.x, v.y, v.width, v.height));
      if (v instanceof $.use('DOMException')) return keep(err(v.message, v.name));
      if ($.isNode(v) || v === window || kind !== 'Object' && kind !== 'Arguments' || v instanceof Promise || v instanceof WeakMap || v instanceof WeakSet) fail(v);
      return fill(keep({}));
    };
    return copy(value);
  };

  // --- navigator ---
  // Ten sam opis co w nagłówku HTTP.
  const agent = $.agent();
  class PluginArray { get length() { return 0; } item() { return null; } namedItem() { return null; } refresh() {} [Symbol.iterator]() { return [][Symbol.iterator](); } }
  class Navigator {
    constructor(key) { only(key); }
    get userAgent() { return agent; }
    get appVersion() { return agent.slice(8); }
    get appName() { return 'Netscape'; }
    get appCodeName() { return 'Mozilla'; }
    get product() { return 'Gecko'; }
    get productSub() { return '20030107'; }
    get vendor() { return ''; }
    get vendorSub() { return ''; }
    get platform() { return agent.includes('Windows') ? 'Win32' : 'Linux x86_64'; }
    get language() { return 'pl'; }
    get languages() { return Object.freeze(['pl', 'en']); }
    get onLine() { return true; }
    get cookieEnabled() { return true; }
    get doNotTrack() { return null; }
    get hardwareConcurrency() { return 4; }
    get deviceMemory() { return 8; }
    get maxTouchPoints() { return 0; }
    get webdriver() { return false; }
    get pdfViewerEnabled() { return false; }
    get plugins() { return plugins; }
    get mimeTypes() { return plugins; }
    javaEnabled() { return false; }
    vibrate() { return false; }
    sendBeacon(url, data) { $.use('fetch')(url, { method: 'POST', body: data, mode: 'no-cors', credentials: 'include' }).catch(() => {}); return true; }
    get clipboard() { return clipboard; }
    get permissions() { return permissions; }
    get mediaDevices() { return undefined; }
    get connection() { return undefined; }
    get serviceWorker() { return undefined; }
  }
  for (const k of ['mediaDevices', 'connection', 'serviceWorker']) delete Navigator.prototype[k];
  const plugins = new PluginArray();
  const clipboard = { writeText: () => Promise.reject(err('Write permission denied.', 'NotAllowedError')), readText: () => Promise.reject(err('Read permission denied.', 'NotAllowedError')) };
  const permissions = { query: ({ name }) => Promise.resolve(Object.assign(new EventTarget(), { name, state: 'denied', onchange: null })) };

  class Screen {
    constructor(key) { only(key); }
    get width() { return window.outerWidth; }
    get height() { return window.outerHeight; }
    get availWidth() { return window.outerWidth; }
    get availHeight() { return window.outerHeight; }
    get availLeft() { return 0; }
    get availTop() { return 0; }
    get colorDepth() { return 24; }
    get pixelDepth() { return 24; }
    get orientation() { return orientation; }
  }
  const orientation = Object.assign(new EventTarget(), { angle: 0, type: 'landscape-primary', onchange: null });

  // --- performance ---
  class PerformanceEntry {
    constructor(key, o) { only(key); Object.assign(this, o); }
    toJSON() { return { ...this }; }
  }
  class PerformanceMark extends PerformanceEntry {
    constructor(name, o) { super($, { name: `${name}`, entryType: 'mark', startTime: o?.startTime ?? $.now(), duration: 0, detail: o?.detail ?? null }); }
  }
  class PerformanceMeasure extends PerformanceEntry {}
  let entries = [];
  const origin = $.start();
  const observers = new Set();
  const push = (e) => {
    if (entries.length > 10000) entries.shift();
    entries.push(e);
    for (const o of observers) offer(o, e);
    return e;
  };
  // Stary interfejs: same chwile w milisekundach od 1970 roku.
  const timing = Object.fromEntries(['navigationStart', 'fetchStart', 'domainLookupStart', 'domainLookupEnd', 'connectStart', 'connectEnd', 'requestStart', 'responseStart', 'responseEnd', 'domLoading', 'domInteractive',
    'domContentLoadedEventStart', 'domContentLoadedEventEnd', 'domComplete', 'loadEventStart', 'loadEventEnd'].map((k) => [k, Math.round(origin)]));
  class Performance extends EventTarget {
    constructor(key) { only(key); super(); }
    get timeOrigin() { return origin; }
    get timing() { return timing; }
    get navigation() { return { type: 0, redirectCount: 0 }; }
    now() { return $.now(); }
    mark(name, o) { return push(new PerformanceMark(name, o)); }
    measure(name, a, b) {
      const time = (m, d) => {
        if (m === undefined || m === null) return d;
        if (typeof m === 'number') return m;
        if (m in timing) return timing[m] - timing.navigationStart;
        const e = entries.findLast((e) => e.entryType === 'mark' && e.name === `${m}`);
        if (!e) throw err(`Failed to execute 'measure' on 'Performance': The mark '${m}' does not exist.`, 'SyntaxError');
        return e.startTime;
      };
      const o = typeof a === 'object' && a !== null ? a : { start: a, end: b };
      let start = time(o.start, 0), end = time(o.end, $.now());
      if (o.duration !== undefined) o.start === undefined ? start = end - o.duration : end = start + o.duration;
      return push(new PerformanceMeasure($, { name: `${name}`, entryType: 'measure', startTime: start, duration: end - start, detail: o.detail ?? null }));
    }
    clearMarks(name) { entries = entries.filter((e) => e.entryType !== 'mark' || name !== undefined && e.name !== `${name}`); }
    clearMeasures(name) { entries = entries.filter((e) => e.entryType !== 'measure' || name !== undefined && e.name !== `${name}`); }
    clearResourceTimings() {}
    setResourceTimingBufferSize() {}
    getEntries() { return [...entries].sort((a, b) => a.startTime - b.startTime); }
    getEntriesByType(t) {
      if (t === 'navigation') return [new PerformanceEntry($, { name: $.pageURL(), entryType: 'navigation', type: 'navigate', startTime: 0, duration: 0, responseStart: 0, domContentLoadedEventEnd: 0, loadEventEnd: 0, transferSize: 0 })];
      return this.getEntries().filter((e) => e.entryType === `${t}`);
    }
    getEntriesByName(n, t) { return this.getEntries().filter((e) => e.name === `${n}` && (t === undefined || e.entryType === `${t}`)); }
    toJSON() { return { timeOrigin: origin }; }
  }
  class PerformanceObserver {
    #callback; #types = []; #queue = [];
    constructor(f) { this.#callback = f; }
    static get supportedEntryTypes() { return Object.freeze(['mark', 'measure']); }
    observe(o = {}) {
      this.#types.push(...(o.entryTypes || [o.type]));
      observers.add(this);
      if (o.buffered) for (const e of entries) offer(this, e);
    }
    disconnect() { observers.delete(this); this.#types = []; this.#queue = []; }
    takeRecords() { return this.#queue.splice(0); }
    static offer(o, e) {
      if (!o.#types.includes(e.entryType)) return;
      if (o.#queue.push(e) === 1) $.task(() => {
        const list = o.#queue.splice(0);
        const get = (f) => list.filter(f);
        if (list.length) o.#callback({ getEntries: () => list, getEntriesByType: (t) => get((e) => e.entryType === t), getEntriesByName: (n) => get((e) => e.name === n) }, o);
      });
    }
  }
  const { offer } = PerformanceObserver;
  delete PerformanceObserver.offer;

  // --- crypto ---
  // SHA-1 i SHA-2 na 32-bitowych słowach; SHA-384 i 512 na BigInt, bo są rzadkie.
  const primes = [];
  for (let n = 2; primes.length < 80; n++) if (primes.every((p) => n % p)) primes.push(n);
  const root = (p, k, bits) => {
    // Część ułamkowa pierwiastka k-tego stopnia, policzona dokładnie na liczbach całkowitych.
    const x = BigInt(p) << BigInt(bits * k);
    let lo = 0n, hi = 1n << BigInt(bits + 10);
    while (lo < hi) { const m = lo + hi + 1n >> 1n; if (m ** BigInt(k) <= x) lo = m; else hi = m - 1n; }
    return lo & (1n << BigInt(bits)) - 1n;
  };
  const pad = (data, block) => {
    const size = block / 8, n = Math.ceil((data.length + 1 + size) / block) * block, out = new Uint8Array(n);
    out.set(data);
    out[data.length] = 128;
    new DataView(out.buffer).setBigUint64(n - 8, BigInt(data.length) * 8n);
    return new DataView(out.buffer);
  };
  const rot = (x, n) => x >>> n | x << 32 - n;
  const sha1 = (data) => {
    const v = pad(data, 64), h = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0], w = new Int32Array(80);
    for (let at = 0; at < v.byteLength; at += 64) {
      for (let i = 0; i < 80; i++) w[i] = i < 16 ? v.getInt32(at + 4 * i) : rot(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 31);
      let [a, b, c, d, e] = h;
      for (let i = 0; i < 80; i++) {
        const [f, k] = i < 20 ? [b & c | ~b & d, 0x5A827999] : i < 40 ? [b ^ c ^ d, 0x6ED9EBA1] : i < 60 ? [b & c | b & d | c & d, 0x8F1BBCDC] : [b ^ c ^ d, 0xCA62C1D6];
        [a, b, c, d, e] = [rot(a, 27) + f + e + k + w[i] | 0, a, rot(b, 2), c, d];
      }
      [a, b, c, d, e].forEach((x, i) => { h[i] = h[i] + x | 0; });
    }
    return h;
  };
  let k256, h256;
  const sha256 = (data) => {
    k256 ??= primes.slice(0, 64).map((p) => Number(root(p, 3, 32)) | 0);
    h256 ??= primes.slice(0, 8).map((p) => Number(root(p, 2, 32)) | 0);
    const v = pad(data, 64), h = [...h256], w = new Int32Array(64);
    for (let at = 0; at < v.byteLength; at += 64) {
      for (let i = 0; i < 64; i++) {
        if (i < 16) { w[i] = v.getInt32(at + 4 * i); continue; }
        const x = w[i - 15], y = w[i - 2];
        w[i] = w[i - 16] + (rot(x, 7) ^ rot(x, 18) ^ x >>> 3) + w[i - 7] + (rot(y, 17) ^ rot(y, 19) ^ y >>> 10);
      }
      let [a, b, c, d, e, f, g, j] = h;
      for (let i = 0; i < 64; i++) {
        const t = j + (rot(e, 6) ^ rot(e, 11) ^ rot(e, 25)) + (e & f ^ ~e & g) + k256[i] + w[i] | 0;
        const u = (rot(a, 2) ^ rot(a, 13) ^ rot(a, 22)) + (a & b ^ a & c ^ b & c) | 0;
        j = g; g = f; f = e; e = d + t | 0; d = c; c = b; b = a; a = t + u | 0;
      }
      [a, b, c, d, e, f, g, j].forEach((x, i) => { h[i] = h[i] + x | 0; });
    }
    return h;
  };
  const sha512 = (data, short) => {
    const U = (x) => BigInt.asUintN(64, x), r = (x, n) => U(x >> n | x << 64n - n);
    const k = primes.map((p) => root(p, 3, 64)), v = pad(data, 128), w = [];
    const h = (short ? primes.slice(8, 16) : primes.slice(0, 8)).map((p) => root(p, 2, 64));
    for (let at = 0; at < v.byteLength; at += 128) {
      for (let i = 0; i < 80; i++) {
        if (i < 16) { w[i] = v.getBigUint64(at + 8 * i); continue; }
        const x = w[i - 15], y = w[i - 2];
        w[i] = U(w[i - 16] + (r(x, 1n) ^ r(x, 8n) ^ x >> 7n) + w[i - 7] + (r(y, 19n) ^ r(y, 61n) ^ y >> 6n));
      }
      let [a, b, c, d, e, f, g, j] = h;
      for (let i = 0; i < 80; i++) {
        const t = U(j + (r(e, 14n) ^ r(e, 18n) ^ r(e, 41n)) + (e & f ^ U(~e) & g) + k[i] + w[i]);
        const u = U((r(a, 28n) ^ r(a, 34n) ^ r(a, 39n)) + (a & b ^ a & c ^ b & c));
        j = g; g = f; f = e; e = U(d + t); d = c; c = b; b = a; a = U(t + u);
      }
      [a, b, c, d, e, f, g, j].forEach((x, i) => { h[i] = U(h[i] + x); });
    }
    return h.slice(0, short ? 6 : 8);
  };
  const bytesOf = (b) => ArrayBuffer.isView(b) ? new Uint8Array(b.buffer, b.byteOffset, b.byteLength) : new Uint8Array(b);
  class SubtleCrypto {
    constructor(key) { only(key); }
    async digest(algorithm, data) {
      const name = `${algorithm?.name ?? algorithm}`.toUpperCase(), d = bytesOf(data);
      if (name === 'SHA-384' || name === 'SHA-512') {
        const h = sha512(d, name === 'SHA-384'), v = new DataView(new ArrayBuffer(h.length * 8));
        h.forEach((x, i) => v.setBigUint64(8 * i, x));
        return v.buffer;
      }
      if (name !== 'SHA-1' && name !== 'SHA-256') throw err('Unrecognized name.', 'NotSupportedError');
      const h = name === 'SHA-1' ? sha1(d) : sha256(d), v = new DataView(new ArrayBuffer(h.length * 4));
      h.forEach((x, i) => v.setInt32(4 * i, x));
      return v.buffer;
    }
  }
  class Crypto {
    constructor(key) { only(key); }
    get subtle() { return subtle; }
    getRandomValues(a) {
      if (!ArrayBuffer.isView(a) || a instanceof DataView || a instanceof Float32Array || a instanceof Float64Array) throw err("Failed to execute 'getRandomValues' on 'Crypto': The provided ArrayBufferView is of the wrong type.", 'TypeMismatchError');
      if (a.byteLength > 65536) throw err(`Failed to execute 'getRandomValues' on 'Crypto': The ArrayBufferView's byte length (${a.byteLength}) exceeds the number of bytes of entropy available via this API (65536).`, 'QuotaExceededError');
      bytesOf(a).set($.random(a.byteLength));
      return a;
    }
    randomUUID() {
      const b = $.random(16);
      b[6] = b[6] & 15 | 64;
      b[8] = b[8] & 63 | 128;
      return Array.from(b, (x, i) => (i === 4 || i === 6 || i === 8 || i === 10 ? '-' : '') + (x + 256).toString(16).slice(1)).join('');
    }
  }
  const subtle = new SubtleCrypto($);

  // --- matchMedia ---
  const queries = new Set();
  class MediaQueryList extends EventTarget {
    #media; #last;
    constructor(key, q) { only(key); super(); this.#media = q; this.#last = $.media(q); }
    get media() { return this.#media; }
    get matches() { return $.media(this.#media); }
    addListener(f) { this.addEventListener('change', f); }
    removeListener(f) { this.removeEventListener('change', f); }
    static check(m) {
      const now = m.matches;
      if (now === m.#last) return;
      m.#last = now;
      $.fire(m, 'MediaQueryListEvent', 'change', { media: m.#media, matches: now });
    }
  }
  const { check } = MediaQueryList;
  delete MediaQueryList.check;
  $.handlers(MediaQueryList.prototype, 'change');
  const matchMedia = (q) => {
    const m = new MediaQueryList($, `${q}`.trim());
    queries.add(new WeakRef(m));
    return m;
  };
  const mediaTick = () => {
    for (const r of queries) { const m = r.deref(); if (m) check(m); else queries.delete(r); }
  };

  // --- Wiadomości ---
  const send = (target, data, o) => $.task(() => $.fire(target, 'MessageEvent', 'message', { data, ports: [], ...o }));
  const postMessage = (data, a, b) => {
    const target = typeof a === 'object' && a !== null ? a.targetOrigin ?? '/' : a ?? '/', transfer = typeof a === 'object' && a !== null && !Array.isArray(a) ? a.transfer : b;
    const d = structuredClone(data, { transfer });
    if (target !== '*' && target !== '/') {
      const u = $.url(`${target}`, null);
      if (!u) throw err(`Failed to execute 'postMessage' on 'Window': Invalid target origin '${target}' in a call to 'postMessage'.`, 'SyntaxError');
      if (u[1] !== window.origin) return;
    }
    send(window, d, { origin: window.origin, source: window, ports: (transfer || []).filter((p) => p instanceof MessagePort) });
  };
  class MessagePort extends EventTarget {
    #other = null; #on = false; #queue = []; #handler = null;
    constructor(key) { only(key); super(); }
    static join(a, b) { a.#other = b; b.#other = a; }
    postMessage(data, o) {
      const to = this.#other;
      if (!to) return;
      const transfer = Array.isArray(o) ? o : o?.transfer;
      const m = [structuredClone(data, { transfer }), { ports: (transfer || []).filter((p) => p instanceof MessagePort) }];
      if (to.#on) send(to, ...m); else to.#queue.push(m);
    }
    start() { this.#on = true; for (const m of this.#queue.splice(0)) send(this, ...m); }
    close() { if (this.#other) this.#other.#other = null; this.#other = null; }
    get onmessage() { return this.#handler; }
    set onmessage(f) {
      if (this.#handler) this.removeEventListener('message', this.#handler);
      this.#handler = typeof f === 'function' ? f : null;
      if (this.#handler) this.addEventListener('message', this.#handler);
      this.start();
    }
  }
  const { join } = MessagePort;
  delete MessagePort.join;
  $.handlers(MessagePort.prototype, 'messageerror close');
  class MessageChannel {
    #a = new MessagePort($); #b = new MessagePort($);
    constructor() { join(this.#a, this.#b); }
    get port1() { return this.#a; }
    get port2() { return this.#b; }
  }
  const channels = new Set();
  class BroadcastChannel extends EventTarget {
    #name;
    constructor(name) { super(); this.#name = `${name}`; channels.add(this); }
    get name() { return this.#name; }
    postMessage(data) {
      if (!channels.has(this)) throw err("Failed to execute 'postMessage' on 'BroadcastChannel': Channel is closed", 'InvalidStateError');
      for (const c of channels) if (c !== this && c.name === this.#name) send(c, structuredClone(data), { origin: window.origin });
    }
    close() { channels.delete(this); }
  }
  $.handlers(BroadcastChannel.prototype, 'message messageerror');

  // --- Reszta ---
  const idle = new Map();
  let idleCount = 0;
  const requestIdleCallback = (f) => {
    const id = ++idleCount;
    idle.set(id, setTimeout(() => {
      idle.delete(id);
      const end = $.now() + 12;
      f({ didTimeout: false, timeRemaining: () => Math.max(0, end - $.now()) });
    }, 1));
    return id;
  };
  const cancelIdleCallback = (id) => { clearTimeout(idle.get(id)); idle.delete(id); };
  class VisualViewport extends EventTarget {
    constructor(key) { only(key); super(); }
    get width() { return window.innerWidth; }
    get height() { return window.innerHeight; }
    get offsetLeft() { return 0; }
    get offsetTop() { return 0; }
    get pageLeft() { return window.scrollX; }
    get pageTop() { return window.scrollY; }
    get scale() { return 1; }
  }
  $.handlers(VisualViewport.prototype, 'resize scroll scrollend');
  class Notification extends EventTarget {
    static get permission() { return 'denied'; }
    static requestPermission(f) { f?.('denied'); return Promise.resolve('denied'); }
    close() {}
  }
  // Konstruktory elementów o innych nazwach niż ich interfejsy.
  const factory = (name, tag, init) => {
    const F = { [name]: function (...a) { if (!new.target) throw new TypeError(`Failed to construct '${name}': Please use the 'new' operator`); const el = document.createElement(tag); init(el, a); return el; } }[name];
    F.prototype = window[{ img: 'HTMLImageElement', audio: 'HTMLAudioElement', option: 'HTMLOptionElement' }[tag]].prototype;
    return F;
  };
  const Image = factory('Image', 'img', (el, [w, h]) => { if (w !== undefined) el.width = w; if (h !== undefined) el.height = h; });
  const Audio = factory('Audio', 'audio', (el, [src]) => { el.preload = 'auto'; if (src !== undefined) el.src = src; });
  const Option = factory('Option', 'option', (el, [text, value, defaultSelected, selected]) => {
    if (text !== undefined) el.text = text;
    if (value !== undefined) el.value = value;
    if (defaultSelected) el.defaultSelected = true;
    el.selected = !!selected;
  });
  // Animacje ze skryptu jeszcze nie ruszają obrazem, ale od razu kończą się stanem końcowym, żeby strona szła dalej.
  const animate = (el, frames, options) => {
    const o = typeof options === 'object' && options ? options : { duration: options };
    const a = Object.assign(new EventTarget(), { playState: 'finished', currentTime: o.duration ?? 0, effect: { target: el }, onfinish: null, oncancel: null, id: o.id ?? '' });
    if (o.fill === 'forwards' || o.fill === 'both') {
      const last = Array.isArray(frames) ? frames.at(-1) : Object.fromEntries(Object.entries(frames || {}).map(([k, v]) => [k, Array.isArray(v) ? v.at(-1) : v]));
      for (const [k, v] of Object.entries(last || {})) if (k !== 'offset' && k !== 'easing' && k !== 'composite') el.style[k] = v;
    }
    for (const k of ['cancel', 'finish', 'play', 'pause', 'reverse', 'updatePlaybackRate', 'commitStyles', 'persist']) a[k] = () => {};
    a.finished = a.ready = Promise.resolve(a);
    $.task(() => { const e = new Event('finish'); a.onfinish?.(e); a.dispatchEvent(e); });
    return a;
  };
  const lastModified = () => {
    const d = new Date($.modified() ?? Date.now()), p = (n) => `${n}`.padStart(2, '0');
    return `${p(d.getMonth() + 1)}/${p(d.getDate())}/${d.getFullYear()} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
  };
  const bar = { visible: true };

  $.brand(Navigator, PluginArray, Screen, PerformanceEntry, PerformanceMark, PerformanceMeasure, Performance, PerformanceObserver, SubtleCrypto, Crypto, MediaQueryList, MessagePort, MessageChannel, BroadcastChannel, VisualViewport, Notification);
  const navigator = new Navigator($);
  return {
    navigator, Navigator, clientInformation: navigator, screen: new Screen($), Screen, performance: new Performance($), Performance, PerformanceObserver, PerformanceEntry, PerformanceMark, PerformanceMeasure, crypto: new Crypto($), Crypto,
    SubtleCrypto, matchMedia, MediaQueryList, requestIdleCallback, cancelIdleCallback, postMessage, MessageChannel, MessagePort, BroadcastChannel, visualViewport: new VisualViewport($), VisualViewport, structuredClone,
    reportError: (e) => $.report(e), external: { AddSearchProvider() {}, IsSearchProviderInstalled() {} }, locationbar: bar, menubar: bar, personalbar: bar, scrollbars: bar, statusbar: bar, toolbar: bar, Notification, Image, Audio, Option,
    mediaTick, lastModified, timeline: { get currentTime() { return $.now(); } }, animate
  };
})
