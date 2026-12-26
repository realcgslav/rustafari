// Wyjątki, przerywanie, obserwator zmian i własne elementy.
(function ($, window) {
  'use strict';
  const codes = {
    IndexSizeError: 1, HierarchyRequestError: 3, WrongDocumentError: 4, InvalidCharacterError: 5, NoModificationAllowedError: 7, NotFoundError: 8, NotSupportedError: 9, InUseAttributeError: 10, InvalidStateError: 11,
    SyntaxError: 12, InvalidModificationError: 13, NamespaceError: 14, InvalidAccessError: 15, TypeMismatchError: 17, SecurityError: 18, NetworkError: 19, AbortError: 20, URLMismatchError: 21, QuotaExceededError: 22,
    TimeoutError: 23, InvalidNodeTypeError: 24, DataCloneError: 25
  };
  class DOMException {
    #name; #message;
    constructor(message = '', name = 'Error') {
      this.#message = `${message}`;
      this.#name = typeof name === 'object' && name ? (name.name === undefined ? 'Error' : `${name.name}`) : `${name}`;
      Object.defineProperty(this, 'stack', { value: `${this.#name}: ${this.#message}\n${new Error().stack.split('\n').slice(2).join('\n')}`, writable: true, configurable: true });
    }
    get name() { return this.#name; }
    get message() { return this.#message; }
    get code() { return codes[this.#name] || 0; }
    toString() { return this.#message ? `${this.#name}: ${this.#message}` : this.#name; }
  }
  Object.setPrototypeOf(DOMException.prototype, Error.prototype);
  // The last three have a number, but no exception has had their name for years.
  for (const [name, code] of [...Object.entries(codes), ['DomstringSizeError', 2], ['NoDataAllowedError', 6], ['ValidationError', 16]]) {
    const key = name.replace(/Error$/, '').replace(/URL/, 'Url').replace('InUse', 'Inuse').replace(/[A-Z]/g, (c) => '_' + c).toUpperCase().slice(1) + '_ERR';
    for (const o of [DOMException, DOMException.prototype]) Object.defineProperty(o, key, { value: code, enumerable: true });
  }

  class QuotaExceededError extends DOMException {
    #quota; #requested;
    constructor(message = '', { quota = null, requested = null } = {}) { super(message, 'QuotaExceededError'); this.#quota = quota; this.#requested = requested; }
    get quota() { return this.#quota; }
    get requested() { return this.#requested; }
  }

  // --- AbortController ---
  const own = {};
  class AbortSignal extends EventTarget {
    #aborted = false; #reason; #after = [];
    /** Dla sygnału z `any`: od czego zależy. Dla zwykłego: co zależy od niego. */
    #sources = null; #dependent = [];
    constructor(key) {
      if (key !== own) throw new TypeError('Illegal constructor');
      super();
    }
    get aborted() { return this.#aborted; }
    get reason() { return this.#reason; }
    throwIfAborted() { if (this.#aborted) throw this.#reason; }
    static abort(reason) {
      const s = new AbortSignal(own);
      s.#aborted = true;
      s.#reason = reason === undefined ? new DOMException('signal is aborted without reason', 'AbortError') : reason;
      return s;
    }
    static timeout(ms) {
      const s = new AbortSignal(own);
      setTimeout(() => abortSignal(s, new DOMException('signal timed out', 'TimeoutError')), ms);
      return s;
    }
    static any(signals) {
      const s = new AbortSignal(own);
      signals = [...signals];
      if (!signals.every((x) => x instanceof AbortSignal)) throw new TypeError("Failed to execute 'any' on 'AbortSignal': Failed to convert value to 'AbortSignal'.");
      for (const x of signals) {
        if (x.aborted) { s.#aborted = true; s.#reason = x.reason; return s; }
      }
      s.#sources = new Set(signals.flatMap((x) => x.#sources ? [...x.#sources] : [x]));
      for (const x of s.#sources) x.#dependent.push(s);
      return s;
    }
    static fire(s, reason) {
      if (s.#aborted) return;
      s.#aborted = true;
      s.#reason = reason === undefined ? new DOMException('signal is aborted without reason', 'AbortError') : reason;
      const all = [s, ...s.#dependent.splice(0).filter((x) => !x.#aborted)];
      for (const x of all) { x.#aborted = true; x.#reason = s.#reason; }
      for (const x of all) {
        for (const f of x.#after.splice(0)) f();
        $.fire(x, 'Event', 'abort');
      }
    }
    static after(s, f) { s.#after.push(f); }
  }
  const { fire: abortSignal, after: onAbort } = AbortSignal;
  delete AbortSignal.fire;
  delete AbortSignal.after;
  $.onAbort = onAbort;
  $.handlers(AbortSignal.prototype, 'abort');
  class AbortController {
    #signal = new AbortSignal(own);
    get signal() { return this.#signal; }
    abort(reason) { abortSignal(this.#signal, reason); }
  }

  // --- MutationObserver ---
  class MutationRecord { constructor() { throw new TypeError('Illegal constructor'); } }
  // The engine writes the values, see `RECORD` in mutate.rs.
  $.attributes(MutationRecord, 'type target addedNodes removedNodes previousSibling nextSibling attributeName attributeNamespace oldValue');
  class MutationObserver {
    #callback;
    constructor(callback) {
      if (typeof callback !== 'function') throw new TypeError("Failed to construct 'MutationObserver': parameter 1 is not of type 'Function'.");
      this.#callback = callback;
    }
    observe(target, o = {}) {
      if (!$.isNode(target)) throw new TypeError("Failed to execute 'observe' on 'MutationObserver': parameter 1 is not of type 'Node'.");
      o = o || {};
      const has = (v) => v !== undefined;
      const attributes = has(o.attributes) ? !!o.attributes : has(o.attributeOldValue) || has(o.attributeFilter);
      const text = has(o.characterData) ? !!o.characterData : has(o.characterDataOldValue);
      if (!o.childList && !attributes && !text) {
        throw new TypeError("Failed to execute 'observe' on 'MutationObserver': The options object must set at least one of 'attributes', 'characterData', or 'childList' to true.");
      }
      if (!attributes && (o.attributeOldValue || has(o.attributeFilter)) || !text && o.characterDataOldValue) {
        throw new TypeError("Failed to execute 'observe' on 'MutationObserver': The options object conflicts with itself.");
      }
      const flags = !!o.childList | attributes << 1 | text << 2 | !!o.subtree << 3 | !!o.attributeOldValue << 4 | !!o.characterDataOldValue << 5;
      $.observe(this, this.#callback, target, flags, o.attributeFilter);
    }
    disconnect() { $.unobserve(this); }
    takeRecords() { return $.takeRecords(this); }
  }

  // --- Własne elementy ---
  const byName = new Map(), byClass = new Map(), waiting = new Map();
  const reserved = ['annotation-xml', 'color-profile', 'font-face', 'font-face-src', 'font-face-uri', 'font-face-format', 'font-face-name', 'missing-glyph'];
  const valid = (n) => /^[a-z][^A-Z\0\t\n\f\r />]*-[^A-Z\0\t\n\f\r />]*$/.test(n) && !reserved.includes(n);
  let defining = false;
  class CustomElementRegistry {
    define(name, ctor, options) {
      name = `${name}`;
      const fail = "Failed to execute 'define' on 'CustomElementRegistry': ";
      let constructible = typeof ctor === 'function';
      if (constructible) try { Reflect.construct(Object, [], ctor); } catch { constructible = false; }
      if (!constructible) throw new TypeError(fail + 'parameter 2 is not a constructor.');
      if (!valid(name)) throw new DOMException(`${fail}"${name}" is not a valid custom element name`, 'SyntaxError');
      if (byName.has(name)) throw new DOMException(`${fail}the name "${name}" has already been used with this registry`, 'NotSupportedError');
      if (byClass.has(ctor)) throw new DOMException(fail + 'this constructor has already been used with this registry', 'NotSupportedError');
      const tag = options && options.extends !== undefined ? `${options.extends}` : name;
      if (tag !== name && valid(tag)) throw new DOMException(`${fail}"${tag}" is a valid custom element name`, 'NotSupportedError');
      if (defining) throw new DOMException(fail + 'an element definition is already being processed', 'NotSupportedError');
      defining = true;
      let proto, calls, attrs = [];
      try {
        proto = ctor.prototype;
        if (Object(proto) !== proto) throw new TypeError(fail + "constructor prototype is not an object");
        calls = ['connectedCallback', 'disconnectedCallback', 'adoptedCallback', 'attributeChangedCallback'].map((n) => {
          const f = proto[n];
          if (f !== undefined && typeof f !== 'function') throw new TypeError(`${fail}${n} is not a function`);
          return f;
        });
        if (calls[3]) attrs = ctor.observedAttributes || [];
        attrs = Array.from(attrs, String);
      } finally {
        defining = false;
      }
      byName.set(name, ctor);
      byClass.set(ctor, name);
      $.define(name, ctor, proto, calls, attrs, tag);
      const w = waiting.get(name);
      waiting.delete(name);
      if (w) w.resolve(ctor);
    }
    get(name) { return byName.get(`${name}`); }
    getName(ctor) { return byClass.get(ctor) ?? null; }
    whenDefined(name) {
      name = `${name}`;
      if (!valid(name)) return Promise.reject(new DOMException(`Failed to execute 'whenDefined' on 'CustomElementRegistry': Invalid element name: ${name}`, 'SyntaxError'));
      if (byName.has(name)) return Promise.resolve(byName.get(name));
      let w = waiting.get(name);
      if (!w) waiting.set(name, w = Promise.withResolvers());
      return w.promise;
    }
    upgrade(root) { $.upgrade(root); }
  }

  // --- ElementInternals ---
  const internals = new WeakSet();
  class ElementInternals {
    #el; #validity = {}; #message = ''; #states = new Set();
    constructor(key, el) {
      if (key !== own) throw new TypeError('Illegal constructor');
      this.#el = el;
    }
    get shadowRoot() { return this.#el.shadowRoot; }
    get form() { return this.#el.closest('form'); }
    get states() { return this.#states; }
    get labels() { return []; }
    get willValidate() { return true; }
    get validity() { return { valid: !this.#message, ...this.#validity }; }
    get validationMessage() { return this.#message; }
    setFormValue() {}
    setValidity(flags = {}, message = '') { this.#validity = flags; this.#message = Object.values(flags).some(Boolean) ? `${message}` : ''; }
    checkValidity() { return !this.#message; }
    reportValidity() { return !this.#message; }
  }
  const attachInternals = (el) => {
    if (!byClass.has(el.constructor)) throw new DOMException("Failed to execute 'attachInternals' on 'HTMLElement': Unable to attach ElementInternals to non-custom elements.", 'NotSupportedError');
    if (internals.has(el)) throw new DOMException("Failed to execute 'attachInternals' on 'HTMLElement': ElementInternals for the specified element was already attached.", 'NotSupportedError');
    internals.add(el);
    return new ElementInternals(own, el);
  };

  $.brand(DOMException, QuotaExceededError, AbortSignal, AbortController, MutationRecord, MutationObserver, CustomElementRegistry, ElementInternals);
  return { DOMException, QuotaExceededError, AbortController, AbortSignal, MutationRecord, MutationObserver, customElements: new CustomElementRegistry(), CustomElementRegistry, ElementInternals, attachInternals, parseJSON: JSON.parse };
})
