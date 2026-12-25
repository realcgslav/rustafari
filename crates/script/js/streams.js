// Streams, after https://streams.spec.whatwg.org. The state of every object is kept apart from the object that a page sees:
// `s` is a readable stream, `w` a writable one, `c` a controller, `r` a reader or a writer, `t` a transform.
(function ($, window) {
  'use strict';
  const { then } = Promise.prototype, { apply } = Reflect;
  const noop = () => {};
  const on = (p, ok, bad) => apply(then, p, [ok, bad]);
  const quiet = (p) => { on(p, noop, noop); return p; };
  const resolved = (v) => new Promise((ok) => ok(v));
  /** For those who only wait. A page never gets this one. */
  const DONE = resolved();
  const rejected = (e) => new Promise((_, bad) => bad(e));
  const soon = (f) => { try { return f(); } catch (e) { return rejected(e); } };
  class Deferred {
    done = false; p; yes; no;
    constructor() { this.p = new Promise((ok, bad) => { this.yes = ok; this.no = bad; }); }
    ok(v) { this.done = true; this.yes(v); }
    bad(e) { this.done = true; this.no(e); }
    static ok() { const d = new Deferred(); d.ok(); return d; }
    static bad(e) { const d = new Deferred(); d.bad(e); quiet(d.p); return d; }
  }
  /** Rejects the promise, or a new one in its place when it is already settled. */
  const spoil = (d, e) => { if (d.done) return Deferred.bad(e); d.bad(e); quiet(d.p); return d; };
  const wrong = (msg) => new TypeError(msg);
  const illegal = () => wrong('Illegal invocation');
  const own = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'detached').get, { transfer, slice } = ArrayBuffer.prototype;
  const detached = (b) => apply(own, b, []);
  const move = (b) => apply(transfer, b, []);

  // --- Queues with sizes ---
  class Queue {
    list = []; at = 0; total = 0;
    get length() { return this.list.length - this.at; }
    get first() { return this.list[this.at]; }
    push(v, size) { this.list.push(v); this.total += size; }
    shift() {
      const v = this.list[this.at];
      this.list[this.at++] = undefined;
      if (this.at > 64 && this.at * 2 > this.list.length) { this.list.splice(0, this.at); this.at = 0; }
      return v;
    }
    clear() { this.list = []; this.at = this.total = 0; }
  }
  const put = (q, v, size) => {
    size = Number(size);
    if (!(size >= 0 && size < Infinity)) throw new RangeError('The size of a chunk must be a finite, non-negative number.');
    q.push([v, size], size);
  };
  const take = (q) => { const [v, size] = q.shift(); q.total = Math.max(0, q.total - size); return v; };

  // --- What a page gives us ---
  const dictionary = (o, what) => {
    if (o === undefined || o === null) return {};
    if (typeof o !== 'object' && typeof o !== 'function') throw wrong(`${what} is not an object.`);
    return o;
  };
  const method = (o, k) => {
    const f = o[k];
    if (f !== undefined && typeof f !== 'function') throw wrong(`The member '${k}' is not a function.`);
    return f;
  };
  /** Calls a method of an object of the page and gives a promise. */
  const ask = (f, o, ...a) => {
    if (f === undefined) return DONE;
    try {
      const x = apply(f, o, a);
      return x === undefined ? DONE : resolved(x);
    } catch (e) { return rejected(e); }
  };
  const strategy = (o) => {
    o = dictionary(o, 'The strategy');
    let hwm = o.highWaterMark;
    if (hwm !== undefined) hwm = Number(hwm);
    const size = method(o, 'size');
    return { hwm, size: size && ((x) => size(x)) };
  };
  const mark = (hwm, usual) => {
    if (hwm === undefined) return usual;
    if (!(hwm >= 0)) throw new RangeError('The value of highWaterMark is invalid.');
    return hwm;
  };
  const one = () => 1;

  // --- Readable streams ---
  const locked = (s) => s.reader !== null;
  const newReadable = () => ({ self: null, state: 'readable', error: undefined, reader: null, disturbed: false, c: null });
  const wants = (s) => !!s.reader && s.reader.reqs.length > 0;
  const cancel = (s, reason) => {
    s.disturbed = true;
    if (s.state === 'closed') return resolved();
    if (s.state === 'errored') return rejected(s.error);
    close(s);
    if (s.reader?.byob) for (const q of s.reader.reqs.splice(0)) q.close(undefined);
    return on(s.c.cancelled(reason), noop);
  };
  const close = (s) => {
    s.state = 'closed';
    const r = s.reader;
    if (!r) return;
    r.closed.ok();
    if (!r.byob) for (const q of r.reqs.splice(0)) q.close();
  };
  const fail = (s, e) => {
    s.state = 'errored';
    s.error = e;
    const r = s.reader;
    if (!r) return;
    r.closed.bad(e);
    quiet(r.closed.p);
    for (const q of r.reqs.splice(0)) q.error(e);
  };
  const fulfill = (s, chunk, done) => { const q = s.reader.reqs.shift(); if (done) q.close(chunk); else q.chunk(chunk); };

  const attach = (s, byob) => {
    if (locked(s)) throw wrong('ReadableStreamDefaultReader constructor can only accept readable streams that are not yet locked to a reader');
    if (byob && !s.c.byte) throw wrong('Cannot use a BYOB reader with a non-byte stream');
    const closed = s.state === 'readable' ? new Deferred() : s.state === 'closed' ? Deferred.ok() : Deferred.bad(s.error);
    return s.reader = { s, byob, closed, reqs: [] };
  };
  const release = (r) => {
    const { s } = r, e = wrong('The reader was released.');
    r.closed = spoil(r.closed, e);
    s.c.released();
    s.reader = null;
    r.s = null;
    for (const q of r.reqs.splice(0)) q.error(e);
  };
  /** Asks for a chunk. The request `q` has methods `chunk`, `close` and `error`. */
  const read = (r, q) => {
    const { s } = r;
    s.disturbed = true;
    if (s.state === 'closed') q.close();
    else if (s.state === 'errored') q.error(s.error);
    else s.c.pull(q);
  };
  const readInto = (r, view, min, q) => {
    const { s } = r;
    s.disturbed = true;
    if (s.state === 'errored') q.error(s.error);
    else s.c.pullInto(view, min, q);
  };

  /** What controllers of both kinds do in the same way. */
  class Source {
    // All fields are declared, so that a setter which a page puts on `Object.prototype` is never called.
    q = new Queue(); started = false; closing = false; pulling = false; again = false; self = null; s; hwm; onPull; onCancel; size;
    constructor(s, hwm, onPull, onCancel) { this.s = s; this.hwm = hwm; this.onPull = onPull; this.onCancel = onCancel; s.c = this; }
    begin(start) { on(resolved(start()), () => { this.started = true; this.more(); }, (e) => this.fail(e)); }
    get open() { return !this.closing && this.s.state === 'readable'; }
    get room() { return this.s.state === 'errored' ? null : this.s.state === 'closed' ? 0 : this.hwm - this.q.total; }
    get hungry() { return this.open && this.started && (wants(this.s) || this.room > 0); }
    more() {
      if (!this.hungry) return;
      if (this.pulling) { this.again = true; return; }
      this.pulling = true;
      on(this.onPull(), () => {
        this.pulling = false;
        if (this.again) { this.again = false; this.more(); }
      }, (e) => this.fail(e));
    }
    forget() { this.onPull = this.onCancel = this.size = undefined; }
    fail(e) {
      if (this.s.state !== 'readable') return;
      this.drop();
      this.q.clear();
      this.forget();
      fail(this.s, e);
    }
    cancelled(reason) {
      this.drop();
      this.q.clear();
      const p = this.onCancel(reason);
      this.forget();
      return p;
    }
    end() { this.forget(); close(this.s); }
    drop() {}
    released() {}
  }

  class Chunks extends Source {
    constructor(s, hwm, size, onPull, onCancel) { super(s, hwm, onPull, onCancel); this.size = size; }
    enqueue(chunk) {
      if (wants(this.s)) fulfill(this.s, chunk, false);
      else {
        try { put(this.q, chunk, this.size(chunk)); } catch (e) { this.fail(e); throw e; }
      }
      this.more();
    }
    close() {
      if (!this.open) return;
      this.closing = true;
      if (!this.q.length) this.end();
    }
    pull(q) {
      if (this.q.length) q.chunk(this.next()); else { this.s.reader.reqs.push(q); this.more(); }
    }
    next() {
      const chunk = take(this.q);
      if (this.closing && !this.q.length) this.end(); else this.more();
      return chunk;
    }
  }

  const kinds = new Map([Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, BigInt64Array, BigUint64Array, Float32Array, Float64Array, window.Float16Array].filter(Boolean).map((C) => [C.name, C]));
  const typed = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), Symbol.toStringTag).get;
  const maker = (view) => kinds.get(apply(typed, view, [])) ?? DataView;

  /** A controller of bytes. Buffers of readers wait in `pending` with the number of bytes that already came. */
  class Bytes extends Source {
    byte = true; pending = []; request = null; auto;
    constructor(s, hwm, auto, onPull, onCancel) { super(s, hwm, onPull, onCancel); this.auto = auto; }
    withdraw() { if (this.request) { this.request.c = null; this.request.view = null; this.request = null; } }
    drop() { this.withdraw(); this.pending = []; }
    released() { if (this.pending.length) { this.pending[0].kind = 'none'; this.pending.length = 1; } }
    keep(buffer, at, length) { this.q.push({ buffer, at, length }, length); }
    keepCopy(buffer, at, length) {
      let copy;
      try { copy = apply(slice, buffer, [at, at + length]); } catch (e) { this.fail(e); throw e; }
      this.keep(copy, 0, length);
    }
    /** Bytes given to a reader that has gone away belong to the next one. */
    keepOrphan(into) {
      if (into.filled) this.keepCopy(into.buffer, into.at, into.filled);
      this.pending.shift();
    }
    enqueue(chunk) {
      if (!this.open) return;
      const { buffer, byteOffset: at, byteLength: length } = chunk;
      if (detached(buffer)) throw wrong('The buffer of the chunk is detached.');
      const moved = move(buffer);
      if (this.pending.length) {
        const first = this.pending[0];
        if (detached(first.buffer)) throw wrong("The buffer of the BYOB request is detached.");
        this.withdraw();
        first.buffer = move(first.buffer);
        if (first.kind === 'none') this.keepOrphan(first);
      }
      const r = this.s.reader;
      if (r && !r.byob) {
        while (r.reqs.length && this.q.total) this.serve(r.reqs.shift());
        if (!r.reqs.length) this.keep(moved, at, length);
        else {
          if (this.pending.length) this.pending.shift();
          fulfill(this.s, new Uint8Array(moved, at, length), false);
        }
      } else {
        this.keep(moved, at, length);
        if (r) for (const into of this.fillPending()) this.commit(into);
      }
      this.more();
    }
    close() {
      if (!this.open) return;
      if (this.q.total) { this.closing = true; return; }
      if (this.pending.length && this.pending[0].filled % this.pending[0].unit) {
        const e = wrong('The stream was closed in the middle of an element of a view.');
        this.fail(e);
        throw e;
      }
      this.end();
    }
    drained() { if (!this.q.total && this.closing) this.end(); else this.more(); }
    serve(q) {
      const { buffer, at, length } = this.q.shift();
      this.q.total -= length;
      this.drained();
      q.chunk(new Uint8Array(buffer, at, length));
    }
    pull(q) {
      if (this.q.total) { this.serve(q); return; }
      if (this.auto !== undefined) {
        let buffer;
        try { buffer = new ArrayBuffer(this.auto); } catch (e) { q.error(e); return; }
        this.pending.push({ buffer, whole: this.auto, at: 0, length: this.auto, filled: 0, min: 1, unit: 1, make: Uint8Array, kind: 'auto' });
      }
      this.s.reader.reqs.push(q);
      this.more();
    }
    view(into) { return new into.make(move(into.buffer), into.at, into.filled / into.unit); }
    commit(into) {
      const done = this.s.state === 'closed', view = this.view(into);
      if (into.kind === 'auto') fulfill(this.s, done ? undefined : view, done); else fulfill(this.s, view, done);
    }
    /** Copies waiting bytes into the buffer of a reader. Says whether it has as many as it wanted. */
    fill(into) {
      const most = Math.min(this.q.total, into.length - into.filled), whole = into.filled + most - (into.filled + most) % into.unit;
      const ready = whole >= into.min;
      let left = ready ? whole - into.filled : most;
      while (left > 0) {
        const head = this.q.first, n = Math.min(left, head.length);
        new Uint8Array(into.buffer, into.at + into.filled, n).set(new Uint8Array(head.buffer, head.at, n));
        if (n === head.length) this.q.shift(); else { head.at += n; head.length -= n; }
        this.q.total -= n;
        into.filled += n;
        left -= n;
      }
      return ready;
    }
    fillPending() {
      const full = [];
      while (this.pending.length && this.q.total) if (this.fill(this.pending[0])) full.push(this.pending.shift());
      return full;
    }
    pullInto(view, min, q) {
      const make = maker(view), unit = make === DataView ? 1 : make.BYTES_PER_ELEMENT, { byteOffset: at, byteLength: length } = view, whole = view.buffer.byteLength;
      let buffer;
      try { buffer = move(view.buffer); } catch (e) { q.error(e); return; }
      const into = { buffer, whole, at, length, filled: 0, min: min * unit, unit, make, kind: 'byob' }, { reqs } = this.s.reader;
      if (this.pending.length) { this.pending.push(into); reqs.push(q); return; }
      if (this.s.state === 'closed') { q.close(new make(buffer, at, 0)); return; }
      if (this.q.total) {
        if (this.fill(into)) {
          const full = this.view(into);
          this.drained();
          q.chunk(full);
          return;
        }
        if (this.closing) {
          const e = wrong('Too few bytes were left in the stream for an element of the view.');
          this.fail(e);
          q.error(e);
          return;
        }
      }
      this.pending.push(into);
      reqs.push(q);
      this.more();
    }
    respond(n) {
      const first = this.pending[0];
      if (this.s.state === 'closed') {
        if (n !== 0) throw wrong('bytesWritten must be 0 when the stream is closed.');
      } else {
        if (n === 0) throw wrong('bytesWritten must be greater than 0 while the stream is open.');
        if (first.filled + n > first.length) throw new RangeError('bytesWritten is out of range.');
      }
      first.buffer = move(first.buffer);
      this.answer(n);
    }
    respondView(view) {
      const first = this.pending[0], { byteOffset: at, byteLength: length, buffer } = view;
      if (this.s.state === 'closed') {
        if (length !== 0) throw wrong('The view must be empty when the stream is closed.');
      } else if (length === 0) throw wrong('The view must not be empty while the stream is open.');
      if (first.at + first.filled !== at) throw new RangeError('The view starts at a wrong place in its buffer.');
      if (first.whole !== buffer.byteLength) throw new RangeError('The buffer of the view has a wrong length.');
      if (first.filled + length > first.length) throw new RangeError('The view is too long.');
      first.buffer = move(buffer);
      this.answer(length);
    }
    answer(n) {
      const first = this.pending[0], r = this.s.reader;
      this.withdraw();
      if (this.s.state === 'closed') {
        if (first.kind === 'none') this.pending.shift();
        if (r?.byob) for (const into of this.pending.splice(0, r.reqs.length)) this.commit(into);
      } else {
        first.filled += n;
        if (first.kind === 'none') {
          this.keepOrphan(first);
          for (const into of this.fillPending()) this.commit(into);
        } else if (first.filled >= first.min) {
          this.pending.shift();
          const rest = first.filled % first.unit;
          if (rest) this.keepCopy(first.buffer, first.at + first.filled - rest, rest);
          first.filled -= rest;
          const full = this.fillPending();
          this.commit(first);
          for (const into of full) this.commit(into);
        }
      }
      this.more();
    }
    get asked() {
      if (!this.request && this.pending.length) {
        const f = this.pending[0], q = { c: this, view: new Uint8Array(f.buffer, f.at + f.filled, f.length - f.filled) };
        this.request = q;
        q.self = new ReadableStreamBYOBRequest($, q);
      }
      return this.request;
    }
  }

  const readable = (start, pull, onCancel, hwm = 1, size = one) => {
    const s = newReadable();
    s.self = new ReadableStream($, s);
    new Chunks(s, hwm, size, pull, onCancel).begin(start);
    return s;
  };
  const byteStream = (start, pull, onCancel, hwm = 0) => {
    const s = newReadable();
    s.self = new ReadableStream($, s);
    new Bytes(s, hwm, undefined, pull, onCancel).begin(start);
    return s;
  };

  const tee = (s, copy) => s.c.byte ? teeBytes(s) : teeChunks(s, copy);
  const teeChunks = (s, copy) => {
    const r = attach(s, false), over = new Deferred(), gone = [false, false], why = [], b = [];
    let reading = false, again = false;
    const each = (f) => { for (const i of [0, 1]) if (!gone[i]) f(b[i].c, i); };
    const pull = () => {
      if (reading) { again = true; return resolved(); }
      reading = true;
      read(r, {
        chunk: (x) => queueMicrotask(() => {
          again = false;
          let second = x;
          if (copy && !gone[1]) try { second = $.clone(x); } catch (e) { b[0].c.fail(e); b[1].c.fail(e); over.ok(cancel(s, e)); return; }
          each((c, i) => c.enqueue(i ? second : x));
          reading = false;
          if (again) pull();
        }),
        close() { reading = false; each((c) => c.close()); if (!gone[0] || !gone[1]) over.ok(); },
        error() { reading = false; }
      });
      return resolved();
    };
    const give = (i) => (reason) => { gone[i] = true; why[i] = reason; if (gone[1 - i]) over.ok(cancel(s, why)); return over.p; };
    for (const i of [0, 1]) b[i] = readable(noop, pull, give(i));
    on(r.closed.p, noop, (e) => { for (const x of b) x.c.fail(e); if (!gone[0] || !gone[1]) over.ok(); });
    return b;
  };
  const copied = (x) => new Uint8Array(apply(slice, x.buffer, [x.byteOffset, x.byteOffset + x.byteLength]));
  const teeBytes = (s) => {
    const over = new Deferred(), gone = [false, false], why = [], again = [false, false], b = [];
    let r = attach(s, false), reading = false;
    const settle = () => { if (!gone[0] || !gone[1]) over.ok(); };
    const forward = (mine) => on(mine.closed.p, noop, (e) => { if (mine !== r) return; for (const x of b) x.c.fail(e); settle(); });
    const turn = (byob) => { if (r.byob !== byob) { release(r); r = attach(s, byob); forward(r); } };
    const next = () => { reading = false; if (again[0]) pull(0); else if (again[1]) pull(1); };
    const copyOr = (x) => { try { return copied(x); } catch (e) { for (const y of b) y.c.fail(e); over.ok(cancel(s, e)); return null; } };
    const error = () => { reading = false; };
    const pullChunk = () => {
      turn(false);
      read(r, {
        chunk: (x) => queueMicrotask(() => {
          again[0] = again[1] = false;
          const second = gone[0] || gone[1] ? x : copyOr(x);
          if (!second) return;
          if (!gone[0]) b[0].c.enqueue(x);
          if (!gone[1]) b[1].c.enqueue(second);
          next();
        }),
        close() {
          reading = false;
          for (const i of [0, 1]) if (!gone[i]) b[i].c.close();
          for (const x of b) if (x.c.pending.length) x.c.respond(0);
          settle();
        },
        error
      });
    };
    const pullView = (view, i) => {
      turn(true);
      const mine = b[i].c, other = b[1 - i].c;
      readInto(r, view, 1, {
        chunk: (x) => queueMicrotask(() => {
          again[0] = again[1] = false;
          if (!gone[1 - i]) {
            const second = copyOr(x);
            if (!second) return;
            if (!gone[i]) mine.respondView(x);
            other.enqueue(second);
          } else if (!gone[i]) mine.respondView(x);
          next();
        }),
        close(x) {
          reading = false;
          if (!gone[i]) mine.close();
          if (!gone[1 - i]) other.close();
          if (x !== undefined) {
            if (!gone[i]) mine.respondView(x);
            if (!gone[1 - i] && other.pending.length) other.respond(0);
          }
          settle();
        },
        error
      });
    };
    const pull = (i) => {
      if (reading) { again[i] = true; return resolved(); }
      reading = true;
      const q = b[i].c.asked;
      if (q) pullView(q.view, i); else pullChunk();
      return resolved();
    };
    const give = (i) => (reason) => { gone[i] = true; why[i] = reason; if (gone[1 - i]) over.ok(cancel(s, why)); return over.p; };
    for (const i of [0, 1]) b[i] = byteStream(noop, () => pull(i), give(i));
    forward(r);
    return b;
  };

  /** A stream of what an iterable object gives. */
  const from = (list) => {
    if (Object(list) !== list) throw wrong('ReadableStream.from: the value is not iterable.');
    const far = list[Symbol.asyncIterator], f = far ?? list[Symbol.iterator];
    if (typeof f !== 'function') throw wrong('ReadableStream.from: the value is not iterable.');
    const it = apply(f, list, []);
    if (Object(it) !== it) throw wrong('ReadableStream.from: the iterator is not an object.');
    const { next } = it, plain = far === undefined || far === null;
    const settled = (x) => {
      if (Object(x) !== x) throw wrong('ReadableStream.from: the result of the iterator is not an object.');
      return x;
    };
    /** Of an iterator that isn't asynchronous, the values are waited for. */
    const wait = (x) => { if (!plain) return x; const { done } = settled(x); return on(resolved(x.value), (value) => ({ done, value })); };
    const s = readable(noop, () => on(soon(() => resolved(wait(apply(next, it, [])))), (x) => {
      if (settled(x).done) s.c.close(); else s.c.enqueue(x.value);
    }), (reason) => soon(() => {
      const stop = it.return;
      if (stop === undefined || stop === null) return resolved();
      return on(resolved(wait(apply(stop, it, [reason]))), (x) => { settled(x); });
    }), 0);
    return s;
  };

  // --- Writable streams ---
  const END = Symbol('close');
  const newWritable = () => ({ self: null, state: 'writable', error: undefined, writer: null, c: null, reqs: [], closeReq: null, writing: null, closing: null, abort: null, full: false });
  const ending = (w) => !!(w.closeReq || w.closing);
  const abort = (w, reason) => {
    if (w.state === 'closed' || w.state === 'errored') return resolved();
    w.c.control.abort(reason);
    if (w.state === 'closed' || w.state === 'errored') return resolved();
    if (w.abort) return w.abort.d.p;
    const late = w.state === 'erroring', d = new Deferred();
    w.abort = { d, reason: late ? undefined : reason, late };
    if (!late) spoiling(w, reason);
    return d.p;
  };
  const finish = (w) => {
    if (w.state === 'closed' || w.state === 'errored') return rejected(wrong(`The stream is ${w.state}, so it can't be closed.`));
    const d = w.closeReq = new Deferred();
    if (w.writer && w.full && w.state === 'writable') w.writer.ready.ok();
    w.c.q.push([END, 0], 0);
    w.c.advance();
    return d.p;
  };
  const spoiling = (w, e) => {
    w.state = 'erroring';
    w.error = e;
    if (w.writer) w.writer.ready = spoil(w.writer.ready, e);
    if (!w.writing && !w.closing && w.c.started) spoiled(w);
  };
  const spoiled = (w) => {
    w.state = 'errored';
    w.c.q.clear();
    for (const d of w.reqs.splice(0)) d.bad(w.error);
    const a = w.abort, shut = () => {
      if (w.closeReq) { w.closeReq.bad(w.error); w.closeReq = null; }
      if (w.writer) w.writer.closed = spoil(w.writer.closed, w.error);
    };
    w.abort = null;
    if (!a) return shut();
    if (a.late) { a.d.bad(w.error); return shut(); }
    on(w.c.aborted(a.reason), () => { a.d.ok(); shut(); }, (e) => { a.d.bad(e); shut(); });
  };
  const refuse = (w, e) => { if (w.state === 'writable') spoiling(w, e); else spoiled(w); };
  const pressure = (w, full) => {
    if (w.writer && full !== w.full) { if (full) w.writer.ready = new Deferred(); else w.writer.ready.ok(); }
    w.full = full;
  };

  class Sink {
    q = new Queue(); started = false; control = new ($.use('AbortController'))(); self = null; w; hwm; size; onWrite; onClose; onAbort;
    constructor(w, hwm, size, onWrite, onClose, onAbort) { this.w = w; this.hwm = hwm; this.size = size; this.onWrite = onWrite; this.onClose = onClose; this.onAbort = onAbort; w.c = this; }
    begin(start) {
      pressure(this.w, this.room <= 0);
      on(resolved(start()), () => { this.started = true; this.advance(); }, (e) => { this.started = true; refuse(this.w, e); });
    }
    get room() { return this.hwm - this.q.total; }
    forget() { this.onWrite = this.onClose = this.onAbort = this.size = undefined; }
    fail(e) { if (this.w.state === 'writable') { this.forget(); spoiling(this.w, e); } }
    aborted(reason) { const p = this.onAbort(reason); this.forget(); return p; }
    measure(chunk) {
      if (!this.size) return 1;
      try { return this.size(chunk); } catch (e) { this.fail(e); return 1; }
    }
    write(chunk, size) {
      try { put(this.q, chunk, size); } catch (e) { this.fail(e); return; }
      this.told();
      this.advance();
    }
    told() { if (!ending(this.w) && this.w.state === 'writable') pressure(this.w, this.room <= 0); }
    advance() {
      const { w } = this;
      if (!this.started || w.writing) return;
      if (w.state === 'erroring') { spoiled(w); return; }
      if (!this.q.length) return;
      const [chunk] = this.q.first;
      if (chunk === END) {
        const d = w.closing = w.closeReq;
        w.closeReq = null;
        take(this.q);
        const p = this.onClose();
        this.forget();
        on(p, () => {
          d.ok();
          w.closing = null;
          if (w.state === 'erroring') { w.error = undefined; w.abort?.d.ok(); w.abort = null; }
          w.state = 'closed';
          w.writer?.closed.ok();
        }, (e) => {
          d.bad(e);
          w.closing = null;
          w.abort?.d.bad(e);
          w.abort = null;
          refuse(w, e);
        });
        return;
      }
      const d = w.writing = w.reqs.shift();
      on(this.onWrite(chunk), () => {
        d.ok();
        w.writing = null;
        take(this.q);
        this.told();
        this.advance();
      }, (e) => {
        if (w.state === 'writable') this.forget();
        d.bad(e);
        w.writing = null;
        refuse(w, e);
      });
    }
  }
  const writable = (start, write, onClose, onAbort, hwm = 1, size = one) => {
    const w = newWritable();
    w.self = new WritableStream($, w);
    new Sink(w, hwm, size, write, onClose, onAbort).begin(start);
    return w;
  };
  const hold = (w) => {
    if (w.writer) throw wrong('The stream is already locked to a writer.');
    const closed = w.state === 'closed' ? Deferred.ok() : w.state === 'errored' ? Deferred.bad(w.error) : new Deferred();
    const ready = w.state === 'erroring' || w.state === 'errored' ? Deferred.bad(w.error) : w.state === 'writable' && !ending(w) && w.full ? new Deferred() : Deferred.ok();
    return w.writer = { w, ready, closed };
  };
  const letGo = (r) => {
    const e = wrong('The writer was released.');
    r.ready = spoil(r.ready, e);
    r.closed = spoil(r.closed, e);
    r.w.writer = null;
    r.w = null;
  };
  const write = (r, chunk) => {
    const { w } = r, size = w.c.measure(chunk);
    if (r.w !== w) return rejected(wrong('The writer was released.'));
    if (w.state === 'errored') return rejected(w.error);
    if (ending(w) || w.state === 'closed') return rejected(wrong('The stream is closing or closed, so nothing can be written to it.'));
    if (w.state === 'erroring') return rejected(w.error);
    const d = new Deferred();
    w.reqs.push(d);
    w.c.write(chunk, size);
    return d.p;
  };

  const pipe = (s, w, { preventClose, preventAbort, preventCancel, signal }) => {
    const r = attach(s, false), out = hold(w), d = new Deferred();
    let down = false, last = resolved();
    s.disturbed = true;
    const finalize = (bad, e) => { letGo(out); release(r); if (bad) d.bad(e); else d.ok(); };
    const written = () => { const p = last; return on(p, () => p !== last ? written() : undefined); };
    /** Ends the pipe once everything read so far is written. */
    const shut = (action, bad, e) => {
      if (down) return;
      down = true;
      const go = () => action ? on(action(), () => finalize(bad, e), (e) => finalize(true, e)) : finalize(bad, e);
      if (w.state === 'writable' && !ending(w)) on(written(), go); else go();
    };
    if (signal) {
      const stop = () => {
        const e = signal.reason;
        shut(() => Promise.all([!preventAbort && w.state === 'writable' ? abort(w, e) : undefined, !preventCancel && s.state === 'readable' ? cancel(s, e) : undefined]), true, e);
      };
      if (signal.aborted) { stop(); return d.p; }
      $.onAbort(signal, stop);
    }
    const sourceFailed = (e) => shut(preventAbort ? null : () => abort(w, e), true, e);
    const targetFailed = (e) => shut(preventCancel ? null : () => cancel(s, e), true, e);
    const sourceClosed = () => shut(preventClose ? null : () => ending(w) || w.state === 'closed' ? resolved() : w.state === 'errored' ? rejected(w.error) : finish(w), false);
    if (s.state === 'errored') sourceFailed(s.error); else on(r.closed.p, noop, sourceFailed);
    if (w.state === 'errored') targetFailed(w.error); else on(out.closed.p, noop, targetFailed);
    if (s.state === 'closed') sourceClosed(); else on(r.closed.p, sourceClosed, noop);
    if (ending(w) || w.state === 'closed') targetFailed(wrong('The stream to write to is closed.'));
    const step = () => {
      if (down) return;
      on(out.ready.p, () => {
        if (down) return;
        read(r, {
          chunk(x) { queueMicrotask(() => { last = on(write(out, x), noop, noop); step(); }); },
          close: noop,
          error: noop
        });
      }, noop);
    };
    step();
    return d.p;
  };

  // --- Transforms ---
  class Transform {
    ending = null; change = null; full = false; self = null; w; s; onChunk; onFlush; onCancel;
    constructor(change, flush, onCancel) { this.onChunk = change; this.onFlush = flush; this.onCancel = onCancel; }
    begin(start, inHwm, inSize, outHwm, outSize) {
      const began = new Deferred(), first = () => began.p;
      this.w = writable(first, (x) => this.write(x), () => this.close(), (e) => this.abort(e), inHwm, inSize);
      this.press(true);
      this.s = readable(first, () => { this.press(false); return this.change.p; }, (e) => this.cancelled(e), outHwm, outSize);
      began.ok(start());
      return this;
    }
    press(full) { this.change?.ok(); this.change = new Deferred(); this.full = full; }
    forget() { this.onChunk = this.onFlush = this.onCancel = undefined; }
    unblock() { if (this.full) this.press(false); }
    failWriter(e) { this.forget(); this.w.c.fail(e); this.unblock(); }
    fail(e) { this.s.c.fail(e); this.failWriter(e); }
    write(x) {
      const go = () => on(this.onChunk(x), noop, (e) => { this.fail(e); throw e; });
      return this.full ? on(this.change.p, () => { if (this.w.state === 'erroring') throw this.w.error; return go(); }) : go();
    }
    /** The one end of the transform: whatever asks for it later gets the same promise. */
    last(action, ok, bad) {
      if (this.ending) return this.ending;
      const d = new Deferred();
      this.ending = d.p;
      const p = action();
      this.forget();
      on(p, () => { try { ok(); d.ok(); } catch (e) { d.bad(e); } }, (e) => { bad(e); d.bad(e); });
      return d.p;
    }
    abort(reason) {
      return this.last(() => this.onCancel(reason), () => { if (this.s.state === 'errored') throw this.s.error; this.s.c.fail(reason); }, (e) => this.s.c.fail(e));
    }
    close() {
      return this.last(() => this.onFlush(), () => { if (this.s.state === 'errored') throw this.s.error; this.s.c.close(); }, (e) => this.s.c.fail(e));
    }
    cancelled(reason) {
      const stop = (e) => { this.w.c.fail(e); this.unblock(); };
      return this.last(() => this.onCancel(reason), () => { if (this.w.state === 'errored') throw this.w.error; stop(reason); }, stop);
    }
    enqueue(chunk) {
      const { c } = this.s;
      if (!c.open) throw wrong('The readable side is closed or errored, so nothing can be added to it.');
      try { c.enqueue(chunk); } catch (e) { this.failWriter(e); throw this.s.error; }
      if (!c.hungry !== this.full) this.press(true);
    }
    terminate() { this.s.c.close(); this.failWriter(wrong('The transform was terminated.')); }
  }

  // --- Streams on the way to another page or worker ---
  /** What is written here comes out of [`farReadable`] at the other end of the port. */
  const post = (port, type, value) => $.portPost(port, { type, value });
  const tell = (port, e) => { try { post(port, 'error', e); } catch (e) { post(port, 'error', e); throw e; } };
  const farWritable = (port) => {
    let room = new Deferred();
    port.onmessage = ({ data }) => {
      if (data.type === 'error') w.c.fail(data.value);
      room.ok();
    };
    port.onmessageerror = () => { const e = new ($.use('DOMException'))('The chunk could not be read.', 'DataCloneError'); post(port, 'error', e); w.c.fail(e); $.portClose(port); room.ok(); };
    const w = writable(noop, (x) => on(room.p, () => {
      if (w.state === 'erroring') return;
      room = new Deferred();
      try { post(port, 'chunk', x); } catch (e) { tell(port, e); $.portClose(port); throw e; }
    }), () => soon(() => { post(port, 'close'); $.portClose(port); return resolved(); }), (e) => soon(() => { try { tell(port, e); } finally { $.portClose(port); } return resolved(); }));
    return w;
  };
  const farReadable = (port) => {
    port.onmessage = ({ data: { type, value } }) => {
      if (type === 'chunk') { if (s.c.open) s.c.enqueue(value); return; }
      if (type === 'close') s.c.close(); else s.c.fail(value);
      $.portClose(port);
    };
    port.onmessageerror = () => { const e = new ($.use('DOMException'))('The chunk could not be read.', 'DataCloneError'); post(port, 'error', e); s.c.fail(e); $.portClose(port); };
    const s = readable(noop, () => { post(port, 'pull'); return resolved(); }, (e) => soon(() => { try { tell(port, e); } finally { $.portClose(port); } return resolved(); }), 0);
    return s;
  };
  const sendReadable = (s) => { const { port1, port2 } = new ($.use('MessageChannel'))(); quiet(pipe(s, farWritable(port1), {})); return port2; };
  const sendWritable = (w) => { const { port1, port2 } = new ($.use('MessageChannel'))(); quiet(pipe(farReadable(port1), w, {})); return port2; };
  /** Whether a stream can go away: nobody holds it. */
  const streamFree = (o) => isStream(o) ? !locked(streamOf(o)) : isSink(o) ? !sinkOf(o).writer : !locked(streamOf(sidesOf(o)[0])) && !sinkOf(sidesOf(o)[1]).writer;
  /** Ports through which the content of a stream goes to its copy. */
  const streamOut = (o) => {
    // A transform can't go together with one of its sides.
    if (!streamFree(o)) throw new ($.use('DOMException'))('The object could not be cloned.', 'DataCloneError');
    if (isStream(o)) return [sendReadable(streamOf(o))];
    if (isSink(o)) return [sendWritable(sinkOf(o))];
    const [r, w] = sidesOf(o);
    return [sendReadable(streamOf(r)), sendWritable(sinkOf(w))];
  };
  const streamIn = (name, a, b) => name === 'ReadableStream' ? farReadable(a).self : name === 'WritableStream' ? farWritable(a).self : new TransformStream($, { s: farReadable(a), w: farWritable(b) });

  // --- What pages see ---
  const key = (k) => { if (k !== $) throw wrong('Illegal constructor'); };
  const flag = (o, k) => !!o[k];
  const signalOf = (o) => {
    const { signal } = o;
    if (signal !== undefined && !(signal instanceof $.use('AbortSignal'))) throw wrong("Failed to read the 'signal' property: the value is not of type 'AbortSignal'.");
    return signal;
  };
  const pipeOptions = (o) => {
    o = dictionary(o, 'The options');
    const preventAbort = flag(o, 'preventAbort'), preventCancel = flag(o, 'preventCancel'), preventClose = flag(o, 'preventClose');
    return { preventAbort, preventCancel, preventClose, signal: signalOf(o) };
  };

  class ReadableStream {
    #s;
    constructor(...[source, plan]) {
      if (source === $) { this.#s = plan; return; }
      if (source === null) throw wrong("Failed to construct 'ReadableStream': the source is not an object.");
      source = dictionary(source, 'The source');
      const { hwm, size } = strategy(plan);
      let auto = source.autoAllocateChunkSize;
      if (auto !== undefined) {
        auto = Math.trunc(Number(auto));
        if (!(auto >= 0 && auto <= Number.MAX_SAFE_INTEGER)) throw wrong('The value of autoAllocateChunkSize is out of range.');
      }
      const stop = method(source, 'cancel'), pull = method(source, 'pull'), start = method(source, 'start');
      let { type } = source;
      if (type !== undefined && (type = `${type}`) !== 'bytes') throw wrong(`The provided value '${type}' is not a valid enum value of type ReadableStreamType.`);
      const s = this.#s = newReadable();
      s.self = this;
      const onPull = () => ask(pull, source, c.self), onCancel = (e) => ask(stop, source, e);
      let c;
      if (type) {
        if (size) throw new RangeError('A stream of bytes has no size function.');
        const most = mark(hwm, 0);
        if (auto === 0) throw wrong('autoAllocateChunkSize must be greater than 0.');
        c = new Bytes(s, most, auto, onPull, onCancel);
        c.self = new ReadableByteStreamController($, c);
      } else {
        c = new Chunks(s, mark(hwm, 1), size ?? one, onPull, onCancel);
        c.self = new ReadableStreamDefaultController($, c);
      }
      c.begin(() => start && apply(start, source, [c.self]));
    }
    static of(o) { if (!(Object(o) === o && #s in o)) throw illegal(); return o.#s; }
    static is(o) { return Object(o) === o && #s in o; }
    static from(list) { return from(list).self; }
    get locked() { return locked(this.#s); }
    cancel(...[reason]) { return soon(() => locked(this.#s) ? rejected(wrong('Cannot cancel a locked stream')) : cancel(this.#s, reason)); }
    getReader(...[o]) {
      let { mode } = dictionary(o, 'The options');
      const s = this.#s;
      if (mode === undefined) return new ReadableStreamDefaultReader(s.self);
      if (`${mode}` !== 'byob') throw wrong(`The provided value '${mode}' is not a valid enum value of type ReadableStreamReaderMode.`);
      return new ReadableStreamBYOBReader(s.self);
    }
    pipeThrough(pair, ...[o]) {
      const s = this.#s;
      if (!arguments.length) throw wrong("Failed to execute 'pipeThrough' on 'ReadableStream': 1 argument required, but only 0 present.");
      pair = dictionary(pair, 'The transform');
      const { readable } = pair;
      streamOf(readable);
      const w = sinkOf(pair.writable), options = pipeOptions(o);
      if (locked(s)) throw wrong("Failed to execute 'pipeThrough' on 'ReadableStream': Cannot pipe a locked stream");
      if (w.writer) throw wrong("Failed to execute 'pipeThrough' on 'ReadableStream': Cannot pipe to a locked stream");
      quiet(pipe(s, w, options));
      return readable;
    }
    pipeTo(target, ...[o]) {
      return soon(() => {
        const s = this.#s, w = sinkOf(target), options = pipeOptions(o);
        if (locked(s)) throw wrong("Failed to execute 'pipeTo' on 'ReadableStream': Cannot pipe a locked stream");
        if (w.writer) throw wrong("Failed to execute 'pipeTo' on 'ReadableStream': Cannot pipe to a locked stream");
        return pipe(s, w, options);
      });
    }
    tee() { return tee(this.#s).map((s) => s.self); }
    values(...[o]) { const keep = flag(dictionary(o, 'The options'), 'preventCancel'); return walk(this.#s, keep); }
  }
  const { of: streamOf, is: isStream } = ReadableStream;
  delete ReadableStream.of; delete ReadableStream.is;
  Object.defineProperty(ReadableStream, 'from', { enumerable: true });
  Object.defineProperty(ReadableStream.prototype, Symbol.asyncIterator, { value: ReadableStream.prototype.values, writable: true, configurable: true });

  // The iterator of a stream is an object without a constructor.
  const walks = new WeakMap(), walker = Object.create(Object.getPrototypeOf(Object.getPrototypeOf(Object.getPrototypeOf((async function* () {})()))));
  const inOrder = (i, f) => i.last = i.last ? on(i.last, f, f) : f();
  Object.assign(walker, {
    next() {
      const i = walks.get(this);
      if (!i) return rejected(illegal());
      return inOrder(i, () => {
        if (i.done) return resolved({ value: undefined, done: true });
        const d = new Deferred();
        read(i.r, {
          chunk: (value) => queueMicrotask(() => d.ok({ value, done: false })),
          close() { i.done = true; release(i.r); d.ok({ value: undefined, done: true }); },
          error(e) { i.done = true; release(i.r); d.bad(e); }
        });
        return d.p;
      });
    },
    return(value) {
      const i = walks.get(this);
      if (!i) return rejected(illegal());
      return inOrder(i, () => {
        if (i.done) return resolved({ value, done: true });
        i.done = true;
        const p = i.keep ? resolved() : cancel(i.r.s, value);
        release(i.r);
        return on(p, () => ({ value, done: true }));
      });
    }
  });
  const walk = (s, keep) => { const o = Object.create(walker); walks.set(o, { r: attach(s, false), keep, done: false, last: null }); return o; };

  const readerParts = (C, of) => {
    Object.defineProperties(C.prototype, {
      closed: { get() { return soon(() => of(this).closed.p); }, configurable: true },
      cancel: { value: { cancel(...[reason]) { return soon(() => { const r = of(this); return r.s ? cancel(r.s, reason) : rejected(wrong('The reader was released.')); }); } }.cancel, writable: true, configurable: true },
      releaseLock: { value: { releaseLock() { const r = of(this); if (r.s) release(r); } }.releaseLock, writable: true, configurable: true }
    });
  };
  const answerTo = (d) => ({ chunk(value) { d.ok({ value, done: false }); }, close(value) { d.ok({ value, done: true }); }, error(e) { d.bad(e); } });
  class ReadableStreamDefaultReader {
    #r;
    constructor(stream) { this.#r = attach(streamOf(stream), false); }
    static of(o) { return o.#r; }
    read() {
      try {
        const r = this.#r, { s } = r;
        if (!s) throw wrong('The reader was released.');
        // Usually the next chunk is ready.
        if (s.state === 'readable' && !s.c.byte && s.c.q.length) {
          s.disturbed = true;
          return resolved({ value: s.c.next(), done: false });
        }
        const d = new Deferred();
        read(r, answerTo(d));
        return d.p;
      } catch (e) { return rejected(e); }
    }
  }
  readerParts(ReadableStreamDefaultReader, ReadableStreamDefaultReader.of);
  delete ReadableStreamDefaultReader.of;
  class ReadableStreamBYOBReader {
    #r;
    constructor(stream) { this.#r = attach(streamOf(stream), true); }
    static of(o) { return o.#r; }
    read(view, ...[o]) {
      return soon(() => {
        const r = this.#r, d = new Deferred();
        if (!ArrayBuffer.isView(view)) throw wrong('The argument is not a view of a buffer.');
        let { min } = dictionary(o, 'The options');
        min = min === undefined ? 1 : Math.trunc(Number(min));
        if (!(min >= 0 && min <= Number.MAX_SAFE_INTEGER)) throw wrong('The value of min is out of range.');
        if (view.byteLength === 0 || view.buffer.byteLength === 0) throw wrong('The view is empty.');
        if (detached(view.buffer)) throw wrong('The buffer of the view is detached.');
        if (min === 0) throw wrong('min must be greater than 0.');
        if (min > (view.length ?? view.byteLength)) throw new RangeError('min is greater than the length of the view.');
        if (!r.s) throw wrong('The reader was released.');
        readInto(r, view, min, answerTo(d));
        return d.p;
      });
    }
  }
  readerParts(ReadableStreamBYOBReader, ReadableStreamBYOBReader.of);
  delete ReadableStreamBYOBReader.of;

  class ReadableStreamDefaultController {
    #c;
    constructor(k, c) { key(k); this.#c = c; }
    get desiredSize() { return this.#c.room; }
    close() {
      if (!this.#c.open) throw wrong("The stream is not in a state that permits close");
      this.#c.close();
    }
    enqueue(...[chunk]) {
      if (!this.#c.open) throw wrong("The stream is not in a state that permits enqueue");
      this.#c.enqueue(chunk);
    }
    error(...[e]) { this.#c.fail(e); }
  }
  class ReadableByteStreamController {
    #c;
    constructor(k, c) { key(k); this.#c = c; }
    get byobRequest() { return this.#c.asked?.self ?? null; }
    get desiredSize() { return this.#c.room; }
    close() {
      if (!this.#c.open) throw wrong("The stream is not in a state that permits close");
      this.#c.close();
    }
    enqueue(chunk) {
      const c = this.#c;
      if (!ArrayBuffer.isView(chunk)) throw wrong('The chunk is not a view of a buffer.');
      if (chunk.byteLength === 0 || chunk.buffer.byteLength === 0) throw wrong('The chunk is empty.');
      if (!c.open) throw wrong("The stream is not in a state that permits enqueue");
      c.enqueue(chunk);
    }
    error(...[e]) { this.#c.fail(e); }
  }
  class ReadableStreamBYOBRequest {
    #q;
    constructor(k, q) { key(k); this.#q = q; }
    get view() { return this.#q.view; }
    respond(n) {
      const q = this.#q;
      if (!arguments.length) throw wrong("Failed to execute 'respond' on 'ReadableStreamBYOBRequest': 1 argument required, but only 0 present.");
      n = Math.trunc(Number(n));
      if (!(n >= 0 && n <= Number.MAX_SAFE_INTEGER)) throw wrong('bytesWritten is out of range.');
      if (!q.c) throw wrong('The request is no longer valid.');
      if (detached(q.view.buffer)) throw wrong('The buffer of the request is detached.');
      q.c.respond(n);
    }
    respondWithNewView(view) {
      const q = this.#q;
      if (!ArrayBuffer.isView(view)) throw wrong('The argument is not a view of a buffer.');
      if (!q.c) throw wrong('The request is no longer valid.');
      if (detached(view.buffer)) throw wrong('The buffer of the view is detached.');
      q.c.respondView(view);
    }
  }

  class WritableStream {
    #w;
    constructor(...[sink, plan]) {
      if (sink === $) { this.#w = plan; return; }
      if (sink === null) throw wrong("Failed to construct 'WritableStream': the sink is not an object.");
      sink = dictionary(sink, 'The sink');
      const { hwm, size } = strategy(plan);
      const stop = method(sink, 'abort'), end = method(sink, 'close'), start = method(sink, 'start');
      if (sink.type !== undefined) throw new RangeError('Invalid type is specified');
      const push = method(sink, 'write');
      const w = this.#w = newWritable();
      w.self = this;
      const c = new Sink(w, mark(hwm, 1), size, (x) => ask(push, sink, x, c.self), () => ask(end, sink), (e) => ask(stop, sink, e));
      c.self = new WritableStreamDefaultController($, c);
      c.begin(() => start && apply(start, sink, [c.self]));
    }
    static of(o) { if (!(Object(o) === o && #w in o)) throw illegal(); return o.#w; }
    static is(o) { return Object(o) === o && #w in o; }
    get locked() { return !!this.#w.writer; }
    abort(...[reason]) { return soon(() => this.#w.writer ? rejected(wrong('Cannot abort a stream that is locked to a writer')) : abort(this.#w, reason)); }
    close() {
      return soon(() => {
        const w = this.#w;
        if (w.writer) throw wrong('Cannot close a stream that is locked to a writer');
        if (ending(w)) throw wrong('Cannot close a stream that is already being closed');
        return finish(w);
      });
    }
    getWriter() { return new WritableStreamDefaultWriter(this); }
  }
  const { of: sinkOf, is: isSink } = WritableStream;
  delete WritableStream.of; delete WritableStream.is;
  class WritableStreamDefaultWriter {
    #r;
    constructor(stream) { this.#r = hold(sinkOf(stream)); }
    #held() { const r = this.#r; if (!r.w) throw wrong('The writer was released.'); return r; }
    get closed() { return soon(() => this.#r.closed.p); }
    get desiredSize() {
      const { w } = this.#held();
      return w.state === 'errored' || w.state === 'erroring' ? null : w.state === 'closed' ? 0 : w.c.room;
    }
    get ready() { return soon(() => this.#r.ready.p); }
    abort(...[reason]) { return soon(() => abort(this.#held().w, reason)); }
    close() {
      return soon(() => {
        const { w } = this.#held();
        if (ending(w)) throw wrong('Cannot close a stream that is already being closed');
        return finish(w);
      });
    }
    releaseLock() { if (this.#r.w) letGo(this.#r); }
    write(...[chunk]) { return soon(() => write(this.#held(), chunk)); }
  }
  class WritableStreamDefaultController {
    #c;
    constructor(k, c) { key(k); this.#c = c; }
    get signal() { return this.#c.control.signal; }
    error(...[e]) { this.#c.fail(e); }
  }

  class TransformStream {
    #t;
    constructor(...[work, input, output]) {
      if (work === $) { this.#t = input; return; }
      if (work === null) throw wrong("Failed to construct 'TransformStream': the transformer is not an object.");
      work = dictionary(work, 'The transformer');
      const i = strategy(input), o = strategy(output);
      const stop = method(work, 'cancel'), flush = method(work, 'flush');
      if (work.readableType !== undefined) throw new RangeError('Invalid readableType was specified');
      const start = method(work, 'start'), change = method(work, 'transform');
      if (work.writableType !== undefined) throw new RangeError('Invalid writableType was specified');
      const outHwm = mark(o.hwm, 0), inHwm = mark(i.hwm, 1);
      const pass = (x) => soon(() => { t.enqueue(x); return DONE; });
      const t = this.#t = new Transform(change ? (x) => ask(change, work, x, t.self) : pass, () => ask(flush, work, t.self), (e) => ask(stop, work, e));
      t.self = new TransformStreamDefaultController($, t);
      t.begin(() => start && apply(start, work, [t.self]), inHwm, i.size, outHwm, o.size);
    }
    static sides(o) { return [o.#t.s.self, o.#t.w.self]; }
    get readable() { return this.#t.s.self; }
    get writable() { return this.#t.w.self; }
  }
  const { sides: sidesOf } = TransformStream;
  delete TransformStream.sides;
  class TransformStreamDefaultController {
    #t;
    constructor(k, t) { key(k); this.#t = t; }
    get desiredSize() { return this.#t.s.c.room; }
    enqueue(...[chunk]) { this.#t.enqueue(chunk); }
    error(...[e]) { this.#t.fail(e); }
    terminate() { this.#t.terminate(); }
  }

  const { size: countOf } = { size: () => 1 }, { size: lengthOf } = { size: (chunk) => chunk.byteLength };
  const highWaterMark = (o, name) => {
    if (Object(o) !== o || o.highWaterMark === undefined) throw wrong(`Failed to construct '${name}': the member 'highWaterMark' is required.`);
    return Number(o.highWaterMark);
  };
  class CountQueuingStrategy {
    #hwm;
    constructor(init) { this.#hwm = highWaterMark(init, 'CountQueuingStrategy'); }
    get highWaterMark() { return this.#hwm; }
    get size() { this.#hwm; return countOf; }
  }
  class ByteLengthQueuingStrategy {
    #hwm;
    constructor(init) { this.#hwm = highWaterMark(init, 'ByteLengthQueuingStrategy'); }
    get highWaterMark() { return this.#hwm; }
    get size() { this.#hwm; return lengthOf; }
  }

  // --- Ready transforms ---
  const TextEncoder = $.use('TextEncoder'), TextDecoder = $.use('TextDecoder');
  /** A transform made of plain functions, which may throw. */
  const simple = (change, flush = noop) => {
    const soonDone = (f) => (x) => soon(() => { f(x); return DONE; });
    const t = new Transform(soonDone((x) => change(x, t)), soonDone(() => flush(t)), () => resolved());
    return t.begin(noop, 1, undefined, 0, undefined);
  };
  const bytes = (x) => {
    if (ArrayBuffer.isView(x) && !(x.buffer instanceof ArrayBuffer) || !ArrayBuffer.isView(x) && !(x instanceof ArrayBuffer)) throw wrong("The chunk is not of type '(ArrayBuffer or ArrayBufferView)'.");
    return ArrayBuffer.isView(x) ? new Uint8Array(x.buffer, x.byteOffset, x.byteLength) : new Uint8Array(x);
  };
  const { encode } = TextEncoder.prototype, { decode } = TextDecoder.prototype;
  class TextEncoderStream {
    #t; #high = '';
    constructor() {
      const coder = new TextEncoder();
      this.#t = simple((x, t) => {
        x = this.#high + `${x}`;
        // Half of a pair of surrogates waits for the other half.
        this.#high = /[\ud800-\udbff]$/.test(x) ? x.slice(-1) : '';
        if (this.#high) x = x.slice(0, -1);
        if (x) t.enqueue(apply(encode, coder, [x]));
      }, (t) => { if (this.#high) t.enqueue(new Uint8Array([0xef, 0xbf, 0xbd])); });
    }
    get encoding() { this.#t; return 'utf-8'; }
    get readable() { return this.#t.s.self; }
    get writable() { return this.#t.w.self; }
  }
  class TextDecoderStream {
    #t; #coder;
    constructor(...[label, o]) {
      const coder = this.#coder = new TextDecoder(label, o);
      const give = (t, s) => { if (s) t.enqueue(s); };
      this.#t = simple((x, t) => give(t, apply(decode, coder, [bytes(x), { stream: true }])), (t) => give(t, apply(decode, coder, [])));
    }
    get encoding() { return this.#coder.encoding; }
    get fatal() { return this.#coder.fatal; }
    get ignoreBOM() { return this.#coder.ignoreBOM; }
    get readable() { return this.#t.s.self; }
    get writable() { return this.#t.w.self; }
  }
  const packer = (name, format, unpacks) => {
    if (!['deflate', 'deflate-raw', 'gzip'].includes(format = `${format}`)) throw wrong(`Failed to construct '${name}': Unsupported compression format: '${format}'`);
    const z = $.zipNew(format, unpacks), work = (t, x, last) => { for (let b = $.zip(z, x, last); b; b = $.zip(z)) t.enqueue(b); };
    return simple((x, t) => work(t, bytes(x), false), (t) => work(t, undefined, true));
  };
  class CompressionStream {
    #t;
    constructor(format) { this.#t = packer('CompressionStream', format, false); }
    get readable() { return this.#t.s.self; }
    get writable() { return this.#t.w.self; }
  }
  class DecompressionStream {
    #t;
    constructor(format) { this.#t = packer('DecompressionStream', format, true); }
    get readable() { return this.#t.s.self; }
    get writable() { return this.#t.w.self; }
  }

  // --- Bodies of requests, responses and files ---
  /** A stream over `pull(give)`, where `give` takes bytes, `null` at the end, or `undefined` and the reason for a failure. */
  const bodyStream = (pull, stop) => {
    const s = byteStream(noop, () => soon(() => {
      const d = new Deferred();
      pull((b, e) => {
        if (s.state !== 'readable') return;
        if (b === undefined) return s.c.fail(e);
        if (b) { s.c.enqueue(b); return d.ok(); }
        s.c.close();
        if (s.c.pending.length) s.c.respond(0);
        d.ok();
      });
      return d.p;
    }), () => { stop(); return resolved(); });
    return s.self;
  };
  /** The body that has been read already. */
  const spentStream = () => { const s = byteStream(noop, resolved, resolved); s.disturbed = true; close(s); attach(s, false); return s.self; };
  /** The same content in a new stream. The old one is locked for good. */
  const passStream = (o) => { const t = simple((x, t) => t.enqueue(x)); quiet(pipe(streamOf(o), t.w, {})); return t.s.self; };
  /** All bytes of a stream, as a list of parts. */
  const drainStream = (o) => new Promise((ok, bad) => {
    const r = attach(streamOf(o), false), parts = [];
    const step = () => read(r, {
      chunk(x) {
        if (!(x instanceof Uint8Array)) { const e = wrong('Received a chunk that is not a Uint8Array.'); quiet(cancel(r.s, e)); return bad(e); }
        parts.push(x);
        queueMicrotask(step);
      },
      close() { ok(parts); },
      error: bad
    });
    step();
  });
  const usable = (o) => { const s = streamOf(o); return !s.disturbed && !locked(s); };
  const disturbed = (o) => streamOf(o).disturbed;
  const teeStream = (o) => tee(streamOf(o), true).map((s) => s.self);

  $.brand(ReadableStream, ReadableStreamDefaultReader, ReadableStreamBYOBReader, ReadableStreamDefaultController, ReadableByteStreamController, ReadableStreamBYOBRequest, WritableStream, WritableStreamDefaultWriter, WritableStreamDefaultController,
    TransformStream, TransformStreamDefaultController, CountQueuingStrategy, ByteLengthQueuingStrategy, TextEncoderStream, TextDecoderStream, CompressionStream, DecompressionStream);
  return { ReadableStream, ReadableStreamDefaultReader, ReadableStreamBYOBReader, ReadableStreamDefaultController, ReadableByteStreamController, ReadableStreamBYOBRequest, WritableStream, WritableStreamDefaultWriter, WritableStreamDefaultController,
    TransformStream, TransformStreamDefaultController, CountQueuingStrategy, ByteLengthQueuingStrategy, TextEncoderStream, TextDecoderStream, CompressionStream, DecompressionStream, isStream, bodyStream, spentStream, passStream, drainStream, usable, disturbed, teeStream, streamFree, streamOut, streamIn };
})
