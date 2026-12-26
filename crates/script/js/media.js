// Films and sounds: ranges, errors, the promises of play(), and an element on the whole screen.
(function ($, window) {
  'use strict';
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);

  class TimeRanges {
    #list;
    constructor(key, list) { if (key !== $) throw new TypeError('Illegal constructor'); this.#list = list; }
    #at(i, end, what) {
      if (arguments.length && i === undefined) throw new TypeError(`Failed to execute '${what}' on 'TimeRanges': 1 argument required, but only 0 present.`);
      const n = i >>> 0;
      if (n >= this.length) throw err(`Failed to execute '${what}' on 'TimeRanges': The index provided (${n}) is greater than or equal to the maximum bound (${this.length}).`, 'IndexSizeError');
      return this.#list[2 * n + end];
    }
    get length() { return this.#list.length / 2; }
    start(index) { return this.#at(index, 0, 'start'); }
    end(index) { return this.#at(index, 1, 'end'); }
  }
  class MediaError {
    #code; #message;
    constructor(key, code, message) { if (key !== $) throw new TypeError('Illegal constructor'); this.#code = code; this.#message = message; }
    get code() { return this.#code; }
    get message() { return this.#message; }
  }
  ['MEDIA_ERR_ABORTED', 'MEDIA_ERR_NETWORK', 'MEDIA_ERR_DECODE', 'MEDIA_ERR_SRC_NOT_SUPPORTED'].forEach((k, i) => { for (const o of [MediaError, MediaError.prototype]) Object.defineProperty(o, k, { value: i + 1, enumerable: true }); });
  // Subtitles are not drawn yet, but players add them without asking.
  class TextTrack extends EventTarget {
    #cues = []; #about; #mode = 'hidden';
    constructor(key, kind, label, language) { if (key !== $) throw new TypeError('Illegal constructor'); super(); this.#about = { kind, label, language }; }
    get kind() { return this.#about.kind; }
    get label() { return this.#about.label; }
    get language() { return this.#about.language; }
    get id() { return ''; }
    get mode() { return this.#mode; }
    set mode(v) { if (['disabled', 'hidden', 'showing'].includes(`${v}`)) this.#mode = `${v}`; }
    get cues() { return this.mode === 'disabled' ? null : this.#cues; }
    get activeCues() { return this.mode === 'disabled' ? null : []; }
    addCue(cue) { this.#cues.push(cue); }
    removeCue(cue) { const i = this.#cues.indexOf(cue); if (i < 0) throw err("Failed to execute 'removeCue' on 'TextTrack': The specified cue is not listed in the TextTrack's list of cues.", 'NotFoundError'); this.#cues.splice(i, 1); }
  }
  class TextTrackList extends EventTarget {
    constructor(key) { if (key !== $) throw new TypeError('Illegal constructor'); super(); }
    get length() { let n = 0; while (n in this) n++; return n; }
    getTrackById() { return null; }
    [Symbol.iterator]() { return Array.prototype[Symbol.iterator].call(this); }
  }
  $.handlers(TextTrackList.prototype, 'addtrack change removetrack');
  $.handlers(TextTrack.prototype, 'cuechange');
  $.brand(TimeRanges, MediaError, TextTrack, TextTrackList);

  const tracks = new WeakMap(), errors = new WeakMap();
  // The track of a `<track>` belongs to its element, the others to their film.
  const mediaTrackOf = (el) => { let t = tracks.get(el); if (!t) { tracks.set(el, t = new TextTrack($, el.kind, el.label, el.srclang)); t.mode = 'disabled'; } return t; };
  const added = new WeakMap();
  const mediaTracks = (el) => {
    let list = tracks.get(el);
    if (!list) { tracks.set(el, list = new TextTrackList($)); added.set(el, []); }
    const now = [...[...el.children].filter((c) => c.localName === 'track').map(mediaTrackOf), ...added.get(el)];
    for (let i = list.length; i-- > now.length;) delete list[i];
    now.forEach((value, i) => Object.defineProperty(list, i, { value, configurable: true, enumerable: true }));
    return list;
  };
  const mediaAddTrack = (el, kind, label = '', language = '') => {
    if (!['subtitles', 'captions', 'descriptions', 'chapters', 'metadata'].includes(`${kind}`)) throw new TypeError(`Failed to execute 'addTextTrack' on 'HTMLMediaElement': The provided value '${kind}' is not a valid enum value of type TextTrackKind.`);
    const t = new TextTrack($, `${kind}`, `${label}`, `${language}`);
    mediaTracks(el);
    added.get(el).push(t);
    return t;
  };
  const mediaError = (el, code, message) => {
    let e = errors.get(el);
    if (!e || e.code !== code || e.message !== message) errors.set(el, e = new MediaError($, code, message));
    return e;
  };

  // --- play() ---
  const waiting = new Map();
  /** A sound that plays belongs to nobody but us: `new Audio(url).play()` has to be heard to the end. */
  const playing = new Set();
  const refusals = {
    '+abort': ['The play() request was interrupted by a call to pause().', 'AbortError'],
    '+unsupported': ['Failed to load because no supported source was found.', 'NotSupportedError'],
    '+refused': ["play() failed because the user didn't interact with the document first.", 'NotAllowedError']
  };
  const mediaPlay = (el) => new Promise((ok, no) => {
    if (!waiting.has(el)) waiting.set(el, []);
    waiting.get(el).push([ok, no]);
    $.filmPlay(el);
  });

  // --- requestVideoFrameCallback ---
  const watchers = new Map(), called = new Map();
  let last = 0;
  const mediaWatch = (el, f) => {
    if (typeof f !== 'function') throw new TypeError("Failed to execute 'requestVideoFrameCallback' on 'HTMLVideoElement': parameter 1 is not of type 'Function'.");
    if (!watchers.has(el)) watchers.set(el, new Map());
    watchers.get(el).set(++last, f);
    $.filmWatch(el);
    return last;
  };
  const mediaUnwatch = (el, ...id) => {
    if (!id.length) throw new TypeError("Failed to execute 'cancelVideoFrameCallback' on 'HTMLVideoElement': 1 argument required, but only 0 present.");
    for (const m of [watchers, called]) m.get(el)?.delete(id[0] | 0);
  };
  const fresh = new Set();
  /** Before the callbacks of `requestAnimationFrame`, so what they paint goes with the picture. */
  const mediaFrames = (now) => {
    for (const el of [...fresh]) {
      const list = watchers.get(el);
      fresh.delete(el);
      watchers.delete(el);
      if (!list) continue;
      called.set(el, list);
      const at = performance.now(), about = { presentationTime: at, expectedDisplayTime: now, width: el.videoWidth, height: el.videoHeight, mediaTime: $.filmShown(el), presentedFrames: el.getVideoPlaybackQuality().totalVideoFrames, processingDuration: 0 };
      for (const f of list.values()) {
        try { f(now, about); } catch (e) { $.report(e); }
      }
      called.delete(el);
    }
  };

  // --- The whole screen ---
  let entering = [], leaving = [];
  const requestFullscreen = (el) => new Promise((ok, no) => {
    const fail = () => { $.fire(el, 'Event', 'fullscreenerror', null, true); no(new TypeError('Permissions check failed')); };
    if (!el.isConnected || !$.fill(el)) return fail();
    entering.push(ok);
  });
  const exitFullscreen = () => new Promise((ok, no) => {
    if (!$.isFull()) return no(new TypeError('Document not active'));
    leaving.push(ok);
    $.fill(null);
  });

  const mediaEvent = (el, event) => {
    if (event === 'fullscreenchange') {
      const list = $.isFull() ? entering : leaving;
      list.splice(0).forEach((ok) => ok());
      return;
    }
    if (event === '+frame') { fresh.add(el); return; }
    if (event === 'play') playing.add(el);
    if (event === 'emptied' || event === '+left') $.filmLeft?.(el);
    if (event === 'pause' || event === 'ended' || event === 'error' || event === 'emptied') playing.delete(el);
    const list = event[0] === '+' && waiting.get(el);
    if (!list) return;
    waiting.delete(el);
    for (const [ok, no] of list) event === '+play' ? ok() : no(err(...refusals[event]));
  };

  return {
    TimeRanges, MediaError, TextTrack, TextTrackList, mediaRanges: (list) => new TimeRanges($, list), mediaError, mediaTracks, mediaTrackOf, mediaAddTrack, mediaPlay, mediaEvent, mediaWatch, mediaUnwatch, mediaFrames, requestFullscreen, exitFullscreen,
    mediaQuality: (all, late) => ({ creationTime: performance.now(), totalVideoFrames: all, droppedVideoFrames: late, corruptedVideoFrames: 0 })
  };
})
