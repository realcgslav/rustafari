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
    constructor(key, list) {
      if (key !== $) throw new TypeError('Illegal constructor');
      list.forEach((r, i) => { this[i] = r; });
      Object.defineProperty(this, 'length', { value: list.length });
    }
    item(i) { return this[i] ?? null; }
  }
  Object.defineProperty(DOMRectList.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });

  class DOMPointReadOnly {
    constructor(x, y, z, w = 1) { this.x = num(x); this.y = num(y); this.z = num(z); this.w = +w; }
    static fromPoint(p = {}) { return new this(p.x, p.y, p.z, p.w); }
    matrixTransform(m) { m = DOMMatrix.fromMatrix(m); return new DOMPoint(m.a * this.x + m.c * this.y + m.e, m.b * this.x + m.d * this.y + m.f, this.z, this.w); }
    toJSON() { return { x: this.x, y: this.y, z: this.z, w: this.w }; }
  }
  class DOMPoint extends DOMPointReadOnly {}

  // Macierz 2D z polami 4x4 tylko do odczytu typowych bibliotek.
  const unit = { deg: Math.PI / 180, grad: Math.PI / 200, rad: 1, turn: 2 * Math.PI };
  const angle = (s) => { const m = /^(-?[\d.e+-]+)(deg|grad|rad|turn)?$/i.exec(s.trim()); return m ? m[1] * (unit[m[2]] ?? 1) : 0; };
  class DOMMatrixReadOnly {
    constructor(v) {
      Object.assign(this, { a: 1, b: 0, c: 0, d: 1, e: 0, f: 0, is2D: true });
      if (typeof v === 'string') {
        for (const [, name, args] of v.matchAll(/([a-z0-9]+)\(([^)]*)\)/gi)) {
          const p = args.split(/\s*,\s*|\s+/).filter(Boolean), n = p.map(parseFloat);
          let m;
          switch (name) {
            case 'matrix': m = n; break;
            case 'matrix3d': m = [n[0], n[1], n[4], n[5], n[12], n[13]]; break;
            case 'translate': case 'translate3d': m = [1, 0, 0, 1, n[0], n[1] || 0]; break;
            case 'translateX': m = [1, 0, 0, 1, n[0], 0]; break;
            case 'translateY': m = [1, 0, 0, 1, 0, n[0]]; break;
            case 'scale': case 'scale3d': m = [n[0], 0, 0, n[1] ?? n[0], 0, 0]; break;
            case 'scaleX': m = [n[0], 0, 0, 1, 0, 0]; break;
            case 'scaleY': m = [1, 0, 0, n[0], 0, 0]; break;
            case 'rotate': { const r = angle(p[0]); m = [Math.cos(r), Math.sin(r), -Math.sin(r), Math.cos(r), 0, 0]; break; }
            default: continue;
          }
          this.set(m);
        }
      } else if (v) {
        const n = Array.from(v, Number);
        [this.a, this.b, this.c, this.d, this.e, this.f] = n.length === 16 ? [n[0], n[1], n[4], n[5], n[12], n[13]] : n;
      }
    }
    set([a, b, c, d, e, f]) {
      const m = { ...this };
      this.a = m.a * a + m.c * b; this.b = m.b * a + m.d * b; this.c = m.a * c + m.c * d; this.d = m.b * c + m.d * d;
      this.e = m.a * e + m.c * f + m.e; this.f = m.b * e + m.d * f + m.f;
      return this;
    }
    static fromMatrix(m) { return m instanceof DOMMatrixReadOnly ? m : new DOMMatrix([m?.a ?? m?.m11 ?? 1, m?.b ?? 0, m?.c ?? 0, m?.d ?? 1, m?.e ?? 0, m?.f ?? 0]); }
    get m11() { return this.a; } get m12() { return this.b; } get m21() { return this.c; } get m22() { return this.d; } get m41() { return this.e; } get m42() { return this.f; }
    get m33() { return 1; } get m44() { return 1; } get m43() { return 0; }
    get isIdentity() { return this.a === 1 && !this.b && !this.c && this.d === 1 && !this.e && !this.f; }
    #copy() { return new DOMMatrix([this.a, this.b, this.c, this.d, this.e, this.f]); }
    multiply(m) { m = DOMMatrixReadOnly.fromMatrix(m); return this.#copy().set([m.a, m.b, m.c, m.d, m.e, m.f]); }
    translate(x = 0, y = 0) { return this.#copy().set([1, 0, 0, 1, x, y]); }
    scale(x = 1, y = x) { return this.#copy().set([x, 0, 0, y, 0, 0]); }
    rotate(deg = 0) { const r = deg * unit.deg; return this.#copy().set([Math.cos(r), Math.sin(r), -Math.sin(r), Math.cos(r), 0, 0]); }
    inverse() {
      const { a, b, c, d, e, f } = this, det = a * d - b * c;
      return new DOMMatrix([d / det, -b / det, -c / det, a / det, (c * f - d * e) / det, (b * e - a * f) / det]);
    }
    transformPoint(p) { return DOMPointReadOnly.prototype.matrixTransform.call({ x: 0, y: 0, z: 0, w: 1, ...p, x: p?.x ?? 0, y: p?.y ?? 0 }, this); }
    toString() { return `matrix(${this.a}, ${this.b}, ${this.c}, ${this.d}, ${this.e}, ${this.f})`; }
  }
  for (const [k, T] of [['toFloat32Array', Float32Array], ['toFloat64Array', Float64Array]]) {
    Object.defineProperty(DOMMatrixReadOnly.prototype, k, { value() { return new T([this.a, this.b, 0, 0, this.c, this.d, 0, 0, 0, 0, 1, 0, this.e, this.f, 0, 1]); }, writable: true, configurable: true });
  }
  class DOMMatrix extends DOMMatrixReadOnly {}
  for (const k of ['multiply', 'translate', 'scale', 'rotate']) {
    DOMMatrix.prototype[k + 'Self'] = function (...a) { return Object.assign(this, { ...this[k](...a) }); };
  }

  // --- IntersectionObserver ---
  const views = new Set(), sizes = new Set();
  const watch = () => $.watch(views.size + sizes.size > 0);
  class IntersectionObserverEntry { constructor(o) { Object.assign(this, o); } }
  const margins = (s) => {
    const p = `${s ?? '0px'}`.trim().split(/\s+/).map((v) => {
      const m = /^(-?[\d.]+)(px|%)$/.exec(v) || /^([+-]?0(?:\.0*)?)()$/.exec(v);
      if (!m) throw new ($.use('DOMException'))("Failed to construct 'IntersectionObserver': rootMargin must be specified in pixels or percent.", 'SyntaxError');
      return [+m[1], m[2] === '%'];
    });
    return [p[0], p[1] ?? p[0], p[2] ?? p[0], p[3] ?? p[1] ?? p[0]];
  };
  // Prostokąt, którym pudełko przycina zawartość. Wspólny dla wszystkich obserwatorów jednej klatki.
  let clips = new Map();
  const clip = (p) => {
    let b = clips.get(p);
    if (b === undefined) {
      const s = getComputedStyle(p);
      b = s.overflowX === 'visible' && s.overflowY === 'visible' ? null : $.rect(p);
      clips.set(p, b);
    }
    return b;
  };
  class IntersectionObserver {
    #callback; #root; #margin; #limits; #targets = new Map(); #queue = [];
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
    static check(io) {
      if (!io.#targets.size) return;
      const page = !io.#root || io.#root.nodeType === 9;
      const base = page ? [0, 0, window.innerWidth, window.innerHeight] : $.rect(io.#root) || [0, 0, 0, 0];
      const m = io.#margin.map(([v, p], i) => p ? v * base[i % 2 ? 2 : 3] / 100 : v);
      const root = [base[0] - m[3], base[1] - m[0], base[0] + base[2] + m[1], base[1] + base[3] + m[2]];
      const time = $.now();
      for (const [el, old] of io.#targets) {
        const r = $.rect(el) || [0, 0, 0, 0];
        let c = [r[0], r[1], r[0] + r[2], r[1] + r[3]], hit = $.rect(el) !== null;
        // Po drodze przycinają przewijane pudełka.
        for (let p = el.parentElement; hit && p && p !== io.#root && p !== document.documentElement && p !== document.body; p = p.parentElement) {
          const b = clip(p);
          if (b) c = [Math.max(c[0], b[0]), Math.max(c[1], b[1]), Math.min(c[2], b[0] + b[2]), Math.min(c[3], b[1] + b[3])];
        }
        c = [Math.max(c[0], root[0]), Math.max(c[1], root[1]), Math.min(c[2], root[2]), Math.min(c[3], root[3])];
        hit = hit && c[2] >= c[0] && c[3] >= c[1] && (page || io.#root.contains(el));
        const area = r[2] * r[3];
        const ratio = !hit ? 0 : area ? Math.min(1, (c[2] - c[0]) * (c[3] - c[1]) / area) : 1;
        const over = io.#limits.findIndex((l) => l > ratio);
        const level = hit ? 1 + (over < 0 ? io.#limits.length : over) : 0;
        if (level === old) continue;
        io.#targets.set(el, level);
        const rect = (a) => new DOMRectReadOnly(...a);
        io.#queue.push(new IntersectionObserverEntry({
          time, target: el, isIntersecting: hit && ratio >= io.#limits[0], intersectionRatio: ratio, boundingClientRect: rect(r),
          intersectionRect: hit ? rect([c[0], c[1], c[2] - c[0], c[3] - c[1]]) : rect([]), rootBounds: rect([root[0], root[1], root[2] - root[0], root[3] - root[1]])
        }));
      }
      if (io.#queue.length) {
        const list = io.#queue.splice(0);
        try { io.#callback.call(io, list, io); } catch (e) { $.report(e); }
      }
    }
  }
  const checkView = IntersectionObserver.check;
  delete IntersectionObserver.check;

  // --- ResizeObserver ---
  class ResizeObserverSize { constructor(w, h) { this.inlineSize = w; this.blockSize = h; } }
  class ResizeObserverEntry { constructor(o) { Object.assign(this, o); } }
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
    clips = new Map();
    for (const io of [...views]) checkView(io);
    clips = new Map();
  };

  $.brand(DOMRectReadOnly, DOMRect, DOMRectList, DOMPointReadOnly, DOMPoint, DOMMatrixReadOnly, DOMMatrix, IntersectionObserver, IntersectionObserverEntry, ResizeObserver, ResizeObserverEntry, ResizeObserverSize);
  return {
    DOMRectReadOnly, DOMRect, DOMRectList, DOMPointReadOnly, DOMPoint, DOMMatrixReadOnly, DOMMatrix, IntersectionObserver, IntersectionObserverEntry, ResizeObserver, ResizeObserverEntry, ResizeObserverSize, layoutTick,
    rectList: (list) => new DOMRectList($, list), svgMatrix: (x, y) => new DOMMatrix([1, 0, 0, 1, x, y])
  };
})
