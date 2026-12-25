// Prostokąty, punkty, macierze oraz obserwatory układu.
(function ($, window) {
  'use strict';
  const num = (v) => v === undefined ? 0 : +v;
  class DOMRectReadOnly {
    #x; #y; #w; #h;
    constructor(x, y, w, h) { this.#x = num(x); this.#y = num(y); this.#w = num(w); this.#h = num(h); }
    static fromRect(r = {}) { return new this(r.x, r.y, r.width, r.height); }
    get x() { return this.#x; }
    get y() { return this.#y; }
    get width() { return this.#w; }
    get height() { return this.#h; }
    get left() { return Math.min(this.#x, this.#x + this.#w); }
    get top() { return Math.min(this.#y, this.#y + this.#h); }
    get right() { return Math.max(this.#x, this.#x + this.#w); }
    get bottom() { return Math.max(this.#y, this.#y + this.#h); }
    toJSON() { return { x: this.x, y: this.y, width: this.width, height: this.height, top: this.top, right: this.right, bottom: this.bottom, left: this.left }; }
    static set(r, i, v) { v = +v; if (i === 0) r.#x = v; else if (i === 1) r.#y = v; else if (i === 2) r.#w = v; else r.#h = v; }
  }
  const { set } = DOMRectReadOnly;
  delete DOMRectReadOnly.set;
  class DOMRect extends DOMRectReadOnly {}
  ['x', 'y', 'width', 'height'].forEach((k, i) => {
    const get = Object.getOwnPropertyDescriptor(DOMRectReadOnly.prototype, k).get;
    Object.defineProperty(DOMRect.prototype, k, { get, set(v) { set(this, i, v); }, enumerable: true, configurable: true });
  });
  class DOMRectList {
    #length;
    constructor(key, list) {
      if (key !== $) throw new TypeError('Illegal constructor');
      list.forEach((r, i) => { this[i] = r; });
      this.#length = list.length;
    }
    get length() { return this.#length; }
    item(i) { return this[i] ?? null; }
  }
  Object.defineProperty(DOMRectList.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });

  class DOMPointReadOnly {
    #x; #y; #z; #w;
    constructor(x, y, z, w = 1) { this.#x = num(x); this.#y = num(y); this.#z = num(z); this.#w = +w; }
    static fromPoint(p = {}) { return new this(p.x, p.y, p.z, p.w); }
    get x() { return this.#x; }
    get y() { return this.#y; }
    get z() { return this.#z; }
    get w() { return this.#w; }
    matrixTransform(m) { return place(this, m); }
    toJSON() { return { x: this.#x, y: this.#y, z: this.#z, w: this.#w }; }
    static set(p, i, v) { v = +v; if (i === 0) p.#x = v; else if (i === 1) p.#y = v; else if (i === 2) p.#z = v; else p.#w = v; }
  }
  const setPoint = DOMPointReadOnly.set;
  delete DOMPointReadOnly.set;
  class DOMPoint extends DOMPointReadOnly {}
  ['x', 'y', 'z', 'w'].forEach((k, i) => {
    const get = Object.getOwnPropertyDescriptor(DOMPointReadOnly.prototype, k).get;
    Object.defineProperty(DOMPoint.prototype, k, { get, set(v) { setPoint(this, i, v); }, enumerable: true, configurable: true });
  });
  const place = ({ x = 0, y = 0, z = 0, w = 1 }, m) => {
    const t = of(m), at = (i) => t[i] * x + t[4 + i] * y + t[8 + i] * z + t[12 + i] * w;
    return new DOMPoint(at(0), at(1), at(2), at(3));
  };

  // --- Matrices: sixteen numbers, column after column, and whether all of it happens in the plane ---
  const plane = (a, b, c, d, e, f) => [a, b, 0, 0, c, d, 0, 0, 0, 0, 1, 0, e, f, 0, 1];
  const LETTERS = { a: 0, b: 1, c: 4, d: 5, e: 12, f: 13 }, OUTSIDE = [2, 3, 6, 7, 8, 9, 10, 11, 14, 15];
  const one = (i) => i % 5 ? 0 : 1;
  const flat = (t) => OUTSIDE.every((i) => t[i] === one(i));
  /** The matrix that first does `b` and then `a`. */
  const times = (a, b) => {
    const out = [];
    for (let c = 0; c < 16; c += 4) for (let r = 0; r < 4; r++) out.push(a[r] * b[c] + a[4 + r] * b[c + 1] + a[8 + r] * b[c + 2] + a[12 + r] * b[c + 3]);
    return out;
  };
  /** Sine and cosine of an angle in degrees, exact for right angles. */
  const turn = (deg) => deg % 90 ? [Math.sin(deg * Math.PI / 180), Math.cos(deg * Math.PI / 180)] : [[0, 1], [1, 0], [0, -1], [-1, 0]][(deg / 90 % 4 + 4) % 4] ?? [NaN, NaN];
  const about = (x, y, z, deg) => {
    const n = Math.hypot(x, y, z);
    if (!n) return plane(1, 0, 0, 1, 0, 0);
    x /= n; y /= n; z /= n;
    const [s, c] = turn(deg), t = 1 - c;
    return [t * x * x + c, t * x * y + s * z, t * x * z - s * y, 0, t * x * y - s * z, t * y * y + c, t * y * z + s * x, 0, t * x * z + s * y, t * y * z - s * x, t * z * z + c, 0, 0, 0, 0, 1];
  };
  const move = (x = 0, y = 0, z = 0) => [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, y, z, 1];
  const grow = (x = 1, y = x, z = 1, ox = 0, oy = 0, oz = 0) => times(times(move(ox, oy, oz), [x, 0, 0, 0, 0, y, 0, 0, 0, 0, z, 0, 0, 0, 0, 1]), move(-ox, -oy, -oz));
  const lean = (x, y) => plane(1, Math.tan(y * Math.PI / 180), Math.tan(x * Math.PI / 180), 1, 0, 0);
  /** What the methods put after the matrix, by the name without `Self`. */
  const STEPS = {
    translate: move, scale: grow, scale3d: (s = 1, x, y, z) => grow(s, s, s, x, y, z), skewX: (x = 0) => lean(x, 0), skewY: (y = 0) => lean(0, y),
    rotate: (x = 0, y, z) => y === undefined && z === undefined ? about(0, 0, 1, x) : times(times(about(0, 0, 1, z ?? 0), about(0, 1, 0, y ?? 0)), about(1, 0, 0, x)),
    rotateFromVector: (x = 0, y = 0) => about(0, 0, 1, x || y ? Math.atan2(y, x) * 180 / Math.PI : 0), rotateAxisAngle: (x = 0, y = 0, z = 0, a = 0) => about(x, y, z, a)
  };
  const inverted = (t) => {
    const minor = (i, j) => {
      const [a, b, c] = [0, 1, 2, 3].filter((r) => r !== i), [d, e, f] = [0, 1, 2, 3].filter((k) => k !== j), at = (r, k) => t[4 * k + r];
      return at(a, d) * (at(b, e) * at(c, f) - at(c, e) * at(b, f)) - at(a, e) * (at(b, d) * at(c, f) - at(c, d) * at(b, f)) + at(a, f) * (at(b, d) * at(c, e) - at(c, d) * at(b, e));
    };
    const sign = (i, j) => (i + j) % 2 ? -1 : 1;
    const det = [0, 1, 2, 3].reduce((s, j) => s + sign(0, j) * t[4 * j] * minor(0, j), 0);
    // `+ 0` turns a negative zero into the ordinary one.
    return det && isFinite(det) ? t.map((_, i) => sign(i >> 2, i & 3) * minor(i >> 2, i & 3) / det + 0) : null;
  };
  // --- A matrix from the text of `transform` ---
  const LENGTHS = { px: 1, cm: 96 / 2.54, mm: 96 / 25.4, q: 96 / 101.6, in: 96, pt: 4 / 3, pc: 16 }, ANGLES = { deg: 1, grad: 0.9, rad: 180 / Math.PI, turn: 360 };
  const wrong = (s) => new ($.use('DOMException'))(`Failed to parse '${s}'.`, 'SyntaxError');
  const parsed = (text) => {
    const s = text.trim().toLowerCase();
    if (!s || s === 'none') return [plane(1, 0, 0, 1, 0, 0), true];
    if (!/^([a-z0-9]+\([^()]*\)\s*)+$/.test(s)) throw wrong(text);
    let out = null, still = true;
    for (const [, name, args] of s.matchAll(/([a-z0-9]+)\(([^()]*)\)/g)) {
      const p = args.trim().split(/\s*,\s*/);
      const read = (units) => (v, i) => {
        const [, n, unit] = /^([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)([a-z%]*)$/.exec(p[i] ?? '') ?? [];
        if (n === undefined || (unit ? units[unit] === undefined : units !== PLAIN && +n)) throw wrong(text);
        return n * (unit ? units[unit] : 1);
      };
      const PLAIN = { '%': 0.01 }, all = (units, ...sizes) => { if (!sizes.includes(p.length)) throw wrong(text); return p.map(read(units)); };
      const step = {
        matrix: () => plane(...all(PLAIN, 6)), matrix3d: () => all(PLAIN, 16),
        translate: () => move(...all(LENGTHS, 1, 2)), translate3d: () => move(...all(LENGTHS, 3)), translatex: () => move(...all(LENGTHS, 1)), translatey: () => move(0, ...all(LENGTHS, 1)), translatez: () => move(0, 0, ...all(LENGTHS, 1)),
        scale: () => grow(...all(PLAIN, 1, 2)), scale3d: () => grow(...all(PLAIN, 3)), scalex: () => grow(all(PLAIN, 1)[0], 1), scaley: () => grow(1, ...all(PLAIN, 1)), scalez: () => grow(1, 1, ...all(PLAIN, 1)),
        rotate: () => about(0, 0, 1, ...all(ANGLES, 1)), rotatez: () => about(0, 0, 1, ...all(ANGLES, 1)), rotatex: () => about(1, 0, 0, ...all(ANGLES, 1)), rotatey: () => about(0, 1, 0, ...all(ANGLES, 1)),
        rotate3d: () => { if (p.length !== 4) throw wrong(text); return about(...[0, 1, 2].map((i) => read(PLAIN)(0, i)), read(ANGLES)(0, 3)); },
        skew: () => lean(...all(ANGLES, 1, 2), 0), skewx: () => lean(...all(ANGLES, 1), 0), skewy: () => lean(0, ...all(ANGLES, 1)),
        perspective: () => { const [d] = p[0] === 'none' ? [Infinity] : all(LENGTHS, 1), t = plane(1, 0, 0, 1, 0, 0); t[11] = -1 / Math.max(d, 1) || 0; return t; }
      }[name];
      if (!step) throw wrong(text);
      const m = step();
      out = out ? times(out, m) : m;
      still &&= !/3d|z$|^rotate[xy]|perspective/.test(name);
    }
    return [out, still];
  };
  const listed = (v) => {
    const n = Array.from(v, Number);
    if (n.length !== 6 && n.length !== 16) throw new TypeError("Failed to construct 'DOMMatrix': The sequence must contain 6 elements for a 2D matrix or 16 elements for a 3D matrix.");
    return n.length === 6 ? [plane(...n), true] : [n, false];
  };
  /** The numbers of anything that a method takes as a matrix. */
  const numbers = (v) => {
    const t = plane(1, 0, 0, 1, 0, 0);
    let still = true;
    for (let i = 0; i < 16; i++) {
      const name = `m${(i >> 2) + 1}${(i & 3) + 1}`, short = Object.keys(LETTERS).find((k) => LETTERS[k] === i), given = v?.[name], old = short && v?.[short];
      if (given !== undefined && old !== undefined && !Object.is(+given, +old) && +given !== +old) throw new TypeError(`Property mismatch on matrix initialization.`);
      if ((given ?? old) === undefined) continue;
      t[i] = +(given ?? old);
      if (!short && t[i] !== one(i)) still = false;
    }
    if (v?.is2D === true && !still) throw new TypeError('The is2D member is set to true but the input matrix is a 3D matrix.');
    return [t, v?.is2D ?? still];
  };
  class DOMMatrixReadOnly {
    #m; #plane;
    constructor(v) { [this.#m, this.#plane] = v === undefined ? [plane(1, 0, 0, 1, 0, 0), true] : typeof v === 'object' && v ? listed(v) : parsed(`${v}`); }
    static fromMatrix(v) { const m = new this(); [m.#m, m.#plane] = inside(v) ?? numbers(v); return m; }
    static fromFloat32Array(v) { return new this(v); }
    static fromFloat64Array(v) { return new this(v); }
    get is2D() { return this.#plane; }
    get isIdentity() { return this.#m.every((v, i) => v === one(i)); }
    multiply(v) { return after(copy(this), inside(v) ?? numbers(v)); }
    scaleNonUniform(x = 1, y = 1) { return after(copy(this), [grow(+x, +y), true]); }
    flipX() { return after(copy(this), [plane(-1, 0, 0, 1, 0, 0), true]); }
    flipY() { return after(copy(this), [plane(1, 0, 0, -1, 0, 0), true]); }
    inverse() { return turned(copy(this)); }
    transformPoint(p) { return place(p ?? {}, this); }
    toFloat32Array() { return new Float32Array(this.#m); }
    toFloat64Array() { return new Float64Array(this.#m); }
    toJSON() { const o = {}; for (const k of [...Object.keys(LETTERS), ...CELLS, 'is2D', 'isIdentity']) o[k] = this[k]; return o; }
    toString() {
      if (!this.#m.every(isFinite)) throw new ($.use('DOMException'))("Failed to execute 'toString' on 'DOMMatrixReadOnly': DOMMatrix cannot be serialized with NaN or Infinity values.", 'InvalidStateError');
      return this.#plane ? `matrix(${Object.values(LETTERS).map((i) => this.#m[i]).join(', ')})` : `matrix3d(${this.#m.join(', ')})`;
    }
    static inside(v) { return typeof v === 'object' && v && #m in v ? [v.#m, v.#plane] : null; }
    static cell(m, i) { return m.#m[i]; }
    static write(m, i, v) { v = +v; m.#m = m.#m.with(i, v); if (OUTSIDE.includes(i) && v !== one(i)) m.#plane = false; }
    static put(m, [t, still]) { m.#m = t; m.#plane = still; return m; }
  }
  const { inside, cell, write, put } = DOMMatrixReadOnly;
  for (const k of ['inside', 'cell', 'write', 'put']) delete DOMMatrixReadOnly[k];
  class DOMMatrix extends DOMMatrixReadOnly {
    multiplySelf(v) { return after(this, inside(v) ?? numbers(v)); }
    preMultiplySelf(v) { const [t, still] = inside(v) ?? numbers(v), [m, own] = inside(this); return put(this, [times(t, m), own && still]); }
    invertSelf() { return turned(this); }
    setMatrixValue(s) { return put(this, parsed(`${s}`)); }
  }
  const of = (m) => (inside(m) ?? numbers(m))[0];
  const copy = (m) => put(new DOMMatrix(), inside(m));
  const after = (m, [t, still]) => { const [own, was] = inside(m); return put(m, [times(own, t), was && still]); };
  const turned = (m) => { const [t, still] = inside(m), back = inverted(t); return put(m, back ? [back, still] : [t.map(() => NaN), false]); };
  const CELLS = Array.from({ length: 16 }, (_, i) => `m${(i >> 2) + 1}${(i & 3) + 1}`);
  for (const [k, i] of [...Object.entries(LETTERS), ...CELLS.map((k, i) => [k, i])]) {
    const get = Object.getOwnPropertyDescriptor({ get [k]() { return cell(this, i); } }, k).get;
    Object.defineProperty(DOMMatrixReadOnly.prototype, k, { get, enumerable: true, configurable: true });
    Object.defineProperty(DOMMatrix.prototype, k, { get, set(v) { write(this, i, v); }, enumerable: true, configurable: true });
  }
  for (const [k, step] of Object.entries(STEPS)) {
    const go = (m, a) => { const t = step(...a.map((v) => v === undefined ? v : +v)); return after(m, [t, flat(t)]); };
    const own = { [k](...a) { return go(copy(this), a); }, [k + 'Self'](...a) { return go(this, a); } };
    Object.defineProperty(DOMMatrixReadOnly.prototype, k, { value: own[k], writable: true, enumerable: true, configurable: true });
    Object.defineProperty(DOMMatrix.prototype, k + 'Self', { value: own[k + 'Self'], writable: true, enumerable: true, configurable: true });
  }

  // --- IntersectionObserver ---
  const views = new Set(), sizes = new Set();
  const watch = () => $.watch(views.size + sizes.size > 0);
  // Pages look for these on the prototype to learn whether we have them. YouTube put its own slow observer in place of ours.
  const attributes = (C, read, names) => names.split(' ').forEach((k) => Object.defineProperty(C.prototype, k, { get() { return read(this)[k]; }, enumerable: true, configurable: true }));
  class IntersectionObserverEntry {
    #o;
    constructor(o) { this.#o = o; }
    static { attributes(this, (e) => e.#o, 'time rootBounds boundingClientRect intersectionRect isIntersecting intersectionRatio target'); }
  }
  const margins = (s) => {
    const p = `${s ?? '0px'}`.trim().split(/\s+/).map((v) => {
      const m = /^(-?[\d.]+)(px|%)$/.exec(v) || /^([+-]?0(?:\.0*)?)()$/.exec(v);
      if (!m) throw new ($.use('DOMException'))("Failed to construct 'IntersectionObserver': rootMargin must be specified in pixels or percent.", 'SyntaxError');
      return [+m[1], m[2] === '%'];
    });
    return [p[0], p[1] ?? p[0], p[2] ?? p[0], p[3] ?? p[1] ?? p[0]];
  };
  class IntersectionObserver {
    #callback; #root; #margin; #limits; #queue = [];
    // How many limits each target has crossed.
    #targets = new Map();
    constructor(callback, o = {}) {
      if (typeof callback !== 'function') throw new TypeError("Failed to construct 'IntersectionObserver': parameter 1 is not of type 'Function'.");
      this.#callback = callback;
      this.#root = o.root ?? null;
      this.#margin = margins(o.rootMargin);
      this.#limits = (o.threshold === undefined ? [0] : [o.threshold].flat().map(Number)).sort((a, b) => a - b);
      if (this.#limits.some((v) => !(v >= 0 && v <= 1))) throw new RangeError("Failed to construct 'IntersectionObserver': Threshold values must be numbers between 0 and 1.");
      if (!this.#limits.length) this.#limits = [0];
    }
    get root() { return this.#root; }
    get rootMargin() { return this.#margin.map(([v, p]) => v + (p ? '%' : 'px')).join(' '); }
    get thresholds() { return Object.freeze([...this.#limits]); }
    observe(el) {
      if (!$.isNode(el)) throw new TypeError("Failed to execute 'observe' on 'IntersectionObserver': parameter 1 is not of type 'Element'.");
      if (!this.#targets.has(el)) this.#targets.set(el, -1);
      views.add(this);
      watch();
    }
    unobserve(el) { this.#targets.delete(el); if (!this.#targets.size) { views.delete(this); watch(); } }
    disconnect() { this.#targets.clear(); this.#queue = []; views.delete(this); watch(); }
    takeRecords() { return this.#queue.splice(0); }
    static check() {
      const all = [...views], time = $.now();
      const asked = all.map((io) => [io.#root?.nodeType === 9 ? null : io.#root, io.#margin.flat(), io.#limits, [...io.#targets.keys()], [...io.#targets.values()]]);
      // What every observer sees is worked out before the first of them can change the page.
      $.overlaps([innerWidth, innerHeight], asked).forEach(([root, ...found], i) => {
        const io = all[i], targets = asked[i][3], rect = (a) => new DOMRectReadOnly(...a);
        for (const [k, level, ratio, box, seen] of found) {
          io.#targets.set(targets[k], level);
          io.#queue.push(new IntersectionObserverEntry({
            time, target: targets[k], isIntersecting: level > 0 && ratio >= io.#limits[0], intersectionRatio: ratio, boundingClientRect: rect(box),
            intersectionRect: rect(seen), rootBounds: rect(root)
          }));
        }
      });
      for (const io of all) {
        const list = io.#queue.splice(0);
        if (list.length) try { io.#callback.call(io, list, io); } catch (e) { $.report(e); }
      }
    }
  }
  const checkViews = IntersectionObserver.check;
  delete IntersectionObserver.check;

  // --- ResizeObserver ---
  class ResizeObserverSize {
    #o;
    constructor(inlineSize, blockSize) { this.#o = { inlineSize, blockSize }; }
    static { attributes(this, (e) => e.#o, 'inlineSize blockSize'); }
  }
  class ResizeObserverEntry {
    #o;
    constructor(o) { this.#o = o; }
    static { attributes(this, (e) => e.#o, 'target contentRect borderBoxSize contentBoxSize devicePixelContentBoxSize'); }
  }
  class ResizeObserver {
    #callback; #targets = new Map();
    constructor(callback) {
      if (typeof callback !== 'function') throw new TypeError("Failed to construct 'ResizeObserver': parameter 1 is not of type 'Function'.");
      this.#callback = callback;
    }
    observe(el, o) {
      if (!$.isNode(el)) throw new TypeError("Failed to execute 'observe' on 'ResizeObserver': parameter 1 is not of type 'Element'.");
      this.#targets.set(el, { border: o?.box === 'border-box', w: -1, h: -1 });
      sizes.add(this);
      watch();
    }
    unobserve(el) { this.#targets.delete(el); if (!this.#targets.size) { sizes.delete(this); watch(); } }
    disconnect() { this.#targets.clear(); sizes.delete(this); watch(); }
    static check(ro) {
      const list = [];
      for (const [el, t] of ro.#targets) {
        const s = $.sizes(el) || [0, 0, 0, 0, 0, 0];
        const [w, h] = t.border ? [s[2], s[3]] : s;
        if (w === t.w && h === t.h) continue;
        // Pierwszy pomiar elementu bez rozmiaru niczego nie zmienia.
        const quiet = t.w < 0 && !w && !h;
        t.w = w; t.h = h;
        if (quiet) continue;
        const size = [new ResizeObserverSize(s[0], s[1])];
        list.push(new ResizeObserverEntry({
          target: el, contentRect: new DOMRectReadOnly(s[4], s[5], s[0], s[1]), contentBoxSize: size, borderBoxSize: [new ResizeObserverSize(s[2], s[3])], devicePixelContentBoxSize: size
        }));
      }
      if (list.length) try { ro.#callback.call(ro, list, ro); } catch (e) { $.report(e); }
      return list.length > 0;
    }
  }
  const checkSize = ResizeObserver.check;
  delete ResizeObserver.check;

  // Zmiana rozmiaru w odpowiedzi na zmianę rozmiaru mogłaby się nie skończyć, więc powtarzamy najwyżej kilka razy.
  const layoutTick = () => {
    for (let i = 0, again = true; again && i < 4; i++) again = [...sizes].map(checkSize).includes(true);
    if (views.size) checkViews();
  };

  $.brand(DOMRectReadOnly, DOMRect, DOMRectList, DOMPointReadOnly, DOMPoint, DOMMatrixReadOnly, DOMMatrix, IntersectionObserver, IntersectionObserverEntry, ResizeObserver, ResizeObserverEntry, ResizeObserverSize);
  return {
    DOMRectReadOnly, DOMRect, DOMRectList, DOMPointReadOnly, DOMPoint, DOMMatrixReadOnly, DOMMatrix, IntersectionObserver, IntersectionObserverEntry, ResizeObserver, ResizeObserverEntry, ResizeObserverSize, layoutTick,
    rectList: (list) => new DOMRectList($, list)
  };
})
