// Media Source Extensions: a film that a script puts together. The frames are kept by `rf_media::mse`; here are the rules about
// what may be asked for when, and the events.
(function ($, window) {
  'use strict';
  const err = (msg, name) => name === 'QuotaExceededError' ? new ($.use(name))(msg) : new ($.use('DOMException'))(msg, name);
  const ranges = $.use('mediaRanges');
  const cannot = (what, where, why, name = 'InvalidStateError') => err(`Failed to execute '${what}' on '${where}': ${why}`, name);
  const refuse = (where, name, why) => err(`Failed to set the '${name}' property on '${where}': ${why}`, 'InvalidStateError');
  const number = (v, where, name) => { v = +v; if (!Number.isFinite(v)) throw new TypeError(`Failed to set the '${name}' property on '${where}': The provided double value is non-finite.`); return v; };
  /** MP3 and AAC without a container say nothing about time, so only the order of the frames counts. */
  const bare = (type) => /^\s*audio\/(mpeg|aac)\s*(;|$)/i.test(type);
  const form = (type) => bare(type) ? 2 : /^\s*(video|audio)\/webm/i.test(type) ? 1 : 0;
  const key = {};

  class SourceBufferList extends EventTarget {
    constructor(k) { if (k !== key) throw new TypeError('Illegal constructor'); super(); }
    get length() { let n = 0; while (Object.hasOwn(this, n)) n++; return n; }
    [Symbol.iterator]() { return Array.prototype[Symbol.iterator].call(this); }
  }
  $.handlers(SourceBufferList.prototype, 'addsourcebuffer removesourcebuffer');
  const tell = (target, event) => $.task(() => $.fire(target, 'Event', event));
  const put = (list, all) => {
    const before = [...list];
    if (before.length === all.length && before.every((b, i) => b === all[i])) return;
    for (let i = before.length; i-- > all.length;) delete list[i];
    all.forEach((value, i) => Object.defineProperty(list, i, { value, configurable: true, enumerable: true }));
    if (all.some((b) => !before.includes(b))) tell(list, 'addsourcebuffer');
    if (before.some((b) => !all.includes(b))) tell(list, 'removesourcebuffer');
  };

  class SourceBuffer extends EventTarget {
    /** `#run` changes when what was going on is called off. */
    #source; #feed; #id; #run = 0; #updating = false; #removing = false; #gone = false; #active = false; #mode = 'segments'; #offset = 0; #start = 0; #end = Infinity; #buffered = null; #bare = false;
    constructor(k, source, feed, type) { if (k !== key) throw new TypeError('Illegal constructor'); super(); this.#source = source; this.#feed = feed; this.#id = $.feedAdd(feed, form(type)); this.#kind(type); }
    #kind(type) { if ((this.#bare = bare(type))) { this.#mode = 'sequence'; $.feedSequence(this.#feed, this.#id, true); } }
    static active(b) { return b.#active; }
    static drop(b) { b.#stop(); b.#gone = true; $.feedDrop(b.#feed, b.#id); }
    #ready(throwing) {
      if (this.#gone) throw throwing('This SourceBuffer has been removed from the parent media source.');
      if (this.#updating) throw throwing("This SourceBuffer is still processing an 'appendBuffer' or 'remove' operation.");
    }
    #whole(throwing) { if ($.feedInside(this.#feed, this.#id)) throw throwing('The SourceBuffer is in the middle of a media segment.'); }
    #stop() {
      if (!this.#updating) return;
      this.#run++;
      this.#updating = this.#removing = false;
      tell(this, 'abort');
      tell(this, 'updateend');
    }
    #work(f) {
      const run = ++this.#run;
      this.#updating = true;
      $.task(() => {
        $.fire(this, 'Event', 'updatestart');
        if (run !== this.#run) return;
        const failed = f();
        this.#updating = this.#removing = false;
        $.fire(this, 'Event', failed ? 'error' : 'update');
        $.fire(this, 'Event', 'updateend');
        if (failed) finish(this.#source, 'decode');
      });
    }
    get updating() { return this.#updating; }
    get mode() { return this.#mode; }
    set mode(v) {
      v = `${v}`;
      if (v !== 'segments' && v !== 'sequence') return;
      const no = (why) => refuse('SourceBuffer', 'mode', why);
      this.#ready(no);
      if (this.#bare && v === 'segments') throw new TypeError("Failed to set the 'mode' property on 'SourceBuffer': The mode value provided (segments) is invalid for a byte stream format that uses generated timestamps.");
      reopen(this.#source);
      this.#whole(no);
      this.#mode = v;
      $.feedSequence(this.#feed, this.#id, v === 'sequence');
    }
    get timestampOffset() { return this.#offset; }
    set timestampOffset(v) {
      v = number(v, 'SourceBuffer', 'timestampOffset');
      const no = (why) => refuse('SourceBuffer', 'timestampOffset', why);
      this.#ready(no);
      reopen(this.#source);
      this.#whole(no);
      this.#offset = v;
      $.feedOffset(this.#feed, this.#id, v);
    }
    get appendWindowStart() { return this.#start; }
    set appendWindowStart(v) {
      v = number(v, 'SourceBuffer', 'appendWindowStart');
      this.#ready((why) => refuse('SourceBuffer', 'appendWindowStart', why));
      if (v < 0 || v >= this.#end) throw new TypeError(`Failed to set the 'appendWindowStart' property on 'SourceBuffer': The value provided (${v}) is outside the range [0, ${this.#end}).`);
      $.feedWindow(this.#feed, this.#id, this.#start = v, this.#end);
    }
    get appendWindowEnd() { return this.#end; }
    set appendWindowEnd(v) {
      v = +v;
      this.#ready((why) => refuse('SourceBuffer', 'appendWindowEnd', why));
      if (!(v > this.#start)) throw new TypeError(`Failed to set the 'appendWindowEnd' property on 'SourceBuffer': The value provided (${v}) is not greater than the minimum bound (${this.#start}).`);
      $.feedWindow(this.#feed, this.#id, this.#start, this.#end = v);
    }
    get buffered() {
      if (this.#gone) throw err("Failed to read the 'buffered' property from 'SourceBuffer': This SourceBuffer has been removed from the parent media source.", 'InvalidStateError');
      // The same object as long as nothing has changed.
      const list = $.feedBuffered(this.#feed, this.#id), old = this.#buffered;
      return old && `${old.list}` === `${list}` ? old.ranges : (this.#buffered = { list, ranges: ranges(list) }).ranges;
    }
    appendBuffer(data) {
      if (!ArrayBuffer.isView(data) && Object.prototype.toString.call(data) !== '[object ArrayBuffer]') throw new TypeError("Failed to execute 'appendBuffer' on 'SourceBuffer': parameter 1 is not of type 'ArrayBuffer' or 'ArrayBufferView'.");
      this.#ready((why) => cannot('appendBuffer', 'SourceBuffer', why));
      if (broken(this.#source)) throw cannot('appendBuffer', 'SourceBuffer', 'The HTMLMediaElement.error attribute is not null.');
      reopen(this.#source);
      if (!$.feedAppend(this.#feed, this.#id, data)) throw cannot('appendBuffer', 'SourceBuffer', 'The SourceBuffer is full, and cannot free space to append additional buffers.', 'QuotaExceededError');
      this.#work(() => {
        const found = $.feedParse(this.#feed, this.#id);
        if (this.#mode === 'sequence') this.#offset = $.feedOffset(this.#feed, this.#id);
        if (found === null) return true;
        if (found) { this.#active = true; arrange(this.#source); }
      });
    }
    remove(start, end) {
      if (arguments.length < 2) throw new TypeError(`Failed to execute 'remove' on 'SourceBuffer': 2 arguments required, but only ${arguments.length} present.`);
      start = number(start, 'SourceBuffer', 'start');
      end = +end;
      this.#ready((why) => cannot('remove', 'SourceBuffer', why));
      const all = this.#source.duration;
      if (!(start >= 0 && start <= all)) throw new TypeError(`Failed to execute 'remove' on 'SourceBuffer': The start provided (${start}) is outside the range (0, ${all}).`);
      if (!(end > start)) throw new TypeError(`Failed to execute 'remove' on 'SourceBuffer': The end value provided (${end}) must be greater than the start value provided (${start}).`);
      reopen(this.#source);
      this.#removing = true;
      this.#work(() => { $.feedRemove(this.#feed, this.#id, start, end); });
    }
    abort() {
      const no = (why) => cannot('abort', 'SourceBuffer', why);
      if (this.#gone) throw no('This SourceBuffer has been removed from the parent media source.');
      if (this.#source.readyState !== 'open') throw no("The parent media source's 'readyState' is not 'open'.");
      if (this.#removing) throw no('Aborting asynchronous remove() operation is disallowed.');
      this.#stop();
      $.feedReset(this.#feed, this.#id);
      $.feedWindow(this.#feed, this.#id, this.#start = 0, this.#end = Infinity);
    }
    changeType(type) {
      if (!arguments.length) throw new TypeError("Failed to execute 'changeType' on 'SourceBuffer': 1 argument required, but only 0 present.");
      if ((type = `${type}`) === '') throw new TypeError("Failed to execute 'changeType' on 'SourceBuffer': The type provided is empty.");
      this.#ready((why) => cannot('changeType', 'SourceBuffer', why));
      if (!fits(type)) throw cannot('changeType', 'SourceBuffer', `The type provided ('${type}') is not supported.`, 'NotSupportedError');
      reopen(this.#source);
      $.feedRetype(this.#feed, this.#id, form(type));
      this.#kind(type);
    }
  }
  const { active, drop } = SourceBuffer;
  delete SourceBuffer.active;
  delete SourceBuffer.drop;
  $.handlers(SourceBuffer.prototype, 'updatestart update updateend error abort');

  /** Without a list of codecs nobody can promise anything. */
  const sure = (type) => bare(type) ? $.canPlay(type) !== '' : /^\s*(video|audio)\/(mp4|webm)\s*;/i.test(type) && /;\s*codecs\s*=\s*"?[^",;]*[^",;\s]/i.test(type) && $.canPlay(type) !== '';
  const fits = (type) => sure(type) || /^\s*(video|audio)\/(mp4|webm)\s*$/i.test(type) && $.canPlay(type) !== '';

  const all = new WeakMap();
  /** What a source has inside. The film may have left it a moment ago. */
  const inside = { get(source) {
    const s = all.get(source);
    if (s.film && !$.filmHas(s.film, s.feed)) $.filmLeft(s.film);
    return s;
  } };
  class MediaSource extends EventTarget {
    constructor() {
      super();
      all.set(this, { feed: $.feedNew(), state: 'closed', film: null, all: new SourceBufferList(key), active: new SourceBufferList(key) });
    }
    static get canConstructInDedicatedWorker() { return false; }
    static isTypeSupported(type) {
      if (!arguments.length) throw new TypeError("Failed to execute 'isTypeSupported' on 'MediaSource': 1 argument required, but only 0 present.");
      return sure(`${type}`);
    }
    get readyState() { return inside.get(this).state; }
    get sourceBuffers() { return inside.get(this).all; }
    get activeSourceBuffers() { return inside.get(this).active; }
    get duration() { const s = inside.get(this); return s.state === 'closed' ? NaN : $.feedDuration(s.feed); }
    set duration(v) {
      v = +v;
      const s = inside.get(this);
      if (!(v >= 0)) throw new TypeError(`Failed to set the 'duration' property on 'MediaSource': The value provided (${v}) is ${v < 0 ? 'negative' : 'not a number'}.`);
      open(s, (why) => refuse('MediaSource', 'duration', why));
      resize(s, v);
    }
    addSourceBuffer(type) {
      if (!arguments.length) throw new TypeError("Failed to execute 'addSourceBuffer' on 'MediaSource': 1 argument required, but only 0 present.");
      if ((type = `${type}`) === '') throw new TypeError("Failed to execute 'addSourceBuffer' on 'MediaSource': The type provided is empty.");
      const s = inside.get(this), no = (why, name) => cannot('addSourceBuffer', 'MediaSource', why, name);
      if (!fits(type)) throw no(`The type provided ('${type}') is unsupported.`, 'NotSupportedError');
      if (s.state !== 'open') throw no("The MediaSource's readyState is not 'open'.");
      if (s.all.length >= 16 || s.film.readyState > 0) throw no('This MediaSource has reached the limit of SourceBuffer objects it can handle. No additional SourceBuffer objects may be added.', 'QuotaExceededError');
      const b = new SourceBuffer(key, this, s.feed, type);
      put(s.all, [...s.all, b]);
      return b;
    }
    removeSourceBuffer(b) {
      const s = inside.get(this);
      if (!(b instanceof SourceBuffer)) throw new TypeError("Failed to execute 'removeSourceBuffer' on 'MediaSource': parameter 1 is not of type 'SourceBuffer'.");
      if (![...s.all].includes(b)) throw cannot('removeSourceBuffer', 'MediaSource', 'The SourceBuffer provided is not contained in this MediaSource.', 'NotFoundError');
      drop(b);
      put(s.active, [...s.active].filter((x) => x !== b));
      put(s.all, [...s.all].filter((x) => x !== b));
    }
    endOfStream(why) {
      if (why !== undefined && (why = `${why}`) !== 'network' && why !== 'decode') throw new TypeError(`Failed to execute 'endOfStream' on 'MediaSource': The provided value '${why}' is not a valid enum value of type EndOfStreamError.`);
      open(inside.get(this), (text) => cannot('endOfStream', 'MediaSource', text));
      finish(this, why);
    }
    setLiveSeekableRange(start, end) {
      const s = inside.get(this);
      start = +start; end = +end;
      if (s.state !== 'open') throw cannot('setLiveSeekableRange', 'MediaSource', "The MediaSource's readyState is not 'open'.");
      if (!(start >= 0 && start <= end)) throw new TypeError(`Failed to execute 'setLiveSeekableRange' on 'MediaSource': The start value provided (${start}) must be between 0 and the end value provided (${end}).`);
      $.feedLive(s.feed, start, end);
    }
    clearLiveSeekableRange() {
      const s = inside.get(this);
      if (s.state !== 'open') throw cannot('clearLiveSeekableRange', 'MediaSource', "The MediaSource's readyState is not 'open'.");
      $.feedLive(s.feed);
    }
  }
  $.handlers(MediaSource.prototype, 'sourceopen sourceended sourceclose');
  $.brand(MediaSource, SourceBuffer, SourceBufferList);

  const open = (s, no) => {
    if (s.state !== 'open') throw no("The MediaSource's readyState is not 'open'.");
    if ([...s.all].some((b) => b.updating)) throw no("The 'updating' attribute is true on one or more of this MediaSource's SourceBuffers.");
  };
  const resize = (s, v) => {
    const now = $.feedDuration(s.feed);
    if (v === now) return;
    const [start, end] = $.feedHighest(s.feed);
    if (v < start) throw refuse('MediaSource', 'duration', 'Setting duration below highest presentation timestamp of any buffered coded frames is disallowed. Instead, first do asynchronous remove(newDuration, oldDuration) on all sourceBuffers, where newDuration < oldDuration.');
    v = Math.max(v, end);
    // Asked first, because the player may keep the place inside the new length at once.
    const beyond = s.film.currentTime > v;
    $.feedDuration(s.feed, v);
    if (beyond) s.film.currentTime = v;
  };
  const broken = (source) => { const { film } = inside.get(source); return !film || film.error !== null; };
  const reopen = (source) => {
    const s = inside.get(source);
    if (s.state !== 'ended') return;
    s.state = 'open';
    $.feedEnd(s.feed, false);
    tell(source, 'sourceopen');
  };
  const finish = (source, why) => {
    const s = inside.get(source);
    if (s.state === 'closed') return;
    s.state = 'ended';
    tell(source, 'sourceended');
    if (why) return $.feedFail(s.feed, why === 'network');
    const end = $.feedHighest(s.feed)[1];
    $.feedDuration(s.feed, end);
    $.feedEnd(s.feed, true);
  };
  const arrange = (source) => { const s = inside.get(source); put(s.active, [...s.all].filter(active)); };

  // --- The film it belongs to ---
  const films = new WeakMap();
  /** An address may be taken back as soon as a film has been given it. */
  const left = new Map();
  $.revoking = (url, b) => { if (b instanceof MediaSource && $.filmAwaits(url)) left.set(url, b); };
  /** Gives the film what is behind the address, if that is a source that no other film has. `undefined` when it is something else. */
  const mediaSource = (url, film) => {
    const b = left.get(url) ?? $.blobs?.get(url);
    left.delete(url);
    if (!(b instanceof MediaSource)) return undefined;
    const s = inside.get(b);
    if (s.state !== 'closed') return null;
    $.filmLeft(film);
    s.state = 'open';
    films.set(film, b);
    // Only from now on: the film gets it when this returns.
    $.task(() => { if (films.get(film) === b) s.film = film; });
    tell(b, 'sourceopen');
    return s.feed;
  };
  $.use('mediaEvent');
  $.filmLeft = (film) => {
    const b = films.get(film), s = b && all.get(b);
    if (!b) return;
    films.delete(film);
    for (const x of s.all) drop(x);
    put(s.active, []);
    put(s.all, []);
    $.feedClose(s.feed);
    s.state = 'closed';
    s.film = null;
    tell(b, 'sourceclose');
  };

  // --- What plays here, and how well ---
  const bad = (why) => { throw new TypeError(`Failed to execute 'decodingInfo' on 'MediaCapabilities': ${why}`); };
  const positive = (v, name) => { v = Number(v); if (!Number.isFinite(v) || v < 0) bad(`The provided value for '${name}' is not valid.`); return v; };
  /** One track of the question. Its type may say one codec and nothing else. */
  const track = (t, kind, needed) => {
    for (const k of needed) if (t[k] === undefined) bad(`Failed to read the '${k}' property: Required member is undefined.`);
    const type = String(t.contentType), rest = type.split(';').slice(1);
    const strange = /codecs\s*=\s*"?(opus|vorbis|flac|mp4a|mp3|ac-3|ec-3)/i.test(type) !== (kind === 'audio');
    // Only these files hold one kind of sound, so they need not name it.
    if (rest.length ? strange : !/^\s*audio\/(mpeg|mp3|aac|flac|wav)\s*$/i.test(type)) bad(`The provided contentType does not name one ${kind} codec.`);
    if (!new RegExp(`^\\s*(${kind}|application)/[\\w.+-]+\\s*(;|$)`, 'i').test(type) || rest.length > 1 || rest.some((r) => !/^\s*codecs\s*=\s*("[^",]+"|[^",\s]+)\s*$/i.test(r))) bad(`The provided contentType is not a valid ${kind} type with one codec.`);
    return type;
  };
  class MediaCapabilities {
    constructor(key) { if (key !== $) throw new TypeError('Illegal constructor'); }
    async decodingInfo(q) {
      if (q === null || typeof q !== 'object') bad('The provided value is not of type \'MediaDecodingConfiguration\'.');
      const { type, video, audio } = q;
      if (!['file', 'media-source', 'webrtc'].includes(type)) bad(`The provided value '${type}' is not a valid enum value of type MediaDecodingType.`);
      if (video === undefined && audio === undefined) bad('The configuration dictionary has neither |video| nor |audio| specified and needs at least one of them.');
      const types = [];
      let pixels = 0, plain = true;
      if (video !== undefined) {
        types.push(track(video, 'video', ['contentType', 'width', 'height', 'bitrate', 'framerate']));
        // Nothing here turns high dynamic range into the colours of the screen, so it is not promised.
        for (const [k, ...known] of [['transferFunction', 'srgb', 'pq', 'hlg'], ['colorGamut', 'srgb', 'p3', 'rec2020'], ['hdrMetadataType', '', 'smpteSt2086', 'smpteSt2094-10', 'smpteSt2094-40']]) {
          const v = video[k];
          if (v !== undefined && (v === '' || !known.includes(String(v)))) bad(`The provided value '${v}' is not a valid enum value of '${k}'.`);
          plain &&= v === undefined || v === 'srgb';
        }
        positive(video.bitrate, 'bitrate');
        const rate = positive(video.framerate, 'framerate');
        if (rate === 0) bad('The provided framerate is not valid.');
        pixels = positive(video.width, 'width') * positive(video.height, 'height') * rate;
      }
      if (audio !== undefined) types.push(track(audio, 'audio', ['contentType']));
      if (q.keySystemConfiguration !== undefined && type === 'webrtc') bad('Keys do not go with webrtc.');
      const plays = type === 'media-source' ? sure : (t) => $.canPlay(t) !== '';
      const supported = type !== 'webrtc' && q.keySystemConfiguration === undefined && plain && types.every(plays);
      // The processor decodes: 1080p at 60 frames is what it was measured to keep up with, and past 720p at 30 it is not cheap.
      return { supported, smooth: supported && pixels <= 1920 * 1088 * 60, powerEfficient: supported && pixels <= 1280 * 720 * 30, keySystemAccess: null, configuration: q };
    }
    async encodingInfo(q) { return { supported: false, smooth: false, powerEfficient: false, configuration: q }; }
  }
  return { MediaSource, SourceBuffer, SourceBufferList, mediaSource, MediaCapabilities, mediaCapabilities: new MediaCapabilities($) };
})
