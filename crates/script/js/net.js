// Sieć i dane binarne: fetch, XMLHttpRequest, Blob, FormData i kodowania tekstu.
(function ($, window) {
  'use strict';
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);
  const bytesOf = (b) => ArrayBuffer.isView(b) ? new Uint8Array(b.buffer, b.byteOffset, b.byteLength) : new Uint8Array(b);
  const text = (b) => $.decode(b, 'utf-8', false, false);
  const join = (list) => {
    const out = new Uint8Array(list.reduce((n, b) => n + b.length, 0));
    let at = 0;
    for (const b of list) { out.set(b, at); at += b.length; }
    return out;
  };

  // --- Kodowania ---
  class TextEncoder {
    get encoding() { return 'utf-8'; }
    encode(s = '') { return $.encode(`${s}`); }
    encodeInto(s, dest) {
      let read = 0, written = 0;
      for (const c of `${s}`) {
        const b = $.encode(c);
        if (written + b.length > dest.length) break;
        dest.set(b, written);
        written += b.length;
        read += c.length;
      }
      return { read, written };
    }
  }
  // Ile bajtów na końcu to niedokończony znak UTF-8.
  const unfinished = (b) => {
    for (let i = 1; i <= Math.min(3, b.length); i++) {
      const c = b[b.length - i];
      if ((c & 0xC0) !== 0x80) return c >= 0xF0 ? (i < 4 ? i : 0) : c >= 0xE0 ? (i < 3 ? i : 0) : c >= 0xC0 && i < 2 ? i : 0;
    }
    return 0;
  };
  class TextDecoder {
    #label; #fatal; #keep; #rest = null; #started = false;
    constructor(label = 'utf-8', o = {}) {
      this.#label = $.encoding(`${label}`);
      if (!this.#label || this.#label === 'replacement') throw new RangeError(`Failed to construct 'TextDecoder': The encoding label provided ('${label}') is invalid.`);
      this.#fatal = !!o?.fatal;
      this.#keep = !!o?.ignoreBOM;
    }
    get encoding() { return this.#label; }
    get fatal() { return this.#fatal; }
    get ignoreBOM() { return this.#keep; }
    decode(input, o) {
      let b = input === undefined ? new Uint8Array() : bytesOf(input);
      if (this.#rest) b = join([this.#rest, b]);
      this.#rest = null;
      if (o?.stream) {
        const n = this.#label === 'utf-8' ? unfinished(b) : this.#label.startsWith('utf-16') ? b.length % 2 : 0;
        if (n) { this.#rest = b.slice(b.length - n); b = b.subarray(0, b.length - n); }
      }
      const s = $.decode(b, this.#label, this.#fatal, this.#keep || this.#started);
      this.#started = !!o?.stream && (this.#started || b.length > 0);
      if (s === null) throw new TypeError("Failed to execute 'decode' on 'TextDecoder': The encoded data was not valid.");
      return s;
    }
  }

  // --- Blob ---
  const raw = Symbol('dane');
  class Blob {
    // Plik z dysku ma zamiast danych numer i miejsce, od którego się zaczyna. Czytamy go dopiero, gdy jest potrzebny.
    #data; #type; #id = 0; #from = 0; #size;
    constructor(list = [], o = {}) {
      if (typeof list !== 'object' || !list?.[Symbol.iterator]) throw new TypeError("Failed to construct 'Blob': The provided value cannot be converted to a sequence.");
      this.#data = list instanceof Uint8Array && o === raw ? list : join([...list].map((p) => p instanceof Blob ? blobBytes(p) : p instanceof ArrayBuffer || ArrayBuffer.isView(p) ? bytesOf(p).slice() : $.encode(`${p}`)));
      const type = o?.type === undefined ? '' : `${o.type}`;
      this.#type = /[^\x20-\x7e]/.test(type) ? '' : type.toLowerCase();
    }
    static bytes(b) {
      if (!b.#id) return b.#data;
      const data = $.slice(b.#id, b.#from, b.#from + b.#size);
      if (!data) throw err('The requested file could not be read, typically due to permission problems that have occurred after a reference to a file was acquired.', 'NotReadableError');
      return data;
    }
    static of(data, type) { const b = new Blob(data, raw); b.#type = type; return b; }
    static disk(b, id, from, size, type) { b.#id = id; b.#from = from; b.#size = size; b.#type = type; return b; }
    get size() { return this.#id ? this.#size : this.#data.length; }
    get type() { return this.#type; }
    slice(a = 0, b = this.size, type = '') {
      type = `${type}`.toLowerCase();
      if (!this.#id) return bytesBlob(this.#data.slice(a, b), type);
      const n = this.#size, at = (v) => { v = Math.trunc(v) || 0; return v < 0 ? Math.max(0, n + v) : Math.min(v, n); }, from = at(a);
      return diskBlob(new Blob(), this.#id, this.#from + from, Math.max(0, at(b) - from), type);
    }
    async text() { return text(blobBytes(this)); }
    async arrayBuffer() { return blobBytes(this).slice().buffer; }
    async bytes() { return blobBytes(this).slice(); }
    stream() { return partsOf(this.size, (from, to) => blobBytes(this.slice(from, to))); }
  }
  const { bytes: blobBytes, of: bytesBlob, disk: diskBlob } = Blob;
  // Kopia z innej strony. Plik ma nazwę i czas zmiany.
  const blobOf = (b, type, name, lastModified) => name === null ? bytesBlob(b, type) : new File([b], name, { type, lastModified });
  delete Blob.bytes;
  delete Blob.of;
  delete Blob.disk;
  class File extends Blob {
    #name; #time;
    constructor(list, name, o) { super(list, o); this.#name = `${name}`; this.#time = o?.lastModified ?? Date.now(); }
    get name() { return this.#name; }
    get lastModified() { return this.#time; }
    get lastModifiedDate() { return new Date(this.#time); }
    get webkitRelativePath() { return ''; }
  }
  class FileList {
    #list;
    constructor(key, list) { if (key !== $) throw new TypeError('Illegal constructor'); this.#list = list; list.forEach((value, i) => Object.defineProperty(this, i, { value, enumerable: true, configurable: true })); }
    get length() { return this.#list.length; }
    item(i) { return this.#list[i >>> 0] ?? null; }
    [Symbol.iterator]() { return this.#list[Symbol.iterator](); }
  }
  const chosen = new WeakMap();
  /** Files from five values each: the number of a file on the disk or the bytes, then name, type, size and time of the last change. */
  const filesOf = (flat) => {
    const all = [];
    for (let i = 0; i < flat.length; i += 5) {
      const [from, name, type, size, lastModified] = flat.slice(i, i + 5);
      all.push(typeof from === 'number' ? diskBlob(new File([], name, { lastModified }), from, 0, size, type) : new File([from], name, { type, lastModified }));
    }
    return all;
  };
  /** Pliki wybrane w polu. Lista jest ta sama, dopóki użytkownik nie wybierze innych. */
  const inputFiles = (el) => {
    if (el.type !== 'file') return null;
    const flat = $.files(el), old = chosen.get(el), key = `${flat.filter((_, i) => i % 5 === 0)}`;
    if (old?.key === key) return old.list;
    const list = new FileList($, filesOf(flat));
    chosen.set(el, { key, list });
    return list;
  };
  const base64 = (b) => {
    let s = '';
    for (let i = 0; i < b.length; i += 8192) s += String.fromCharCode(...b.subarray(i, i + 8192));
    return btoa(s);
  };
  class FileReader extends EventTarget {
    #state = 0; #result = null; #run = 0; #error = null;
    get readyState() { return this.#state; }
    get result() { return this.#result; }
    get error() { return this.#error; }
    #read(blob, make) {
      if (!(blob instanceof Blob)) throw new TypeError("Failed to execute 'read' on 'FileReader': parameter 1 is not of type 'Blob'.");
      if (this.#state === 1) throw err('The object is already busy reading Blobs.', 'InvalidStateError');
      this.#state = 1;
      this.#result = this.#error = null;
      const run = ++this.#run, info = { lengthComputable: true, loaded: blob.size, total: blob.size };
      $.task(() => {
        if (run !== this.#run) return;
        $.fire(this, 'ProgressEvent', 'loadstart', { total: blob.size });
        let data;
        try { data = blobBytes(blob); } catch (e) { this.#error = e; }
        this.#state = 2;
        if (this.#error) { for (const k of ['error', 'loadend']) $.fire(this, 'ProgressEvent', k); return; }
        this.#result = make(data, blob);
        for (const k of ['progress', 'load', 'loadend']) $.fire(this, 'ProgressEvent', k, info);
      });
    }
    readAsArrayBuffer(b) { this.#read(b, (d) => d.slice().buffer); }
    readAsText(b, label) { this.#read(b, (d) => $.decode(d, $.encoding(`${label ?? 'utf-8'}`) ?? 'utf-8', false, false)); }
    readAsDataURL(b) { this.#read(b, (d) => `data:${b.type || 'application/octet-stream'};base64,${base64(d)}`); }
    readAsBinaryString(b) { this.#read(b, (d) => atob(base64(d))); }
    abort() { if (this.#state !== 1) return; this.#run++; this.#state = 2; this.#result = null; for (const k of ['abort', 'loadend']) $.fire(this, 'ProgressEvent', k); }
  }
  $.handlers(FileReader.prototype, 'loadstart progress load abort error loadend');
  [FileReader, FileReader.prototype].forEach((o) => ['EMPTY', 'LOADING', 'DONE'].forEach((k, value) => Object.defineProperty(o, k, { value, enumerable: true })));

  // --- FormData ---
  const buttons = ['submit', 'image', 'reset', 'button'];
  const collect = (form, submitter) => {
    const out = [];
    for (const el of form.elements) {
      const { name, type } = el;
      if (el.matches(':disabled') || el.closest('datalist') || !name || buttons.includes(type) && el !== submitter) continue;
      if (type === 'checkbox' || type === 'radio') { if (el.checked) out.push([name, el.getAttribute('value') ?? 'on']); }
      else if (el.localName === 'select') { for (const o of el.selectedOptions) if (!o.disabled) out.push([name, o.value]); }
      else if (type === 'file') out.push(...(el.files.length ? [...el.files] : [new File([], '', { type: 'application/octet-stream' })]).map((f) => [name, f]));
      else if (el.localName !== 'fieldset' && el.localName !== 'object' && el.localName !== 'output') out.push([name, el.value]);
    }
    return out;
  };
  class FormData {
    #list = [];
    constructor(...[form, submitter]) {
      if (form === undefined) return;
      if (form?.localName !== 'form') throw new TypeError("Failed to construct 'FormData': parameter 1 is not of type 'HTMLFormElement'.");
      this.#list = collect(form, submitter);
      $.fire(form, 'FormDataEvent', 'formdata', { formData: this }, true);
    }
    #entry(k, v, name) {
      if (v instanceof Blob) return [`${k}`, v instanceof File && name === undefined ? v : new File([v], name ?? 'blob', { type: v.type })];
      return [`${k}`, `${v}`];
    }
    append(k, v, name) { this.#list.push(this.#entry(k, v, name)); }
    delete(k) { this.#list = this.#list.filter((e) => e[0] !== `${k}`); }
    get(k) { return this.#list.find((e) => e[0] === `${k}`)?.[1] ?? null; }
    getAll(k) { return this.#list.filter((e) => e[0] === `${k}`).map((e) => e[1]); }
    has(k) { return this.#list.some((e) => e[0] === `${k}`); }
    set(k, v, name) {
      const e = this.#entry(k, v, name), i = this.#list.findIndex((x) => x[0] === e[0]);
      if (i < 0) this.#list.push(e);
      else { this.#list[i] = e; this.#list = this.#list.filter((x, j) => j <= i || x[0] !== e[0]); }
    }
    forEach(f, that) { for (const [k, v] of this) f.call(that, v, k, this); }
    *entries() { for (const e of this.#list) yield [...e]; }
    *keys() { for (const e of this.#list) yield e[0]; }
    *values() { for (const e of this.#list) yield e[1]; }
  }
  Object.defineProperty(FormData.prototype, Symbol.iterator, { value: FormData.prototype.entries, writable: true, configurable: true });
  const multipart = (fd) => {
    const mark = `----RustafariFormBoundary${Array.from($.random(8), (b) => (b + 256).toString(16).slice(1)).join('')}`, out = [];
    const esc = (s) => s.replace(/\r\n?|\n/g, '%0D%0A').replaceAll('"', '%22');
    for (const [k, v] of fd) {
      const file = v instanceof Blob;
      out.push($.encode(`--${mark}\r\nContent-Disposition: form-data; name="${esc(k)}"${file ? `; filename="${esc(v.name)}"\r\nContent-Type: ${v.type || 'application/octet-stream'}` : ''}\r\n\r\n`));
      out.push(file ? blobBytes(v) : $.encode(v.replace(/\r\n?|\n/g, '\r\n')), $.encode('\r\n'));
    }
    out.push($.encode(`--${mark}--\r\n`));
    return [join(out), `multipart/form-data; boundary=${mark}`];
  };

  // --- Treść żądań i odpowiedzi ---
  /** Bajty i domyślny Content-Type. */
  const pack = (b) => {
    if (b === null || b === undefined) return [null, null];
    if (b instanceof Blob) return [blobBytes(b), b.type || null];
    if (b instanceof ArrayBuffer || ArrayBuffer.isView(b)) return [bytesOf(b).slice(), null];
    if (b instanceof FormData) return multipart(b);
    if (b instanceof $.use('URLSearchParams')) return [$.encode(`${b}`), 'application/x-www-form-urlencoded;charset=UTF-8'];
    if ($.isNode(b) && b.nodeType === 9) return [$.encode(new (window.XMLSerializer)().serializeToString(b)), 'text/html;charset=UTF-8'];
    if (typeof b === 'object' && $.use('isStream')(b)) {
      if (!$.use('usable')(b)) throw new TypeError('The stream is locked or has been read already.');
      return [b, null];
    }
    return [$.encode(`${b}`), 'text/plain;charset=UTF-8'];
  };
  /** A stream of `size` bytes that `read` gives in parts. */
  const partsOf = (size, read, signal) => {
    let at = 0;
    return $.use('bodyStream')((give) => {
      if (signal?.aborted) return give(undefined, signal.reason);
      if (at >= size) return give(null);
      const from = at;
      at = Math.min(size, at + 65536);
      give(read(from, at));
    }, () => {});
  };
  const gather = (s) => $.use('drainStream')(s).then(join);
  const copyOf = (b, signal) => partsOf(b.length, (from, to) => b.slice(from, to), signal);

  /** The content of an answer that is still coming. Clones of the answer share it. */
  class Source {
    count = 1; #id; #error = null; #give = null; #all = null; #parts = null;
    constructor(id) { this.#id = id; unread.register(this, id); }
    #pull(give, whole) {
      if (this.#error) return give(undefined, this.#error);
      this.#give = give;
      $.pull(this.#id, (b) => { this.#give = null; give(b, b === undefined ? new TypeError('network error') : null); }, whole);
    }
    fail(e) {
      this.#error = e;
      $.abort(this.#id);
      this.#give?.(undefined, e);
    }
    all() {
      if (this.#parts) return gather(this.open());
      return this.#all ??= new Promise((ok, bad) => this.#pull((b, e) => b ? ok(b) : bad(e), true));
    }
    open() {
      const bodyStream = $.use('bodyStream'), teeStream = $.use('teeStream');
      if (this.#all) {
        let from = null;
        return bodyStream((give) => {
          if (from) return give(null);
          from = this.#all;
          from.then((b) => { if (b.length) give(b.slice()); else give(null); }, (e) => give(undefined, e));
        }, () => {});
      }
      if (!this.#parts) {
        this.#parts = [bodyStream((give) => this.#pull(give, false), () => $.abort(this.#id))];
        while (this.#parts.length < this.count) this.#parts.push(...teeStream(this.#parts.pop()));
      }
      return this.#parts.pop();
    }
  }
  // An answer that nobody reads must not hold the connection.
  const unread = new FinalizationRegistry((id) => $.abort(id));

  const token = /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/;
  const checked = (k, v) => {
    k = `${k}`;
    if (!token.test(k)) throw new TypeError(`Failed to execute 'append' on 'Headers': Invalid name`);
    if (v === undefined) return [k.toLowerCase()];
    v = `${v}`.replace(/^[\t\n\r ]+|[\t\n\r ]+$/g, '');
    if (/[\0\n\r]|[^\0-\xff]/.test(v)) throw new TypeError(`Failed to execute 'append' on 'Headers': Invalid value`);
    return [k.toLowerCase(), v];
  };
  class Headers {
    #map = new Map(); #frozen = false;
    constructor(init) {
      if (init === undefined) return;
      if (init === null || typeof init !== 'object' && typeof init !== 'function') throw new TypeError("Failed to construct 'Headers': The provided value is not of type '(record<ByteString, ByteString> or sequence<sequence<ByteString>>)'.");
      if (init[Symbol.iterator]) {
        for (const p of init) {
          const a = [...p];
          if (a.length !== 2) throw new TypeError("Failed to construct 'Headers': Invalid value");
          this.append(a[0], a[1]);
        }
      } else for (const k of Reflect.ownKeys(init)) if (Object.getOwnPropertyDescriptor(init, k)?.enumerable) this.append(k, init[k]);
    }
    static freeze(h) { h.#frozen = true; return h; }
    #edit() { if (this.#frozen) throw new TypeError("Failed to execute 'set' on 'Headers': Headers are immutable"); }
    append(k, v) { [k, v] = checked(k, `${v}`); this.#edit(); this.#map.set(k, this.#map.has(k) ? `${this.#map.get(k)}, ${v}` : v); }
    set(k, v) { [k, v] = checked(k, `${v}`); this.#edit(); this.#map.set(k, v); }
    delete(k) { [k] = checked(k); this.#edit(); this.#map.delete(k); }
    get(k) { return this.#map.get(checked(k)[0]) ?? null; }
    has(k) { return this.#map.has(checked(k)[0]); }
    getSetCookie() { return []; }
    forEach(f, that) { for (const [k, v] of this) f.call(that, v, k, this); }
    *entries() { for (const k of [...this.#map.keys()].sort()) yield [k, this.#map.get(k)]; }
    *keys() { for (const [k] of this.entries()) yield k; }
    *values() { for (const [, v] of this.entries()) yield v; }
  }
  const { freeze } = Headers;
  delete Headers.freeze;
  Object.defineProperty(Headers.prototype, Symbol.iterator, { value: Headers.prototype.entries, writable: true, configurable: true });

  /** Wspólna część Request i Response: treść, którą można przeczytać raz. */
  class Body {
    // Bytes, a `Source` or a stream given by the page. The stream of the first two is made only for those who ask.
    #data = null; #used = false; #stream = null; #signal = null;
    /** An answer given up must not be read, even when all of it has come. */
    static tie(o, signal) { o.#signal = signal; return o; }
    static put(o, data) { if (data && !(data instanceof Uint8Array || data instanceof Source)) o.#stream = data; else o.#data = data; }
    static has(o) { return !!(o.#data || o.#stream); }
    static #check(o) { if (o.bodyUsed || o.#stream?.locked) throw new TypeError(`Failed to execute on '${o.constructor.name}': body stream already read`); }
    /** The bytes or a promise of them. */
    static take(o) {
      Body.#check(o);
      if (o.#stream) return gather(o.#stream);
      if (!o.#data) return new Uint8Array();
      if (o.#signal?.aborted) throw o.#signal.reason;
      o.#used = true;
      return o.#data instanceof Source ? o.#data.all() : o.#data;
    }
    /** Gives the body of one object to another. */
    static hand(from, to) {
      Body.#check(from);
      if (from.#stream) { to.#stream = $.use('passStream')(from.#stream); return; }
      to.#data = from.#data;
      from.#used = !!from.#data;
    }
    static share(from, to) {
      Body.#check(from);
      if (from.#stream) { [from.#stream, to.#stream] = $.use('teeStream')(from.#stream); return; }
      to.#data = from.#data;
      to.#signal = from.#signal;
      if (to.#data instanceof Source) to.#data.count++;
    }
    get bodyUsed() { return this.#used || !!this.#stream && $.use('disturbed')(this.#stream); }
    get body() {
      if (this.#stream || !this.#data) return this.#stream;
      return this.#stream = this.#used ? $.use('spentStream')() : this.#data instanceof Source ? this.#data.open() : copyOf(this.#data, this.#signal);
    }
    async text() { return text(await take(this)); }
    async json() { return JSON.parse(text(await take(this))); }
    async arrayBuffer() { return (await take(this)).slice().buffer; }
    async bytes() { return (await take(this)).slice(); }
    async blob() { return bytesBlob(await take(this), (this.headers.get('content-type') ?? '').toLowerCase()); }
    async formData() {
      const d = await take(this), type = this.headers.get('content-type') ?? '', out = new FormData();
      if (type.startsWith('application/x-www-form-urlencoded')) { for (const [k, v] of new ($.use('URLSearchParams'))(text(d))) out.append(k, v); return out; }
      const mark = /boundary="?([^";]+)/.exec(type)?.[1];
      if (!mark) throw new TypeError('Failed to fetch');
      for (const part of atob(base64(d)).split(`--${mark}`).slice(1, -1)) {
        const i = part.indexOf('\r\n\r\n'), head = part.slice(0, i), bytes = Uint8Array.from(part.slice(i + 4, -2), (c) => c.charCodeAt(0));
        const name = text(Uint8Array.from(/name="([^"]*)"/.exec(head)?.[1] ?? '', (c) => c.charCodeAt(0))), file = /filename="([^"]*)"/.exec(head)?.[1];
        if (file === undefined) out.append(name, text(bytes)); else out.append(name, new File([bytes], file, { type: /content-type: *(.*)/i.exec(head)?.[1] ?? '' }));
      }
      return out;
    }
  }
  const { put, has: hasBody, take, hand, share, tie } = Body;
  for (const k of ['tie', 'put', 'has', 'take', 'hand', 'share']) delete Body[k];

  const methods = ['DELETE', 'GET', 'HEAD', 'OPTIONS', 'POST', 'PUT'];
  const method = (m) => {
    m = `${m}`;
    if (!token.test(m)) throw new TypeError(`'${m}' is not a valid HTTP method.`);
    const up = m.toUpperCase();
    if (['CONNECT', 'TRACE', 'TRACK'].includes(up)) throw new TypeError(`'${m}' HTTP method is unsupported.`);
    return methods.includes(up) ? up : m;
  };
  const choices = { mode: 'cors no-cors same-origin navigate', credentials: 'omit same-origin include', cache: 'default no-store reload no-cache force-cache only-if-cached', redirect: 'follow error manual' };
  class Request extends Body {
    #o;
    constructor(input, init = {}) {
      super();
      init = init ?? {};
      const from = input instanceof Request ? input : null;
      let url = from?.url;
      if (!from) {
        const p = $.url(`${input}`, $.baseURL());
        if (!p) throw new TypeError(`Failed to construct 'Request': Failed to parse URL from ${input}`);
        if (p[3] || p[4]) throw new TypeError(`Failed to construct 'Request': Request cannot be constructed from a URL that includes credentials: ${input}`);
        url = p[0];
      }
      const pick = (k, d) => {
        if (init[k] === undefined) return from?.[k] ?? d;
        const v = `${init[k]}`;
        if (choices[k] && !choices[k].split(' ').includes(v)) throw new TypeError(`Failed to construct 'Request': Failed to read the '${k}' property from 'RequestInit': The provided value '${v}' is not a valid enum value.`);
        return v;
      };
      if (init.window !== undefined && init.window !== null) throw new TypeError("Failed to construct 'Request': 'window' member must be null");
      this.#o = {
        url, method: init.method === undefined ? from?.method ?? 'GET' : method(init.method), headers: new Headers(init.headers ?? from?.headers), mode: pick('mode', 'cors'), credentials: pick('credentials', 'same-origin'),
        cache: pick('cache', 'default'), redirect: pick('redirect', 'follow'), referrer: pick('referrer', 'about:client'), referrerPolicy: pick('referrerPolicy', ''), integrity: pick('integrity', ''), keepalive: !!(init.keepalive ?? from?.keepalive),
        signal: init.signal === undefined ? from?.signal ?? new ($.use('AbortController'))().signal : init.signal ?? new ($.use('AbortController'))().signal
      };
      if (this.#o.mode === 'navigate') throw new TypeError("Failed to construct 'Request': Cannot construct a Request with a RequestInit whose mode member is set as 'navigate'.");
      const has = init.body !== undefined && init.body !== null;
      if ((has || from && hasBody(from)) && (this.method === 'GET' || this.method === 'HEAD')) throw new TypeError("Failed to construct 'Request': Request with GET/HEAD method cannot have body.");
      if (has) {
        const [data, type] = pack(init.body);
        if (!(data instanceof Uint8Array) && init.duplex !== 'half') throw new TypeError("Failed to construct 'Request': The `duplex` member must be specified for a request with a streaming body");
        put(this, data);
        if (type && !this.headers.has('content-type')) this.headers.set('content-type', type);
      } else if (from) hand(from, this);
    }
    clone() {
      if (this.bodyUsed) throw new TypeError("Failed to execute 'clone' on 'Request': Request body is already used");
      const r = new Request(this.url, { ...this.#o });
      share(this, r);
      return r;
    }
    get destination() { return ''; }
    get duplex() { return 'half'; }
    static read(r, k) { return r.#o[k]; }
  }
  const readRequest = Request.read;
  delete Request.read;
  for (const k of ['method', 'url', 'headers', 'mode', 'credentials', 'cache', 'redirect', 'referrer', 'referrerPolicy', 'integrity', 'keepalive', 'signal']) {
    Object.defineProperty(Request.prototype, k, { get() { return readRequest(this, k); }, enumerable: true, configurable: true });
  }

  class Response extends Body {
    #o;
    constructor(body = null, init = {}) {
      super();
      init = init ?? {};
      const status = init.status === undefined ? 200 : +init.status;
      if (!(status >= 200 && status <= 599)) throw new RangeError(`Failed to construct 'Response': The status provided (${init.status}) is outside the range [200, 599].`);
      this.#o = { status, statusText: init.statusText === undefined ? '' : `${init.statusText}`, headers: new Headers(init.headers), type: 'default', url: '', redirected: false };
      if (body !== null) {
        if ([204, 205, 304].includes(status)) throw new TypeError("Failed to construct 'Response': Response with null body status cannot have body");
        const [data, type] = pack(body);
        put(this, data);
        if (type && !this.headers.has('content-type')) this.headers.set('content-type', type);
      }
    }
    static error() { return build({ status: 0, type: 'error' }, null); }
    static redirect(url, status = 302) {
      if (![301, 302, 303, 307, 308].includes(status)) throw new RangeError("Failed to execute 'redirect' on 'Response': Invalid status code");
      const p = $.url(`${url}`, $.baseURL());
      if (!p) throw new TypeError(`Failed to parse URL from ${url}`);
      return build({ status, headers: freeze(new Headers({ location: p[0] })) }, null);
    }
    static json(data, init) {
      const s = JSON.stringify(data);
      if (s === undefined) throw new TypeError("Failed to execute 'json' on 'Response': The data is not JSON serializable");
      const r = new Response(s, init);
      if (!new Headers(init?.headers).has('content-type')) r.headers.set('content-type', 'application/json');
      return r;
    }
    static build(o, data) { const r = new Response(); Object.assign(r.#o, { headers: freeze(new Headers()) }, o); put(r, data); return r; }
    static read(r, k) { return r.#o[k]; }
    get ok() { return this.#o.status >= 200 && this.#o.status < 300; }
    clone() {
      if (this.bodyUsed) throw new TypeError("Failed to execute 'clone' on 'Response': Response body is already used");
      const r = build({ ...this.#o, headers: new Headers(this.headers) }, null);
      share(this, r);
      return r;
    }
  }

  /** The bytes of a module of WebAssembly, for `compileStreaming`. */
  const moduleBytes = async (answer) => {
    answer = await answer;
    if (!(answer instanceof Response)) throw new TypeError("Failed to execute 'compile' on 'WebAssembly': An argument must be provided, which must be a Response or Promise<Response> object");
    if (answer.headers.get('content-type')?.trim().toLowerCase() !== 'application/wasm') throw new TypeError("Failed to execute 'compile' on 'WebAssembly': Incorrect response MIME type. Expected 'application/wasm'.");
    if (!answer.ok) throw new TypeError("Failed to execute 'compile' on 'WebAssembly': HTTP status code is not ok");
    return take(answer);
  };
  const { build, read: readResponse } = Response;
  delete Response.build; delete Response.read;
  for (const k of ['status', 'statusText', 'headers', 'type', 'url', 'redirected']) {
    Object.defineProperty(Response.prototype, k, { get() { return readResponse(this, k); }, enumerable: true, configurable: true });
  }

  const reasons = { 200: 'OK', 201: 'Created', 202: 'Accepted', 204: 'No Content', 206: 'Partial Content', 301: 'Moved Permanently', 302: 'Found', 304: 'Not Modified', 400: 'Bad Request', 401: 'Unauthorized', 403: 'Forbidden',
    404: 'Not Found', 405: 'Method Not Allowed', 409: 'Conflict', 410: 'Gone', 422: 'Unprocessable Content', 429: 'Too Many Requests', 500: 'Internal Server Error', 502: 'Bad Gateway', 503: 'Service Unavailable', 504: 'Gateway Timeout' };
  const pairs = (list) => { const h = new Headers(); for (let i = 0; i < list.length; i += 2) h.append(list[i], list[i + 1]); return h; };
  /** What is under a `blob:` address: ours or, when there are workers, of any of them and of the page. */
  const local = (url) => {
    if (!url.startsWith('blob:')) return null;
    url = url.split('#')[0];
    const b = $.blobs?.get(url);
    if (b instanceof Blob) return b;
    const far = ($.shareBlobs || !window.document) && $.sharedBlob(url);
    return far ? bytesBlob(...far) : null;
  };

  /** Bajty strony spod adresu `blob:` albo `null`. */
  const blobPage = (url) => { const b = local(url); return b && /^text\/|html|xml/.test(b.type) ? blobBytes(b) : null; };

  /** Bajty i typ dowolnej treści spod adresu `blob:`, do zapisania w pliku. */
  const blobData = (url) => { const b = local(url); return b && blobBytes(b); };
  const blobType = (url) => local(url)?.type ?? '';

  const fetch = async (input, init) => {
    const r = new Request(input, init);
    if (r.signal.aborted) throw r.signal.reason;
    // A stream goes out only when all of it is known.
    const body = hasBody(r) ? take(r) : null;
    return send(r, body instanceof Promise ? await body : body);
  };
  const send = (r, body) => new Promise((resolve, reject) => {
    const { signal, url } = r;
    let source = null;
    if (signal.aborted) return reject(signal.reason);
    const blob = local(url);
    if (blob) return resolve(build({ status: 200, url, type: 'basic', statusText: 'OK', headers: pairs(['content-type', blob.type, 'content-length', `${blob.size}`]) }, blobBytes(blob)));
    const id = $.fetch((e, status, to, headers, buffer, type, rest) => {
      if (e !== null) return reject(new TypeError('Failed to fetch'));
      const empty = type === 'opaque' || [204, 205, 304].includes(status);
      if (rest !== undefined) source = new Source(rest);
      resolve(tie(build({ status, url: to, type, statusText: reasons[status] ?? '', headers: freeze(pairs(headers)), redirected: !!to && to !== url.split('#')[0] }, empty ? null : source ?? new Uint8Array(buffer)), signal));
    }, url, r.method, [...r.headers].flat(), body, r.mode, true, r.credentials, r.redirect, false, r.referrer === '' ? 'no-referrer' : r.referrerPolicy);
    $.onAbort(signal, () => { if (source) source.fail(signal.reason); else { $.abort(id); reject(signal.reason); } });
  });

  // --- XMLHttpRequest ---
  class XMLHttpRequestEventTarget extends EventTarget {}
  $.handlers(XMLHttpRequestEventTarget.prototype, 'loadstart progress abort error load timeout loadend');
  class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {}
  class XMLHttpRequest extends XMLHttpRequestEventTarget {
    #state = 0; #method; #url; #headers = null; #id = null; #timer = 0; #sent = false; #type = ''; #mime = null; #timeout = 0; #sync = false;
    #status = 0; #reply = null; #data = null; #to = ''; #cache; #upload = new XMLHttpRequestUpload(); #credentials = false;
    get readyState() { return this.#state; }
    get status() { return this.#status; }
    get statusText() { return reasons[this.#status] ?? ''; }
    get responseURL() { return this.#to; }
    get upload() { return this.#upload; }
    get timeout() { return this.#timeout; }
    set timeout(v) {
      if (this.#sync && window.document) throw err("Failed to set the 'timeout' property on 'XMLHttpRequest': Timeouts cannot be set for synchronous requests made from a document.", 'InvalidAccessError');
      this.#timeout = +v || 0;
    }
    get withCredentials() { return this.#credentials; }
    set withCredentials(v) {
      if (this.#state > 1 || this.#sent) throw err("Failed to set the 'withCredentials' property on 'XMLHttpRequest': The value may only be set if the object's state is UNSENT or OPENED.", 'InvalidStateError');
      this.#credentials = !!v;
    }
    get responseType() { return this.#type; }
    set responseType(v) {
      if (this.#state > 2) throw err("Failed to set the 'responseType' property on 'XMLHttpRequest': The response type cannot be set if the object's state is LOADING or DONE.", 'InvalidStateError');
      if (this.#sync && window.document) throw err("Failed to set the 'responseType' property on 'XMLHttpRequest': The response type cannot be changed for synchronous requests made from a document.", 'InvalidAccessError');
      if (['', 'arraybuffer', 'blob', 'document', 'json', 'text'].includes(`${v}`)) this.#type = `${v}`;
    }
    #go(state) { this.#state = state; $.fire(this, 'Event', 'readystatechange'); }
    open(m, url, ...rest) {
      // As in every browser, an `undefined` that was passed means `false`.
      const async = !rest.length || !!rest[0];
      m = method(m);
      const p = $.url(`${url}`, $.baseURL());
      if (!p) throw err("Failed to execute 'open' on 'XMLHttpRequest': Invalid URL", 'SyntaxError');
      if (!async && window.document && (this.#timeout || this.#type)) throw err("Failed to execute 'open' on 'XMLHttpRequest': Synchronous requests from a document must not set a timeout or a response type.", 'InvalidAccessError');
      this.#sync = !async;
      this.#stop();
      this.#method = m; this.#url = p[0].split('#')[0]; this.#headers = new Headers(); this.#sent = false;
      this.#clear();
      if (this.#state !== 1) this.#go(1);
    }
    #clear() { this.#status = 0; this.#reply = null; this.#data = null; this.#cache = undefined; this.#to = ''; }
    #stop() { if (this.#id !== null) $.abort(this.#id); this.#id = null; clearTimeout(this.#timer); }
    setRequestHeader(k, v) {
      if (this.#state !== 1 || this.#sent) throw err("Failed to execute 'setRequestHeader' on 'XMLHttpRequest': The object's state must be OPENED.", 'InvalidStateError');
      this.#headers.append(k, v);
    }
    overrideMimeType(m) { this.#mime = `${m}`; }
    send(body = null) {
      if (this.#state !== 1 || this.#sent) throw err("Failed to execute 'send' on 'XMLHttpRequest': The object's state must be OPENED.", 'InvalidStateError');
      const [data, type] = this.#method === 'GET' || this.#method === 'HEAD' ? [null, null] : pack(body);
      if (type && !this.#headers.has('content-type')) this.#headers.set('content-type', type);
      if (!this.#headers.has('accept')) this.#headers.set('accept', '*/*');
      this.#sent = true;
      const size = data?.length ?? 0;
      if (!this.#sync) $.fire(this, 'ProgressEvent', 'loadstart');
      if (size && !this.#sync) $.fire(this.#upload, 'ProgressEvent', 'loadstart', { lengthComputable: true, total: size });
      let came = false;
      const done = (e, status, to, headers, buffer) => {
        clearTimeout(this.#timer);
        this.#id = null;
        if (e !== null) return this.#sync || this.#fail('error');
        if (size && !this.#sync) for (const k of ['progress', 'load', 'loadend']) $.fire(this.#upload, 'ProgressEvent', k, { lengthComputable: true, loaded: size, total: size });
        this.#status = status; this.#to = to; this.#reply = pairs(headers);
        came = true;
        // Whoever waits hears only of the end.
        if (!this.#sync) {
          this.#go(2);
          if (this.#state !== 2) return;
        }
        this.#data = new Uint8Array(buffer);
        const n = this.#data.length, info = { lengthComputable: this.#reply.has('content-length'), loaded: n, total: n };
        if (!this.#sync) {
          this.#go(3);
          if (this.#state !== 3) return;
          $.fire(this, 'ProgressEvent', 'progress', info);
        }
        this.#sent = false;
        this.#go(4);
        for (const k of ['load', 'loadend']) if (this.#state === 4) $.fire(this, 'ProgressEvent', k, info);
      };
      const blob = local(this.#url);
      if (blob) { (this.#sync ? (f, ...a) => f(...a) : $.task)(done, null, 200, this.#url, ['content-type', blob.type], blobBytes(blob).slice().buffer); return; }
      this.#id = $.fetch(done, this.#url, this.#method, [...this.#headers].flat(), data, 'cors', false, this.#credentials ? 'include' : 'same-origin', '', this.#sync);
      if (this.#sync) {
        const id = this.#id, late = $.wait(id, this.#timeout);
        if (late) $.abort(id);
        if (!came) this.#broken();
        if (late && this.#timeout) throw err(`Failed to execute 'send' on 'XMLHttpRequest': '${this.#url}' took longer than ${this.#timeout} ms.`, 'TimeoutError');
        if (!came) throw err(`Failed to execute 'send' on 'XMLHttpRequest': Failed to load '${this.#url}'.`, 'NetworkError');
      } else if (this.#timeout) this.#timer = setTimeout(() => { this.#stop(); this.#fail('timeout'); }, this.#timeout);
    }
    #broken() { this.#sent = false; this.#id = null; this.#clear(); this.#state = 4; }
    #fail(kind) {
      this.#sent = false;
      this.#clear();
      this.#go(4);
      $.fire(this, 'ProgressEvent', kind);
      $.fire(this, 'ProgressEvent', 'loadend');
    }
    abort() {
      const busy = this.#sent;
      this.#stop();
      if (busy) this.#fail('abort');
      this.#clear();
      if (this.#state === 4) this.#state = 0;
    }
    getResponseHeader(k) { return this.#reply?.get(k) ?? null; }
    getAllResponseHeaders() { return this.#reply ? [...this.#reply].map(([k, v]) => `${k}: ${v}\r\n`).join('') : ''; }
    #kind() { return (this.#mime ?? this.#reply?.get('content-type') ?? 'text/xml').toLowerCase(); }
    #text() {
      if (!this.#data) return '';
      return $.decode(this.#data, $.encoding(/charset="?([^;"]+)/.exec(this.#kind())?.[1] ?? 'utf-8') ?? 'utf-8', false, false);
    }
    #document() {
      const kind = this.#kind().split(';')[0].trim();
      if (!this.#data || !window.DOMParser || !/html|xml$/.test(kind) || kind === 'text/html' && this.#type !== 'document') return null;
      return new (window.DOMParser)().parseFromString(this.#text(), kind === 'text/html' ? kind : kind.endsWith('xml') ? 'application/xml' : kind);
    }
    get responseText() {
      if (this.#type !== '' && this.#type !== 'text') throw err(`Failed to read the 'responseText' property from 'XMLHttpRequest': The value is only accessible if the object's 'responseType' is '' or 'text' (was '${this.#type}').`, 'InvalidStateError');
      return this.#state < 3 ? '' : this.#text();
    }
    get responseXML() {
      if (this.#type !== '' && this.#type !== 'document') throw err(`Failed to read the 'responseXML' property from 'XMLHttpRequest': The value is only accessible if the object's 'responseType' is '' or 'document' (was '${this.#type}').`, 'InvalidStateError');
      return this.#state < 4 ? null : this.#cache ??= this.#document();
    }
    get response() {
      if (this.#type === '' || this.#type === 'text') return this.responseText;
      if (this.#state !== 4 || !this.#data) return null;
      if (this.#cache !== undefined) return this.#cache;
      switch (this.#type) {
        case 'json': try { this.#cache = JSON.parse(text(this.#data)); } catch { this.#cache = null; } break;
        case 'arraybuffer': this.#cache = this.#data.slice().buffer; break;
        case 'blob': this.#cache = bytesBlob(this.#data, this.#kind()); break;
        default: this.#cache = this.#document();
      }
      return this.#cache;
    }
  }
  $.handlers(XMLHttpRequest.prototype, 'readystatechange');
  [XMLHttpRequest, XMLHttpRequest.prototype].forEach((o) => ['UNSENT', 'OPENED', 'HEADERS_RECEIVED', 'LOADING', 'DONE'].forEach((k, value) => Object.defineProperty(o, k, { value, enumerable: true })));

  // Metody wspólnej części mają być widoczne na obu interfejsach, a jej samej w standardzie nie ma.
  for (const C of [Request, Response]) {
    for (const k of Reflect.ownKeys(Body.prototype)) if (k !== 'constructor') Object.defineProperty(C.prototype, k, Object.getOwnPropertyDescriptor(Body.prototype, k));
    Object.setPrototypeOf(C.prototype, Object.prototype);
  }
  $.brand(TextEncoder, TextDecoder, Blob, File, FileList, FileReader, FormData, Headers, Request, Response, XMLHttpRequestEventTarget, XMLHttpRequestUpload, XMLHttpRequest);
  return { TextEncoder, TextDecoder, Blob, File, FileList, FileReader, FormData, Headers, Request, Response, fetch, XMLHttpRequest, XMLHttpRequestEventTarget, XMLHttpRequestUpload, inputFiles, filesOf, fileList: (l) => new FileList($, l), formData: (f, s) => new FormData(f, s), blobBytes, blobPage, blobData, blobType, blobOf, base64, moduleBytes };
})
