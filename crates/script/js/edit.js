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

  const DELETE = { deleteContentBackward: [-1, false], deleteContentForward: [1, false], deleteWordBackward: [-1, true], deleteWordForward: [1, true] };
  /** What the user, or `execCommand`, does in an editable element. Returns whether anything could be done. */
  const edit = (kind, data, extend, far) => {
    const host = hostOf(document.activeElement);
    if (!host) return false;
    const s = getSelection();
    if (!s.rangeCount || !host.contains(s.focusNode) || !host.contains(s.anchorNode)) s.collapse(...deep([host, 0]));
    if (kind === 'move') return move(host, data, extend, far), true;
    if (kind === 'selectAll') return s.setBaseAndExtent(...deep([host, 0]), ...deep([host, size(host)])), true;
    let r = s.getRangeAt(0).cloneRange();
    if (DELETE[kind] && r.collapsed) {
      const [by, word] = DELETE[kind], from = caret(), to = go(host, from, by, word);
      if (to) by < 0 ? (r.setStart(...to), r.setEnd(...from)) : (r.setStart(...from), r.setEnd(...to));
    }
    const text = kind === 'insertText' ? data : null, details = { inputType: kind, data: text };
    if (kind === 'insertFromPaste') { details.dataTransfer = new DataTransfer(); details.dataTransfer.setData('text/plain', data); }
    if (!$.fire(host, 'InputEvent', 'beforeinput', { ...details, targetRanges: [new StaticRange(r)] }, true, true)) return true;
    const deletes = kind.startsWith('delete');
    if (deletes && r.collapsed) return false;
    if (deletes || !s.isCollapsed) remove(host, deletes ? r : s.getRangeAt(0).cloneRange());
    if (kind === 'insertText') put(data);
    else if (kind === 'insertFromPaste') paste(host, data);
    else if (kind === 'insertParagraph') paragraph(host);
    else if (kind === 'insertLineBreak') line();
    else if (kind === 'insertHTML') insertHTML(data);
    else if (!deletes) return false;
    $.fire(host, 'InputEvent', 'input', details, true);
    return true;
  };

  // --- The clipboard ---

  /** Tells the page about `copy`, `cut` or `paste`. Returns whether the page stopped it, and the text to go on with. */
  const carry = (kind, text) => {
    const data = new DataTransfer(), at = document.activeElement, field = at?.matches('input, textarea');
    if (kind === 'paste') data.setData('text/plain', text);
    const go = $.fire(field ? at : getSelection().anchorNode ?? document.body, 'ClipboardEvent', kind, { clipboardData: data }, true, true, true);
    return go ? [false, text] : [true, kind === 'paste' ? '' : data.getData('text/plain')];
  };
  const COMMANDS = { inserttext: 'insertText', insertparagraph: 'insertParagraph', insertlinebreak: 'insertLineBreak', inserthtml: 'insertHTML', delete: 'deleteContentBackward', forwarddelete: 'deleteContentForward', selectall: 'selectAll' };
  /** `document.execCommand` */
  const execCommand = (command, _, value) => {
    command = `${command}`.toLowerCase();
    if (command !== 'copy' && command !== 'cut') return Object.hasOwn(COMMANDS, command) && edit(COMMANDS[command], `${value ?? ''}`);
    if (!$.active()) return false;
    const at = document.activeElement, field = at?.matches('input, textarea') && at.selectionStart !== null;
    const [stopped, text] = carry(command, field ? at.value.slice(at.selectionStart, at.selectionEnd) : `${getSelection()}`);
    if (!stopped && (text === '' || !$.copy(text))) return false;
    if (!stopped && command === 'cut' && !field) edit('deleteByCut');
    return !stopped || $.copy(text);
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
  return { CaretPosition, edit, carry, execCommand, modify, caretPosition, caretRange, supports };
})
