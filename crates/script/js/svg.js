// What SVG elements offer to scripts beyond attributes: values with `baseVal`, matrices, measuring of paths.
(function ($, window) {
  'use strict';
  const [DOMPoint, DOMRect, DOMMatrix] = ['DOMPoint', 'DOMRect', 'DOMMatrix'].map($.use);
  const own = {};
  const only = (key) => { if (key !== own) throw new TypeError('Illegal constructor'); };
  const numbers = (s) => (s ?? '').match(/[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?/gi)?.map(Number) ?? [];

  class SVGAnimatedString {
    #el; #name;
    constructor(key, el, name) { only(key); this.#el = el; this.#name = name; }
    // `href` may still be written the old way.
    get baseVal() { return this.#el.getAttribute(this.#name) ?? (this.#name === 'href' ? this.#el.getAttribute('xlink:href') : null) ?? ''; }
    set baseVal(v) { this.#el.setAttribute(this.#name === 'href' && !this.#el.hasAttribute('href') && this.#el.hasAttribute('xlink:href') ? 'xlink:href' : this.#name, v); }
    get animVal() { return this.baseVal; }
  }

  const UNITS = ['', '', '%', 'em', 'ex', 'px', 'cm', 'mm', 'in', 'pt', 'pc'];
  const PIXELS = [1, 1, 0, 0, 0, 1, 96 / 2.54, 96 / 25.4, 96, 4 / 3, 16];
  class SVGLength {
    #read; #write; #whole;
    constructor(key, read, write, whole) { only(key); this.#read = read; this.#write = write; this.#whole = whole; }
    get valueAsString() { return this.#read(); }
    set valueAsString(v) { this.#write(`${v}`); }
    get unitType() { const u = UNITS.lastIndexOf((/[a-z%]+$/i.exec(this.#read().trim())?.[0] ?? '').toLowerCase()); return u < 0 ? 0 : u; }
    get valueInSpecifiedUnits() { return parseFloat(this.#read()) || 0; }
    set valueInSpecifiedUnits(v) { this.#write(`${+v}${UNITS[this.unitType]}`); }
    get value() { return this.valueInSpecifiedUnits * this.#unit(this.unitType); }
    set value(v) { v = +v; if (!Number.isFinite(v)) throw new TypeError("Failed to set the 'value' property on 'SVGLength': The provided float value is non-finite."); this.#write(`${v}`); }
    newValueSpecifiedUnits(unit, v) { this.#write(`${+v}${UNITS[unit]}`); }
    convertToSpecifiedUnits(unit) { this.#write(`${this.value / (this.#unit(unit) || 1)}${UNITS[unit]}`); }
    #unit(u) { return u === 2 ? this.#whole().size / 100 : u === 3 ? this.#whole().font : u === 4 ? this.#whole().font / 2 : PIXELS[u]; }
  }
  ['UNKNOWN', 'NUMBER', 'PERCENTAGE', 'EMS', 'EXS', 'PX', 'CM', 'MM', 'IN', 'PT', 'PC'].forEach((k, i) => { for (const o of [SVGLength, SVGLength.prototype]) Object.defineProperty(o, `SVG_LENGTHTYPE_${k}`, { value: i, enumerable: true }); });
  class SVGAnimatedLength {
    #base;
    constructor(key, base) { only(key); this.#base = base; }
    get baseVal() { return this.#base; }
    get animVal() { return this.#base; }
  }
  const lengthOf = (el, name) => {
    const start = /^(width|height)$/.test(name) && el.localName === 'svg' ? '100%' : '0';
    const whole = () => {
      const root = el.ownerSVGElement, box = root ? view(root) : el.parentElement?.getBoundingClientRect() ?? new DOMRect();
      const [w, h] = [box.width, box.height];
      return { size: /^(x|x1|x2|cx|rx|width)$/.test(name) ? w : name === 'r' ? Math.hypot(w, h) / Math.SQRT2 : h, font: parseFloat(getComputedStyle(el).fontSize) || 16 };
    };
    return new SVGAnimatedLength(own, new SVGLength(own, () => el.getAttribute(name) ?? start, (v) => el.setAttribute(name, v), whole));
  };

  class SVGAnimatedRect {
    #el;
    constructor(key, el) { only(key); this.#el = el; }
    get baseVal() { return new DOMRect(...(numbers(this.#el.getAttribute('viewBox')).length === 4 ? numbers(this.#el.getAttribute('viewBox')) : [0, 0, 0, 0])); }
    get animVal() { return this.baseVal; }
  }

  // --- Matrices ---
  /** The matrix of a `transform` attribute, in which angles have no units and `rotate` may have a centre. */
  const matrixOf = (s) => {
    let m = new DOMMatrix();
    for (const [, name, args] of (s ?? '').matchAll(/([a-z]+)\s*\(([^)]*)\)/gi)) {
      const [a = 0, b, c, d, e, f] = numbers(args), rad = a * Math.PI / 180, cos = Math.cos(rad), sin = Math.sin(rad);
      const one = {
        matrix: () => [a, b, c, d, e, f], translate: () => [1, 0, 0, 1, a, b ?? 0], scale: () => [a, 0, 0, b ?? a, 0, 0],
        rotate: () => [cos, sin, -sin, cos, (b ?? 0) * (1 - cos) + (c ?? 0) * sin, (c ?? 0) * (1 - cos) - (b ?? 0) * sin],
        skewX: () => [1, 0, Math.tan(rad), 1, 0, 0], skewY: () => [1, Math.tan(rad), 0, 1, 0, 0]
      }[name]?.();
      if (one) m = m.multiply(new DOMMatrix(one));
    }
    return m;
  };
  /** The area the content of an `<svg>` is measured in. */
  const view = (svg) => {
    const v = numbers(svg.getAttribute('viewBox'));
    if (v.length === 4 && v[2] > 0 && v[3] > 0) return new DOMRect(...v);
    const r = svg.getBoundingClientRect();
    return new DOMRect(0, 0, r.width, r.height);
  };
  /** How the content of an outer `<svg>` lands in its box. */
  const fit = (svg, w, h) => {
    const v = view(svg), how = svg.getAttribute('preserveAspectRatio') ?? '', [sx, sy] = [w / v.width || 1, h / v.height || 1];
    if (/none/.test(how)) return [sx, 0, 0, sy, -v.x * sx, -v.y * sy];
    const s = /slice/.test(how) ? Math.max(sx, sy) : Math.min(sx, sy), at = (k) => ({ Min: 0, Max: 1 })[k] ?? 0.5;
    const [, x, y] = /x(M..)Y(M..)/.exec(how) ?? [];
    return [s, 0, 0, s, (w - v.width * s) * at(x) - v.x * s, (h - v.height * s) * at(y) - v.y * s];
  };
  const matrix = (el, screen) => {
    let m = new DOMMatrix(), svg = el;
    for (; svg.ownerSVGElement; svg = svg.parentNode) {
      if (svg.localName === 'svg') m = new DOMMatrix([1, 0, 0, 1, lengthOf(svg, 'x').baseVal.value, lengthOf(svg, 'y').baseVal.value]).multiply(m);
      m = matrixOf(svg.getAttribute('transform')).multiply(m);
    }
    const r = svg.getBoundingClientRect(), c = getComputedStyle(svg), px = (k) => parseFloat(c[k]) || 0;
    const [l, t] = [px('borderLeftWidth') + px('paddingLeft'), px('borderTopWidth') + px('paddingTop')];
    const inner = fit(svg, r.width - l - px('borderRightWidth') - px('paddingRight'), r.height - t - px('borderBottomWidth') - px('paddingBottom'));
    m = new DOMMatrix(inner).multiply(m);
    return screen ? new DOMMatrix([1, 0, 0, 1, r.x + l, r.y + t]).multiply(m) : m;
  };
  const box = (el) => {
    const r = el.getBoundingClientRect();
    if (!r.width && !r.height) return new DOMRect();
    const m = matrix(el, true).inverse(), all = [[r.left, r.top], [r.right, r.top], [r.left, r.bottom], [r.right, r.bottom]].map(([x, y]) => new DOMPoint(x, y).matrixTransform(m));
    const [xs, ys] = [all.map((p) => p.x), all.map((p) => p.y)], [x, y] = [Math.min(...xs), Math.min(...ys)];
    return new DOMRect(x, y, Math.max(...xs) - x, Math.max(...ys) - y);
  };

  class SVGTransform {
    #m; #type; #angle;
    constructor(key, text) { only(key); this.#set(text ?? 'matrix(1 0 0 1 0 0)'); }
    #set(text) {
      this.#m = matrixOf(text);
      this.#type = TYPES.indexOf(text.split('(')[0].trim()) + 1;
      this.#angle = this.#type > 3 ? numbers(text.split('(')[1])[0] ?? 0 : 0;
    }
    get type() { return this.#type; }
    get matrix() { return this.#m; }
    get angle() { return this.#angle; }
    setMatrix(m) { this.#set(written(DOMMatrix.fromMatrix(m))); }
    setTranslate(x, y) { this.#set(`translate(${+x} ${+y})`); }
    setScale(x, y) { this.#set(`scale(${+x} ${+y})`); }
    setRotate(a, x, y) { this.#set(`rotate(${+a} ${+x} ${+y})`); }
    setSkewX(a) { this.#set(`skewX(${+a})`); }
    setSkewY(a) { this.#set(`skewY(${+a})`); }
  }
  const TYPES = ['matrix', 'translate', 'scale', 'rotate', 'skewX', 'skewY'], written = (m) => `matrix(${m.a} ${m.b} ${m.c} ${m.d} ${m.e} ${m.f})`;
  ['UNKNOWN', ...TYPES].forEach((k, value) => { for (const o of [SVGTransform, SVGTransform.prototype]) Object.defineProperty(o, `SVG_TRANSFORM_${k.toUpperCase()}`, { value, enumerable: true }); });
  class SVGTransformList {
    #el;
    constructor(key, el) { only(key); this.#el = el; }
    get numberOfItems() { return this.#all().length; }
    get length() { return this.#all().length; }
    getItem(i) { const all = this.#all(); this.#at(all, i); return all[i]; }
    clear() { this.#el.removeAttribute('transform'); }
    initialize(t) { this.#set([t]); return t; }
    appendItem(t) { this.#set([...this.#all(), t]); return t; }
    #at(all, i) { if (!(i >>> 0 < all.length)) throw new ($.use('DOMException'))('The index provided is out of range.', 'IndexSizeError'); }
    insertItemBefore(t, i) { this.#set(this.#all().toSpliced(i >>> 0, 0, t)); return t; }
    replaceItem(t, i) { const all = this.#all(); this.#at(all, i); this.#set(all.with(i, t)); return t; }
    removeItem(i) { const all = this.#all(); this.#at(all, i); const [t] = all.splice(i, 1); this.#set(all); return t; }
    createSVGTransformFromMatrix(m) { return new SVGTransform(own, written(DOMMatrix.fromMatrix(m))); }
    consolidate() { if (!this.length) return null; const t = this.createSVGTransformFromMatrix(matrixOf(this.#el.getAttribute('transform'))); this.#set([t]); return t; }
    #all() { return ((this.#el.getAttribute('transform') ?? '').match(/[a-z]+\s*\([^)]*\)/gi) ?? []).map((s) => new SVGTransform(own, s)); }
    #set(list) { this.#el.setAttribute('transform', list.map((t) => written(t.matrix)).join(' ')); }
  }
  class SVGAnimatedTransformList {
    #base;
    constructor(key, el) { only(key); this.#base = new SVGTransformList(own, el); }
    get baseVal() { return this.#base; }
    get animVal() { return this.#base; }
  }

  // --- Shapes ---
  /** The outline of a shape as the data of a path. */
  const outline = (el) => {
    const at = (name) => lengthOf(el, name).baseVal.value;
    switch (el.localName) {
      case 'path': return el.getAttribute('d') ?? '';
      case 'line': return `M${at('x1')} ${at('y1')}L${at('x2')} ${at('y2')}`;
      case 'rect': return `M${at('x')} ${at('y')}h${at('width')}v${at('height')}h${-at('width')}z`;
      case 'circle': case 'ellipse': {
        const [rx, ry] = el.localName === 'circle' ? [at('r'), at('r')] : [at('rx'), at('ry')];
        return `M${at('cx') + rx} ${at('cy')}a${rx} ${ry} 0 0 1 ${-2 * rx} 0a${rx} ${ry} 0 0 1 ${2 * rx} 0z`;
      }
      default: { const n = numbers(el.getAttribute('points')); return n.length > 1 ? `M${n.join(' ')}${el.localName === 'polygon' ? 'z' : ''}` : ''; }
    }
  };

  const kept = new WeakMap();
  /** The object behind a property of an element, always the same one. */
  const value = (el, name) => {
    let all = kept.get(el);
    if (!all) kept.set(el, all = {});
    return all[name] ??= name === 'className' ? new SVGAnimatedString(own, el, 'class') : name === 'href' ? new SVGAnimatedString(own, el, name)
      : name === 'viewBox' ? new SVGAnimatedRect(own, el) : name === 'transform' ? new SVGAnimatedTransformList(own, el) : lengthOf(el, name);
  };
  const methods = {
    getBBox: box, getCTM: (el) => matrix(el, false), getScreenCTM: (el) => matrix(el, true),
    getTotalLength: (el) => $.trace(outline(el), 0)[0],
    getPointAtLength: (el, at) => { const [, x, y] = $.trace(outline(el), Math.max(0, +at || 0)); return new DOMPoint(x, y); },
    createSVGPoint: () => new DOMPoint(), createSVGMatrix: () => new DOMMatrix(), createSVGRect: () => new DOMRect(), createSVGNumber: () => ({ value: 0 }),
    createSVGLength: () => { let v = '0'; return new SVGLength(own, () => v, (s) => { v = s; }, () => ({ size: 0, font: 16 })); },
    createSVGTransform: () => new SVGTransform(own), createSVGTransformFromMatrix: (el, m) => new SVGTransform(own, written(DOMMatrix.fromMatrix(m)))
  };

  $.brand(SVGAnimatedString, SVGLength, SVGAnimatedLength, SVGAnimatedRect, SVGTransform, SVGTransformList, SVGAnimatedTransformList);
  return {
    SVGAnimatedString, SVGLength, SVGAnimatedLength, SVGAnimatedRect, SVGTransform, SVGTransformList, SVGAnimatedTransformList,
    svgValue: value, svgCall: (el, name, ...a) => methods[name](el, ...a)
  };
})
