// Zakresy, zaznaczenie, przechodzenie drzewa oraz czytanie i zapis dokumentów z tekstu.
(function ($, window) {
  'use strict';
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);
  const size = (n) => n.nodeType === 10 ? 0 : n.nodeType === 1 || n.nodeType === 9 || n.nodeType === 11 ? n.childNodes.length : n.data.length;
  const index = (n) => { let i = 0; while ((n = n.previousSibling)) i++; return i; };
  const isText = (n) => n.nodeType === 3 || n.nodeType === 4;
  const isData = (n) => isText(n) || n.nodeType === 7 || n.nodeType === 8;
  const node = (n, what) => { if (!$.isNode(n)) throw new TypeError(`Failed to execute '${what}' on 'Range': parameter 1 is not of type 'Node'.`); return n; };
  /** Położenie punktu względem drugiego: -1, 0 albo 1. */
  const order = (a, i, b, j) => {
    if (a === b) return i < j ? -1 : i > j ? 1 : 0;
    const p = a.compareDocumentPosition(b);
    if (p & 2) return -order(b, j, a, i);
    if (p & 16) {
      let c = b;
      while (c.parentNode !== a) c = c.parentNode;
      return index(c) < i ? 1 : -1;
    }
    return -1;
  };
  const check = (n, i) => {
    node(n, 'setStart');
    if (n.nodeType === 10) throw err('The node provided is a DocumentType node.', 'InvalidNodeTypeError');
    i >>>= 0;
    if (i > size(n)) throw err(`The offset ${i} is larger than the node's length (${size(n)}).`, 'IndexSizeError');
    return i;
  };

  // Zakresy i iteratory, które muszą nadążać za zmianami drzewa. Trzymamy je słabo, a dopóki nie ma żadnego,
  // Rust nie woła `moved` i zmiany drzewa nic nie kosztują.
  let live = [], limit = 32;
  const watch = (o) => {
    if (live.length >= limit) { live = live.filter((w) => w.deref()); limit = Math.max(32, live.length * 2); }
    if (live.push(new WeakRef(o)) === 1) $.live(true);
  };
  class AbstractRange {
    #a; #i; #b; #j;
    constructor(a, i, b, j) { this.#a = a; this.#i = i; this.#b = b; this.#j = j; }
    static set(r, a, i, b, j) { r.#a = a; r.#i = i; r.#b = b; r.#j = j; }
    /** Przesuwa oba końce funkcją `f(węzeł, przesunięcie)`, która oddaje nowy punkt albo nic. */
    static shift(r, f) {
      const p = f(r.#a, r.#i), q = f(r.#b, r.#j);
      if (p) [r.#a, r.#i] = p;
      if (q) [r.#b, r.#j] = q;
      if (p || q) changed(r);
    }
    get startContainer() { return this.#a; }
    get startOffset() { return this.#i; }
    get endContainer() { return this.#b; }
    get endOffset() { return this.#j; }
    get collapsed() { return this.#a === this.#b && this.#i === this.#j; }
  }
  const { set, shift } = AbstractRange;
  delete AbstractRange.set;
  delete AbstractRange.shift;
  /** Reguły „live range” ze specyfikacji DOM. Usunięcie woła nas jeszcze przed odłączeniem węzła. */
  const moves = {
    insert: (p, at, count) => (n, i) => n === p && i > at ? [n, i + count] : null,
    remove: (x, p, at) => (n, i) => n === p ? i > at ? [n, i - 1] : null : x.contains(n) ? [p, at] : null,
    data: (x, at, count, len) => (n, i) => n === x && i > at ? [n, i <= at + count ? at : i + len - count] : null,
    split: (x, fresh, at) => { const p = x.parentNode, k = p && index(x) + 1; return (n, i) => n === x && i > at ? [fresh, i - at] : n === p && i === k ? [n, i + 1] : null; },
    merge: (x, into, len) => { const p = x.parentNode, k = index(x); return (n, i) => n === x ? [into, i + len] : n === p && i === k ? [into, len] : null; }
  };
  const moved = (kind, ...args) => {
    const f = moves[kind](...args);
    for (const w of live) {
      const o = w.deref();
      if (o instanceof Range) shift(o, f); else if (o && kind === 'remove') skip(o, args[0]);
    }
  };
  class StaticRange extends AbstractRange {
    constructor(o) { super(o.startContainer, o.startOffset, o.endContainer, o.endOffset); }
  }
  class Range extends AbstractRange {
    constructor() { super(document, 0, document, 0); watch(this); }
    get commonAncestorContainer() { let n = this.startContainer; while (!n.contains(this.endContainer)) n = n.parentNode; return n; }
    #put(a, i, b, j) { set(this, a, i, b, j); changed(this); }
    setStart(n, i) {
      i = check(n, i);
      const { endContainer: b, endOffset: j } = this;
      if (n.getRootNode() !== b.getRootNode() || order(n, i, b, j) > 0) this.#put(n, i, n, i); else this.#put(n, i, b, j);
    }
    setEnd(n, i) {
      i = check(n, i);
      const { startContainer: a, startOffset: j } = this;
      if (n.getRootNode() !== a.getRootNode() || order(n, i, a, j) < 0) this.#put(n, i, n, i); else this.#put(a, j, n, i);
    }
    #parent(n, what) { const p = node(n, what).parentNode; if (!p) throw err('the given Node has no parent.', 'InvalidNodeTypeError'); return p; }
    setStartBefore(n) { this.setStart(this.#parent(n, 'setStartBefore'), index(n)); }
    setStartAfter(n) { this.setStart(this.#parent(n, 'setStartAfter'), index(n) + 1); }
    setEndBefore(n) { this.setEnd(this.#parent(n, 'setEndBefore'), index(n)); }
    setEndAfter(n) { this.setEnd(this.#parent(n, 'setEndAfter'), index(n) + 1); }
    collapse(start = false) { if (start) this.#put(this.startContainer, this.startOffset, this.startContainer, this.startOffset); else this.#put(this.endContainer, this.endOffset, this.endContainer, this.endOffset); }
    selectNode(n) { const p = this.#parent(n, 'selectNode'), i = index(n); this.#put(p, i, p, i + 1); }
    selectNodeContents(n) { check(n, 0); this.#put(n, 0, n, size(n)); }
    compareBoundaryPoints(how, r) {
      how &= 0xFFFF;
      if (how > 3) throw err("The comparison method provided must be one of 'START_TO_START', 'START_TO_END', 'END_TO_END', or 'END_TO_START'.", 'NotSupportedError');
      if (this.startContainer.getRootNode() !== r.startContainer.getRootNode()) throw err('The source range is in a different document than this range.', 'WrongDocumentError');
      const mine = how === 0 || how === 3 ? [this.startContainer, this.startOffset] : [this.endContainer, this.endOffset];
      const other = how === 0 || how === 1 ? [r.startContainer, r.startOffset] : [r.endContainer, r.endOffset];
      return order(...mine, ...other);
    }
    comparePoint(n, i) {
      if (node(n, 'comparePoint').getRootNode() !== this.startContainer.getRootNode()) throw err('The node provided is in a different document than the range.', 'WrongDocumentError');
      i = check(n, i);
      return order(n, i, this.startContainer, this.startOffset) < 0 ? -1 : order(n, i, this.endContainer, this.endOffset) > 0 ? 1 : 0;
    }
    isPointInRange(n, i) { return node(n, 'isPointInRange').getRootNode() === this.startContainer.getRootNode() && this.comparePoint(n, i) === 0; }
    intersectsNode(n) {
      if (node(n, 'intersectsNode').getRootNode() !== this.startContainer.getRootNode()) return false;
      const p = n.parentNode;
      if (!p) return true;
      const i = index(n);
      return order(p, i, this.endContainer, this.endOffset) < 0 && order(p, i + 1, this.startContainer, this.startOffset) > 0;
    }
    /** Wspólna droga wycinania i kopiowania. `mode`: 0 kopia, 1 wycięcie, 2 samo usunięcie. */
    #take(mode) {
      const doc = this.startContainer.ownerDocument ?? this.startContainer, out = doc.createDocumentFragment();
      const { startContainer: a, startOffset: i, endContainer: b, endOffset: j } = this;
      if (this.collapsed) return out;
      const part = (n, from, to) => { const c = n.cloneNode(false); c.data = n.data.slice(from, to); if (mode) n.replaceData(from, to - from, ''); return c; };
      if (a === b && isData(a)) { out.append(part(a, i, j)); if (mode) this.#put(a, i, a, i); return out; }
      const top = this.commonAncestorContainer;
      const child = (n) => { while (n.parentNode !== top) n = n.parentNode; return n; };
      const first = a === top ? null : child(a), last = b === top ? null : child(b);
      const inside = top.nodeType === 1 || top.nodeType === 9 || top.nodeType === 11 ? [...top.childNodes].filter((c) => {
        const k = index(c);
        return order(top, k, a, i) >= 0 && order(top, k + 1, b, j) <= 0;
      }) : [];
      if (inside.some((c) => c.nodeType === 10)) throw err('The Range contains a doctype.', 'HierarchyRequestError');
      // Nowe miejsce zakresu: za tym, co zostało z początku.
      const place = first ? [top, index(first) + 1] : [a, i];
      const partial = (n, s, si, e, ei) => {
        if (isData(n)) { out.append(part(n, si, ei)); return; }
        const c = n.cloneNode(false);
        out.append(c);
        const r = new Range();
        set(r, s, si, e, ei);
        const f = r.#take(mode);
        c.append(f);
      };
      if (first) partial(first, a, i, first, size(first));
      for (const c of inside) out.append(mode ? c : c.cloneNode(true));
      if (last) partial(last, last, 0, b, j);
      if (mode) this.#put(...place, ...place);
      return out;
    }
    deleteContents() { this.#take(2); }
    extractContents() { return this.#take(1); }
    cloneContents() { return this.#take(0); }
    insertNode(n) {
      node(n, 'insertNode');
      let { startContainer: a, startOffset: i } = this;
      if (a.nodeType === 7 || a.nodeType === 8 || isText(a) && !a.parentNode || a === n) throw err('The node to be inserted is not valid here.', 'HierarchyRequestError');
      const same = this.collapsed;
      let ref = isText(a) ? a : a.childNodes[i] ?? null;
      const parent = ref ? ref.parentNode : a;
      if (isText(a)) ref = a.splitText(i);
      if (n === ref) ref = ref.nextSibling;
      n.parentNode?.removeChild(n);
      const count = n.nodeType === 11 ? n.childNodes.length : 1;
      parent.insertBefore(n, ref);
      const end = ref ? index(ref) : size(parent);
      if (same) this.#put(parent, end - count, parent, end);
      else if (this.endContainer === a && isText(a)) this.#put(a, i, ref, Math.max(0, ref.data.length));
    }
    surroundContents(n) {
      const cut = (x) => isText(x) ? x.parentNode : x;
      if (cut(this.startContainer) !== cut(this.endContainer)) throw err('The Range has partially selected a non-Text node.', 'InvalidStateError');
      if ([9, 10, 11].includes(n.nodeType)) throw err('The node provided is not valid here.', 'InvalidNodeTypeError');
      const f = this.extractContents();
      n.replaceChildren();
      this.insertNode(n);
      n.append(f);
      this.selectNode(n);
    }
    cloneRange() { const r = new Range(); set(r, this.startContainer, this.startOffset, this.endContainer, this.endOffset); return r; }
    detach() {}
    toString() {
      const { startContainer: a, startOffset: i, endContainer: b, endOffset: j } = this;
      if (a === b && isText(a)) return a.data.slice(i, j);
      let s = isText(a) ? a.data.slice(i) : '';
      for (const t of this.#texts()) if (t !== a && t !== b) s += t.data;
      return s + (isText(b) ? b.data.slice(0, j) : '');
    }
    #texts() {
      const top = this.commonAncestorContainer, out = [], w = new TreeWalker($, top, 4 | 8, null);
      if (isText(top)) return [top];
      while (w.nextNode()) if (this.intersectsNode(w.currentNode)) out.push(w.currentNode);
      return out;
    }
    createContextualFragment(html) {
      let c = this.startContainer;
      if (c.nodeType !== 1) c = c.parentElement ?? document.body;
      const t = (c.localName === 'html' ? document.body : c).cloneNode(false);
      t.innerHTML = `${html}`;
      const f = document.createDocumentFragment();
      f.append(...t.childNodes);
      // W odróżnieniu od innerHTML skrypty z takiego fragmentu mają zadziałać.
      for (const s of f.querySelectorAll('script')) {
        const n = document.createElement('script');
        for (const { name, value } of s.attributes) n.setAttribute(name, value);
        n.text = s.text;
        s.replaceWith(n);
      }
      return f;
    }
    getClientRects() {
      const { startContainer: a, startOffset: i, endContainer: b, endOffset: j } = this, R = $.use('DOMRect');
      if (this.collapsed) {
        const c = $.caretBox(a, i);
        return $.use('rectList')(c && isText(a) ? [new R(c[0], c[1], 0, c[2])] : []);
      }
      const parts = $.rangeBoxes(a, i, b, j).map((r) => new R(...r));
      if (parts.length) return $.use('rectList')(parts);
      // What holds no text, such as pictures, is shown by its elements.
      const seen = new Set(), out = [];
      for (const t of this.#texts()) { const p = t.parentElement; if (p && !seen.has(p)) { seen.add(p); out.push(...p.getClientRects()); } }
      if (!out.length && this.startContainer.nodeType === 1) { const c = this.startContainer.childNodes[this.startOffset]; if (c?.nodeType === 1 && !this.collapsed) out.push(...c.getClientRects()); }
      return $.use('rectList')(out);
    }
    getBoundingClientRect() {
      const l = [...this.getClientRects()], R = $.use('DOMRect');
      if (!l.length) return new R();
      const x = Math.min(...l.map((r) => r.left)), y = Math.min(...l.map((r) => r.top));
      return new R(x, y, Math.max(...l.map((r) => r.right)) - x, Math.max(...l.map((r) => r.bottom)) - y);
    }
  }
  [Range, Range.prototype].forEach((o) => ['START_TO_START', 'START_TO_END', 'END_TO_END', 'END_TO_START'].forEach((k, value) => Object.defineProperty(o, k, { value, enumerable: true })));

  // --- Selection ---
  let picked = null, back = false, told = false;
  const send = () => { if (picked) $.select(picked.startContainer, picked.startOffset, picked.endContainer, picked.endOffset, back); else $.select(); };
  const tell = () => { send(); if (!told) { told = true; $.task(() => { told = false; $.fire(document, 'Event', 'selectionchange'); }); } };
  const changed = (r) => { if (r === picked) tell(); if (named.size) renew(); };
  /** The selected range, together with what the user has selected in the meantime. */
  const at = () => {
    const s = $.selected();
    if (s) {
      const [a, i, b, j] = s;
      picked = a ? new Range() : null;
      back = !!a && order(a, i, b, j) > 0;
      if (a) if (back) set(picked, b, j, a, i); else set(picked, a, i, b, j);
    }
    return picked;
  };
  class Selection {
    constructor(key) { if (key !== $) throw new TypeError('Illegal constructor'); }
    get rangeCount() { return at() ? 1 : 0; }
    get isCollapsed() { return !at() || picked.collapsed; }
    get type() { return !at() ? 'None' : picked.collapsed ? 'Caret' : 'Range'; }
    get direction() { return !at() || picked.collapsed ? 'none' : back ? 'backward' : 'forward'; }
    get anchorNode() { return at() && (back ? picked.endContainer : picked.startContainer); }
    get anchorOffset() { return at() ? back ? picked.endOffset : picked.startOffset : 0; }
    get focusNode() { return at() && (back ? picked.startContainer : picked.endContainer); }
    get focusOffset() { return at() ? back ? picked.startOffset : picked.endOffset : 0; }
    get baseNode() { return this.anchorNode; }
    get baseOffset() { return this.anchorOffset; }
    get extentNode() { return this.focusNode; }
    get extentOffset() { return this.focusOffset; }
    getRangeAt(i) { if (i !== 0 || !at()) throw err(`${i} is not a valid index.`, 'IndexSizeError'); return picked; }
    addRange(r) { if (!at() && r.startContainer.isConnected) { picked = r; back = false; tell(); } }
    removeRange(r) { if (r !== at()) throw err('The given range isn\'t in document.', 'NotFoundError'); picked = null; tell(); }
    removeAllRanges() { if (at()) { picked = null; tell(); } }
    empty() { this.removeAllRanges(); }
    collapse(n, i = 0) {
      if (n === null) return this.removeAllRanges();
      const r = new Range();
      r.setStart(n, i);
      picked = r; back = false; tell();
    }
    setPosition(n, i) { this.collapse(n, i); }
    collapseToStart() { if (!at()) throw err('there is no selection.', 'InvalidStateError'); this.collapse(picked.startContainer, picked.startOffset); }
    collapseToEnd() { if (!at()) throw err('there is no selection.', 'InvalidStateError'); this.collapse(picked.endContainer, picked.endOffset); }
    extend(n, i = 0) { if (!at()) throw err('This Selection object doesn\'t have any Ranges.', 'InvalidStateError'); this.setBaseAndExtent(this.anchorNode, this.anchorOffset, n, i); }
    setBaseAndExtent(a, i, b, j) {
      i = check(a, i); j = check(b, j);
      const r = new Range(), turned = order(a, i, b, j) > 0;
      if (turned) set(r, b, j, a, i); else set(r, a, i, b, j);
      picked = r; back = turned; tell();
    }
    selectAllChildren(n) { this.setBaseAndExtent(n, 0, n, size(n)); }
    deleteFromDocument() { at()?.deleteContents(); }
    containsNode(n, part = false) { return !!at() && (part ? picked.intersectsNode(n) : picked.comparePoint(n, 0) === 0 && picked.comparePoint(n, size(n)) === 0); }
    modify(alter, way, unit) { $.use('modify')(alter, way, unit); }
    toString() { return at() ? $.selectedText() ?? `${picked}` : ''; }
  }

  // --- Highlight ---
  const named = new Map();
  let late = false;
  /** Many ranges are usually added one after another, so they go to the page together. */
  const renew = () => {
    if (late) return;
    late = true;
    queueMicrotask(() => {
      late = false;
      const out = [];
      for (const [name, h] of [...named].sort((a, b) => a[1].priority - b[1].priority)) for (const r of h) if (!r.collapsed) out.push(name, r.startContainer, r.startOffset, r.endContainer, r.endOffset);
      $.highlight(...out);
    });
  };
  class Highlight {
    #set = new Set(); #priority = 0; #type = 'highlight';
    constructor(...ranges) { ranges.forEach((r) => this.add(r)); }
    get type() { return this.#type; }
    set type(v) { if (['highlight', 'spelling-error', 'grammar-error'].includes(`${v}`)) this.#type = `${v}`; }
    get priority() { return this.#priority; }
    set priority(v) { this.#priority = v | 0; renew(); }
    get size() { return this.#set.size; }
    add(r) { if (!(r instanceof AbstractRange)) throw new TypeError("Failed to execute 'add' on 'Highlight': parameter 1 is not of type 'AbstractRange'."); this.#set.add(r); renew(); return this; }
    delete(r) { renew(); return this.#set.delete(r); }
    clear() { this.#set.clear(); renew(); }
    has(r) { return this.#set.has(r); }
    keys() { return this.#set.keys(); }
    values() { return this.#set.values(); }
    entries() { return this.#set.entries(); }
    forEach(f, self) { this.#set.forEach((r) => f.call(self, r, r, this)); }
    [Symbol.iterator]() { return this.#set.values(); }
  }
  class HighlightRegistry {
    constructor(key) { if (key !== $) throw new TypeError('Illegal constructor'); }
    get size() { return named.size; }
    set(name, h) { if (!(h instanceof Highlight)) throw new TypeError("Failed to execute 'set' on 'HighlightRegistry': parameter 2 is not of type 'Highlight'."); named.set(`${name}`, h); renew(); return this; }
    get(name) { return named.get(`${name}`); }
    delete(name) { renew(); return named.delete(`${name}`); }
    clear() { named.clear(); renew(); }
    has(name) { return named.has(`${name}`); }
    keys() { return named.keys(); }
    values() { return named.values(); }
    entries() { return named.entries(); }
    forEach(f, self) { named.forEach((h, name) => f.call(self, h, name, this)); }
    [Symbol.iterator]() { return named.entries(); }
  }

  // --- TreeWalker i NodeIterator ---
  const NodeFilter = function NodeFilter() { throw new TypeError('Illegal constructor'); };
  const names = ['ELEMENT', 'ATTRIBUTE', 'TEXT', 'CDATA_SECTION', 'ENTITY_REFERENCE', 'ENTITY', 'PROCESSING_INSTRUCTION', 'COMMENT', 'DOCUMENT', 'DOCUMENT_TYPE', 'DOCUMENT_FRAGMENT', 'NOTATION'];
  const constants = { FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3, SHOW_ALL: 0xFFFFFFFF };
  names.forEach((n, i) => { constants[`SHOW_${n}`] = 1 << i; });
  for (const [k, value] of Object.entries(constants)) Object.defineProperty(NodeFilter, k, { value, enumerable: true });
  class Walk {
    #root; #show; #filter; #busy = false;
    constructor(key, root, show, filter) {
      if (key !== $) throw new TypeError('Illegal constructor');
      this.#root = root; this.#show = show; this.#filter = filter ?? null;
    }
    get root() { return this.#root; }
    get whatToShow() { return this.#show; }
    get filter() { return this.#filter; }
    static test(w, n) {
      if (w.#busy) throw err('Filter function can\'t be recursive', 'InvalidStateError');
      if (!(w.#show >>> n.nodeType - 1 & 1)) return 3;
      const f = w.#filter;
      if (!f) return 1;
      w.#busy = true;
      try { return +(typeof f === 'function' ? f(n) : f.acceptNode(n)); } finally { w.#busy = false; }
    }
  }
  const { test } = Walk;
  delete Walk.test;
  const after = (n, root) => { while (n && n !== root) { if (n.nextSibling) return n.nextSibling; n = n.parentNode; } return null; };
  class TreeWalker extends Walk {
    #at;
    constructor(key, root, show, filter) { super(key, root, show, filter); this.#at = root; }
    get currentNode() { return this.#at; }
    set currentNode(n) { this.#at = node(n, 'currentNode'); }
    parentNode() {
      let n = this.#at;
      while (n && n !== this.root) { n = n.parentNode; if (n && test(this, n) === 1) return this.#at = n; }
      return null;
    }
    #child(first, next) {
      let n = this.#at[first];
      while (n) {
        const r = test(this, n);
        if (r === 1) return this.#at = n;
        if (r === 3 && n[first]) { n = n[first]; continue; }
        while (n) {
          if (n[next]) { n = n[next]; break; }
          n = n.parentNode;
          if (!n || n === this.root || n === this.#at) return null;
        }
      }
      return null;
    }
    firstChild() { return this.#child('firstChild', 'nextSibling'); }
    lastChild() { return this.#child('lastChild', 'previousSibling'); }
    #sibling(next, first) {
      let n = this.#at;
      if (n === this.root) return null;
      for (;;) {
        let s = n[next];
        while (s) {
          n = s;
          const r = test(this, n);
          if (r === 1) return this.#at = n;
          s = r === 2 || !n[first] ? n[next] : n[first];
        }
        n = n.parentNode;
        if (!n || n === this.root || test(this, n) === 1) return null;
      }
    }
    nextSibling() { return this.#sibling('nextSibling', 'firstChild'); }
    previousSibling() { return this.#sibling('previousSibling', 'lastChild'); }
    nextNode() {
      let n = this.#at, r = 1;
      for (;;) {
        while (r !== 2 && n.firstChild) { n = n.firstChild; r = test(this, n); if (r === 1) return this.#at = n; }
        n = after(n, this.root);
        if (!n) return null;
        r = test(this, n);
        if (r === 1) return this.#at = n;
      }
    }
    previousNode() {
      let n = this.#at;
      while (n !== this.root) {
        let s = n.previousSibling;
        while (s) {
          n = s;
          let r = test(this, n);
          while (r !== 2 && n.lastChild) { n = n.lastChild; r = test(this, n); }
          if (r === 1) return this.#at = n;
          s = n.previousSibling;
        }
        if (n === this.root || !n.parentNode) return null;
        n = n.parentNode;
        if (test(this, n) === 1) return this.#at = n;
      }
      return null;
    }
  }
  class NodeIterator extends Walk {
    #at; #before = true;
    constructor(key, root, show, filter) { super(key, root, show, filter); this.#at = root; watch(this); }
    static skip(it, gone) {
      if (!gone.contains(it.#at) || gone.contains(it.root)) return;
      if (it.#before) { const n = after(gone, it.root); if (n) { it.#at = n; return; } it.#before = false; }
      let p = gone.previousSibling;
      if (p) while (p.lastChild) p = p.lastChild;
      it.#at = p ?? gone.parentNode;
    }
    get referenceNode() { return this.#at; }
    get pointerBeforeReferenceNode() { return this.#before; }
    #go(forward) {
      let n = this.#at, before = this.#before;
      if (!this.root.contains(n)) n = this.root;
      for (;;) {
        if (forward) { if (before) before = false; else { n = n.firstChild ?? after(n, this.root); if (!n) return null; } }
        else if (!before) before = true;
        else {
          if (n === this.root) return null;
          let p = n.previousSibling;
          if (p) { while (p.lastChild) p = p.lastChild; n = p; } else n = n.parentNode;
        }
        if (test(this, n) === 1) break;
      }
      this.#at = n; this.#before = before;
      return n;
    }
    nextNode() { return this.#go(true); }
    previousNode() { return this.#go(false); }
    detach() {}
  }

  // Each of the two has the common attributes as its own.
  for (const C of [TreeWalker, NodeIterator]) {
    for (const k of ['root', 'whatToShow', 'filter']) Object.defineProperty(C.prototype, k, Object.getOwnPropertyDescriptor(Walk.prototype, k));
    Object.setPrototypeOf(C.prototype, Object.prototype);
  }
  const { skip } = NodeIterator;
  delete NodeIterator.skip;

  // --- DOMParser i XMLSerializer ---
  const kinds = ['text/html', 'text/xml', 'application/xml', 'application/xhtml+xml', 'image/svg+xml'];
  const entity = { lt: '<', gt: '>', amp: '&', quot: '"', apos: "'" };
  const plain = (s) => s.replace(/&(#x[0-9a-f]+|#\d+|\w+);/gi, (m, e) => {
    if (e[0] === '#') return String.fromCodePoint(e[1] === 'x' || e[1] === 'X' ? parseInt(e.slice(2), 16) : +e.slice(1));
    if (e in entity) return entity[e];
    throw new SyntaxError(`Entity '${e}' not defined`);
  });
  const parseXML = (src) => {
    const doc = document.implementation.createDocument(null, null);
    let at = doc;
    const spaces = [{ xml: 'http://www.w3.org/XML/1998/namespace', xmlns: 'http://www.w3.org/2000/xmlns/' }];
    const re = /<!--([^]*?)-->|<!\[CDATA\[([^]*?)\]\]>|<\?([^]*?)\?>|<!DOCTYPE\s+([^\s>[]+)[^>[]*(?:\[[^\]]*\])?[^>]*>|<\/([^\s>]+)\s*>|<([^\s/>!?][^\s/>]*)((?:\s+[^\s=>/]+\s*=\s*(?:"[^"<]*"|'[^'<]*'))*)\s*(\/?)>|([^<]+)|(<)/gi;
    for (const [m, comment, cdata, pi, doctype, close, open, attrs, empty, chars, bad] of src.replace(/^\uFEFF/, '').matchAll(re)) {
      if (bad) throw new SyntaxError('StartTag: invalid element name');
      if (comment !== undefined) at.append(doc.createComment(comment));
      else if (cdata !== undefined) at.append(doc.createCDATASection(cdata));
      else if (pi !== undefined) { const [, t, d = ''] = /^(\S+)\s*([^]*)$/.exec(pi); if (t.toLowerCase() !== 'xml') at.append(doc.createProcessingInstruction(t, d)); }
      else if (doctype !== undefined) {
        const q = [...m.matchAll(/"([^"]*)"|'([^']*)'/g)].map((x) => x[1] ?? x[2]);
        at.append(doc.implementation.createDocumentType(doctype, /PUBLIC/i.test(m) ? q[0] ?? '' : '', (/PUBLIC/i.test(m) ? q[1] : q[0]) ?? ''));
      } else if (close !== undefined) {
        if (at === doc || at.nodeName !== close) throw new SyntaxError(`Opening and ending tag mismatch: ${at.nodeName} and ${close}`);
        at = at.parentNode;
        spaces.pop();
      } else if (open !== undefined) {
        if (at === doc && doc.documentElement) throw new SyntaxError('Extra content at the end of the document');
        const list = [...attrs.matchAll(/([^\s=]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g)].map((a) => [a[1], plain(a[2] ?? a[3])]);
        // Only an element that names a space gets a list of its own, or looking one up would cost more with every level.
        const ns = list.some(([k]) => k.startsWith('xmlns')) ? Object.create(spaces.at(-1)) : spaces.at(-1);
        for (const [k, v] of list) if (k === 'xmlns') ns[''] = v; else if (k.startsWith('xmlns:')) ns[k.slice(6)] = v;
        const space = (n, d) => { const i = n.indexOf(':'); if (i < 0) return d; const p = n.slice(0, i); if (!(p in ns)) throw new SyntaxError(`Namespace prefix ${p} on ${n} is not defined`); return ns[p]; };
        const el = doc.createElementNS(space(open, ns[''] || null), open);
        for (const [k, v] of list) {
          if (el.hasAttribute(k)) throw new SyntaxError(`Attribute ${k} redefined`);
          el.setAttributeNS(k === 'xmlns' ? ns.xmlns : space(k, null), k, v);
        }
        at.append(el);
        if (!empty) { at = el; spaces.push(ns); }
      } else if (at === doc) { if (chars.trim()) throw new SyntaxError("Start tag expected, '<' not found"); } else at.append(plain(chars.replace(/\r\n?/g, '\n')));
    }
    if (at !== doc) throw new SyntaxError(`Premature end of data in tag ${at.nodeName}`);
    if (!doc.documentElement) throw new SyntaxError('Document is empty');
    return doc;
  };
  class DOMParser {
    parseFromString(src, type) {
      type = `${type}`;
      if (!kinds.includes(type)) throw new TypeError(`Failed to execute 'parseFromString' on 'DOMParser': The provided value '${type}' is not a valid enum value of type SupportedType.`);
      if (type === 'text/html') return $.parseHTML(`${src}`);
      try { return parseXML(`${src}`); } catch (e) {
        if (!(e instanceof SyntaxError)) throw e;
        const doc = document.implementation.createDocument('http://www.mozilla.org/newlayout/xml/parsererror.xml', 'parsererror');
        doc.documentElement.append(e.message);
        return doc;
      }
    }
  }
  class XMLSerializer { serializeToString(n) { return $.xml(node(n, 'serializeToString')); } }

  const show = (v) => v === undefined ? 0xFFFFFFFF : v >>> 0;
  $.brand(AbstractRange, StaticRange, Range, Selection, Highlight, HighlightRegistry, TreeWalker, NodeIterator, DOMParser, XMLSerializer);
  return {
    Range, StaticRange, Selection, Highlight, HighlightRegistry, highlights: new HighlightRegistry($), NodeFilter, TreeWalker, NodeIterator, DOMParser, XMLSerializer, moved, selection: new Selection($),
    createRange: (doc) => { const r = new Range(); set(r, doc, 0, doc, 0); return r; },
    createTreeWalker: (doc, root, what, f) => new TreeWalker($, node(root, 'createTreeWalker'), show(what), f),
    createNodeIterator: (doc, root, what, f) => new NodeIterator($, node(root, 'createNodeIterator'), show(what), f)
  };
})
