// Writing in elements with `contenteditable`, moving the caret in them, and the events of the clipboard.
// The engine draws the caret and says where places are; everything else happens on the tree, through a `Range`,
// because rich editors listen to `beforeinput` and watch the tree.
(function ($, window) {
  'use strict';
  const isText = (n) => n.nodeType === 3;
  const size = (n) => isText(n) ? n.data.length : n.childNodes.length;
  const index = (n) => { let i = 0; while ((n = n.previousSibling)) i++; return i; };
  const SOLID = 'br,img,input,hr,textarea,select,button,video,audio,iframe,object,svg,canvas,[contenteditable="false"]';
  /** An element which the caret passes as a whole. */
  const solid = (n) => n.nodeType !== 1 || n.matches(SOLID);
  const isBr = (n) => n?.nodeName === 'BR';
  const isBlock = (n) => n.nodeType === 1 && !isBr(n) && !/^(inline|none|contents|ruby)/.test(getComputedStyle(n).display);
  const empty = (n) => !n.textContent && !n.querySelector(SOLID);
  /** The nearest block around a node, at most the whole host. */
  const block = (host, n) => { while (n !== host && !isBlock(n)) n = n.parentNode; return n; };
  /** The child of `p` which holds `n`. */
  const child = (p, n) => { while (n.parentNode !== p) n = n.parentNode; return n; };
  /** A `<br>` that only keeps the height of an empty last line. */
  const filler = (n) => {
    if (!isBr(n)) return false;
    for (; ; n = n.parentNode) {
      for (let m = n.nextSibling; m; m = m.nextSibling) if (isText(m) ? m.data : m.nodeType === 1) return isBlock(m);
      if (!n.parentNode || isBlock(n.parentNode)) return true;
    }
  };
  /** The element in which one writes: the outermost editable one around the node. */
  const hostOf = (n) => {
    let host = null;
    for (let el = n?.nodeType === 1 ? n : n?.parentElement; el; el = el.parentElement) {
      const v = el.getAttribute('contenteditable');
      if (v === null) continue;
      if (v.toLowerCase() === 'false') break;
      host = el;
    }
    return host;
  };

  // --- Places: [node, offset] ---

  /** The same place as deep in the tree as possible, in a text if there is one. */
  const deep = ([n, i]) => {
    while (!isText(n)) {
      const c = n.childNodes[i], before = n.childNodes[i - 1];
      if (c && isText(c)) return [c, 0];
      if (c && !solid(c)) [n, i] = [c, 0];
      else if (before && isText(before)) return [before, size(before)];
      else if (!c && before && !solid(before)) [n, i] = [before, size(before)];
      else if (!c && filler(before)) return [n, i - 1];
      else break;
    }
    return [n, i];
  };
  const MARK = /^[\p{M}\u200D\u{1F3FB}-\u{1F3FF}]/u;
  /** The offset one character further. What makes a single sign together stays together. */
  const letter = (s, i, by) => {
    const pair = (k) => /^[\uD800-\uDBFF][\uDC00-\uDFFF]/.test(s.slice(k, k + 2));
    do i = by < 0 ? i - (i > 1 && pair(i - 2) ? 2 : 1) : i + (pair(i) ? 2 : 1);
    while (i > 0 && i < s.length && (MARK.test(s.slice(i, i + 2)) || s[i - 1] === '\u200D'));
    return i;
  };
  /** The next place in the tree, even one that looks the same. */
  const beside = (host, [n, i], by) => {
    if (isText(n)) {
      if (by < 0 ? i > 0 : i < size(n)) return [n, letter(n.data, i, by)];
      [n, i] = [n.parentNode, index(n) + (by > 0)];
    }
    for (; ;) {
      const c = n.childNodes[by < 0 ? i - 1 : i];
      if (!c) {
        if (n === host) return null;
        [n, i] = [n.parentNode, index(n) + (by > 0)];
      } else if (isText(c) && c.data) return [c, by < 0 ? size(c) : 0];
      else if (c.nodeType !== 1) i += by;
      else if (solid(c)) return [n, i + by];
      else {
        [n, i] = [c, by < 0 ? size(c) : 0];
        if (!c.childNodes.length) return [n, i];
      }
    }
  };
  /** The next place where the caret stands somewhere else. */
  const step = (host, from, by) => {
    const here = $.caretBox(...from);
    for (let p = beside(host, from, by); p; p = beside(host, p, by)) {
      const box = $.caretBox(...p);
      // Without a picture there is nothing to compare.
      if (!here || box && (Math.abs(box[0] - here[0]) > 0.01 || Math.abs(box[1] - here[1]) > 0.01)) return p;
    }
    return null;
  };
  /** What the caret passed on its way, a line feed when it went to another line or block. */
  const between = (a, b, by) => {
    const same = a[0] === b[0], t = isText(b[0]) ? b[0].data : '';
    return (by < 0 ? t.slice(b[1], same ? a[1] : undefined) : t.slice(same ? a[1] : 0, b[1])) || '\n';
  };
  /** One character further, or one word: backwards to its start, forwards to the start of the next one. */
  const go = (host, from, by, word) => {
    const inWord = (a, b) => /[\p{L}\p{N}\p{M}_]/u.test(between(a, b, by));
    let p = step(host, from, by);
    if (!word || !p || between(from, p, by) === '\n') return p;
    let turn = by < 0 ? inWord(from, p) : !inWord(from, p);
    for (let q; (q = step(host, p, by)) && between(p, q, by) !== '\n'; p = q) {
      const passed = by < 0 ? inWord(p, q) : !inWord(p, q);
      if (turn && !passed) break;
      turn ||= passed;
    }
    return p;
  };

  let column = null;
  const move = (host, where, extend, far) => {
    const s = getSelection(), from = [s.focusNode, s.focusOffset], r = s.getRangeAt(0);
    const by = where === 'left' || where === 'up' || where === 'start' ? -1 : 1;
    let to = null;
    const edge = () => deep(by < 0 ? [host, 0] : [host, size(host)]);
    if (where === 'left' || where === 'right') {
      if (!s.isCollapsed && !extend) to = by < 0 ? [r.startContainer, r.startOffset] : [r.endContainer, r.endOffset];
      else to = go(host, from, by, far);
    } else if (where === 'up' || where === 'down') {
      const box = $.caretBox(...from);
      if (box) {
        const [x, y, h] = box, at = column?.[0] === from[0] && column[1] === from[1] ? column[2] : x;
        for (let k = 1; k < 8 && !to; k++) {
          const p = $.placeAt(host, at, by < 0 ? y - k * h / 2 : y + h + k * h / 2), b = p && $.caretBox(...p);
          if (b && (b[1] - y) * by > h / 4) to = p;
        }
        to ??= edge();
        column = [...to, at];
      }
    } else if (far) to = edge();
    else {
      const box = $.caretBox(...from);
      if (box) to = $.placeAt(host, by * 1e6, box[1] + box[2] / 2);
    }
    if (!to) return;
    if (extend) s.extend(...to); else s.collapse(...to);
  };

  // --- Changes ---

  /** An empty block gets a `<br>`, without which it would have no height. */
  const fill = (b) => {
    if (!empty(b)) return;
    let n = b;
    while (n.lastElementChild && !solid(n.lastElementChild)) n = n.lastElementChild;
    n.append(document.createElement('br'));
  };
  /** Moves what follows the place in block `b` to the end of block `a`. */
  const join = (host, a, b, [n, i]) => {
    if (isBr(a.lastChild) && filler(a.lastChild)) a.lastChild.remove();
    if (a !== host && empty(a) && !a.contains(b)) return a.remove();
    const at = a.contains(b) ? child(a, b) : null;
    let c = n === b ? b.childNodes[i] : child(b, n);
    while (c && !isBlock(c)) {
      const next = c.nextSibling;
      if (filler(c) && !empty(a)) c.remove(); else a.insertBefore(c, at);
      c = next;
    }
    for (let p = b; p !== host && !p.contains(a) && empty(p);) { const up = p.parentNode; p.remove(); p = up; }
  };
  const remove = (host, r) => {
    if (r.collapsed) return;
    const [a, b] = [block(host, r.startContainer), block(host, r.endContainer)];
    let start = [r.startContainer, r.startOffset];
    const end = r.endContainer, after = document.createRange();
    after.setStart(end, r.endOffset);
    r.deleteContents();
    if (a !== b && a.isConnected && b.isConnected) {
      const joint = deep([after.startContainer, after.startOffset]);
      join(host, a, b, joint);
      if (!a.isConnected) start = joint;
    }
    // Empty shells of what was here, such as `<b></b>`.
    const bare = (n) => n !== host && n.isConnected && (isText(n) ? !n.data : !isBlock(n) && !solid(n) && empty(n));
    for (let n = end; n !== start[0] && !n.contains(start[0]) && bare(n);) { const up = n.parentNode; n.remove(); n = up; }
    while (bare(start[0])) {
      const n = start[0];
      start = [n.parentNode, index(n)];
      n.remove();
    }
    const home = block(host, start[0]);
    fill(home);
    start = deep(start);
    keep(start);
    getSelection().collapse(...start);
  };

  const collapses = (n) => !/pre|break-spaces/.test(getComputedStyle(isText(n) ? n.parentElement : n).whiteSpace);
  /** Spaces that would vanish at the edge of a line, or next to another one, become ones that don't. */
  const keep = ([n, i], edge) => {
    if (!isText(n) || !collapses(n)) return;
    const a = n.data[i - 1], b = n.data[i];
    if (a === ' ' && (edge || b === undefined || b === ' ')) n.replaceData(i - 1, 1, '\u00A0');
    if (b === ' ' && (edge || i === 0)) n.replaceData(i, 1, '\u00A0');
  };
  const caret = () => { const s = getSelection(); return deep([s.focusNode, s.focusOffset]); };
  const put = (text) => {
    const [n, i] = caret(), s = getSelection();
    const loose = collapses(n);
    // A space next to another one or at the edge would vanish, so it is written as one that doesn't.
    if (loose) text = text.replace(/  /g, ' \u00A0');
    if (!isText(n)) {
      const t = document.createTextNode(loose ? text.replace(/^ | $/g, '\u00A0') : text), c = n.childNodes[i] ?? null;
      if (filler(c)) c.replaceWith(t); else n.insertBefore(t, c);
      return s.collapse(t, t.length);
    }
    const before = n.data[i - 1], after = n.data[i];
    if (loose && text[0] === ' ' && (i === 0 || /\s/.test(before))) text = '\u00A0' + text.slice(1);
    if (loose && text.at(-1) === ' ' && (after === undefined || /\s/.test(after))) text = text.slice(0, -1) + '\u00A0';
    if (loose && before === '\u00A0' && /^\S/.test(text) && i > 1 && /\S/.test(n.data[i - 2])) n.replaceData(i - 1, 1, ' ' + text);
    else n.insertData(i, text);
    s.collapse(n, i + text.length);
  };
  const line = () => {
    let [n, i] = caret();
    keep([n, i], true);
    const br = document.createElement('br');
    if (isText(n)) {
      const c = i === 0 ? n : i < n.length ? n.splitText(i) : n.nextSibling;
      [n, i] = [n.parentNode, c ? index(c) : size(n.parentNode)];
    }
    n.insertBefore(br, n.childNodes[i] ?? null);
    // A line break at the very end needs another one to be seen.
    if (filler(br)) br.after(document.createElement('br'));
    getSelection().collapse(n, index(br) + 1);
  };
  const paragraph = (host) => {
    const [n, i] = caret(), b = block(host, n), r = document.createRange();
    if (host.getAttribute('contenteditable') === 'plaintext-only') return line();
    keep([n, i], true);
    // Enter in an empty item leaves the list.
    if (b.localName === 'li' && b.parentNode !== host && !b.textContent && !b.querySelector(SOLID.replace('br,', ''))) {
      const list = b.parentNode, out = document.createElement(list.parentNode.localName === 'ul' || list.parentNode.localName === 'ol' ? 'li' : 'div');
      if (b.nextElementSibling) {
        const rest = list.cloneNode(false);
        while (b.nextSibling) rest.append(b.nextSibling);
        list.after(rest);
      }
      list.after(out);
      b.remove();
      if (empty(list)) list.remove();
      fill(out);
      return getSelection().collapse(...deep([out, 0]));
    }
    let next;
    if (b === host) {
      // Text right in the host: what stands behind the caret gets a paragraph, and the rest one too if there is nothing in it.
      let last = n === host ? host.childNodes[i] : child(host, n), first = last;
      while (last?.nextSibling && !isBlock(last.nextSibling) && !isBr(last)) last = last.nextSibling;
      next = document.createElement('div');
      r.setStart(n, i);
      if (last) r.setEndAfter(last);
      next.append(r.extractContents());
      next.normalize();
      if (isBr(next.lastChild) && next.childNodes.length > 1) next.lastChild.remove();
      const at = first?.isConnected ? first.nextSibling : host.childNodes[i] ?? null;
      host.insertBefore(next, at);
      if (isText(n) && !n.data) n.remove();
      if (!next.previousSibling) {
        const lead = document.createElement('div');
        next.before(lead);
        fill(lead);
      }
    } else {
      r.setStart(n, i);
      r.setEnd(b, size(b));
      const tail = r.extractContents(), bare = !tail.textContent && !tail.querySelector('img,[contenteditable="false"]');
      next = bare && /^h[1-6]$/.test(b.localName) ? document.createElement('div') : b.cloneNode(false);
      next.removeAttribute('id');
      next.append(tail);
      next.normalize();
      b.after(next);
      if (isText(n) && !n.data) n.remove();
      fill(b);
    }
    fill(next);
    getSelection().collapse(...deep([next, 0]));
  };
  const paste = (host, text) => {
    const lines = text.replace(/\r\n?/g, '\n').split('\n');
    lines.forEach((l, i) => { if (i) paragraph(host); if (l) put(l); });
  };
  const insertHTML = (html) => {
    const s = getSelection(), r = s.getRangeAt(0), f = r.createContextualFragment(html), last = f.lastChild;
    r.insertNode(f);
    if (last) s.collapse(last.parentNode, index(last) + 1);
  };

  // --- Bold, italic and lines at the text ---

  const lineOf = (n, name) => { for (let el = n; el?.nodeType === 1; el = el.parentElement) if (getComputedStyle(el).textDecorationLine.includes(name)) return true; return false; };
  /** Tag to write, elements that mean the same, the style they set, its plain value, and whether an element looks so. */
  const LOOKS = {
    formatBold: ['b', 'b,strong', 'font-weight', 'normal', (el) => +getComputedStyle(el).fontWeight >= 600],
    formatItalic: ['i', 'i,em', 'font-style', 'normal', (el) => getComputedStyle(el).fontStyle !== 'normal'],
    formatUnderline: ['u', 'u,ins', 'text-decoration', '', (el) => lineOf(el, 'underline'), 'underline'],
    formatStrikeThrough: ['s', 's,strike,del', 'text-decoration', '', (el) => lineOf(el, 'line-through'), 'line-through'],
  };
  /** What was chosen with nothing marked: it waits for the next text written in the same place. */
  let waiting = null;
  const waits = () => { const s = getSelection(); return waiting && s.isCollapsed && s.focusNode === waiting.node && s.focusOffset === waiting.offset ? waiting.looks : null; };
  /** The texts in a range that have something to show. With `cut`, those at its ends are divided there. */
  const textsIn = (host, r, cut) => {
    let { startContainer: a, startOffset: i, endContainer: b, endOffset: j } = r;
    if (cut && isText(b) && j > 0 && j < b.length) b.splitText(j);
    if (cut && isText(a) && i > 0 && i < a.length) { const next = a.splitText(i); if (b === a) [b, j] = [next, j - i]; [a, i] = [next, 0]; }
    const whole = document.createRange(), out = [], walk = document.createTreeWalker(host, NodeFilter.SHOW_TEXT);
    whole.setStart(a, i);
    whole.setEnd(b, j);
    if (a.nodeType === 1 || b.nodeType === 1 || a !== b) walk.currentNode = a; else return a.data && j > i ? [a] : [];
    for (let n = isText(a) ? a : walk.nextNode(); n; n = walk.nextNode()) {
      if (whole.comparePoint(n, 0) > 0) break;
      const from = n === a ? i : 0, to = n === b ? j : n.length;
      if (to <= from || !whole.intersectsNode(n) || !n.parentElement.isContentEditable) continue;
      if (/\S/.test(n.data) || !collapses(n) || ![...n.parentNode.children].some(isBlock)) out.push(n);
    }
    return out;
  };
  const looks = (host, kind, texts) => texts.length > 0 && texts.every((t) => LOOKS[kind][4](t.parentElement));
  /** Gives a look to whole texts, or takes it away. */
  const paint = (host, kind, texts, on) => {
    const [tag, same, prop, plain, has, value] = LOOKS[kind];
    const wrap = (t, make) => {
      const before = t.previousSibling;
      if (before && made.has(before)) return before.append(t);
      const el = make();
      made.add(el);
      t.replaceWith(el);
      el.append(t);
    };
    const made = new Set();
    if (on) return texts.forEach((t) => has(t.parentElement) || wrap(t, () => document.createElement(tag)));
    const chosen = new Set(texts), done = new Set(), first = texts[0], last = texts.at(-1);
    for (const t of texts) for (let el = t.parentElement, up; el !== host && !done.has(el); el = up) {
      up = el.parentElement;
      done.add(el);
      const styled = el.style[prop] && (!value || el.style[prop].includes(value));
      if (!el.matches(same) && !styled) continue;
      // What stands before and after the chosen texts keeps the look, in copies of the element.
      const r = document.createRange(), part = (put) => { const f = r.extractContents(); if (f.textContent || f.querySelector(SOLID)) put.call(el, f); };
      if (el.contains(last)) { r.setStartAfter(last); r.setEndAfter(el); part(el.after); }
      if (el.contains(first)) { r.setStartBefore(el); r.setEndBefore(first); part(el.before); }
      if (styled) el.style.removeProperty(prop);
      if (el.matches(same) || styled && el.localName === 'span' && !el.getAttribute('style') && el.attributes.length === 1) el.replaceWith(...el.childNodes);
    }
    // The look comes from a stylesheet: only a style can take it away. A line of an ancestor can't be taken away at all.
    if (plain) for (const t of chosen) if (has(t.parentElement)) wrap(t, () => { const el = document.createElement('span'); el.style.setProperty(prop, plain); return el; });
  };
  const format = (host, kind) => {
    const s = getSelection();
    if (s.isCollapsed) {
      const old = waits(), now = old?.[kind] ?? LOOKS[kind][4](isText(s.focusNode) ? s.focusNode.parentElement : s.focusNode);
      waiting = { node: s.focusNode, offset: s.focusOffset, looks: { ...old, [kind]: !now } };
      return;
    }
    const texts = textsIn(host, s.getRangeAt(0), true);
    if (!texts.length) return;
    paint(host, kind, texts, !looks(host, kind, texts));
    s.setBaseAndExtent(texts[0], 0, texts.at(-1), texts.at(-1).length);
  };
  /** Writes a text with the looks that wait for it. */
  const write = (host, text) => {
    const chosen = waits(), s = getSelection();
    waiting = null;
    put(text);
    if (!chosen || !text) return;
    const n = s.focusNode, end = s.focusOffset, r = document.createRange();
    r.setStart(n, end - text.length);
    r.setEnd(n, end);
    const texts = textsIn(host, r, true);
    for (const kind in chosen) if (texts.length && looks(host, kind, texts) !== chosen[kind]) paint(host, kind, texts, chosen[kind]);
    if (texts.length) s.collapse(texts[0], texts[0].length);
  };

  // --- Back and forth ---

  // Changes come from the same records that a page can watch. Taking them back is a change too, so its records are the way forth.
  const watch = new MutationObserver(() => {}), ALL = { childList: true, characterData: true, attributes: true, subtree: true, characterDataOldValue: true, attributeOldValue: true };
  const past = new WeakMap(), STEPS = 100;
  const story = (host) => { let h = past.get(host); if (!h) past.set(host, h = { undo: [], redo: [] }); return h; };
  const spot = () => { const s = getSelection(); return s.rangeCount ? [s.anchorNode, s.anchorOffset, s.focusNode, s.focusOffset] : null; };
  const same = (a, b) => a && b && a.every((x, i) => x === b[i]);
  const recorded = (host, change) => {
    const from = spot();
    watch.observe(host, ALL);
    try { change(); } finally {
      var list = watch.takeRecords();
      watch.disconnect();
    }
    return { list, from, to: spot() };
  };
  /** Of many changes of one text in a row only the oldest value is needed. */
  const add = (list, more) => {
    for (const m of more) { const l = list.at(-1); if (m.type !== 'characterData' || l?.type !== 'characterData' || l.target !== m.target) list.push(m); }
    return list;
  };
  const remember = (host, kind, data, now) => {
    const h = story(host), last = h.undo.at(-1);
    if (!now.list.length) return;
    h.redo = [];
    // Letters written one after another go back together, a word at a time.
    if (last && last.kind === kind && (kind === 'insertText' ? !/\s$/.test(last.data) || /^\s/.test(data) : /^deleteContent(Back|For)ward$/.test(kind)) && last.data.length < 100 && same(last.to, now.from)) {
      add(last.list, now.list);
      last.to = now.to;
      last.data += data ?? '-';
      return;
    }
    h.undo.push({ ...now, list: add([], now.list), kind, data: data ?? '-' });
    if (h.undo.length > STEPS) h.undo.shift();
  };
  const back = ({ type, target, oldValue, attributeName, attributeNamespace, addedNodes, removedNodes, nextSibling, previousSibling }) => {
    if (type === 'characterData') target.data = oldValue;
    else if (type === 'attributes') oldValue === null ? target.removeAttributeNS(attributeNamespace, attributeName) : target.setAttributeNS(attributeNamespace, attributeName, oldValue);
    else {
      for (const n of addedNodes) if (n.parentNode === target) n.remove();
      // The page may have changed something meanwhile, so the place is looked for from both sides.
      const at = nextSibling?.parentNode === target ? nextSibling : previousSibling?.parentNode === target ? previousSibling.nextSibling : null;
      for (const n of removedNodes) if (!n.contains(target)) target.insertBefore(n, at);
    }
  };
  const travel = (host, kind) => {
    const h = story(host), [a, b] = kind === 'historyUndo' ? [h.undo, h.redo] : [h.redo, h.undo], step = a.pop();
    if (!step) return false;
    const now = recorded(host, () => step.list.reverse().forEach(back)), [n, i, m, j] = step.from ?? [];
    if (host.contains(n) && host.contains(m)) getSelection().setBaseAndExtent(n, Math.min(i, size(n)), m, Math.min(j, size(m)));
    b.push({ list: now.list, from: step.to, to: step.from, kind: '', data: '' });
    return true;
  };

  const DELETE = { deleteContentBackward: [-1, false], deleteContentForward: [1, false], deleteWordBackward: [-1, true], deleteWordForward: [1, true] };
  const WRITE = { insertText: write, insertFromPaste: paste, insertFromDrop: paste, insertParagraph: paragraph, insertLineBreak: line, insertHTML: (_, html) => insertHTML(html) };
  /** What the user, or `execCommand`, does in an editable element. Returns whether anything could be done. */
  const edit = (kind, data, extend, far, at = document.activeElement) => {
    const host = hostOf(at);
    if (!host) return false;
    const s = getSelection();
    if (!s.rangeCount || !host.contains(s.focusNode) || !host.contains(s.anchorNode)) s.collapse(...deep([host, 0]));
    if (kind === 'move') return move(host, data, extend, far), true;
    if (kind === 'selectAll') return s.setBaseAndExtent(...deep([host, 0]), ...deep([host, size(host)])), true;
    const h = past.get(host), plain = host.getAttribute('contenteditable') === 'plaintext-only';
    if (kind === 'historyUndo' && !h?.undo.length || kind === 'historyRedo' && !h?.redo.length || plain && LOOKS[kind]) return false;
    let r = s.getRangeAt(0).cloneRange();
    if (DELETE[kind] && r.collapsed) {
      const [by, word] = DELETE[kind], from = caret(), to = go(host, from, by, word);
      if (to) by < 0 ? (r.setStart(...to), r.setEnd(...from)) : (r.setStart(...from), r.setEnd(...to));
    }
    const text = kind === 'insertText' ? data : null, details = { inputType: kind, data: text };
    if (kind === 'insertFromPaste' || kind === 'insertFromDrop') { details.dataTransfer = new DataTransfer(); details.dataTransfer.setData('text/plain', data); }
    if (!$.fire(host, 'InputEvent', 'beforeinput', { ...details, targetRanges: [new StaticRange(r)] }, true, true)) return true;
    const deletes = kind.startsWith('delete');
    if (deletes && r.collapsed) return false;
    if (kind === 'historyUndo' || kind === 'historyRedo') { if (!travel(host, kind)) return false; }
    else if (LOOKS[kind]) remember(host, kind, null, recorded(host, () => format(host, kind)));
    else if (!deletes && !Object.hasOwn(WRITE, kind)) return false;
    else remember(host, kind, text, recorded(host, () => {
      if (deletes || !s.isCollapsed) remove(host, deletes ? r : s.getRangeAt(0).cloneRange());
      WRITE[kind]?.(host, data);
    }));
    $.fire(host, 'InputEvent', 'input', details, true);
    return true;
  };

  /** Text dropped at a place in an editable element. With `moves` what is selected goes away first. It ends up selected. */
  const drop = (node, offset, text, moves) => {
    const r = document.createRange(), s = getSelection();
    r.setStart(node, offset);
    if (moves) edit('deleteByDrag', '', false, false, s.anchorNode);
    s.collapse(r.startContainer, r.startOffset);
    edit('insertFromDrop', text, false, false, s.anchorNode);
    if (s.focusNode) s.setBaseAndExtent(r.startContainer, r.startOffset, s.focusNode, s.focusOffset);
  };

  // --- The clipboard ---

  /** Tells the page about `copy`, `cut` or `paste` with a transfer. Returns whether the page stopped it. */
  const carry = (kind, clipboardData) => {
    const at = document.activeElement, field = at?.matches('input, textarea');
    return !$.fire(field ? at : getSelection().anchorNode ?? document.body, 'ClipboardEvent', kind, { clipboardData }, true, true, true);
  };
  const COMMANDS = { inserttext: 'insertText', insertparagraph: 'insertParagraph', insertlinebreak: 'insertLineBreak', inserthtml: 'insertHTML', delete: 'deleteContentBackward', forwarddelete: 'deleteContentForward', selectall: 'selectAll', undo: 'historyUndo', redo: 'historyRedo', bold: 'formatBold', italic: 'formatItalic', underline: 'formatUnderline', strikethrough: 'formatStrikeThrough' };
  /** Where commands work: also from a button of the page, which has the focus while the text stays marked. */
  const target = () => hostOf(document.activeElement) ?? hostOf(getSelection().anchorNode);
  /** `document.execCommand` */
  const execCommand = (command, _, value) => {
    command = `${command}`.toLowerCase();
    if (command !== 'copy' && command !== 'cut') return Object.hasOwn(COMMANDS, command) && edit(COMMANDS[command], `${value ?? ''}`, false, false, target());
    if (!$.active()) return false;
    const at = document.activeElement, field = at?.matches('input, textarea') && at.selectionStart !== null;
    const data = new DataTransfer(), stopped = carry(command, data);
    const text = stopped ? data.getData('text/plain') : field ? at.value.slice(at.selectionStart, at.selectionEnd) : `${getSelection()}`;
    if (!stopped && text === '' || !$.copy(text)) return false;
    if (!stopped && command === 'cut' && !field) edit('deleteByCut');
    return true;
  };
  /** `document.queryCommandState` */
  const state = (_, command) => {
    const kind = COMMANDS[`${command}`.toLowerCase()], host = target(), s = getSelection();
    if (!LOOKS[kind] || !host || !s.rangeCount) return false;
    if (!s.isCollapsed) return looks(host, kind, textsIn(host, s.getRangeAt(0), false));
    return waits()?.[kind] ?? LOOKS[kind][4](isText(s.focusNode) ? s.focusNode.parentElement : s.focusNode);
  };
  const modify = (alter, way, unit) => {
    const s = getSelection(), host = s.rangeCount && (hostOf(s.focusNode) ?? document.body);
    if (!host) return;
    const back = /^(backward|left)$/i.test(way), extend = `${alter}`.toLowerCase() === 'extend';
    const [where, far] = { character: [back ? 'left' : 'right'], word: [back ? 'left' : 'right', true], line: [back ? 'up' : 'down'], lineboundary: [back ? 'start' : 'end'], documentboundary: [back ? 'start' : 'end', true] }[`${unit}`.toLowerCase()] ?? [];
    if (where) move(host, where, extend, far);
  };
  // --- Places under a point ---
  class CaretPosition {
    #n; #i;
    constructor(key, n, i) { if (key !== $) throw new TypeError('Illegal constructor'); this.#n = n; this.#i = i; }
    get offsetNode() { return this.#n; }
    get offset() { return this.#i; }
    getClientRect() { const b = $.caretBox(this.#n, this.#i); return b && new DOMRect(b[0], b[1], 0, b[2]); }
  }
  const caretPosition = (_, x, y) => { const p = $.placeAt(null, x, y); return p && new CaretPosition($, ...p); };
  const caretRange = (_, x, y) => {
    const p = $.placeAt(null, x, y), r = p && document.createRange();
    r?.setStart(...p);
    return r;
  };
  const supports = (_, c) => { c = `${c}`.toLowerCase(); return c === 'copy' || c === 'cut' || Object.hasOwn(COMMANDS, c); };
  return { CaretPosition, edit, drop, carry, execCommand, modify, caretPosition, caretRange, supports, state };
})
