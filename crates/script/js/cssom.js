// Arkusze widziane ze skryptu. Reguły czytamy z tekstu, a każda zmiana wysyła nowy tekst do strony.
(function ($, window) {
  'use strict';
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);
  const only = (key) => { if (key !== $) throw new TypeError('Illegal constructor'); };
  /** Koniec bloku albo deklaracji: pomija napisy, komentarze i nawiasy. */
  const skip = (s, i, stops) => {
    for (let depth = 0; i < s.length; i++) {
      const c = s[i];
      if (c === '"' || c === "'") { for (i++; i < s.length && s[i] !== c; i++) if (s[i] === '\\') i++; continue; }
      if (c === '/' && s[i + 1] === '*') { i = s.indexOf('*/', i + 2) + 1; if (i <= 0) return s.length; continue; }
      if (c === '\\') { i++; continue; }
      if (!depth && stops.includes(c)) return i;
      if (c === '(' || c === '[' || c === '{') depth++;
      else if (c === ')' || c === ']' || c === '}') depth--;
    }
    return s.length;
  };
  const bare = (s) => s.replace(/\/\*[^]*?\*\//g, '').trim();
  /** Rozbija tekst na pary: nagłówek i treść bloku (albo `null` po średniku). */
  const split = (s) => {
    const out = [];
    for (let i = 0; i < s.length;) {
      const at = skip(s, i, '{;}'), head = bare(s.slice(i, at)).replace(/^(<!--|-->)\s*/, '');
      if (s[at] === '{') {
        const end = skip(s, at + 1, '}');
        if (head) out.push([head, s.slice(at + 1, end)]);
        i = end + 1;
      } else { if (head.startsWith('@')) out.push([head, null]); i = at + 1; }
    }
    return out;
  };

  class MediaList {
    #list;
    constructor(key, s) { only(key); this.#list = s ? s.split(',').map((m) => m.trim()).filter(Boolean) : []; }
    get mediaText() { return this.#list.join(', '); }
    set mediaText(v) { this.#list = `${v}`.split(',').map((m) => m.trim()).filter(Boolean); }
    get length() { return this.#list.length; }
    item(i) { return this.#list[i] ?? null; }
    appendMedium(m) { if (!this.#list.includes(m)) this.#list.push(m); }
    deleteMedium(m) { this.#list = this.#list.filter((x) => x !== m); }
    toString() { return this.mediaText; }
  }
  // Lists that change by themselves. Their methods work on any receiver of the right kind, because pages replace
  // some of them with `Array.prototype` ones, and those have to reach the items through the proxy.
  const items = new WeakMap();
  const listClass = (name) => ({ [name]: class {
    constructor(key) { only(key); }
    get length() { return items.get(this)().length; }
    item(i) { return items.get(this)()[i] ?? null; }
    static { Object.defineProperty(this.prototype, Symbol.iterator, { value: [].values, writable: true, configurable: true }); }
  } })[name];
  const at = (k) => typeof k === 'string' && /^\d+$/.test(k);
  const indexed = (o, list) => {
    const p = new Proxy(o, {
      get: (t, k, r) => at(k) ? list()[k] : Reflect.get(t, k, r),
      has: (t, k) => at(k) ? +k < list().length : k in t,
      ownKeys: (t) => [...list().keys()].map(String).concat(Reflect.ownKeys(t)),
      getOwnPropertyDescriptor: (t, k) => at(k) ? list()[k] && { value: list()[k], enumerable: true, configurable: true } : Reflect.getOwnPropertyDescriptor(t, k)
    });
    items.set(p, list);
    return p;
  };
  const CSSRuleList = listClass('CSSRuleList'), StyleSheetList = listClass('StyleSheetList');
  const ruleList = (list) => indexed(new CSSRuleList($), list);

  const kinds = { STYLE_RULE: 1, CHARSET_RULE: 2, IMPORT_RULE: 3, MEDIA_RULE: 4, FONT_FACE_RULE: 5, PAGE_RULE: 6, KEYFRAMES_RULE: 7, KEYFRAME_RULE: 8, NAMESPACE_RULE: 10, SUPPORTS_RULE: 12 };
  class CSSRule {
    #parent; #head; #body;
    constructor(key, parent, head, body) { only(key); this.#parent = parent; this.#head = head; this.#body = body; }
    get type() { return 0; }
    get parentRule() { return this.#parent instanceof CSSRule ? this.#parent : null; }
    get parentStyleSheet() { return this.#parent instanceof CSSRule ? this.#parent.parentStyleSheet : this.#parent; }
    get cssText() { return this.#body === null ? `${this.#head};` : `${this.#head} { ${this.#body.trim()} }`; }
    set cssText(v) {}
    static head(r) { return r.#head; }
    /** The text inside the braces. After a change among the rules in it (`undefined`) it is put together again. */
    static body(r) { return r.#body === undefined ? r.#body = nested.get(r).map(source).join('\n') : r.#body; }
    static change(r, head, body) { r.#head = head; r.#body = body; touch(r.#parent); }
    /** After a change in a rule its text and that of the rules around it is stale, and the sheet has to be sent again. */
    static touch(o) {
      while (o instanceof CSSRule) { if (nested.has(o)) o.#body = undefined; o = o.#parent; }
      if (o) store(o);
    }
    /** The rule as the page wrote it, for the engine. */
    static source(r) { const b = body(r); return b === null ? `${r.#head};` : `${r.#head} {${b}}`; }
  }
  const { head, body, change, touch, source } = CSSRule;
  for (const k of ['head', 'body', 'change', 'touch', 'source']) delete CSSRule[k];
  for (const [k, value] of Object.entries(kinds)) for (const o of [CSSRule, CSSRule.prototype]) Object.defineProperty(o, k, { value, enumerable: true });

  const nested = new WeakMap();
  const inner = (r) => {
    let l = nested.get(r);
    if (!l) nested.set(r, l = split(body(r)).map(([h, b]) => make(r, h, b)));
    return l;
  };
  const styled = (C) => {
    const styles = new WeakMap();
    Object.defineProperty(C.prototype, 'style', {
      get() { let s = styles.get(this); if (!s) styles.set(this, s = $.rule(() => body(this), (text) => change(this, head(this), text))); return s; },
      set(v) { this.style.cssText = v; }, enumerable: true, configurable: true
    });
  };
  class CSSStyleRule extends CSSRule {
    get type() { return 1; }
    get selectorText() { return $.selector(head(this)) ?? head(this); }
    set selectorText(v) { if ($.selector(v = `${v}`) !== null) change(this, v, body(this)); }
    get cssText() { const s = this.style.cssText; return `${this.selectorText} { ${s}${s && ' '}}`; }
    get cssRules() { return ruleList(() => []); }
  }
  class CSSFontFaceRule extends CSSRule { get type() { return 5; } }
  class CSSKeyframeRule extends CSSRule {
    get type() { return 8; }
    get keyText() { return head(this).replace(/\bfrom\b/, '0%').replace(/\bto\b/, '100%'); }
  }
  [CSSStyleRule, CSSFontFaceRule, CSSKeyframeRule].forEach(styled);
  class CSSGroupingRule extends CSSRule {
    #list = null;
    get cssRules() { return this.#list ??= ruleList(() => inner(this)); }
    get cssText() { return `${head(this)} {\n  ${inner(this).map((r) => r.cssText).join('\n  ')}\n}`; }
    insertRule(text, i = 0) { insert(inner(this), this, text, i); touch(this); return i; }
    deleteRule(i) { remove(inner(this), i); touch(this); }
  }
  class CSSMediaRule extends CSSGroupingRule {
    get type() { return 4; }
    get conditionText() { return head(this).replace(/^@media\s*/i, ''); }
    get media() { return new MediaList($, this.conditionText); }
  }
  class CSSSupportsRule extends CSSGroupingRule { get type() { return 12; } get conditionText() { return head(this).replace(/^@supports\s*/i, ''); } }
  class CSSLayerBlockRule extends CSSGroupingRule { get name() { return head(this).replace(/^@layer\s*/i, ''); } }
  class CSSKeyframesRule extends CSSRule {
    get type() { return 7; }
    get name() { return head(this).replace(/^@(-\w+-)?keyframes\s*/i, ''); }
    get cssRules() { return ruleList(() => inner(this)); }
    get length() { return inner(this).length; }
    appendRule(text) { for (const [h, b] of split(text)) inner(this).push(make(this, h, b)); touch(this); }
    findRule(k) { return inner(this).find((r) => r.keyText === k) ?? null; }
    deleteRule(k) { const l = inner(this), i = l.findIndex((r) => r.keyText === k); if (i >= 0) l.splice(i, 1); touch(this); }
  }
  class CSSImportRule extends CSSRule { get type() { return 3; } get href() { return /url\(\s*["']?([^"')]*)|["']([^"']*)/.exec(head(this))?.slice(1).find(Boolean) ?? ''; } get styleSheet() { return null; } }
  const quoted = (s) => `"${s.replace(/["\\]/g, '\\$&')}"`;
  class CSSPropertyRule extends CSSRule {
    get name() { return $.word(head(this).replace(/^@property\s*/i, '')); }
    get syntax() { return $.registered(body(this))[0]; }
    get inherits() { return $.registered(body(this))[1]; }
    get initialValue() { return $.registered(body(this))[2]; }
    get cssText() {
      const [syntax, inherits, v] = $.registered(body(this));
      return `${head(this).replace(/\s+/, ' ')} { syntax: ${quoted(syntax)}; inherits: ${inherits};${v === null ? '' : ` initial-value: ${v};`} }`;
    }
  }
  const make = (parent, h, b) => {
    const at = /^@(?:-\w+-)?([\w-]+)/.exec(h)?.[1].toLowerCase();
    const C = !at ? parent instanceof CSSKeyframesRule ? CSSKeyframeRule : CSSStyleRule
      : { media: CSSMediaRule, supports: CSSSupportsRule, 'font-face': CSSFontFaceRule, keyframes: CSSKeyframesRule, import: CSSImportRule, property: CSSPropertyRule, layer: b === null ? CSSRule : CSSLayerBlockRule, container: CSSGroupingRule, scope: CSSGroupingRule }[at] ?? CSSRule;
    return new C($, parent, h, b);
  };
  const insert = (list, parent, text, i) => {
    if (i < 0 || i > list.length) throw err(`Failed to execute 'insertRule' on 'CSSStyleSheet': The index provided (${i}) is larger than the maximum index (${list.length}).`, 'IndexSizeError');
    const [r, more] = split(`${text}`);
    if (!r || more || r[1] !== null && !r[0].startsWith('@') && !/[^\s{}]/.test(r[0])) throw err(`Failed to execute 'insertRule' on 'CSSStyleSheet': Failed to parse the rule '${text}'.`, 'SyntaxError');
    if (!r[0].startsWith('@') && !(parent instanceof CSSKeyframesRule) && $.selector(r[0]) === null) {
      throw err(`Failed to execute 'insertRule' on 'CSSStyleSheet': Failed to parse the rule '${text}'.`, 'SyntaxError');
    }
    list.splice(i, 0, make(parent, ...r));
  };
  const remove = (list, i) => {
    if (i < 0 || i >= list.length) throw err(`Failed to execute 'deleteRule' on 'CSSStyleSheet': The index provided (${i}) is larger than the maximum index (${list.length - 1}).`, 'IndexSizeError');
    list.splice(i, 1);
  };

  class StyleSheet {
    get type() { return 'text/css'; }
  }
  const unsaved = new Set();
  const saveSheets = () => { const all = [...unsaved]; unsaved.clear(); all.forEach(save); };
  class CSSStyleSheet extends StyleSheet {
    // `false` instead of a text: the sheet is from another server, which hasn't let scripts read it.
    #owner = null; #text = ''; #rules = null; #media; #disabled = false; #list = null; #scopes = new Set();
    constructor(o = {}) {
      super();
      this.#media = new MediaList($, typeof o.media === 'string' ? o.media : o.media?.mediaText ?? '');
      this.#disabled = !!o.disabled;
    }
    static of(owner, text) { const s = new CSSStyleSheet({ media: owner.media }); s.#owner = owner; s.#text = text; return s; }
    static text(s) { return s.#disabled ? '' : s.#rules ? s.#rules.map(source).join('\n') : s.#text; }
    static scopes(s) { return s.#scopes; }
    // Biblioteki CSS-in-JS dodają reguły setkami, więc nowy tekst składamy raz na zadanie.
    static store(s) {
      if (!unsaved.size) { $.unsaved(); queueMicrotask(saveSheets); }
      unsaved.add(s);
    }
    static save(s) {
      const t = text(s);
      if (t === false) $.sheetText(s.#owner, null);
      else if (s.#owner && own.get(s.#owner)?.sheet === s) { if (s.#text !== false) s.#text = t; $.sheetText(s.#owner, s.#media.mediaText ? `@media ${s.#media.mediaText} {${t}}` : t); }
      for (const x of s.#scopes) adopt(x);
    }
    #all() {
      if (this.#text === false) throw err('Cannot access rules of a stylesheet from another server that has not allowed it', 'SecurityError');
      return this.#rules ??= split(this.#text).filter(([h]) => h[0] === '@' || $.selector(h) !== null).map(([h, b]) => make(this, h, b));
    }
    get ownerNode() { return this.#owner; }
    get ownerRule() { return null; }
    get parentStyleSheet() { return null; }
    get href() { return this.#owner?.localName === 'link' ? this.#owner.href : null; }
    get title() { return this.#owner?.title || null; }
    get media() { return this.#media; }
    get disabled() { return this.#disabled; }
    set disabled(v) { this.#disabled = !!v; store(this); }
    get cssRules() { this.#all(); return this.#list ??= ruleList(() => this.#all()); }
    get rules() { return this.cssRules; }
    insertRule(rule, i = 0) { insert(this.#all(), this, rule, i); store(this); return i; }
    deleteRule(i) { remove(this.#all(), i); store(this); }
    addRule(sel, css, i = this.#all().length) { this.insertRule(`${sel} {${css}}`, i); return -1; }
    removeRule(i = 0) { this.deleteRule(i); }
    replaceSync(css) {
      if (this.#owner) throw err("Failed to execute 'replaceSync' on 'CSSStyleSheet': Can't call replaceSync on non-constructed CSSStyleSheets.", 'NotAllowedError');
      this.#text = `${css}`; this.#rules = null;
      store(this);
    }
    async replace(css) { this.replaceSync(css); return this; }
  }
  const { of, text, scopes, store, save } = CSSStyleSheet;
  for (const k of ['of', 'text', 'scopes', 'store', 'save']) delete CSSStyleSheet[k];
  // These belong to every kind of sheet, though only ours has them.
  for (const k of ['ownerNode', 'href', 'media', 'title', 'parentStyleSheet', 'disabled']) {
    Object.defineProperty(StyleSheet.prototype, k, Object.getOwnPropertyDescriptor(CSSStyleSheet.prototype, k));
    delete CSSStyleSheet.prototype[k];
  }

  // --- Arkusze elementów ---
  const own = new WeakMap();
  /** Nowa treść elementu to nowy arkusz, a zmiany zrobione wcześniej przez `insertRule` przepadają. */
  const sheetOf = (el) => {
    if (!el.isConnected) return null;
    const src = el.localName === 'style' ? el.textContent : el.href, known = own.get(el);
    if (known?.src === src) return known.sheet;
    const css = $.sheetText(el);
    if (css === null) return null;
    const sheet = of(el, css);
    own.set(el, { src, sheet });
    return sheet;
  };
  const lists = new WeakMap();
  const styleSheets = (scope) => {
    let l = lists.get(scope);
    if (!l) {
      // Scripts walk the list by its length and numbers, and each of these steps would search the whole document.
      let found, version;
      const all = () => {
        const v = $.version();
        if (v !== version) {
          found = [...scope.querySelectorAll('style, link[rel~="stylesheet" i]')].map(sheetOf).filter(Boolean);
          version = v;
        }
        return found;
      };
      lists.set(scope, l = indexed(new StyleSheetList($), all));
    }
    return l;
  };

  // --- adoptedStyleSheets ---
  const adopted = new WeakMap();
  // What `CSS.registerProperty` registered, as rules. They come after all sheets, because a script wins with them.
  const registered = new Map();
  const adopt = (scope) => $.adopt(scope, [...(adopted.get(scope) ?? []).map((s) => (s.media.mediaText ? `@media ${s.media.mediaText} {${text(s)}}` : text(s))), ...(scope === document ? registered.values() : [])].join('\n'));
  const watched = (scope, list) => new Proxy(list, {
    set(t, k, v) { t[k] = v; if (k === 'length' || typeof k === 'string' && /^\d+$/.test(k)) { if (v instanceof CSSStyleSheet) scopes(v).add(scope); if (t.every((s) => s)) adopt(scope); } return true; },
    deleteProperty(t, k) { delete t[k]; return true; }
  });
  const proxies = new WeakMap();
  const setAdoptedSheets = (scope, v) => {
    const list = [...v];
    if (list.some((s) => !(s instanceof CSSStyleSheet))) throw new TypeError("Failed to set the 'adoptedStyleSheets' property: Failed to convert value to 'CSSStyleSheet'.");
    if (list.some((s) => s.ownerNode)) throw err("Failed to set the 'adoptedStyleSheets' property: Can't adopt non-constructed stylesheets.", 'NotAllowedError');
    for (const s of adopted.get(scope) ?? []) scopes(s).delete(scope);
    for (const s of list) scopes(s).add(scope);
    adopted.set(scope, list);
    proxies.set(scope, watched(scope, list));
    adopt(scope);
  };
  const adoptedSheets = (scope) => {
    if (!proxies.has(scope)) { const l = []; adopted.set(scope, l); proxies.set(scope, watched(scope, l)); }
    return proxies.get(scope);
  };

  // --- CSS i fonty ---
  const CSS = {
    get highlights() { return $.use('highlights'); },
    supports: (a, b) => $.supports(a, b),
    escape(s) {
      s = `${s}`;
      return [...s].map((c, i) => {
        const n = c.codePointAt(0);
        if (!n) return '\uFFFD';
        if (n < 32 || n === 127 || /\d/.test(c) && (!i || i === 1 && s[0] === '-')) return `\\${n.toString(16)} `;
        if (!i && c === '-' && s.length === 1) return '\\-';
        return n >= 128 || /[\w-]/.test(c) ? c : `\\${c}`;
      }).join('');
    },
    registerProperty(o) {
      const bad = (msg, name = 'SyntaxError') => { throw err(`Failed to execute 'registerProperty' on 'CSS': ${msg}`, name); };
      if (Object(o) !== o || o.name === undefined) throw new TypeError("Failed to execute 'registerProperty' on 'CSS': required member name is undefined.");
      const name = `${o.name}`, syntax = o.syntax === undefined ? '*' : `${o.syntax}`.trim(), value = o.initialValue === undefined ? undefined : `${o.initialValue}`;
      if (!/^--[^{};]/.test(name)) bad('The name provided is not a valid custom property name.');
      if (registered.has(name)) bad('The name provided has already been registered.', 'InvalidModificationError');
      const wrong = $.registrable(syntax, value);
      if (wrong) bad(wrong === 1 ? 'The syntax provided is not a valid custom property syntax.' : 'The initial value provided does not parse for the given syntax.');
      registered.set(name, `@property ${name}{syntax:${quoted(syntax)};inherits:${o.inherits === undefined || !!o.inherits}${value === undefined ? '' : `;initial-value:${value}`}}`);
      adopt(document);
    }
  };
  class CSSStyleValue {}
  class CSSNumericValue extends CSSStyleValue {
    /** A number with a unit. Sums are not known here. */
    static parse(text) {
      const m = /^\s*([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)(%|[a-z]*)\s*$/i.exec(text);
      if (!m) throw err(`Failed to execute 'parse' on 'CSSNumericValue': '${text}' is not a number with a unit.`, 'SyntaxError');
      return new CSSUnitValue(m[1], { '%': 'percent', '': 'number' }[m[2]] ?? m[2].toLowerCase());
    }
  }
  class CSSUnitValue extends CSSNumericValue {
    constructor(value, unit) {
      super();
      this.value = +value;
      this.unit = `${unit}`;
      if (!Number.isFinite(this.value)) throw new TypeError("Failed to construct 'CSSUnitValue': The value is not finite.");
    }
    toString() { return `${+this.value.toFixed(6)}${{ percent: '%', number: '' }[this.unit] ?? this.unit}`; }
  }
  for (const u of ['px', 'em', 'rem', 'percent', 'vw', 'vh', 'deg', 's', 'ms', 'number']) CSS[u] = (value) => new CSSUnitValue(value, u);
  Object.defineProperty(CSS, Symbol.toStringTag, { value: 'CSS', configurable: true });
  // Czekający na fonty: warunek i to, co zrobić po jego spełnieniu.
  let queue = [];
  const settled = (ready, done) => { if (ready()) done(); else queue.push([ready, done]); };
  const fontsTick = () => {
    const old = queue;
    queue = [];
    for (const [ready, done] of old) settled(ready, done);
  };
  const ready = (font, text) => {
    const r = $.fontsReady(font, text);
    if (r === null) throw err(`Could not resolve '${font}' as a font.`, 'SyntaxError');
    return r;
  };
  let faceCount = 0;
  const base64 = (b) => $.use('base64')(ArrayBuffer.isView(b) ? new Uint8Array(b.buffer, b.byteOffset, b.byteLength) : new Uint8Array(b));
  const rule = (f, family) => `@font-face{font-family:${JSON.stringify(family)};src:${f.source};font-style:${f.style};font-weight:${f.weight};font-stretch:${f.stretch};unicode-range:${f.unicodeRange};font-display:${f.display}}`;
  const attach = (f, family) => {
    const s = document.createElement('style');
    s.textContent = rule(f, family);
    document.head.append(s);
    return s;
  };
  const FACE = { style: 'normal', weight: 'normal', stretch: 'normal', unicodeRange: 'U+0-10FFFF', display: 'auto' };
  class FontFace {
    #loaded = Promise.withResolvers(); #about; #status = 'unloaded';
    constructor(family, source, o) {
      if (arguments.length < 2) throw new TypeError(`Failed to construct 'FontFace': 2 arguments required, but only ${arguments.length} present.`);
      this.#about = { family: `${family}`, source: typeof source === 'object' ? `url(data:font/ttf;base64,${base64(source)})` : `${source}` };
      for (const [k, or] of Object.entries(FACE)) this.#about[k] = `${o?.[k] ?? or}`;
      if (typeof source === 'object') this.load();
    }
    get status() { return this.#status; }
    get loaded() { return this.#loaded.promise; }
    static about(f) { return f.#about; }
    load() {
      if (this.#status === 'unloaded') {
        this.#status = 'loading';
        // Plik pobiera się pod nazwą, której strona nie użyje. Po `add()` jest już gotowy.
        const name = `\u0001${++faceCount}`, s = attach(this.#about, name);
        settled(() => ready(`10px ${JSON.stringify(name)}`, 'A'), () => { s.remove(); this.#status = 'loaded'; this.#loaded.resolve(this); });
      }
      return this.loaded;
    }
  }
  const { about } = FontFace;
  delete FontFace.about;
  for (const k of ['family', ...Object.keys(FACE)]) Object.defineProperty(FontFace.prototype, k, {
    get() { return about(this)[k]; },
    set(v) { about(this)[k] = `${v}`; if (fontSet.has(this)) { fontSet.delete(this); fontSet.add(this); } }, enumerable: true, configurable: true
  });
  class FontFaceSet extends EventTarget {
    #set = new Map();
    #ready = null;
    constructor(key) { only(key); super(); }
    get status() { return ready() ? 'loaded' : 'loading'; }
    get ready() {
      return this.#ready ??= new Promise((ok) => settled(() => ready(), () => { this.#ready = null; ok(this); }));
    }
    get size() { return this.#set.size; }
    add(f) {
      if (!this.#set.has(f)) this.#set.set(f, attach(about(f), f.family));
      return this;
    }
    delete(f) {
      this.#set.get(f)?.remove();
      return this.#set.delete(f);
    }
    clear() { for (const f of [...this.#set.keys()]) this.delete(f); }
    has(f) { return this.#set.has(f); }
    check(font, text = ' ') { return ready(`${font}`, `${text}`); }
    load(font, text = ' ') { return new Promise((ok) => settled(() => ready(`${font}`, `${text}`), () => ok([...this.#set.keys()]))); }
    forEach(f, that) { for (const x of this.#set.keys()) f.call(that, x, x, this); }
    values() { return this.#set.keys(); }
    keys() { return this.#set.keys(); }
    entries() { return new Set(this.#set.keys()).entries(); }
    [Symbol.iterator]() { return this.#set.keys(); }
  }
  $.handlers(FontFaceSet.prototype, 'loading loadingdone loadingerror');
  const fontSet = new FontFaceSet($);

  $.brand(CSSStyleValue, CSSNumericValue, CSSUnitValue, MediaList, CSSRuleList, CSSRule, CSSStyleRule, CSSFontFaceRule, CSSKeyframeRule, CSSGroupingRule, CSSMediaRule, CSSSupportsRule, CSSLayerBlockRule, CSSKeyframesRule, CSSImportRule, CSSPropertyRule, StyleSheet, CSSStyleSheet, StyleSheetList, FontFace, FontFaceSet);
  return {
    CSS, CSSStyleValue, CSSNumericValue, CSSUnitValue, StyleSheet, CSSStyleSheet, StyleSheetList, CSSRule, CSSRuleList, CSSStyleRule, CSSMediaRule, CSSSupportsRule, CSSImportRule, CSSPropertyRule, CSSFontFaceRule, CSSKeyframesRule, CSSKeyframeRule, CSSGroupingRule, CSSLayerBlockRule, MediaList, FontFace,
    FontFaceSet, styleSheets, sheetOf, adoptedSheets, setAdoptedSheets, sheetModule: (css) => { const s = new CSSStyleSheet(); s.replaceSync(css); return s; }, saveSheets, fonts: fontSet, fontsTick
  };
})
