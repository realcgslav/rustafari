// XPath 1.0: `document.evaluate`, `XPathEvaluator`, `XPathExpression` and `XPathResult`.
// An expression is compiled once into functions of a context `[node, position, size]`. A value is a number, a text,
// a boolean or a list of nodes, which is always in the order of the document and without repetitions.
(function ($, window) {
  'use strict';
  const DOMException = $.use('DOMException');
  const bad = (msg) => { throw new DOMException(`Failed to execute 'evaluate' on 'Document': ${msg}`, 'SyntaxError'); };
  const HTML = 'http://www.w3.org/1999/xhtml';

  // --- Values ---
  const textOf = (n) => n.nodeType === 9 ? n.documentElement?.textContent ?? '' : n.nodeType === 2 ? n.value : n.textContent;
  const toText = (v) => Array.isArray(v) ? v.length ? textOf(v[0]) : '' : typeof v === 'number' ? numberText(v) : `${v}`;
  /** Numbers are written without an exponent. */
  const numberText = (n) => {
    const s = `${n || 0 * n}`, m = /^(-?)(\d)(?:\.(\d+))?e([+-]\d+)$/.exec(s);
    if (!m) return s;
    const digits = m[2] + (m[3] ?? ''), e = +m[4];
    return m[1] + (e < 0 ? '0.' + '0'.repeat(-e - 1) + digits : digits.padEnd(e + 1, '0'));
  };
  const toNumber = (v) => {
    if (typeof v === 'number') return v;
    if (typeof v === 'boolean') return +v;
    const s = trim(toText(v));
    return /^-?(\d+(\.\d*)?|\.\d+)$/.test(s) ? +s : NaN;
  };
  const toBool = (v) => Array.isArray(v) ? v.length > 0 : !!v;
  const trim = (s) => s.replace(/^[ \t\r\n]+|[ \t\r\n]+$/g, '');

  // --- The tree ---
  const parent = (n) => n.nodeType === 2 ? n.ownerElement : n.parentNode;
  const lies = (n) => n.nodeType !== 10;
  const next = (n, top) => { for (; n && n !== top; n = n.parentNode) if (n.nextSibling) return n.nextSibling; return null; };
  function* walk(top) { for (let n = top.firstChild; n; n = n.firstChild ?? next(n, top)) if (lies(n)) yield n; }
  const before = (n) => { let c = n.previousSibling; if (!c) return n.parentNode; while (c.lastChild) c = c.lastChild; return c; };
  /** Nodes along an axis, the nearest first. */
  const AXES = {
    *self(n) { yield n; },
    *child(n) { if (n.nodeType !== 2) for (let c = n.firstChild; c; c = c.nextSibling) if (lies(c)) yield c; },
    *parent(n) { if (parent(n)) yield parent(n); },
    *attribute(n) { if (n.nodeType === 1) for (const a of n.attributes) if (a.namespaceURI !== 'http://www.w3.org/2000/xmlns/') yield a; },
    *descendant(n) { if (n.nodeType !== 2) yield* walk(n); },
    *'descendant-or-self'(n) { yield n; if (n.nodeType !== 2) yield* walk(n); },
    *ancestor(n) { while ((n = parent(n))) yield n; },
    *'ancestor-or-self'(n) { for (; n; n = parent(n)) yield n; },
    *'following-sibling'(n) { if (n.nodeType !== 2) while ((n = n.nextSibling)) if (lies(n)) yield n; },
    *'preceding-sibling'(n) { if (n.nodeType !== 2) while ((n = n.previousSibling)) if (lies(n)) yield n; },
    *following(n) {
      n = n.nodeType === 2 ? n.ownerElement?.firstChild ?? next(n.ownerElement) : next(n);
      for (; n; n = n.firstChild ?? next(n)) if (lies(n)) yield n;
    },
    *preceding(n) {
      n = n.nodeType === 2 ? n.ownerElement : n;
      const above = new Set(AXES.ancestor(n));
      while (n && (n = before(n))) if (lies(n) && !above.has(n)) yield n;
    },
    *namespace() {}
  };
  const REVERSE = /^(ancestor|preceding|parent)/;
  const byPlace = (a, b) => {
    if (a === b) return 0;
    const x = a.nodeType === 2 ? a.ownerElement : a, y = b.nodeType === 2 ? b.ownerElement : b;
    if (x === y) {
      if (x === a || y === b) return x === a ? -1 : 1;
      for (const at of x.attributes) if (at === a || at === b) return at === a ? -1 : 1;
      return 0;
    }
    return x.compareDocumentPosition(y) & 4 ? -1 : 1;
  };
  const inOrder = (list) => [...new Set(list)].sort(byPlace);

  // --- Reading an expression ---
  const TOKEN = /\s*(?:("[^"]*"|'[^']*')|(\d+(?:\.\d*)?|\.\d+)|(\.\.|::|\/\/|!=|<=|>=|[()[\]@,|+\-=<>/.*$])|((?:[\p{L}_][\p{L}\p{N}\p{M}_.\-\u00B7]*)(?::(?!:)(?:\*|[\p{L}_][\p{L}\p{N}\p{M}_.\-\u00B7]*))?)|$)/uy;
  const tokens = (src) => {
    const out = [];
    for (TOKEN.lastIndex = 0; TOKEN.lastIndex < src.length;) {
      const m = TOKEN.exec(src);
      if (!m) bad(`The string '${src}' is not a valid XPath expression.`);
      if (m[1]) out.push({ text: m[1].slice(1, -1) });
      else if (m[2]) out.push({ number: +m[2] });
      else if (m[3]) out.push({ sign: m[3] });
      else if (m[4]) out.push({ name: m[4] });
      else break;
    }
    // A name or a star after something complete is an operator.
    out.forEach((t, i) => {
      const p = out[i - 1], ended = p && !p.operator && (p.sign ? /^(\)|\]|\.|\.\.|\*)$/.test(p.sign) : true);
      if (ended && (t.sign === '*' || /^(and|or|div|mod)$/.test(t.name ?? ''))) t.operator = t.sign ?? t.name;
      else if (/^(\/\/?|[|+\-=<>]|!=|<=|>=)$/.test(t.sign ?? '')) t.operator = t.sign;
    });
    return out;
  };

  const compile = (src, resolver) => {
    const list = tokens(src);
    let at = 0;
    const fail = () => bad(`The string '${src}' is not a valid XPath expression.`);
    const sees = (s) => list[at]?.sign === s;
    const take = (s) => sees(s) && !!++at;
    const need = (s) => { if (!take(s)) fail(); };
    const space = (prefix) => {
      const uri = typeof resolver === 'function' ? resolver(prefix) : resolver?.lookupNamespaceURI?.(prefix);
      if (uri === null || uri === undefined || uri === '') throw new DOMException(`Failed to execute 'evaluate' on 'Document': The string '${src}' contains unresolvable namespaces.`, 'NamespaceError');
      return `${uri}`;
    };

    /** Operators from the weakest, all of them binding to the left. */
    const LEVELS = [['or'], ['and'], ['=', '!='], ['<', '<=', '>', '>='], ['+', '-'], ['*', 'div', 'mod']];
    const binary = (level) => {
      if (level === LEVELS.length) return unary();
      let left = binary(level + 1);
      for (let op; (op = list[at]?.operator) && LEVELS[level].includes(op);) {
        at++;
        const a = left, b = binary(level + 1), f = OPERATORS[op];
        left = op === 'or' ? (c) => toBool(a(c)) || toBool(b(c)) : op === 'and' ? (c) => toBool(a(c)) && toBool(b(c)) : (c) => f(a(c), b(c));
      }
      return left;
    };
    const unary = () => {
      let minus = 0;
      while (take('-')) minus++;
      const e = union();
      return minus ? (c) => (minus % 2 ? -1 : 1) * toNumber(e(c)) : e;
    };
    const nodes = (e) => (c) => { const v = e(c); if (!Array.isArray(v)) throw new TypeError("Failed to execute 'evaluate' on 'Document': The expression does not give a list of nodes."); return v; };
    const union = () => {
      let left = path();
      while (take('|')) { const a = nodes(left), b = nodes(path()); left = (c) => inOrder([...a(c), ...b(c)]); }
      return left;
    };
    const path = () => {
      const t = list[at], after = list[at + 1]?.sign;
      const call = t?.name && after === '(' && !/^(node|text|comment|processing-instruction)$/.test(t.name);
      if (t && (t.text !== undefined || t.number !== undefined || t.sign === '(' || call)) {
        let e = primary();
        if (sees('[')) { const base = nodes(e), all = predicates(); e = (c) => filter(base(c), all); }
        return sees('/') || sees('//') ? steps(nodes(e)) : e;
      }
      if (sees('/') && !startsStep(list[at + 1])) { at++; return ([n]) => [top(n)]; }
      return sees('/') || sees('//') ? steps(([n]) => [top(n)]) : steps(([n]) => [n], step());
    };
    const top = (n) => { let r = n; while (parent(r)) r = parent(r); return r; };
    const startsStep = (t) => !!t && !t.operator && (t.name !== undefined || /^(\.|\.\.|@|\*)$/.test(t.sign ?? ''));
    const steps = (from, first) => {
      const all = first ? [first] : [];
      for (;;) {
        if (take('//')) {
          const s = step();
          // `//a` without conditions doesn't depend on whose child the element is.
          if (s.axis === 'child' && !s.conditions.length) all.push({ ...s, axis: 'descendant' });
          else all.push({ axis: 'descendant-or-self', test: () => true, conditions: [] }, s);
        } else if (take('/')) all.push(step());
        else break;
      }
      return (c) => all.reduce(advance, from(c));
    };
    const advance = (list, { axis, test, conditions }) => {
      const found = [];
      for (const n of list) found.push(...filter([...AXES[axis](n)].filter(test), conditions));
      return list.length > 1 ? inOrder(found) : REVERSE.test(axis) ? found.reverse() : found;
    };
    const filter = (list, conditions) => conditions.reduce((l, cond) => l.filter((n, i) => { const v = cond([n, i + 1, l.length]); return typeof v === 'number' ? v === i + 1 : toBool(v); }), list);
    const predicates = () => { const all = []; while (take('[')) { all.push(binary(0)); need(']'); } return all; };
    const step = () => {
      if (take('.')) return { axis: 'self', test: () => true, conditions: [] };
      if (take('..')) return { axis: 'parent', test: () => true, conditions: [] };
      let axis = 'child';
      if (take('@')) axis = 'attribute';
      else if (list[at + 1]?.sign === '::') { axis = list[at].name; at += 2; if (!Object.hasOwn(AXES, axis ?? '')) fail(); }
      const test = nodeTest(axis);
      return { axis, test, conditions: predicates() };
    };
    const nodeTest = (axis) => {
      const kind = axis === 'attribute' ? 2 : 1, t = list[at++];
      if (t?.sign === '*') return (n) => n.nodeType === kind;
      if (t?.name === undefined) fail();
      if (take('(')) {
        const target = t.name === 'processing-instruction' ? list[at]?.text : undefined;
        if (target !== undefined) at++;
        need(')');
        switch (t.name) {
          case 'node': return () => true;
          case 'text': return (n) => n.nodeType === 3 || n.nodeType === 4;
          case 'comment': return (n) => n.nodeType === 8;
          case 'processing-instruction': return (n) => n.nodeType === 7 && (target === undefined || n.target === target);
        }
        fail();
      }
      const [prefix, local] = t.name.includes(':') ? t.name.split(':') : [null, t.name], uri = prefix === null ? null : space(prefix), low = local.toLowerCase();
      return (n) => {
        if (n.nodeType !== kind) return false;
        if (prefix !== null) return n.namespaceURI === uri && (local === '*' || n.localName === local);
        // In HTML documents names have no namespace and their case doesn't matter.
        const el = kind === 2 ? n.ownerElement : n;
        if (el?.namespaceURI === HTML && el.ownerDocument.contentType === 'text/html') return n.localName === low && (kind === 1 || n.namespaceURI === null);
        return n.localName === local && n.namespaceURI === null;
      };
    };
    const primary = () => {
      const t = list[at++];
      if (t.text !== undefined) return () => t.text;
      if (t.number !== undefined) return () => t.number;
      if (t.sign === '(') { const e = binary(0); need(')'); return e; }
      need('(');
      const args = [];
      if (!sees(')')) do args.push(binary(0)); while (take(','));
      need(')');
      const [least, most, f] = Object.hasOwn(FUNCTIONS, t.name) ? FUNCTIONS[t.name] : fail();
      if (args.length < least || args.length > most) fail();
      return (c) => f(c, ...args.map((a) => a(c)));
    };

    if (!list.length) fail();
    const whole = binary(0);
    if (at < list.length) fail();
    return whole;
  };

  // --- Operators and functions ---
  /** Compares as the specification says: a list of nodes fits when any of its nodes does. */
  const compare = (a, b, f, equality) => {
    if (Array.isArray(a) && Array.isArray(b)) { const y = b.map(textOf); return a.some((n) => { const x = textOf(n); return y.some((t) => equality ? f(x, t) : f(toNumber(x), toNumber(t))); }); }
    if (Array.isArray(b)) return compare(b, a, (x, y) => f(y, x), equality);
    if (Array.isArray(a)) {
      if (typeof b === 'boolean') return equality ? f(toBool(a), b) : f(+toBool(a), +b);
      return a.some((n) => typeof b === 'string' && equality ? f(textOf(n), b) : f(toNumber(textOf(n)), toNumber(b)));
    }
    if (!equality) return f(toNumber(a), toNumber(b));
    if (typeof a === 'boolean' || typeof b === 'boolean') return f(toBool(a), toBool(b));
    if (typeof a === 'number' || typeof b === 'number') return f(toNumber(a), toNumber(b));
    return f(a, b);
  };
  const OPERATORS = {
    '=': (a, b) => compare(a, b, (x, y) => x === y, true),
    '!=': (a, b) => compare(a, b, (x, y) => x !== y, true),
    '<': (a, b) => compare(a, b, (x, y) => x < y),
    '<=': (a, b) => compare(a, b, (x, y) => x <= y),
    '>': (a, b) => compare(a, b, (x, y) => x > y),
    '>=': (a, b) => compare(a, b, (x, y) => x >= y),
    '+': (a, b) => toNumber(a) + toNumber(b),
    '-': (a, b) => toNumber(a) - toNumber(b),
    '*': (a, b) => toNumber(a) * toNumber(b),
    div: (a, b) => toNumber(a) / toNumber(b),
    mod: (a, b) => toNumber(a) % toNumber(b)
  };
  const list = (v) => { if (!Array.isArray(v)) throw new TypeError("Failed to execute 'evaluate' on 'Document': The function needs a list of nodes."); return v; };
  const named = (f) => (c, v = [c[0]]) => { const [n] = list(v); return n ? f(n) : ''; };
  const round = (n) => Math.round(n);
  /** The fewest and the most arguments, and what the function does. */
  const FUNCTIONS = {
    last: [0, 0, (c) => c[2]],
    position: [0, 0, (c) => c[1]],
    count: [1, 1, (c, v) => list(v).length],
    id: [1, 1, (c, v) => {
      const doc = c[0].nodeType === 9 ? c[0] : c[0].ownerDocument, names = (Array.isArray(v) ? v.map(textOf) : [toText(v)]).join(' ').split(/[ \t\r\n]+/);
      return inOrder(names.map((n) => n && doc.getElementById(n)).filter(Boolean));
    }],
    'local-name': [0, 1, named((n) => n.localName ?? n.target ?? '')],
    'namespace-uri': [0, 1, named((n) => n.namespaceURI ?? '')],
    name: [0, 1, named((n) => n.nodeType === 1 ? n.prefix ? `${n.prefix}:${n.localName}` : n.localName : n.nodeType === 2 ? n.name : n.target ?? '')],
    string: [0, 1, (c, v = [c[0]]) => toText(v)],
    concat: [2, Infinity, (c, ...all) => all.map(toText).join('')],
    'starts-with': [2, 2, (c, a, b) => toText(a).startsWith(toText(b))],
    contains: [2, 2, (c, a, b) => toText(a).includes(toText(b))],
    'substring-before': [2, 2, (c, a, b) => { a = toText(a); const i = a.indexOf(toText(b)); return i < 0 ? '' : a.slice(0, i); }],
    'substring-after': [2, 2, (c, a, b) => { a = toText(a); b = toText(b); const i = a.indexOf(b); return i < 0 ? '' : a.slice(i + b.length); }],
    substring: [2, 3, (c, s, from, many) => {
      const a = round(toNumber(from)), z = many === undefined ? Infinity : a + round(toNumber(many));
      return [...toText(s)].filter((_, i) => i + 1 >= a && i + 1 < z).join('');
    }],
    'string-length': [0, 1, (c, v = [c[0]]) => [...toText(v)].length],
    'normalize-space': [0, 1, (c, v = [c[0]]) => trim(toText(v)).replace(/[ \t\r\n]+/g, ' ')],
    translate: [3, 3, (c, s, from, to) => {
      const a = [...toText(from)], b = [...toText(to)];
      return [...toText(s)].map((x) => { const i = a.indexOf(x); return i < 0 ? x : b[i] ?? ''; }).join('');
    }],
    boolean: [1, 1, (c, v) => toBool(v)],
    not: [1, 1, (c, v) => !toBool(v)],
    true: [0, 0, () => true],
    false: [0, 0, () => false],
    lang: [1, 1, (c, v) => {
      const want = toText(v).toLowerCase();
      for (const n of AXES['ancestor-or-self'](c[0])) {
        const l = n.nodeType === 1 ? n.getAttribute('xml:lang') ?? n.getAttribute('lang') : null;
        if (l !== null) return l.toLowerCase() === want || l.toLowerCase().startsWith(`${want}-`);
      }
      return false;
    }],
    number: [0, 1, (c, v = [c[0]]) => toNumber(v)],
    sum: [1, 1, (c, v) => list(v).reduce((s, n) => s + toNumber(textOf(n)), 0)],
    floor: [1, 1, (c, v) => Math.floor(toNumber(v))],
    ceiling: [1, 1, (c, v) => Math.ceil(toNumber(v))],
    round: [1, 1, (c, v) => round(toNumber(v))]
  };

  // --- For pages ---
  const [ANY, NUMBER, STRING, BOOLEAN, , ORDERED_ITERATOR, UNORDERED_SNAPSHOT, , ANY_UNORDERED, FIRST] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
  const type = (ok, msg) => { if (!ok) throw new TypeError(msg); };
  class XPathResult {
    #type; #value; #at = 0; #edits;
    constructor(key, kind, value) {
      if (key !== $) throw new TypeError('Illegal constructor');
      const nodes = Array.isArray(value);
      if (kind === ANY) kind = nodes ? 4 : typeof value === 'number' ? NUMBER : typeof value === 'string' ? STRING : BOOLEAN;
      type(kind <= BOOLEAN || nodes, "Failed to execute 'evaluate' on 'Document': The result is not a node set, and therefore cannot be converted to the desired type.");
      this.#type = kind;
      this.#value = kind === NUMBER ? toNumber(value) : kind === STRING ? toText(value) : kind === BOOLEAN ? toBool(value) : value;
      this.#edits = this.#iterates ? $.edits() : 0;
    }
    get #iterates() { return this.#type === 4 || this.#type === ORDERED_ITERATOR; }
    get #changed() { return this.#iterates && this.#edits !== $.edits(); }
    get resultType() { return this.#type; }
    get numberValue() { type(this.#type === NUMBER, 'The result type is not a number.'); return this.#value; }
    get stringValue() { type(this.#type === STRING, 'The result type is not a string.'); return this.#value; }
    get booleanValue() { type(this.#type === BOOLEAN, 'The result type is not a boolean.'); return this.#value; }
    get singleNodeValue() { type(this.#type === ANY_UNORDERED || this.#type === FIRST, 'The result type is not a single node.'); return this.#value[0] ?? null; }
    get invalidIteratorState() { return this.#changed; }
    get snapshotLength() { type(this.#type === UNORDERED_SNAPSHOT || this.#type === 7, 'The result type is not a snapshot.'); return this.#value.length; }
    iterateNext() {
      type(this.#iterates, 'The result type is not an iterator.');
      if (this.#changed) throw new DOMException('The document has mutated since the result was returned.', 'InvalidStateError');
      return this.#value[this.#at++] ?? null;
    }
    snapshotItem(i) { type(this.#type === UNORDERED_SNAPSHOT || this.#type === 7, 'The result type is not a snapshot.'); return this.#value[i >>> 0] ?? null; }
  }
  ['ANY_TYPE', 'NUMBER_TYPE', 'STRING_TYPE', 'BOOLEAN_TYPE', 'UNORDERED_NODE_ITERATOR_TYPE', 'ORDERED_NODE_ITERATOR_TYPE', 'UNORDERED_NODE_SNAPSHOT_TYPE', 'ORDERED_NODE_SNAPSHOT_TYPE', 'ANY_UNORDERED_NODE_TYPE', 'FIRST_ORDERED_NODE_TYPE']
    .forEach((k, value) => { for (const o of [XPathResult, XPathResult.prototype]) Object.defineProperty(o, k, { value, enumerable: true }); });

  const context = (n) => {
    type($.isNode(n), "Failed to execute 'evaluate' on 'Document': parameter 2 is not of type 'Node'.");
    if (n.nodeType === 10 || n.nodeType === 11) throw new DOMException(`Failed to execute 'evaluate' on 'Document': The node provided is '${n.nodeName}', which is not a valid context node type.`, 'NotSupportedError');
    return [n, 1, 1];
  };
  class XPathExpression {
    #run;
    constructor(key, run) { if (key !== $) throw new TypeError('Illegal constructor'); this.#run = run; }
    evaluate(node, kind = ANY, result = null) { return new XPathResult($, kind & 65535, this.#run(context(node))); }
  }
  // Scripts ask the same question many times, so the last expressions without prefixes stay compiled.
  const ready = new Map();
  const prepare = (src, resolver) => {
    src = `${src}`;
    const old = ready.get(src);
    if (old) return old;
    const run = compile(src, resolver);
    if (!/[\w*]:[\w*]/.test(src)) {
      if (ready.size > 200) ready.clear();
      ready.set(src, run);
    }
    return run;
  };
  const evaluate = (src, node, resolver, kind = ANY) => new XPathResult($, kind & 65535, prepare(src, resolver)(context(node)));
  class XPathEvaluator {
    createExpression(src, resolver = null) { return new XPathExpression($, prepare(src, resolver)); }
    createNSResolver(node) { return node; }
    evaluate(src, node, resolver = null, kind = ANY, result = null) { return evaluate(src, node, resolver, kind); }
  }
  $.brand(XPathResult, XPathExpression, XPathEvaluator);
  return { XPathResult, XPathExpression, XPathEvaluator, xpathEvaluate: (doc, ...a) => evaluate(...a), xpathExpression: (doc, src, resolver) => new XPathExpression($, prepare(src, resolver)) };
})
