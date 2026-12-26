// IndexedDB. The records lie on the site's shelf (`shelf.rs`), an ordered map of strings to values:
//   m NAME                      a database: its number, version, stores and indexes
//   n                           the last number given to a database
//   g DB STORE                  the last number given by a store that numbers its records
//   r DB STORE KEY              a record
//   i DB STORE INDEX KEY PRIMARY  an entry of an index; its value is the encoded primary key
// Keys are encoded so that comparing strings compares keys, and no encoded key begins with another.
(function ($, window) {
  'use strict';
  const DOMException = $.use('DOMException');
  const own = {};
  const only = (key) => { if (key !== own) throw new TypeError('Illegal constructor'); };
  const err = (name, msg) => new DOMException(msg, name);
  const END = '\uffff';
  const ch = (n) => String.fromCharCode(n);

  // --- Keys ---
  const dv = new DataView(new ArrayBuffer(8));
  const bytesOf = (v) => ArrayBuffer.isView(v) ? new Uint8Array(v.buffer, v.byteOffset, v.byteLength) : v instanceof ArrayBuffer ? new Uint8Array(v) : null;
  const encodeNumber = (n) => {
    dv.setFloat64(0, n || 0);
    // Negative numbers grow with their bits, so these are turned round.
    const flip = dv.getUint8(0) & 128 ? [65535, 65535] : [32768, 0];
    return ch(dv.getUint16(0) ^ flip[0]) + ch(dv.getUint16(2) ^ flip[1]) + ch(dv.getUint16(4) ^ flip[1]) + ch(dv.getUint16(6) ^ flip[1]);
  };
  const decodeNumber = (s, at) => {
    const u = [0, 1, 2, 3].map((i) => s.charCodeAt(at + i)), flip = u[0] & 32768 ? [32768, 0] : [65535, 65535];
    u.forEach((x, i) => dv.setUint16(2 * i, x ^ flip[i ? 1 : 0]));
    return dv.getFloat64(0);
  };
  /** The encoded key, or `null` when the value can't be one. */
  const encode = (v, inside = []) => {
    if (typeof v === 'number') return v !== v ? null : '\x10' + encodeNumber(v);
    if (typeof v === 'string') return '\x30' + (/[\0\x01]/.test(v) ? v.replace(/[\0\x01]/g, (c) => '\x01' + ch(c.charCodeAt(0) + 1)) : v) + '\0';
    if (v instanceof Date) return v.getTime() !== v.getTime() ? null : '\x20' + encodeNumber(v.getTime());
    if (Array.isArray(v)) {
      if (inside.includes(v)) return null;
      let out = '\x50';
      for (let i = 0; i < v.length; i++) {
        const k = i in v ? encode(v[i], [...inside, v]) : null;
        if (k === null) return null;
        out += k;
      }
      return out + '\0';
    }
    const b = v && typeof v === 'object' ? bytesOf(v) : null;
    return b && '\x40' + Array.from(b, (x) => ch(x + 1)).join('') + '\0';
  };
  /** The key at a place of the string and the place after it. */
  const decodeAt = (s, at) => {
    const tag = s.charCodeAt(at++);
    if (tag === 0x10) return [decodeNumber(s, at), at + 4];
    if (tag === 0x20) return [new Date(decodeNumber(s, at)), at + 4];
    if (tag === 0x50) {
      const out = [];
      while (s[at] !== '\0') { const [v, next] = decodeAt(s, at); out.push(v); at = next; }
      return [out, at + 1];
    }
    const end = s.indexOf('\0', at), text = s.slice(at, end);
    if (tag === 0x40) return [Uint8Array.from(text, (c) => c.charCodeAt(0) - 1).buffer, end + 1];
    return [text.replace(/\x01(.)/gs, (_, c) => ch(c.charCodeAt(0) - 1)), end + 1];
  };
  const decode = (s) => decodeAt(s, 0)[0];
  const valid = (v) => {
    const k = encode(v);
    if (k === null) throw err('DataError', 'The parameter is not a valid key.');
    return k;
  };

  const goodPath = (p) => typeof p === 'string' && (p === '' || p.split('.').every((n) => /^[\p{ID_Start}$_][\p{ID_Continue}$\u200c\u200d]*$/u.test(n)));
  /** The value a key path leads to, `undefined` when it leads nowhere. */
  const follow = (v, path) => {
    if (Array.isArray(path)) {
      const all = path.map((p) => follow(v, p));
      return all.includes(undefined) ? undefined : all;
    }
    if (path === '') return v;
    for (const n of path.split('.')) {
      if (v === null || v === undefined) return undefined;
      if (typeof v === 'string' && n === 'length') { v = v.length; continue; }
      if (typeof v !== 'object') return undefined;
      // Properties of files are read from their classes, all others have to be the value's own.
      if (!Object.hasOwn(v, n) && !(v instanceof $.use('Blob'))) return undefined;
      v = v[n];
    }
    return v;
  };

  class IDBKeyRange {
    #r;
    constructor(key, r) { only(key); this.#r = r; }
    get lower() { return this.#r.lower; }
    get upper() { return this.#r.upper; }
    get lowerOpen() { return this.#r.lowerOpen; }
    get upperOpen() { return this.#r.upperOpen; }
    includes(k) {
      const c = valid(k), { from, to } = IDBKeyRange.ends(this);
      return c >= from && c < to;
    }
    static only(k) { valid(k); return new IDBKeyRange(own, { lower: k, upper: k, lowerOpen: false, upperOpen: false }); }
    static lowerBound(k, open = false) { valid(k); return new IDBKeyRange(own, { lower: k, upper: undefined, lowerOpen: !!open, upperOpen: true }); }
    static upperBound(k, open = false) { valid(k); return new IDBKeyRange(own, { lower: undefined, upper: k, lowerOpen: true, upperOpen: !!open }); }
    static bound(a, b, lowerOpen = false, upperOpen = false) {
      const x = valid(a), y = valid(b);
      if (x > y || x === y && (lowerOpen || upperOpen)) throw err('DataError', 'The lower key is greater than the upper key.');
      return new IDBKeyRange(own, { lower: a, upper: b, lowerOpen: !!lowerOpen, upperOpen: !!upperOpen });
    }
    static ends(r) {
      const { lower, upper, lowerOpen, upperOpen } = r.#r;
      return { from: lower === undefined ? '' : encode(lower) + (lowerOpen ? END : ''), to: upper === undefined ? END : encode(upper) + (upperOpen ? '' : END) };
    }
  }
  const { ends } = IDBKeyRange;
  delete IDBKeyRange.ends;
  /** Encoded ends of a query: a range, a key or everything. */
  const query = (q, must) => {
    if (q === undefined || q === null) {
      if (must) throw err('DataError', 'No key or key range specified.');
      return { from: '', to: END };
    }
    if (q instanceof IDBKeyRange) return ends(q);
    const k = valid(q);
    return { from: k, to: k + END };
  };

  class DOMStringList {
    #n;
    constructor(key, list) { only(key); this.#n = list.length; list.forEach((v, i) => { this[i] = v; }); }
    get length() { return this.#n; }
    item(i) { return this[i] ?? null; }
    contains(s) { return Array.prototype.includes.call(this, `${s}`); }
    [Symbol.iterator]() { return Array.prototype.values.call(this); }
  }
  const names = (list) => new DOMStringList(own, list.map((x) => x.name ?? x).sort((a, b) => a < b ? -1 : a > b ? 1 : 0));

  // --- Requests ---
  /** What the classes don't show: the state of a request, a transaction or a connection. */
  const inner = new WeakMap();
  const of = (o) => inner.get(o);

  class IDBRequest extends EventTarget {
    constructor(key, source, tx) {
      only(key);
      super();
      inner.set(this, { source, tx, state: 'pending', result: undefined, error: null });
      if (tx) $.nest(this, tx);
    }
    get result() { if (of(this).state === 'pending') throw err('InvalidStateError', 'The request has not finished.'); return of(this).result; }
    get error() { if (of(this).state === 'pending') throw err('InvalidStateError', 'The request has not finished.'); return of(this).error; }
    get source() { return of(this).source; }
    get transaction() { return of(this).tx; }
    get readyState() { return of(this).state; }
  }
  class IDBOpenDBRequest extends IDBRequest {}
  $.handlers(IDBRequest.prototype, 'success error');
  $.handlers(IDBOpenDBRequest.prototype, 'blocked upgradeneeded');
  const settle = (req, error, result) => {
    Object.assign(of(req), { state: 'done', error, result });
    return error ? $.fire(req, 'Event', 'error', {}, true, true) : $.fire(req, 'Event', 'success');
  };

  // --- Transactions ---
  /** Transactions of the page that haven't finished, oldest first. */
  const live = [];
  /** Other tabs and workers use the same stores, so every transaction waits for its lock on them, see `locks.rs`. */
  const start = (tx) => {
    const t = of(tx);
    if (t.started || t.fresh || !t.granted || t.done) return;
    t.started = true;
    $.task(step, tx);
  };
  /** One request of a transaction. The next waits for another task, since an answer usually brings a new request. */
  const step = (tx) => {
    const t = of(tx);
    if (t.done) return;
    const next = t.queue.shift();
    if (!next) { finish(tx); return; }
    let result, error = null;
    try {
      result = next.run();
    } catch (e) {
      error = e;
    }
    if (next.req) {
      if (!settle(next.req, error, result)) error = null;
    }
    if (error) abort(tx, error); else $.task(step, tx);
  };
  const finish = (tx, error) => {
    const t = of(tx);
    if (t.done) return;
    t.done = true;
    live.splice(live.indexOf(tx), 1);
    $.fire(tx, 'Event', error === undefined ? 'complete' : 'abort', {}, error !== undefined);
    t.after?.(error);
    if (t.mode !== 'versionchange') $.lockFree(t.lock);
    if (t.db.closing) release(t.db);
  };
  const abort = (tx, error) => {
    const t = of(tx);
    $.lockUndo(t.lock, 0);
    t.error = error;
    t.dead = true;
    if (t.mode === 'versionchange') t.db.meta = t.before;
    const left = t.queue.splice(0).filter((q) => q.req);
    // Requests which will never be answered fail before the transaction does.
    $.task(() => {
      for (const q of left) settle(q.req, err('AbortError', 'The transaction was aborted.'));
      finish(tx, error);
    });
  };
  /** Adds work to a transaction and gives back its request. */
  const enqueue = (tx, source, run, req = new IDBRequest(own, source, tx)) => {
    of(tx).queue.push({ req, run });
    return req;
  };
  const alive = (tx) => {
    const t = of(tx);
    if (t.done || t.dead || t.committing) throw err('TransactionInactiveError', 'The transaction has finished.');
    return t;
  };
  const writable = (tx) => {
    const t = alive(tx);
    if (t.mode === 'readonly') throw err('ReadOnlyError', 'The transaction is read-only.');
    return t;
  };

  class IDBTransaction extends EventTarget {
    constructor(key, conn, scope, mode, durability) {
      only(key);
      super();
      const db = of(conn), t = { conn, db, scope, mode, durability, queue: [], stores: new Map(), error: null, fresh: true, granted: true };
      inner.set(this, t);
      // A change of version has the whole database for itself.
      if (mode === 'versionchange') t.lock = db.lock;
      else {
        const id = $.lockAsk(scope.map((s) => `s${db.meta.id} ${s}`), mode === 'readonly', 0, () => { t.granted = true; start(this); });
        t.granted = id > 0;
        t.lock = Math.abs(id);
      }
      $.nest(this, conn);
      live.push(this);
      $.task(() => { t.fresh = false; start(this); });
    }
    get objectStoreNames() { return names(of(this).mode === 'versionchange' ? of(this).db.meta.stores : of(this).scope); }
    get mode() { return of(this).mode; }
    get durability() { return of(this).durability; }
    get db() { return of(this).conn; }
    get error() { return of(this).error; }
    objectStore(name) {
      const t = of(this);
      name = `${name}`;
      if (t.done) throw err('InvalidStateError', 'The transaction has finished.');
      const meta = t.scope.includes(name) || t.mode === 'versionchange' ? t.db.meta.stores.find((s) => s.name === name) : undefined;
      if (!meta) throw err('NotFoundError', 'The specified object store was not found.');
      if (!t.stores.has(meta.id)) t.stores.set(meta.id, new IDBObjectStore(own, this, meta));
      return t.stores.get(meta.id);
    }
    commit() { alive(this).committing = true; }
    abort() {
      const t = of(this);
      if (t.done || t.dead) throw err('InvalidStateError', 'The transaction has finished.');
      abort(this, null);
    }
  }
  $.handlers(IDBTransaction.prototype, 'complete error abort');

  // --- Stores and indexes ---
  const area = (tx, kind, store, index) => kind + ch(of(tx).db.meta.id) + ch(store.id) + (index ? ch(index.id) : '');
  const entries = (value, index) => {
    const v = follow(value, index.keyPath);
    if (v === undefined) return [];
    const keys = index.multiEntry && Array.isArray(v) ? v.map((x) => encode(x)) : [encode(v)];
    return [...new Set(keys)].filter((k) => k !== null);
  };
  const removeRecord = (tx, store, primary) => {
    const { lock } = of(tx), at = area(tx, 'r', store) + primary;
    if (store.indexes.length) {
      const old = $.dbGet(at);
      if (old !== undefined) for (const x of store.indexes) for (const k of entries(old, x)) $.dbPut(area(tx, 'i', store, x) + k + primary, undefined, lock);
    }
    $.dbPut(at, undefined, lock);
  };
  const addEntries = (tx, store, index, value, primary) => {
    const base = area(tx, 'i', store, index);
    const keys = entries(value, index);
    if (index.unique && keys.some((k) => $.dbCount(base + k, base + k + END))) throw err('ConstraintError', `Unable to add key to index '${index.name}': at least one key does not satisfy the uniqueness requirements.`);
    for (const k of keys) $.dbPut(base + k + primary, primary, of(tx).lock);
  };
  const wipe = (tx, base) => { for (const k of $.dbKeys(base, base + END, Infinity)) $.dbPut(k, undefined, of(tx).lock); };

  /** What a store and an index have in common: reading by a query. */
  class Source {
    get(q) { return this.#one(q, (s, k) => s.value(k)); }
    getKey(q) { return this.#one(q, (s, k) => s.primary(k)); }
    getAll(q, count) { return this.#all(q, count, (s, k) => s.value(k)); }
    getAllKeys(q, count) { return this.#all(q, count, (s, k) => s.primary(k)); }
    count(q) {
      const s = this.#place(), { from, to } = query(q);
      return enqueue(s.tx, this, () => $.dbCount(s.base + from, s.base + to));
    }
    openCursor(q, direction = 'next') { return this.#cursor(IDBCursorWithValue, q, direction); }
    openKeyCursor(q, direction = 'next') { return this.#cursor(IDBCursor, q, direction); }
    #place() {
      const s = of(this);
      if (s.gone?.()) throw err('InvalidStateError', 'The object store or index has been deleted.');
      alive(s.tx);
      return s;
    }
    #one(q, read) {
      const s = this.#place(), { from, to } = query(q, true);
      return enqueue(s.tx, this, () => { const [k] = $.dbKeys(s.base + from, s.base + to, 1); return k === undefined ? undefined : read(s, k); });
    }
    #all(q, count, read) {
      const s = this.#place();
      let back = false;
      if (q && typeof q === 'object' && !(q instanceof IDBKeyRange) && encode(q) === null) { ({ query: q, count } = { count, ...q }); back = `${arguments[0].direction ?? ''}`.startsWith('prev'); }
      const { from, to } = query(q), most = count === undefined ? Infinity : count >>> 0 || Infinity;
      return enqueue(s.tx, this, () => $.dbKeys(s.base + from, s.base + to, most, back).map((k) => read(s, k)));
    }
    #cursor(Class, q, direction) {
      if (!['next', 'nextunique', 'prev', 'prevunique'].includes(direction)) throw new TypeError(`The provided value '${direction}' is not a valid enum value of type IDBCursorDirection.`);
      const s = this.#place(), { from, to } = query(q), c = new Class(own, this, direction);
      const req = enqueue(s.tx, this, () => advance(c));
      Object.assign(of(c), { req, from: s.base + from, to: s.base + to, skip: 0, least: null });
      return req;
    }
  }

  class IDBObjectStore extends Source {
    constructor(key, tx, meta) {
      only(key);
      super();
      const base = area(tx, 'r', meta), cut = base.length;
      inner.set(this, { tx, meta, base, indexes: new Map(), value: (k) => $.dbGet(k), primary: (k) => decode(k.slice(cut)), split: (k) => [k.slice(cut), k.slice(cut)], gone: () => of(tx).mode === 'versionchange' && !of(tx).db.meta.stores.includes(meta) });
    }
    get name() { return of(this).meta.name; }
    set name(v) { rename(this, `${v}`, of(of(this).tx).db.meta.stores); }
    get keyPath() { return of(this).meta.keyPath; }
    get indexNames() { return names(of(this).meta.indexes); }
    get transaction() { return of(this).tx; }
    get autoIncrement() { return of(this).meta.autoIncrement; }
    add(value, key) { return write(this, value, key, true); }
    put(value, key) { return write(this, value, key, false); }
    delete(q) {
      const { tx, meta, base } = of(this);
      writable(tx);
      const { from, to } = query(q, true);
      return enqueue(tx, this, () => { for (const k of $.dbKeys(base + from, base + to, Infinity)) removeRecord(tx, meta, k.slice(base.length)); });
    }
    clear() {
      const { tx, meta, base } = of(this);
      writable(tx);
      return enqueue(tx, this, () => { wipe(tx, base); wipe(tx, area(tx, 'i', meta)); });
    }
    index(name) {
      const s = of(this), meta = s.meta.indexes.find((x) => x.name === `${name}`);
      if (of(s.tx).done) throw err('InvalidStateError', 'The transaction has finished.');
      if (!meta) throw err('NotFoundError', 'The specified index was not found.');
      if (!s.indexes.has(meta.id)) s.indexes.set(meta.id, new IDBIndex(own, this, meta));
      return s.indexes.get(meta.id);
    }
    createIndex(name, keyPath, { unique = false, multiEntry = false } = {}) {
      const { tx, meta, base } = of(this);
      changing(tx);
      name = `${name}`;
      keyPath = path(keyPath);
      if (meta.indexes.some((x) => x.name === name)) throw err('ConstraintError', 'An index with the specified name already exists.');
      if (multiEntry && Array.isArray(keyPath)) throw err('InvalidAccessError', 'The keyPath argument was an array and the multiEntry option is true.');
      const index = { id: meta.next++, name, keyPath, unique: !!unique, multiEntry: !!multiEntry };
      enqueue(tx, this, () => {
        for (const k of $.dbKeys(base, base + END, Infinity)) addEntries(tx, meta, index, $.dbGet(k), k.slice(base.length));
      }, null);
      meta.indexes.push(index);
      save(tx);
      return this.index(name);
    }
    deleteIndex(name) {
      const { tx, meta } = of(this);
      changing(tx);
      const i = meta.indexes.findIndex((x) => x.name === `${name}`);
      if (i < 0) throw err('NotFoundError', 'The specified index was not found.');
      const [index] = meta.indexes.splice(i, 1);
      enqueue(tx, this, () => wipe(tx, area(tx, 'i', meta, index)), null);
      save(tx);
    }
  }
  class IDBIndex extends Source {
    constructor(key, store, meta) {
      only(key);
      super();
      const { tx, meta: parent } = of(store), base = area(tx, 'i', parent, meta), records = area(tx, 'r', parent), cut = base.length;
      const split = (k) => { const p = $.dbGet(k); return [k.slice(cut, k.length - p.length), p]; };
      inner.set(this, { tx, meta, base, store, split, value: (k) => $.dbGet(records + $.dbGet(k)), primary: (k) => decode($.dbGet(k)), gone: () => of(tx).mode === 'versionchange' && !parent.indexes.includes(meta) });
    }
    get name() { return of(this).meta.name; }
    set name(v) { rename(this, `${v}`, of(of(this).store).meta.indexes); }
    get objectStore() { return of(this).store; }
    get keyPath() { return of(this).meta.keyPath; }
    get multiEntry() { return of(this).meta.multiEntry; }
    get unique() { return of(this).meta.unique; }
  }
  // The shared class is ours alone, so pages see the methods on both interfaces.
  for (const C of [IDBObjectStore, IDBIndex]) {
    for (const k of Object.getOwnPropertyNames(Source.prototype)) if (k !== 'constructor') Object.defineProperty(C.prototype, k, Object.getOwnPropertyDescriptor(Source.prototype, k));
    Object.setPrototypeOf(C.prototype, Object.prototype);
  }

  const path = (p) => {
    const out = Array.isArray(p) ? p.map((x) => `${x}`) : `${p}`;
    if (Array.isArray(out) ? !out.length || !out.every(goodPath) : !goodPath(out)) throw err('SyntaxError', 'The keyPath argument contains an invalid key path.');
    return out;
  };
  const changing = (tx) => {
    if (of(tx).mode !== 'versionchange') throw err('InvalidStateError', 'The database is not running a version change transaction.');
    return alive(tx);
  };
  const save = (tx) => { const { db, lock } = of(tx); $.dbPut('m' + db.name, db.meta, lock); };
  const rename = (o, name, among) => {
    const { tx, meta } = of(o);
    changing(tx);
    if (name === meta.name) return;
    if (among.some((x) => x.name === name)) throw err('ConstraintError', 'The name is already taken.');
    meta.name = name;
    save(tx);
  };
  const write = (source, value, key, fresh) => {
    const { tx, meta } = of(source);
    writable(tx);
    if (meta.keyPath !== null && key !== undefined) throw err('DataError', 'The object store uses in-line keys and the key parameter was provided.');
    if (meta.keyPath === null && key === undefined && !meta.autoIncrement) throw err('DataError', 'The object store uses out-of-line keys and has no key generator and the key parameter was not provided.');
    let k = key === undefined ? null : valid(key);
    value = $.cloneKept(value);
    if (meta.keyPath !== null) {
      const found = follow(value, meta.keyPath);
      if (found !== undefined) k = valid(found);
      else if (!meta.autoIncrement) throw err('DataError', "Evaluating the object store's key path did not yield a value.");
      else if (typeof value !== 'object' || value === null) throw err('DataError', 'A generated key could not be inserted into the value.');
    }
    return enqueue(tx, source, () => {
      const { lock } = of(tx), count = area(tx, 'g', meta);
      let primary = k;
      if (meta.autoIncrement) {
        const last = $.dbGet(count) ?? 0;
        if (primary === null) {
          if (last >= 2 ** 53) throw err('ConstraintError', 'The key generator has run out of numbers.');
          primary = encode(last + 1);
          $.dbPut(count, last + 1, lock);
          if (meta.keyPath !== null) {
            const steps = meta.keyPath.split('.'), end = steps.pop();
            let o = value;
            for (const s of steps) o = o[s] ??= {};
            o[end] = last + 1;
          }
        } else {
          const n = decode(primary);
          if (typeof n === 'number' && n > last) $.dbPut(count, Math.min(Math.floor(n), 2 ** 53), lock);
        }
      }
      const at = area(tx, 'r', meta) + primary;
      if (fresh && $.dbCount(at, at + END)) throw err('ConstraintError', 'Key already exists in the object store.');
      // A request that fails leaves nothing behind, also when its transaction goes on.
      const mark = $.lockUndo(lock);
      try {
        if (!fresh) removeRecord(tx, meta, primary);
        for (const x of meta.indexes) addEntries(tx, meta, x, value, primary);
        $.dbPut(at, value, lock);
      } catch (e) {
        $.lockUndo(lock, mark);
        throw e;
      }
      return decode(primary);
    });
  };

  // --- Cursors ---
  class IDBCursor {
    constructor(key, source, direction) { only(key); inner.set(this, { source, direction, got: false }); }
    get source() { return of(this).source; }
    get direction() { return of(this).direction; }
    get request() { return of(this).req; }
    get key() { return of(this).key; }
    get primaryKey() { return of(this).primaryKey; }
    advance(n) {
      if (!(n >= 1)) throw new TypeError('A count argument with value 0 (zero) was supplied, must be greater than 0.');
      again(this, (c) => { c.skip = Math.floor(n) - 1; });
    }
    continue(key) {
      again(this, (c) => {
        if (key === undefined) return;
        const k = valid(key), back = c.direction.startsWith('prev');
        if (back ? k >= c.at[0] : k <= c.at[0]) throw err('DataError', `The parameter is ${back ? 'greater than or equal' : 'less than or equal'} to this cursor's position.`);
        c.least = back ? k + END : k;
      });
    }
    continuePrimaryKey(key, primary) {
      again(this, (c) => {
        if (!(c.source instanceof IDBIndex) || c.direction.endsWith('unique')) throw err('InvalidAccessError', 'The cursor has no primary keys to continue to.');
        const k = valid(key), p = valid(primary), back = c.direction === 'prev', now = c.at[0] + c.at[1];
        if (back ? k + p >= now : k + p <= now) throw err('DataError', "The parameters are not past this cursor's position.");
        c.least = k + p + (back ? END : '');
      });
    }
    update(value) {
      const c = of(this), store = c.source instanceof IDBIndex ? c.source.objectStore : c.source, { meta, tx } = of(store);
      writable(tx);
      if (!c.got || !(this instanceof IDBCursorWithValue)) throw err('InvalidStateError', 'The cursor has no record to change.');
      if (meta.keyPath === null) return write(store, value, c.primaryKey, false);
      if (encode(follow(value, meta.keyPath)) !== c.at[1]) throw err('DataError', "The effective object store of this cursor uses in-line keys and evaluating the key path of the value parameter results in a different value than the cursor's effective key.");
      return write(store, value, undefined, false);
    }
    delete() {
      const c = of(this), store = c.source instanceof IDBIndex ? c.source.objectStore : c.source;
      writable(of(store).tx);
      if (!c.got || !(this instanceof IDBCursorWithValue)) throw err('InvalidStateError', 'The cursor has no record to delete.');
      return store.delete(c.primaryKey);
    }
  }
  class IDBCursorWithValue extends IDBCursor {
    get value() { return of(this).value; }
  }
  const again = (cursor, set) => {
    const c = of(cursor), s = of(c.source);
    alive(s.tx);
    if (!c.got) throw err('InvalidStateError', 'The cursor is being iterated or has iterated past its end.');
    set(c);
    c.got = false;
    of(c.req).state = 'pending';
    enqueue(s.tx, c.source, () => advance(cursor), c.req);
  };
  /** Moves the cursor to its next record. The result is the cursor, or `null` past the end. */
  const advance = (cursor) => {
    const c = of(cursor), s = of(c.source), back = c.direction.startsWith('prev'), unique = c.direction.endsWith('unique');
    let found;
    do {
      if (c.at) {
        const [k, p] = c.at;
        if (back) c.to = s.base + (unique ? k : c.full.slice(s.base.length)); else c.from = unique ? s.base + k + END : c.full + '\0';
      }
      if (c.least !== null) {
        if (back) { if (s.base + c.least < c.to) c.to = s.base + c.least; } else if (s.base + c.least > c.from) c.from = s.base + c.least;
        c.least = null;
      }
      [found] = $.dbKeys(c.from, c.to, 1, back);
      if (found === undefined) return null;
      // Going back, the first of records with the same key is the one that counts.
      if (back && unique) { const base = s.base + s.split(found)[0]; [found] = $.dbKeys(base, base + END, 1); }
      c.full = found;
      c.at = s.split(found);
    } while (c.skip-- > 0);
    c.skip = 0;
    c.got = true;
    c.key = decode(c.at[0]);
    c.primaryKey = decode(c.at[1]);
    if (cursor instanceof IDBCursorWithValue) c.value = s.value(found);
    return cursor;
  };

  // --- Databases ---
  // Every connection holds the shared lock `c NAME`. Requests to open or delete a database hold `q NAME` one after another,
  // and one that changes the version needs `c NAME` for itself, so it knocks at the connections.
  const release = (db) => { if (!live.some((tx) => of(tx).db === db)) $.lockFree(db.lock); };
  class IDBDatabase extends EventTarget {
    constructor(key, name, meta) { only(key); super(); inner.set(this, { name, meta, conn: this }); }
    get name() { return of(this).name; }
    get version() { return of(this).meta.version; }
    get objectStoreNames() { return names(of(this).meta.stores); }
    transaction(stores, mode = 'readonly', { durability = 'default' } = {}) {
      const db = of(this);
      if (live.some((tx) => of(tx).db === db && of(tx).mode === 'versionchange')) throw err('InvalidStateError', 'A version change transaction is running.');
      if (db.closing) throw err('InvalidStateError', 'The database connection is closing.');
      const scope = [...new Set(typeof stores === 'string' ? [stores] : [...stores].map(String))];
      if (scope.some((n) => !db.meta.stores.some((s) => s.name === n))) throw err('NotFoundError', 'One of the specified object stores was not found.');
      if (!scope.length) throw err('InvalidAccessError', 'The storeNames parameter was empty.');
      if (mode !== 'readonly' && mode !== 'readwrite') throw new TypeError(`The provided value '${mode}' is not a valid enum value of type IDBTransactionMode.`);
      return new IDBTransaction(own, this, scope, mode, durability);
    }
    createObjectStore(name, options) {
      const tx = upgrading(this), { meta } = of(this);
      name = `${name}`;
      const keyPath = options?.keyPath === undefined || options.keyPath === null ? null : path(options.keyPath), autoIncrement = !!options?.autoIncrement;
      if (meta.stores.some((s) => s.name === name)) throw err('ConstraintError', 'An object store with the specified name already exists.');
      if (autoIncrement && (keyPath === '' || Array.isArray(keyPath))) throw err('InvalidAccessError', 'The autoIncrement option was set but the keyPath option was empty or an array.');
      meta.stores.push({ id: meta.next++, name, keyPath, autoIncrement, next: 1, indexes: [] });
      save(tx);
      return tx.objectStore(name);
    }
    deleteObjectStore(name) {
      const tx = upgrading(this), { meta } = of(this), i = meta.stores.findIndex((s) => s.name === `${name}`);
      if (i < 0) throw err('NotFoundError', 'The specified object store was not found.');
      const [store] = meta.stores.splice(i, 1);
      enqueue(tx, null, () => { for (const kind of 'rig') wipe(tx, area(tx, kind, store)); }, null);
      save(tx);
    }
    close() {
      const db = of(this);
      if (db.closing) return;
      db.closing = true;
      release(db);
    }
  }
  $.handlers(IDBDatabase.prototype, 'abort close error versionchange');
  const upgrading = (conn) => {
    const tx = live.find((tx) => of(tx).conn === conn && of(tx).mode === 'versionchange');
    if (!tx) throw err('InvalidStateError', 'The database is not running a version change transaction.');
    alive(tx);
    return tx;
  };

  const [GRANTED, , WANTED, REFUSED] = [0, 1, 2, 3];
  /** Holds a connection's lock. Somebody who wants to change the database asks for closing the connection. */
  const connect = (db) => {
    db.lock = Math.abs($.lockAsk(['c' + db.name], true, 0, (news, note) => {
      if (news !== WANTED || db.closing) return;
      const [oldVersion, newVersion] = JSON.parse(note);
      $.fire(db.conn, 'IDBVersionChangeEvent', 'versionchange', { oldVersion, newVersion });
      if (!db.closing) $.lockKeep(db.lock);
    }));
  };
  /** Handles a request for a database whose turn has come. */
  const serve = (job) => {
    const { req, version, name } = job, meta = $.dbGet('m' + name), old = meta?.version ?? 0, remove = version === null, wanted = version ?? (old || 1);
    const served = () => $.lockFree(job.lock);
    if (!remove && wanted < old) {
      served();
      settle(req, err('VersionError', `The requested version (${wanted}) is less than the existing version (${old}).`));
      return;
    }
    if (!remove && wanted === old) {
      const conn = new IDBDatabase(own, name, meta);
      connect(of(conn));
      served();
      settle(req, null, conn);
      return;
    }
    let told = false;
    const versions = [old, remove ? null : wanted], alone = $.lockAsk(['c' + name], false, JSON.stringify(versions), (news) => {
      if (news === GRANTED) change(job, meta, wanted, Math.abs(alone));
      else if (news === REFUSED && !told) {
        told = true;
        $.fire(req, 'IDBVersionChangeEvent', 'blocked', { oldVersion: old, newVersion: versions[1] });
      }
    });
    if (alone > 0) change(job, meta, wanted, alone);
  };
  /** Deletes the database or raises its version, with `lock` on all of it. */
  const change = (job, meta, wanted, lock) => {
    const { req, name } = job, old = meta?.version ?? 0, remove = job.version === null;
    const served = () => $.lockFree(job.lock);
    if (remove) {
      if (meta) {
        for (const kind of 'rig') { const base = kind + ch(meta.id); for (const k of $.dbKeys(base, base + END, Infinity)) $.dbPut(k, undefined, lock); }
        $.dbPut('m' + name, undefined, lock);
      }
      $.lockFree(lock);
      served();
      Object.assign(of(req), { state: 'done', result: undefined });
      $.fire(req, 'IDBVersionChangeEvent', 'success', { oldVersion: old, newVersion: null });
      return;
    }
    const conn = new IDBDatabase(own, name, meta), db = of(conn), before = meta ?? { version: 0, stores: [] };
    db.lock = lock;
    let id = meta?.id;
    if (!meta) $.dbPut('n', id = ($.dbGet('n') ?? 0) + 1, lock);
    db.meta = meta ? { ...$.clone(meta), version: wanted } : { id, version: wanted, next: 1, stores: [] };
    const tx = new IDBTransaction(own, conn, [], 'versionchange', 'default');
    Object.assign(of(tx), { before, scope: db.meta.stores.map((s) => s.name) });
    save(tx);
    Object.assign(of(req), { state: 'done', result: conn, tx });
    of(tx).after = (error) => {
      of(req).tx = null;
      if (error !== undefined || db.closing) db.closing = true;
      $.lockFree(lock);
      // Nobody else can come in between, as this request still has its turn.
      if (!db.closing) connect(db);
      served();
      if (error !== undefined || db.closing) settle(req, err('AbortError', error === undefined ? 'The connection was closed.' : 'Version change transaction was aborted in upgradeneeded event handler.'));
      else settle(req, null, conn);
    };
    $.fire(req, 'IDBVersionChangeEvent', 'upgradeneeded', { oldVersion: old, newVersion: wanted });
  };

  class IDBFactory {
    constructor(key) { only(key); }
    open(name, version) {
      if (!arguments.length) throw new TypeError("Failed to execute 'open' on 'IDBFactory': 1 argument required, but only 0 present.");
      if (version !== undefined) {
        version = Math.floor(Number(version));
        if (!(version >= 1 && version <= Number.MAX_SAFE_INTEGER)) throw new TypeError("Failed to execute 'open' on 'IDBFactory': The version provided must not be 0 or negative.");
      }
      return ask(`${name}`, version);
    }
    deleteDatabase(name) { return ask(`${name}`, null); }
    async databases() { return $.dbKeys('m', 'n', Infinity).map((k) => ({ name: k.slice(1), version: $.dbGet(k).version })); }
    cmp(a, b) { const x = valid(a), y = valid(b); return x < y ? -1 : x > y ? 1 : 0; }
  }
  const ask = (name, version) => {
    // A page that may not keep data learns it at once.
    $.dbGet('n');
    const req = new IDBOpenDBRequest(own, null, null);
    const job = { req, version, name }, id = $.lockAsk(['q' + name], false, 0, () => serve(job));
    job.lock = Math.abs(id);
    if (id > 0) $.task(serve, job);
    return req;
  };

  $.brand(IDBKeyRange, DOMStringList, IDBRequest, IDBOpenDBRequest, IDBTransaction, IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBDatabase, IDBFactory);
  return { indexedDB: new IDBFactory(own), IDBKeyRange, DOMStringList, IDBRequest, IDBOpenDBRequest, IDBTransaction, IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBDatabase, IDBFactory };
})
