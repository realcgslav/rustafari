// Drobne interfejsy okna: navigator, performance, matchMedia, wiadomości.
(function ($, window) {
  'use strict';
  const only = (key) => { if (key !== $) throw new TypeError('Illegal constructor'); };
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);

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
    /** Films under a lock are out of reach: there is no module to open them with. */
    requestMediaKeySystemAccess() { return Promise.reject(new ($.use('DOMException'))('Unsupported keySystem or supportedConfigurations.', 'NotSupportedError')); }
    get mediaCapabilities() { return $.use('mediaCapabilities'); }
    sendBeacon(url, data) {
      // Only a body that a form could send goes without asking the other server.
      const simple = !(data instanceof $.use('Blob')) || !data.type || /^(text\/plain|multipart\/form-data|application\/x-www-form-urlencoded)\s*(;|$)/i.test(data.type);
      $.use('fetch')(url, { method: 'POST', body: data, mode: simple ? 'no-cors' : 'cors', credentials: 'include', keepalive: true }).catch(() => {});
      return true;
    }
    get clipboard() { return $.use('clipboard'); }
    get geolocation() { return $.use('geolocation'); }
    get locks() { return $.use('locks'); }
    get mediaDevices() { return $.use('mediaDevices'); }
    get permissions() { return $.use('permissions'); }
    get storage() { return $.use('storage'); }
    get userActivation() { return $.use('userActivation'); }
    getGamepads() { return []; }
  }
  if (!window.isSecureContext) for (const k of ['clipboard', 'locks', 'mediaDevices', 'storage']) delete Navigator.prototype[k];
  const plugins = new PluginArray();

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
  class ScreenOrientation extends EventTarget {
    constructor(key) { only(key); super(); }
    get angle() { return 0; }
    get type() { return 'landscape-primary'; }
  }
  $.handlers(ScreenOrientation.prototype, 'change');
  const orientation = new ScreenOrientation($);

  // --- performance ---
  /** The attributes of an object as an ordinary one. */
  const plain = (from) => { const o = {}; for (const k in from) if (typeof from[k] !== 'function') o[k] = from[k]; return o; };
  class PerformanceEntry {
    constructor(key, name, type, start, duration = 0) { only(key); keepEntry(this, name, type, start, duration); }
    toJSON() { return plain(this); }
  }
  const keepEntry = $.attributes(PerformanceEntry, 'name entryType startTime duration');
  class PerformanceMark extends PerformanceEntry {
    constructor(name, o) { super($, `${name}`, 'mark', o?.startTime ?? $.now()); keepMark(this, o?.detail ?? null); }
  }
  class PerformanceMeasure extends PerformanceEntry {
    constructor(key, name, start, duration, detail) { super(key, name, 'measure', start, duration); keepMeasure(this, detail); }
  }
  const keepMark = $.attributes(PerformanceMark, 'detail'), keepMeasure = $.attributes(PerformanceMeasure, 'detail');
  class PerformancePaintTiming extends PerformanceEntry {}
  const origin = $.start();
  // When the page reached each stage, 0 for those still ahead. Sites cut themselves down for browsers which don't tell.
  const STAGES = ['domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd', 'domComplete', 'loadEventStart', 'loadEventEnd'];
  // The clock starts when the document arrives, so everything before it took no time.
  const BEFORE = ['fetchStart', 'domainLookupStart', 'domainLookupEnd', 'connectStart', 'secureConnectionStart', 'connectEnd', 'requestStart', 'responseStart', 'responseEnd'];
  class PerformanceResourceTiming extends PerformanceEntry {}
  const keepResource = $.attributes(PerformanceResourceTiming, `initiatorType ${BEFORE.join(' ')} transferSize encodedBodySize decodedBodySize redirectStart redirectEnd workerStart`);
  class PerformanceNavigationTiming extends PerformanceResourceTiming {
    constructor(key) { super(key, $.pageURL(), 'navigation', 0); keepResource(this, 'navigation', ...Array(BEFORE.length + 6).fill(0)); keepNavigation(this, 'navigate', 0, 0, 0, 0); }
    get duration() { return this.loadEventEnd; }
  }
  const keepNavigation = $.attributes(PerformanceNavigationTiming, 'type redirectCount unloadEventStart unloadEventEnd activationStart');
  STAGES.forEach((k, i) => Object.defineProperty(PerformanceNavigationTiming.prototype, k, { get: () => $.stages()[i], enumerable: true, configurable: true }));
  let entries = !window.document ? [] : [new PerformanceNavigationTiming($)];
  const chosen = (f) => entries.filter(f).sort((a, b) => a.startTime - b.startTime);
  const observers = new Set();
  const push = (e) => {
    if (entries.length > 10000) entries.shift();
    entries.push(e);
    for (const o of observers) offer(o, e);
    return e;
  };
  /** The first picture of the page, when it is there. */
  const paintTick = () => {
    const startTime = $.stages()[STAGES.length];
    if (startTime) for (const name of ['first-paint', 'first-contentful-paint']) push(new PerformancePaintTiming($, name, 'paint', startTime));
  };
  paintTick();
  // The old interface: the same moments in milliseconds since 1970.
  class PerformanceTiming { constructor(key) { only(key); } toJSON() { return plain(this); } }
  class PerformanceNavigation {
    constructor(key) { only(key); }
    get type() { return 0; }
    get redirectCount() { return 0; }
    toJSON() { return { type: this.type, redirectCount: this.redirectCount }; }
  }
  ['TYPE_NAVIGATE', 'TYPE_RELOAD', 'TYPE_BACK_FORWARD', 'TYPE_RESERVED'].forEach((k, i) => { for (const o of [PerformanceNavigation, PerformanceNavigation.prototype]) Object.defineProperty(o, k, { value: i < 3 ? i : 255, enumerable: true }); });
  const navigation = new PerformanceNavigation($);
  const timing = new PerformanceTiming($);
  $.attributes(PerformanceTiming, `navigationStart domLoading ${BEFORE.join(' ')}`)(timing, ...Array(BEFORE.length + 2).fill(Math.round(origin)));
  STAGES.forEach((k, i) => Object.defineProperty(PerformanceTiming.prototype, k, { get: () => { const t = $.stages()[i]; return t && Math.round(origin + t); }, enumerable: true, configurable: true }));
  class Performance extends EventTarget {
    constructor(key) { only(key); super(); }
    get timeOrigin() { return origin; }
    get timing() { return timing; }
    get navigation() { return navigation; }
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
      return push(new PerformanceMeasure($, `${name}`, start, end - start, o.detail ?? null));
    }
    clearMarks(name) { entries = entries.filter((e) => e.entryType !== 'mark' || name !== undefined && e.name !== `${name}`); }
    clearMeasures(name) { entries = entries.filter((e) => e.entryType !== 'measure' || name !== undefined && e.name !== `${name}`); }
    clearResourceTimings() {}
    setResourceTimingBufferSize() {}
    getEntries() { return chosen(() => true); }
    getEntriesByType(t) { t = `${t}`; return chosen((e) => e.entryType === t); }
    getEntriesByName(n, t) { n = `${n}`; return chosen((e) => e.name === n && (t === undefined || e.entryType === `${t}`)); }
    toJSON() { return { timeOrigin: origin }; }
  }
  class PerformanceObserver {
    #callback; #types = []; #queue = [];
    constructor(f) { this.#callback = f; }
    static get supportedEntryTypes() { return Object.freeze(['mark', 'measure', 'navigation', 'paint']); }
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
  // Dane kopiuje i rozsyła silnik, bo odbiorcą może być strona z innego serwera.
  class MessagePort extends EventTarget {
    #handler = null;
    constructor(key) { only(key); super(); }
    postMessage(data, o) {
      if (!arguments.length) throw new TypeError("Failed to execute 'postMessage' on 'MessagePort': 1 argument required, but only 0 present.");
      $.portPost(this, data, o);
    }
    start() { $.portStart(this); }
    close() { $.portClose(this); }
    get onmessage() { return this.#handler; }
    set onmessage(f) {
      if (this.#handler) this.removeEventListener('message', this.#handler);
      this.#handler = typeof f === 'function' ? f : null;
      if (this.#handler) this.addEventListener('message', this.#handler);
      this.start();
    }
  }
  const newPort = () => new MessagePort($);
  $.handlers(MessagePort.prototype, 'messageerror close');
  class MessageChannel {
    #a = new MessagePort($); #b = new MessagePort($);
    constructor() { $.joinPorts(this.#a, this.#b); }
    get port1() { return this.#a; }
    get port2() { return this.#b; }
  }
  class BroadcastChannel extends EventTarget {
    #name;
    constructor(name) {
      if (!arguments.length) throw new TypeError("Failed to construct 'BroadcastChannel': 1 argument required, but only 0 present.");
      super();
      this.#name = `${name}`;
      $.channel(this, this.#name);
    }
    get name() { return this.#name; }
    postMessage(data) {
      if (!$.broadcast(this, data)) throw err("Failed to execute 'postMessage' on 'BroadcastChannel': Channel is closed", 'InvalidStateError');
    }
    close() { $.channel(this); }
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
    constructor(title, o) {
      if (!arguments.length) throw new TypeError("Failed to construct 'Notification': 1 argument required, but only 0 present.");
      super();
      keepNotice(this, `${title}`, `${o?.dir ?? 'auto'}`, `${o?.lang ?? ''}`, `${o?.body ?? ''}`, `${o?.tag ?? ''}`, `${o?.icon ?? ''}`, o?.data == null ? null : $.cloneKept(o.data));
      // Nobody has given a permission, so none is ever shown.
      $.task(() => $.fire(this, 'Event', 'error'));
    }
    static get permission() { return 'denied'; }
    static requestPermission(f) { f?.('denied'); return Promise.resolve('denied'); }
    close() {}
  }
  const keepNotice = $.attributes(Notification, 'title dir lang body tag icon data');
  $.handlers(Notification.prototype, 'click show error close');
  // Constructors of elements with names other than their interfaces. A worker has none.
  const factory = (name, tag, init) => {
    if (!window.document) return;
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
  const lastModified = () => {
    const d = new Date($.modified() ?? Date.now()), p = (n) => `${n}`.padStart(2, '0');
    return `${p(d.getMonth() + 1)}/${p(d.getDate())}/${d.getFullYear()} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
  };
  const bar = { visible: true };

  if (!window.document) { delete Performance.prototype.timing; delete Performance.prototype.navigation; }
  $.brand(Navigator, PluginArray, Screen, ScreenOrientation, PerformanceEntry, PerformanceMark, PerformanceMeasure, PerformancePaintTiming, PerformanceResourceTiming, PerformanceNavigationTiming, PerformanceNavigation, PerformanceTiming, Performance, PerformanceObserver, MediaQueryList, MessagePort, MessageChannel, BroadcastChannel, VisualViewport, Notification);
  const navigator = new Navigator($);
  return {
    navigator, Navigator, clientInformation: navigator, screen: new Screen($), Screen, ScreenOrientation, performance: new Performance($), Performance, PerformanceObserver, PerformanceEntry, PerformanceMark, PerformanceMeasure, PerformancePaintTiming, PerformanceResourceTiming, PerformanceNavigationTiming, PerformanceNavigation, PerformanceTiming,
    matchMedia, MediaQueryList, requestIdleCallback, cancelIdleCallback, MessageChannel, MessagePort, BroadcastChannel, visualViewport: new VisualViewport($), VisualViewport,
    reportError: (e) => $.report(e), external: { AddSearchProvider() {}, IsSearchProviderInstalled() {} }, locationbar: bar, menubar: bar, personalbar: bar, scrollbars: bar, statusbar: bar, toolbar: bar, Notification, Image, Audio, Option,
    newPort, mediaTick, paintTick, lastModified
  };
})
