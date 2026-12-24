// Web Animations: Animation, KeyframeEffect i oś czasu. Zegar trwającej animacji zna silnik, a tu są procedury ze specyfikacji.
(function ($, window) {
  'use strict';
  const own = {};
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);
  const illegal = (key) => { if (key !== own) throw new TypeError('Illegal constructor'); };

  // --- Oś czasu ---
  class AnimationTimeline {
    constructor(key) { illegal(key); }
    get currentTime() { return null; }
    get duration() { return null; }
  }
  class DocumentTimeline extends AnimationTimeline {
    #origin;
    constructor(o = {}) {
      super(own);
      this.#origin = +(o?.originTime ?? 0);
      if (!Number.isFinite(this.#origin)) throw new TypeError("Failed to construct 'DocumentTimeline': originTime is not finite.");
    }
    get currentTime() { return $.motionTime() - this.#origin; }
    static origin(t) { return t instanceof DocumentTimeline ? t.#origin : 0; }
  }
  const { origin } = DocumentTimeline;
  delete DocumentTimeline.origin;
  const timeline = new DocumentTimeline();

  // --- Czas trwania ---
  const START = { delay: 0, endDelay: 0, fill: 'auto', iterationStart: 0, iterations: 1, duration: 'auto', direction: 'normal', easing: 'linear' };
  const enums = { fill: ['none', 'forwards', 'backwards', 'both', 'auto'], direction: ['normal', 'reverse', 'alternate', 'alternate-reverse'] };
  const composites = ['replace', 'add', 'accumulate'];
  const bad = (what) => { throw new TypeError(`Failed to construct 'KeyframeEffect': ${what}`); };
  const number = (v, name) => { const n = +v; if (!Number.isFinite(n)) bad(`${name} is not finite.`); return n; };
  const pick = (v, list, name) => { v = `${v}`; if (!list.includes(v)) bad(`'${v}' is not a valid value for ${name}.`); return v; };
  const ease = (v) => $.easing(`${v}`) ?? bad(`'${v}' is not a valid value for easing`);
  /** Sprawdza pola podane przez stronę i zwraca nowe ustawienia. */
  const timingOf = (old, o) => {
    const t = { ...old };
    if (o === undefined || o === null) return t;
    if (typeof o !== 'object') bad('The options are not an object.');
    if (o.delay !== undefined) t.delay = number(o.delay, 'delay');
    if (o.direction !== undefined) t.direction = pick(o.direction, enums.direction, 'direction');
    let d = o.duration;
    if (d !== undefined) {
      if (typeof d !== 'number') { d = `${d}` === 'auto' ? 'auto' : typeof d === 'string' ? bad("duration must be non-negative or 'auto'.") : +d; }
      if (d !== 'auto' && !(d >= 0)) bad("duration must be non-negative or 'auto'.");
      t.duration = d;
    }
    if (o.easing !== undefined) t.easing = ease(o.easing);
    if (o.endDelay !== undefined) t.endDelay = number(o.endDelay, 'endDelay');
    if (o.fill !== undefined) t.fill = pick(o.fill, enums.fill, 'fill');
    if (o.iterationStart !== undefined) { t.iterationStart = number(o.iterationStart, 'iterationStart'); if (t.iterationStart < 0) bad('iterationStart must be non-negative.'); }
    if (o.iterations !== undefined) { t.iterations = +o.iterations; if (!(t.iterations >= 0)) bad('iterations must be non-negative.'); }
    return t;
  };
  const flat = (t) => [t.delay, t.endDelay, t.duration === 'auto' ? 0 : t.duration, t.iterations, t.iterationStart, t.direction, t.fill === 'auto' ? 'none' : t.fill, t.easing];
  const active = (t) => { const d = t.duration === 'auto' ? 0 : t.duration; return d === 0 || t.iterations === 0 ? 0 : d * t.iterations; };
  const endOf = (e) => e ? Math.max(0, e.timing.delay + active(e.timing) + e.timing.endDelay) : 0;

  // --- Klatki kluczowe ---
  const items = (v, name) => {
    if (typeof v === 'object' && v !== null && v[Symbol.iterator]) return [...v];
    return [v];
  };
  const properties = (o) => {
    const out = [];
    for (const k of Object.keys(o)) {
      if (k === 'offset' || k === 'easing' || k === 'composite') continue;
      const p = $.motionProperty(k);
      if (p) out.push([k, p[0], p[1]]);
    }
    return out.sort((a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0);
  };
  const offsetOf = (v) => v === null || v === undefined ? null : number(v, 'offset');
  const compositeOf = (v) => pick(v, [...composites, 'auto'], 'composite');
  const spread = (list) => {
    const n = list.length;
    if (!n) return;
    for (const k of list) k.computed = k.offset;
    if (list[n - 1].computed === null) list[n - 1].computed = 1;
    if (list[0].computed === null) list[0].computed = 0;
    for (let i = 1; i < n; i++) {
      if (list[i].computed !== null) continue;
      let j = i;
      while (list[j].computed === null) j++;
      const a = list[i - 1].computed, b = list[j].computed;
      for (let k = i; k < j; k++) list[k].computed = a + (b - a) * (k - i + 1) / (j - i + 1);
    }
  };
  const framesOf = (o) => {
    if (o === null || o === undefined) return [];
    if (typeof o !== 'object' && typeof o !== 'function') bad('Keyframes must be an object, or an iterable of keyframes.');
    let out = [];
    const iterate = o[Symbol.iterator];
    if (iterate !== undefined && iterate !== null) {
      if (typeof iterate !== 'function') bad('Symbol.iterator is not a function.');
      for (const k of o) {
        if (k !== null && k !== undefined && typeof k !== 'object') bad('Keyframes must be objects, or null or undefined.');
        const f = { offset: null, easing: 'linear', composite: 'auto', values: [] };
        if (k) {
          const { composite, easing, offset } = k;
          if (composite !== undefined) f.composite = compositeOf(composite);
          if (easing !== undefined) f.easing = `${easing}`;
          f.offset = offsetOf(offset);
          for (const [js, css, parts] of properties(k)) f.values.push([js, css, parts, `${k[js]}`]);
        }
        out.push(f);
      }
      let last = 0;
      for (const f of out) {
        if (f.offset === null) continue;
        if (f.offset < last) bad('Offsets must be monotonically non-decreasing.');
        last = f.offset;
      }
    } else {
      const some = (v) => v === undefined ? [] : items(v);
      const composite = some(o.composite).map(compositeOf), easing = some(o.easing).map((v) => `${v}`), offsets = some(o.offset).map(offsetOf);
      const at = new Map();
      for (const [js, css, parts] of properties(o)) {
        const list = items(o[js]).map((v) => `${v}`);
        list.forEach((v, i) => {
          const c = list.length === 1 ? 1 : i / (list.length - 1);
          if (!at.has(c)) at.set(c, { offset: null, easing: 'linear', composite: 'auto', values: [] });
          at.get(c).values.push([js, css, parts, v]);
        });
      }
      out = [...at.keys()].sort((a, b) => a - b).map((k) => at.get(k));
      out.forEach((f, i) => { if (i < offsets.length) f.offset = offsets[i]; });
      let last = 0;
      for (const f of out) {
        if (f.offset === null) continue;
        if (f.offset < last) bad('Offsets must be monotonically non-decreasing.');
        last = f.offset;
      }
      out.forEach((f, i) => {
        if (easing.length) f.easing = easing[i % easing.length];
        if (composite.length) f.composite = composite[i % composite.length];
      });
      easing.slice(out.length).forEach(ease);
    }
    for (const f of out) if (f.offset !== null && !(f.offset >= 0 && f.offset <= 1)) bad('Offsets must be null or in the range [0,1].');
    for (const f of out) {
      f.easing = ease(f.easing);
      f.values = f.values.map(([js, css, parts, v]) => [js, css, parts, $.motionValue(css, v)]).filter((v) => v[3] !== null);
    }
    spread(out);
    return out;
  };
  /** Klatki w postaci, której oczekuje silnik. Szczegółowe właściwości wygrywają ze skrótami. */
  const plain = (frames) => frames.flatMap((f) => [
    f.computed, f.easing, f.composite,
    [...f.values].sort((a, b) => b[2] - a[2]).map(([, css, , v]) => `${css}:${v}`).join(';')
  ]);

  // --- Efekt ---
  class AnimationEffect {
    #e;
    constructor(key, e) { illegal(key); this.#e = e; e.self = this; }
    getTiming() { const t = sync(this.#e).timing; return { delay: t.delay, direction: t.direction, duration: t.duration, easing: t.easing, endDelay: t.endDelay, fill: t.fill, iterationStart: t.iterationStart, iterations: t.iterations }; }
    getComputedTiming() {
      const e = sync(this.#e), t = e.timing, a = e.animation, local = a ? currentTime(a) : null;
      const [, progress, iteration] = $.motionAt(local, a ? a.rate < 0 : false, ...flat(t));
      const o = this.getTiming();
      return { ...o, startTime: 0, fill: t.fill === 'auto' ? 'none' : t.fill, duration: t.duration === 'auto' ? 0 : t.duration, activeDuration: active(t), currentIteration: iteration, endTime: endOf(e), localTime: local, progress };
    }
    updateTiming(o) {
      const e = sync(this.#e);
      e.timing = timingOf(e.timing, o);
      e.timed = true;
      const a = e.animation;
      if (!a) return;
      if (a.known) $.motionTiming(a.id, ...flat(e.timing));
      settle(a, false, false);
      store(a);
    }
    static of(o) { return o.#e; }
  }
  const effectOf = AnimationEffect.of;
  delete AnimationEffect.of;
  /** Ustawienia animacji z arkusza mogły się zmienić razem ze stylem. */
  const sync = (e) => {
    const a = e.animation;
    if (a) pull(a);
    if (a?.css && a.known && !e.timed) {
      const i = $.motionInfo(a.id);
      if (i) e.timing = unpack(i);
    }
    return e;
  };
  const unpack = (i) => ({ delay: i[5], endDelay: i[6], duration: i[7], iterations: i[8], iterationStart: i[9], direction: i[10], fill: i[11], easing: i[12] });
  const pseudos = /^::(before|after|marker|backdrop|placeholder|selection|file-selector-button|first-letter|first-line|details-content|target-text|spelling-error|grammar-error|search-text|cue|checkmark|picker-icon|picker\([^()]+\)|highlight\([^()]+\)|scroll-marker|scroll-marker-group|scroll-button\([^()]+\)|column|view-transition|view-transition-(group|image-pair|old|new)\([^()]+\))$/i;
  const pseudoOf = (v) => {
    if (v === null || v === undefined) return null;
    v = `${v}`;
    if (/^:(before|after|first-letter|first-line)$/i.test(v)) v = `:${v}`;
    if (!pseudos.test(v)) throw err(`Failed to construct 'KeyframeEffect': '${v}' is not a valid pseudo-element.`, 'SyntaxError');
    return v.replace(/^[^(]+/, (n) => n.toLowerCase());
  };
  const element = (v) => {
    if (v === null || v === undefined) return null;
    if (!(v instanceof Element)) bad("parameter 1 is not of type 'Element'.");
    return v;
  };

  class KeyframeEffect extends AnimationEffect {
    #e;
    constructor(target, keyframes, options) {
      let e = target;
      if (keyframes !== own) {
        if (arguments.length === 0) bad('1 argument required, but only 0 present.');
        if (target instanceof KeyframeEffect && arguments.length === 1) {
          const from = sync(target.#e);
          e = { ...from, timing: { ...from.timing }, frames: from.frames ?? read(from), animation: null, timed: false };
        } else {
          const o = typeof options === 'object' && options ? options : options === undefined || options === null ? {} : { duration: options };
          e = { target: element(target), pseudo: pseudoOf(o.pseudoElement), composite: o.composite === undefined ? 'replace' : pick(o.composite, composites, 'composite'), timing: timingOf(START, o), frames: null, animation: null };
          e.frames = framesOf(keyframes);
        }
      }
      super(own, e);
      this.#e = e;
    }
    get target() { return this.#e.target; }
    set target(v) { this.#e.target = element(v); again(this.#e.animation); }
    get pseudoElement() { return this.#e.pseudo; }
    set pseudoElement(v) { this.#e.pseudo = pseudoOf(v); again(this.#e.animation); }
    get composite() { return this.#e.composite; }
    set composite(v) { if (composites.includes(`${v}`)) { this.#e.composite = `${v}`; send(this.#e); } }
    get iterationComposite() { return 'replace'; }
    set iterationComposite(_) {}
    getKeyframes() {
      const e = sync(this.#e);
      return (e.frames ?? read(e)).map((f) => {
        const o = { offset: f.offset, computedOffset: f.computed, easing: f.easing, composite: f.composite };
        for (const [js, , , v] of f.values) o[js] = v;
        return o;
      });
    }
    setKeyframes(keyframes) {
      this.#e.frames = framesOf(keyframes);
      send(this.#e);
    }
  }
  const send = (e) => {
    const a = e.animation;
    if (a?.known) $.motionKeys(a.id, e.composite, ...plain(e.frames ?? read(e)));
  };
  /** Klatki animacji z arkusza, z wartościami policzonymi dla elementu. */
  const read = (e) => $.motionFrames(e.animation.id).map(([offset, easing, composite, ...values]) => ({
    offset, computed: offset, easing, composite, values: values.map(([js, v]) => [js, ...$.motionProperty(js) ?? [js, 1], v])
  }));

  // --- Animacja ---
  const all = new Map();
  const events = [];
  const promise = () => {
    const p = Promise.withResolvers();
    p.promise.catch(() => {});
    p.done = false;
    return p;
  };
  const now = (a) => a.line ? a.line.currentTime : null;
  const currentTime = (a) => {
    if (a.hold !== null) return a.hold;
    const t = now(a);
    return t === null || a.start === null ? null : (t - a.start) * a.rate + 0;
  };
  const target = (a) => a.next ?? a.rate;
  const stateOf = (a) => {
    const t = currentTime(a), r = target(a);
    if (t === null && !a.wait && a.start === null) return 'idle';
    if (a.wait === 2 || a.start === null && a.wait !== 1) return 'paused';
    if (t !== null && (r > 0 && t >= endOf(a.effect) || r < 0 && t <= 0)) return 'finished';
    return 'running';
  };
  /** Pobiera zegar z silnika, bo to on rusza czekające animacje. */
  const pull = (a) => {
    if (!a.known) return a;
    const c = $.motionClock(a.id);
    if (c) {
      const waited = a.wait;
      [a.start, a.hold, a.rate, a.wait, a.next] = c;
      if (a.start !== null) a.start -= origin(a.line);
      if (waited && !a.wait) a.ready.resolve(a.self);
      if (!waited && a.wait) a.ready = promise();
      return a;
    }
    // Silnik nie zna już tej animacji: przejście dobiegło końca albo zmieniły się style.
    a.known = false;
    all.delete(a.id);
    const last = $.motionEnded(a.id);
    if (a.effect && !a.effect.frames) a.effect.frames = [];
    if (last) {
      [a.start, , a.rate] = last;
      if (a.wait) { a.wait = 0; a.ready.resolve(a.self); }
      settle(a, false, false);
    } else {
      cancel(a);
    }
    return a;
  };
  const clockOf = (a) => [a.start === null ? null : a.start + origin(a.line), a.hold, a.rate, a.wait, a.next, a.mine];
  const put = (a) => {
    const e = a.effect;
    $.motionPut(a.id, e?.target ?? null, e?.pseudo ?? '', ...clockOf(a), ...flat(e?.timing ?? START), e?.composite ?? 'replace', ...plain(e?.frames ?? []));
  };
  /** Oddaje animację silnikowi. Skończona i bezczynna nie jest mu potrzebna. */
  const store = (a) => {
    const e = a.effect, state = stateOf(a);
    const fill = e && (e.timing.fill === 'both' || e.timing.fill === (a.rate < 0 ? 'backwards' : 'forwards'));
    if (a.css && a.known) {
      // Animacja z arkusza zostaje w silniku także bezczynna, bo jej nazwa dalej jest w stylu.
      if (state === 'idle') $.motionDrop(a.id); else $.motionClock(a.id, ...clockOf(a));
      return;
    }
    const held = a.line && state !== 'idle' && a.replace !== 'removed' && (state !== 'finished' || a.wait || fill || $.motionAt(currentTime(a), a.rate < 0, ...flat(e?.timing ?? START))[1] !== null);
    if (!held) {
      if (a.known) { a.known = false; all.delete(a.id); if (e && !e.frames) e.frames = read(e); $.motionDrop(a.id); }
    } else if (a.known) {
      $.motionClock(a.id, ...clockOf(a));
    } else {
      a.known = true;
      all.set(a.id, a);
      put(a);
    }
  };
  /** Zmienił się efekt albo jego element, więc silnik musi dostać animację od nowa. */
  const again = (a) => {
    if (!a) return;
    pull(a);
    if (a.known) {
      if (a.effect && !a.effect.frames) a.effect.frames = read(a.effect);
      a.known = false;
      all.delete(a.id);
      $.motionDrop(a.id);
      if (a.css) { a.css = false; a.id = $.motionId(); }
    }
    settle(a, false, false);
    store(a);
  };
  const rate = (a) => { if (a.next !== null) { a.rate = a.next; a.next = null; } };
  const queue = (a, kind, time, at) => { events.push([a, kind, time, at, now(a)]); $.motionAsk(); };
  /** Procedura „update an animation's finished state”. */
  const settle = (a, seek, sync) => {
    const end = endOf(a.effect), t = now(a);
    const free = seek ? currentTime(a) : a.start !== null && t !== null ? (t - a.start) * a.rate : a.hold;
    if (free !== null && a.start !== null && !a.wait) {
      if (a.rate > 0 && free >= end) a.hold = seek ? free : a.prev === null ? end : Math.max(a.prev, end);
      else if (a.rate < 0 && free <= 0) a.hold = seek ? free : a.prev === null ? 0 : Math.min(a.prev, 0) + 0;
      else if (a.rate !== 0) {
        if (seek && a.hold !== null && t !== null) a.start = t - a.hold / a.rate;
        a.hold = null;
      }
    }
    a.prev = currentTime(a);
    const done = stateOf(a) === 'finished';
    if (done && !a.finished.done) {
      const tell = () => {
        a.telling = false;
        if (a.finished.done || stateOf(a) !== 'finished') return;
        a.finished.done = true;
        a.finished.resolve(a.self);
        queue(a, 'finish', currentTime(a), a.start === null ? now(a) : a.rate ? a.start + (a.rate > 0 ? end : 0) / a.rate : now(a));
      };
      if (sync) tell();
      else if (!a.telling) { a.telling = true; queueMicrotask(() => { if (a.telling) tell(); }); }
    } else if (!done && a.finished.done) {
      a.finished = promise();
    }
  };
  const abort = (a) => {
    a.wait = 0;
    rate(a);
    a.ready.reject(err('The animation was aborted', 'AbortError'));
    a.ready = promise();
    a.ready.resolve(a.self);
  };
  const cancel = (a) => {
    if (stateOf(a) !== 'idle' || a.known || a.prev !== null) {
      if (a.wait) abort(a);
      a.finished.reject(err('The user aborted a request.', 'AbortError'));
      a.finished = promise();
      queue(a, 'cancel', null, now(a));
    }
    a.hold = a.start = a.prev = null;
    a.telling = false;
  };
  const seek = (a, v) => {
    const t = now(a);
    if (a.hold !== null || a.start === null || t === null || a.rate === 0) a.hold = v; else a.start = t - v / a.rate;
    if (t === null) a.start = null;
    a.prev = null;
    if (a.wait === 2) {
      a.hold = v;
      rate(a);
      a.start = null;
      a.wait = 0;
      a.ready.resolve(a.self);
    }
    settle(a, true, false);
    store(a);
  };
  const play = (a, rewind) => {
    const paused = a.wait === 2, r = target(a), end = endOf(a.effect), t = currentTime(a);
    let ready = false, seek = null;
    if (rewind && r >= 0 && (t === null || t < 0 || t >= end)) seek = 0;
    else if (rewind && r < 0 && (t === null || t <= 0 || t > end)) {
      if (end === Infinity) throw err("Failed to execute 'play' on 'Animation': Cannot play reversed Animation with infinite target effect end.", 'InvalidStateError');
      seek = end;
    } else if (t === null) seek = 0;
    if (seek !== null) { a.hold = seek; a.start = null; }
    if (a.hold !== null) a.start = null;
    if (a.wait) { a.wait = 0; ready = true; }
    if (a.hold === null && seek === null && !paused && a.next === null) return;
    if (!ready) a.ready = promise();
    a.wait = 1;
    settle(a, false, false);
  };

  class Animation extends EventTarget {
    #a;
    constructor(effect = null, line = timeline, key) {
      super();
      if (key === own) {
        this.#a = effect;
      } else {
        if (effect !== null && !(effect instanceof AnimationEffect)) throw new TypeError("Failed to construct 'Animation': parameter 1 is not of type 'AnimationEffect'.");
        if (line !== null && !(line instanceof AnimationTimeline)) throw new TypeError("Failed to construct 'Animation': parameter 2 is not of type 'AnimationTimeline'.");
        this.#a = make({ id: $.motionId(), line });
        this.#a.self = this;
        if (effect) attach(this.#a, effectOf(effect));
      }
      this.#a.self = this;
    }
    static of(o) { return o.#a; }
    get id() { return this.#a.name; }
    set id(v) { this.#a.name = `${v}`; }
    get effect() { return this.#a.effect?.self ?? null; }
    set effect(v) {
      if (v !== null && !(v instanceof AnimationEffect)) throw new TypeError("Failed to set the 'effect' property on 'Animation': parameter 1 is not of type 'AnimationEffect'.");
      const a = pull(this.#a), e = v ? effectOf(v) : null;
      if (e === a.effect) return;
      const other = e?.animation;
      if (a.effect && !a.effect.frames && a.known) a.effect.frames = read(a.effect);
      if (other) { pull(other); if (!e.frames && other.known) e.frames = read(e); other.effect = null; e.animation = null; again(other); }
      if (a.effect) a.effect.animation = null;
      a.effect = null;
      if (e) attach(a, e);
      again(a);
    }
    get timeline() { return this.#a.line; }
    set timeline(v) {
      const a = pull(this.#a);
      if (v !== null && !(v instanceof AnimationTimeline)) throw new TypeError("Failed to set the 'timeline' property on 'Animation': parameter 1 is not of type 'AnimationTimeline'.");
      if (v === a.line) return;
      const t = currentTime(a);
      a.line = v;
      if (a.start !== null) a.hold = null;
      else if (t !== null) a.hold = t;
      again(a);
    }
    get startTime() { return pull(this.#a).start; }
    set startTime(v) {
      const a = pull(this.#a);
      v = v === null ? null : number(v, 'startTime');
      const t = now(a);
      if (t === null && v !== null) a.hold = null;
      const before = currentTime(a);
      a.mine = true;
      rate(a);
      a.start = v;
      if (v !== null) { if (a.rate !== 0) a.hold = null; } else a.hold = before;
      if (a.wait) { a.wait = 0; a.ready.resolve(this); }
      settle(a, true, false);
      store(a);
    }
    get currentTime() { return currentTime(pull(this.#a)); }
    set currentTime(v) {
      const a = pull(this.#a);
      if (v === null || v === undefined) {
        if (currentTime(a) !== null) throw new TypeError("Failed to set the 'currentTime' property on 'Animation': currentTime may not be changed from resolved to unresolved.");
        return;
      }
      seek(a, number(v, 'currentTime'));
    }
    get playbackRate() { return pull(this.#a).rate; }
    set playbackRate(v) {
      const a = pull(this.#a);
      v = number(v, 'playbackRate');
      a.next = null;
      const t = currentTime(a);
      a.rate = v;
      if (t !== null) seek(a, t); else store(a);
    }
    get playState() { return stateOf(pull(this.#a)); }
    get pending() { return pull(this.#a).wait !== 0; }
    get overallProgress() {
      const a = pull(this.#a), t = currentTime(a), end = endOf(a.effect);
      if (t === null || !a.effect) return null;
      if (end === 0) return t < 0 ? 0 : 1;
      return end === Infinity ? 0 : Math.min(Math.max(t / end, 0), 1);
    }
    get replaceState() { return this.#a.replace; }
    get ready() { return pull(this.#a).ready.promise; }
    get finished() { return pull(this.#a).finished.promise; }
    play() { const a = pull(this.#a); a.mine = true; play(a, true); store(a); }
    pause() {
      const a = pull(this.#a);
      a.mine = true;
      if (a.wait === 2 || stateOf(a) === 'paused') return;
      const end = endOf(a.effect);
      let seek = null;
      if (currentTime(a) === null) {
        if (a.rate >= 0) seek = 0;
        else if (end === Infinity) throw err("Failed to execute 'pause' on 'Animation': Cannot pause reversed Animation with infinite target effect end.", 'InvalidStateError');
        else seek = end;
      }
      if (seek !== null) { a.hold = seek; a.start = null; }
      if (!a.wait) a.ready = promise();
      a.wait = 2;
      settle(a, false, false);
      store(a);
    }
    cancel() {
      const a = pull(this.#a);
      if (a.known && a.effect && !a.effect.frames) a.effect.frames = read(a.effect);
      if (stateOf(a) !== 'idle') cancel(a); else a.hold = a.start = null;
      store(a);
    }
    finish() {
      const a = pull(this.#a), r = target(a), end = endOf(a.effect);
      if (r === 0) throw err("Failed to execute 'finish' on 'Animation': Cannot finish Animation with a playbackRate of 0.", 'InvalidStateError');
      if (r > 0 && end === Infinity) throw err("Failed to execute 'finish' on 'Animation': Cannot finish Animation with an infinite target effect end.", 'InvalidStateError');
      a.mine = true;
      rate(a);
      const limit = r > 0 ? end : 0, t = now(a);
      a.hold = limit;
      if (t !== null) { a.start = t - limit / a.rate; }
      a.prev = null;
      if (a.wait) { a.wait = 0; if (a.start !== null) a.ready.resolve(this); }
      settle(a, true, true);
      store(a);
    }
    reverse() {
      const a = pull(this.#a), old = a.next;
      if (now(a) === null) throw err("Failed to execute 'reverse' on 'Animation': Cannot reverse an animation with no active timeline", 'InvalidStateError');
      a.mine = true;
      a.next = 0 - target(a);
      try { play(a, true); } catch (e) { a.next = old; throw e; }
      store(a);
    }
    updatePlaybackRate(v) {
      const a = pull(this.#a), state = stateOf(a);
      v = number(v, 'playbackRate');
      a.next = v;
      if (a.wait) { store(a); return; }
      if (state === 'idle' || state === 'paused') {
        rate(a);
      } else if (state === 'finished') {
        const t = now(a), free = a.start !== null && t !== null ? (t - a.start) * a.rate : null;
        a.start = v === 0 ? t : free === null ? null : t - free / v;
        rate(a);
        settle(a, false, false);
      } else {
        play(a, false);
      }
      store(a);
    }
    persist() { const a = this.#a; if (a.replace !== 'persisted') { a.replace = 'persisted'; store(a); } }
    commitStyles() {
      const a = pull(this.#a), e = a.effect, el = e?.target;
      if (e?.pseudo) throw err("Failed to execute 'commitStyles' on 'Animation': Animation targets a pseudo-element", 'NoModificationAllowedError');
      if (!el?.style) throw err("Failed to execute 'commitStyles' on 'Animation': Animation has no target element", 'NoModificationAllowedError');
      let box = el;
      while (box && getComputedStyle(box).display === 'contents') box = box.assignedSlot ?? box.parentElement ?? box.getRootNode().host;
      if (!el.isConnected || !$.sizes(box)) throw err("Failed to execute 'commitStyles' on 'Animation': Target element is not rendered.", 'InvalidStateError');
      // Zdjętą albo skończoną animację silnik zna tylko na czas pytania.
      if (!a.known) put(a);
      const values = $.motionCommit(a.id);
      if (!a.known) $.motionDrop(a.id);
      for (const [n, v] of values) el.style.setProperty(n, v);
    }
  }
  delete Animation.of;
  $.handlers(Animation.prototype, 'finish cancel remove');
  const make = (o) => {
    const a = { effect: null, line: timeline, start: null, hold: null, rate: 1, next: null, wait: 0, prev: null, known: false, css: false, mine: false, name: '', replace: 'active', telling: false, ready: promise(), finished: promise(), ...o };
    a.ready.resolve();
    return a;
  };
  const attach = (a, e) => {
    if (e.animation && e.animation !== a) { const o = e.animation; pull(o); if (!e.frames && o.known) e.frames = read(e); o.effect = null; e.animation = null; again(o); }
    a.effect = e;
    e.animation = a;
  };
  class CSSAnimation extends Animation {
    #name;
    constructor(a, key, name) { illegal(key); super(a, null, own); this.#name = name; }
    get animationName() { return this.#name; }
  }
  class CSSTransition extends Animation {
    #name;
    constructor(a, key, name) { illegal(key); super(a, null, own); this.#name = name; }
    get transitionProperty() { return this.#name; }
  }

  /** Obiekt animacji o numerze z silnika. Dla tych z arkusza powstaje przy pierwszym pytaniu. */
  const object = (id) => {
    const found = all.get(id);
    if (found) return found.self;
    const i = $.motionInfo(id), c = $.motionClock(id);
    const a = make({ id, known: true, css: true });
    [a.start, a.hold, a.rate, a.wait, a.next] = c;
    a.ready = promise();
    const e = { target: i[2], pseudo: i[3] || null, composite: i[4], timing: unpack(i), frames: null, animation: null };
    const self = new (i[0] === 'CSSTransition' ? CSSTransition : CSSAnimation)(a, own, i[1]);
    if (!a.wait) a.ready.resolve(self);
    new KeyframeEffect(e, own);
    attach(a, e);
    all.set(id, a);
    if (i[0] === 'CSSTransition') e.frames = read(e);
    settle(a, false, false);
    return self;
  };
  const getAnimations = (node, o) => $.motionList(node, node.nodeType !== 1 || !!o?.subtree, pseudoOf(o?.pseudoElement) ?? '').map(object);
  const animate = (el, frames, options) => {
    const o = typeof options === 'object' && options ? options : {};
    const effect = new KeyframeEffect(el, frames, options);
    const a = new Animation(effect, o.timeline === undefined ? timeline : o.timeline);
    if (o.id !== undefined) a.id = `${o.id}`;
    a.play();
    return a;
  };

  /** Animacja, którą w całości zakrywają późniejsze i też skończone, nie jest już potrzebna. */
  const replaceable = () => {
    const done = [...all.values()].filter((a) => !a.css && a.replace === 'active' && a.effect?.target && stateOf(a) === 'finished');
    if (done.length < 2) return;
    const covered = new Map(), removed = [];
    for (const a of done.sort((x, y) => y.id - x.id)) {
      const e = a.effect, key = e.target;
      if (!covered.has(key)) covered.set(key, new Map());
      const own = covered.get(key), place = e.pseudo ?? '';
      if (!own.has(place)) own.set(place, new Set());
      const names = $.motionNames(a.id);
      if (names.length && names.every((n) => own.get(place).has(n))) {
        removed.unshift(a);
      }
      names.forEach((n) => own.get(place).add(n));
    }
    for (const a of removed) {
      a.replace = 'removed';
      queue(a, 'remove', currentTime(a), now(a));
      store(a);
    }
  };
  /** Przed każdą klatką: rusza czekające animacje, kończy te, które dobiegły końca, i rozsyła zdarzenia. */
  const motionTick = () => {
    for (const a of [...all.values()]) {
      pull(a);
      if (!a.known) continue;
      const was = a.hold;
      settle(a, false, false);
      if (!a.css && (a.hold !== was || stateOf(a) === 'finished')) store(a);
    }
    replaceable();
  };
  const motionEvents = () => {
    const rank = (a) => (a.self instanceof CSSTransition ? 0 : a.self instanceof CSSAnimation ? 1 : 2) * 1e10 + a.id;
    const list = events.splice(0);
    list.sort((x, y) => (x[3] ?? -Infinity) - (y[3] ?? -Infinity) || rank(x[0]) - rank(y[0]));
    for (const [a, kind, currentTime, , timelineTime] of list) $.fire(a.self, 'AnimationPlaybackEvent', kind, { currentTime, timelineTime });
  };

  $.brand(AnimationTimeline, DocumentTimeline, AnimationEffect, KeyframeEffect, Animation, CSSAnimation, CSSTransition);
  return { AnimationTimeline, DocumentTimeline, AnimationEffect, KeyframeEffect, Animation, CSSAnimation, CSSTransition, timeline, animate, getAnimations, motionTick, motionEvents };
})
