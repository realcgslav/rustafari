// Rzadziej używana część `<canvas>`: wybór kontekstu, zapis do pliku, ImageData, ImageBitmap i OffscreenCanvas.
// Samo rysowanie jest w `canvas.rs`.
(function ($, window) {
  'use strict';
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);
  const AREA = 2 ** 28;

  // --- ImageData ---
  const long = (v) => {
    const n = Math.trunc(+v);
    return Number.isFinite(n) ? ((n % 2 ** 32) + 2 ** 32) % 2 ** 32 : 0;
  };
  const space = (o) => {
    if (o !== undefined && o !== null && typeof o !== 'object') throw new TypeError("Failed to construct 'ImageData': The provided value is not of type 'ImageDataSettings'.");
    const s = o?.colorSpace === undefined ? 'srgb' : `${o.colorSpace}`;
    if (s !== 'srgb' && s !== 'display-p3') throw new TypeError(`Failed to construct 'ImageData': The provided value '${s}' is not a valid enum value of type PredefinedColorSpace.`);
    return s;
  };
  class ImageData {
    #data; #width; #height; #space;
    constructor(a, b, c, d) {
      if (arguments.length < 2) throw new TypeError(`Failed to construct 'ImageData': 2 arguments required, but only ${arguments.length} present.`);
      const fail = (msg, name) => { throw err(`Failed to construct 'ImageData': ${msg}`, name); };
      if (a instanceof Uint8ClampedArray) {
        const w = long(b), h = c === undefined ? undefined : long(c);
        this.#space = space(d);
        if (!a.length) fail('The input data has zero elements.', 'InvalidStateError');
        if (a.length % 4) fail('The input data length is not a multiple of 4.', 'InvalidStateError');
        if (!w) fail('The source width is zero or not a number.', 'IndexSizeError');
        if (a.length / 4 % w) fail('The input data length is not a multiple of (4 * width).', 'IndexSizeError');
        if (h === 0) fail('The source height is zero or not a number.', 'IndexSizeError');
        if (h !== undefined && a.length / 4 / w !== h) fail('The input data length is not equal to (4 * width * height).', 'IndexSizeError');
        [this.#data, this.#width, this.#height] = [a, w, a.length / 4 / w];
      } else {
        const w = long(a), h = long(b);
        this.#space = space(c);
        if (!w) fail('The source width is zero or not a number.', 'IndexSizeError');
        if (!h) fail('The source height is zero or not a number.', 'IndexSizeError');
        if (w * h > AREA) throw new RangeError("Failed to construct 'ImageData': Out of memory at ImageData creation.");
        [this.#data, this.#width, this.#height] = [new Uint8ClampedArray(w * h * 4), w, h];
      }
    }
    get width() { return this.#width; }
    get height() { return this.#height; }
    get data() { return this.#data; }
    get colorSpace() { return this.#space; }
    get pixelFormat() { return 'rgba-unorm8'; }
    static check(d) { return #data in d; }
  }
  const { check: isData } = ImageData;
  delete ImageData.check;
  const imageData = (buffer, w, h) => new ImageData(new Uint8ClampedArray(buffer), w, h);

  // --- ImageBitmap ---
  // Piksele trzyma ukryty kontekst obiektu, dzięki czemu `drawImage` traktuje go tak samo jak płótno.
  class ImageBitmap {
    #width; #height; #ctx;
    constructor(key, w, h) {
      if (key !== $) throw new TypeError('Illegal constructor');
      [this.#width, this.#height] = [w, h];
      this.#ctx = $.context2d(this, w, h, true);
    }
    static open(bytes) {
      const b = new ImageBitmap($, 0, 0), size = $.openImage(b.#ctx, bytes);
      if (!size) throw err('The source image could not be decoded.', 'InvalidStateError');
      [b.#width, b.#height] = size;
      return b;
    }
    static context(b) { return b.#ctx; }
    static size(b) { return [b.#width, b.#height]; }
    get width() { return this.#width; }
    get height() { return this.#height; }
    close() {
      this.#width = this.#height = 0;
      $.contextSize(this.#ctx, 0, 0);
    }
  }
  const { open, context: inside, size: sizeOf } = ImageBitmap;
  for (const k of ['open', 'context', 'size']) delete ImageBitmap[k];
  // Workers have `ImageData`, but no drawing.
  const draw = window.CanvasRenderingContext2D && Object.getOwnPropertyDescriptor(window.CanvasRenderingContext2D.prototype, 'drawImage').value;

  const pick = (o, name, list) => {
    const v = o?.[name] === undefined ? list[0] : `${o[name]}`;
    if (!list.includes(v)) throw new TypeError(`Failed to execute 'createImageBitmap' on 'Window': Failed to read the '${name}' property from 'ImageBitmapOptions': The provided value '${v}' is not a valid enum value.`);
    return v;
  };
  /** Gotowa bitmapa trafia do strony zawsze w osobnym zadaniu. */
  function createImageBitmap(source, ...rest) {
    const made = build(...arguments);
    return new Promise((ok, no) => made.then((b) => $.task(ok, b), no));
  }
  async function build(source, ...rest) {
    if (!arguments.length) throw new TypeError("Failed to execute 'createImageBitmap' on 'Window': 1 argument required, but only 0 present.");
    if (rest.length === 2 || rest.length === 3) throw new TypeError("Failed to execute 'createImageBitmap' on 'Window': Overload resolution failed.");
    const o = rest.length > 3 ? rest[4] : rest[0];
    let part = rest.length > 3 ? rest.slice(0, 4).map((v) => Math.trunc(+v) || 0) : null;
    if (part && (!part[2] || !part[3])) throw new RangeError(`Failed to execute 'createImageBitmap' on 'Window': The crop rect ${part[2] ? 'height' : 'width'} is 0.`);
    const turn = pick(o, 'imageOrientation', ['from-image', 'flipY', 'none']) === 'flipY';
    pick(o, 'premultiplyAlpha', ['default', 'none', 'premultiply']);
    pick(o, 'colorSpaceConversion', ['default', 'none']);
    const quality = pick(o, 'resizeQuality', ['low', 'pixelated', 'medium', 'high']);
    const side = (name) => {
      if (o?.[name] === undefined) return 0;
      const v = Math.trunc(+o[name]);
      if (!(v >= 0 && v < 2 ** 32)) throw new TypeError(`Failed to read the '${name}' property from 'ImageBitmapOptions'.`);
      if (!v) throw err(`Failed to execute 'createImageBitmap' on 'Window': The ${name} is equal to 0.`, 'InvalidStateError');
      return v;
    };
    let w = side('resizeWidth'), h = side('resizeHeight');
    let from = source, size;
    if (source instanceof $.use('Blob')) {
      from = open($.use('blobBytes')(source));
      size = sizeOf(from);
    } else if (typeof source === 'object' && source && isData(source)) {
      if (!source.data.length) throw err("Failed to execute 'createImageBitmap' on 'Window': The source data has been detached.", 'InvalidStateError');
      size = [source.width, source.height];
      from = new ImageBitmap($, ...size);
      inside(from).putImageData(source, 0, 0);
    } else if (source instanceof ImageBitmap || source instanceof OffscreenCanvas || source instanceof window.HTMLCanvasElement) {
      size = [source.width, source.height];
      if (!size[0] || !size[1]) throw err(`Failed to execute 'createImageBitmap' on 'Window': The source image ${size[0] ? 'height' : 'width'} is 0.`, 'InvalidStateError');
    } else if (source instanceof window.HTMLImageElement || source instanceof window.SVGElement && source.localName === 'image') {
      const found = $.image(source);
      if (!found) throw err("Failed to execute 'createImageBitmap' on 'Window': The source image is not available.", 'InvalidStateError');
      size = found;
    } else if (source instanceof window.HTMLVideoElement) {
      size = [source.videoWidth, source.videoHeight];
      if (source.readyState < 2 || !size[0]) throw err("Failed to execute 'createImageBitmap' on 'Window': The provided element has not retrieved data.", 'InvalidStateError');
    } else {
      throw new TypeError("Failed to execute 'createImageBitmap' on 'Window': The provided value is not of type '(Blob or HTMLCanvasElement or HTMLImageElement or HTMLVideoElement or ImageBitmap or ImageData or OffscreenCanvas or SVGImageElement or VideoFrame)'.");
    }
    part ??= [0, 0, ...size];
    if (part[2] < 0) { part[0] += part[2]; part[2] *= -1; }
    if (part[3] < 0) { part[1] += part[3]; part[3] *= -1; }
    if (w && !h) h = Math.ceil(part[3] * w / part[2]);
    else if (h && !w) w = Math.ceil(part[2] * h / part[3]);
    else if (!w) [w, h] = [part[2], part[3]];
    if (w * h > AREA) throw err("Failed to execute 'createImageBitmap' on 'Window': The ImageBitmap could not be allocated.", 'InvalidStateError');
    const out = new ImageBitmap($, w, h), c = inside(out);
    if (quality === 'pixelated') c.imageSmoothingEnabled = false;
    if (turn) c.setTransform(1, 0, 0, -1, 0, h);
    draw.call(c, from, ...part, 0, 0, w, h);
    return out;
  }

  // --- Konteksty ---
  /** Rodzaj i kontekst każdego płótna. Drugi rodzaj na tym samym płótnie jest niedostępny. */
  const modes = new WeakMap();
  class ImageBitmapRenderingContext {
    #canvas; #ctx;
    constructor(key, el, ctx) {
      if (key !== $) throw new TypeError('Illegal constructor');
      [this.#canvas, this.#ctx] = [el, ctx];
    }
    get canvas() { return this.#canvas; }
    transferFromImageBitmap(b) {
      if (b === null) return $.contextSize(this.#ctx, this.#canvas.width, this.#canvas.height);
      if (!(b instanceof ImageBitmap)) throw new TypeError("Failed to execute 'transferFromImageBitmap' on 'ImageBitmapRenderingContext': parameter 1 is not of type 'ImageBitmap'.");
      if (!b.width) throw err("Failed to execute 'transferFromImageBitmap' on 'ImageBitmapRenderingContext': The input ImageBitmap has been detached.", 'InvalidStateError');
      $.contextSize(this.#ctx, b.width, b.height);
      $.contextTake(inside(b), this.#ctx);
      b.close();
    }
  }
  const settings = (o) => {
    o = typeof o === 'object' && o || {};
    const { alpha } = o;
    let { colorSpace } = o;
    colorSpace = colorSpace === undefined ? 'srgb' : `${colorSpace}`;
    if (!['srgb', 'srgb-linear', 'display-p3', 'display-p3-linear'].includes(colorSpace)) throw new TypeError(`Failed to read the 'colorSpace' property from 'CanvasRenderingContext2DSettings': The provided value '${colorSpace}' is not a valid enum value of type PredefinedColorSpace.`);
    const { desynchronized, willReadFrequently } = o;
    return [alpha === undefined || !!alpha, !!desynchronized, !!willReadFrequently];
  };
  const make = (el, type, o) => {
    const known = modes.get(el);
    if (known) return known[0] === type ? known[1] : null;
    if (type !== '2d' && type !== 'bitmaprenderer') return null;
    // Odczyt ustawień może uruchomić kod strony, który sam założy kontekst.
    const s = type === '2d' ? settings(o) : [true, false, false];
    if (modes.has(el)) return modes.get(el)[0] === type ? modes.get(el)[1] : null;
    let ctx = $.context2d(el, 0, 0, ...s);
    if (type === 'bitmaprenderer') ctx = new ImageBitmapRenderingContext($, el, ctx);
    modes.set(el, [type, ctx]);
    return ctx;
  };
  const getContext = (el, type, o) => {
    if (type === undefined) throw new TypeError("Failed to execute 'getContext' on 'HTMLCanvasElement': 1 argument required, but only 0 present.");
    if (modes.get(el)?.[0] === 'placeholder') throw err("Failed to execute 'getContext' on 'HTMLCanvasElement': Cannot get context from a canvas that has transferred its control to offscreen.", 'InvalidStateError');
    return make(el, `${type}`, o);
  };

  // --- Zapis ---
  const toDataURL = (el, type, quality) => {
    const made = $.canvasBytes(el, type === undefined ? 'image/png' : `${type}`.toLowerCase(), quality);
    return made ? `data:${made[1]};base64,${$.use('base64')(made[0])}` : 'data:,';
  };
  const blob = (el, type, quality) => {
    const made = $.canvasBytes(el, type === undefined ? 'image/png' : `${type}`.toLowerCase(), quality);
    return made && $.use('blobOf')(made[0], made[1], null);
  };
  const toBlob = (el, f, type, quality) => {
    if (typeof f !== 'function') throw new TypeError("Failed to execute 'toBlob' on 'HTMLCanvasElement': parameter 1 is not of type 'Function'.");
    $.task(f, blob(el, type, quality));
  };

  // --- OffscreenCanvas ---
  const range = (v, name) => {
    const n = Math.trunc(+v);
    if (!(n >= 0 && n <= Number.MAX_SAFE_INTEGER)) throw new TypeError(`Failed to set the '${name}' property on 'OffscreenCanvas': Value is outside the 'unsigned long long' value range.`);
    return n;
  };
  class OffscreenCanvas extends EventTarget {
    #width; #height; #ctx;
    constructor(w, h) {
      if (arguments.length < 2) throw new TypeError(`Failed to construct 'OffscreenCanvas': 2 arguments required, but only ${arguments.length} present.`);
      super();
      [this.#width, this.#height] = [range(w, 'width'), range(h, 'height')];
      // Płótnem można rysować, zanim dostanie kontekst.
      this.#ctx = $.context2d(this, this.#width, this.#height, true);
    }
    static detach(o) {
      if (modes.has(o)) throw err("An OffscreenCanvas could not be transferred because it had a rendering context.", 'InvalidStateError');
      [o.#width, o.#height] = [0, 0];
      $.contextSize(o.#ctx, 0, 0);
      modes.set(o, ['detached', null]);
    }
    static of(el) {
      const o = new OffscreenCanvas(el.width, el.height);
      $.contextShow(o.#ctx, el);
      return o;
    }
    #resize() { $.contextSize(this.#ctx, this.#width, this.#height); }
    get width() { return this.#width; }
    set width(v) { this.#width = range(v, 'width'); this.#resize(); }
    get height() { return this.#height; }
    set height(v) { this.#height = range(v, 'height'); this.#resize(); }
    getContext(type, o) {
      type = `${type}`;
      if (modes.get(this)?.[0] === 'detached') throw err("Failed to execute 'getContext' on 'OffscreenCanvas': OffscreenCanvas object is detached", 'InvalidStateError');
      if (!['2d', 'bitmaprenderer', 'webgl', 'webgl2', 'webgpu'].includes(type)) throw new TypeError(`Failed to execute 'getContext' on 'OffscreenCanvas': The provided value '${type}' is not a valid enum value of type OffscreenRenderingContextType.`);
      return make(this, type, o);
    }
    transferToImageBitmap() {
      if (!modes.has(this)) throw err("Failed to execute 'transferToImageBitmap' on 'OffscreenCanvas': Cannot transfer an ImageBitmap from an OffscreenCanvas with no context.", 'InvalidStateError');
      if (!this.#width || !this.#height) throw err("Failed to execute 'transferToImageBitmap' on 'OffscreenCanvas': The canvas has a width or height of 0.", 'InvalidStateError');
      const out = new ImageBitmap($, this.#width, this.#height);
      $.contextTake(this.#ctx, inside(out));
      return out;
    }
    async convertToBlob(o) {
      if (!this.#width || !this.#height) throw err("Failed to execute 'convertToBlob' on 'OffscreenCanvas': The size of the OffscreenCanvas is zero.", 'IndexSizeError');
      if (!modes.has(this)) throw err("Failed to execute 'convertToBlob' on 'OffscreenCanvas': OffscreenCanvas object has no rendering contexts.", 'InvalidStateError');
      return blob(this, o?.type, o?.quality);
    }
  }
  const { of: linked, detach: leave } = OffscreenCanvas;
  delete OffscreenCanvas.of;
  delete OffscreenCanvas.detach;
  const detach = (o) => { if (o instanceof ImageBitmap) o.close(); else leave(o); };
  $.handlers(OffscreenCanvas.prototype, 'contextlost contextrestored');
  const transferControlToOffscreen = (el) => {
    if (modes.has(el)) throw err("Failed to execute 'transferControlToOffscreen' on 'HTMLCanvasElement': Cannot transfer control from a canvas that has a rendering context.", 'InvalidStateError');
    modes.set(el, ['placeholder', null]);
    return linked(el);
  };

  $.brand(ImageData, OffscreenCanvas, ImageBitmap, ImageBitmapRenderingContext);
  return { ImageData, OffscreenCanvas, ImageBitmap, ImageBitmapRenderingContext, createImageBitmap, getContext, toDataURL, toBlob, transferControlToOffscreen, imageData, bitmap: (w, h) => new ImageBitmap($, w, h), offscreen: (w, h) => new OffscreenCanvas(w, h), detach };
})
