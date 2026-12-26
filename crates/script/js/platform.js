// What `navigator` and `window` offer beyond the page itself: clipboard, position, devices, locks, tasks and windows.
// Anything that would need the user's consent answers like in a browser in which the user refused.
(function ($, window) {
  'use strict';
  const DOMException = $.use('DOMException');
  const only = (key) => { if (key !== $) throw new TypeError('Illegal constructor'); };
  const err = (name, msg) => new DOMException(msg, name);
  const refuse = (msg) => Promise.reject(err('NotAllowedError', msg));

  // --- Clipboard ---
  // What may be done with a transfer: everything, reading, or only asking what is there. After its event nothing is left of it.
  const WRITE = 0, READ = 1, PEEK = 2, GONE = 3;
  class DataTransferItem {
    #kind; #type; #data; #owner;
    constructor(key, kind, type, data, owner) { only(key); this.#kind = kind; this.#type = type; this.#data = data; this.#owner = owner; }
    get kind() { return this.#open(GONE) ? this.#kind : ''; }
    get type() { return this.#open(GONE) ? this.#type : ''; }
    getAsString(f) { if (this.#kind === 'string' && f && this.#open(PEEK)) $.task(f, this.#data); }
    getAsFile() { return this.#kind === 'file' && this.#open(PEEK) ? this.#data : null; }
    webkitGetAsEntry() { return null; }
    #open(mode) { return modeOf(this.#owner) < mode; }
    static data(i) { return i.#data; }
    static kind(i) { return i.#kind; }
  }
  const { data: dataOf, kind: kindOf } = DataTransferItem;
  delete DataTransferItem.data;
  delete DataTransferItem.kind;
  class DataTransferItemList {
    #all = []; #owner;
    constructor(key, owner) { only(key); this.#owner = owner; }
    get length() { return this.#all.length; }
    add(data, type) {
      const file = data instanceof $.use('File'), kind = file ? 'file' : 'string';
      type = file ? data.type : `${type}`.toLowerCase();
      if (modeOf(this.#owner) !== WRITE) return null;
      if (!file && this.#all.some((x) => kindOf(x) === kind && x.type === type)) throw err('NotSupportedError', `An item already exists for type '${type}'.`);
      return this.#put(kind, type, file ? data : `${data}`);
    }
    remove(i) {
      if (modeOf(this.#owner) !== WRITE) throw err('InvalidStateError', 'The transfer can only be read now.');
      this.#all.splice(i, 1);
      this.#show();
    }
    clear() { if (modeOf(this.#owner) === WRITE) this.#empty(); }
    [Symbol.iterator]() { return this.#all.values(); }
    #put(kind, type, data) {
      const item = new DataTransferItem($, kind, type, data, this.#owner);
      this.#all.push(item);
      this.#show();
      return item;
    }
    #empty() { this.#all = []; this.#show(); }
    #show() {
      for (const k of Object.keys(this)) delete this[k];
      this.#all.forEach((x, i) => { this[i] = x; });
    }
    static put(l, ...item) { return l.#put(...item); }
    static empty(l) { l.#empty(); }
  }
  const { put: putIn, empty: emptied } = DataTransferItemList;
  delete DataTransferItemList.put;
  delete DataTransferItemList.empty;
  const format = (f) => { f = `${f}`.toLowerCase(); return f === 'text' ? 'text/plain' : f === 'url' ? 'text/uri-list' : f; };
  const EFFECTS = ['none', 'copy', 'link', 'move'], ALLOWED = ['none', 'copy', 'copyLink', 'copyMove', 'link', 'linkMove', 'move', 'all', 'uninitialized'];
  class DataTransfer {
    #mode = WRITE; #items = new DataTransferItemList($, this); #drop = 'none'; #allowed = 'none';
    get items() { return this.#items; }
    get types() { return Object.freeze([...new Set([...this.#items].map((x) => kindOf(x) === 'file' ? 'Files' : x.type))]); }
    get files() { return $.use('fileList')(this.#mode < PEEK ? [...this.#items].filter((x) => kindOf(x) === 'file').map(dataOf) : []); }
    get dropEffect() { return this.#drop; }
    set dropEffect(v) { if (EFFECTS.includes(v)) this.#drop = v; }
    get effectAllowed() { return this.#allowed; }
    set effectAllowed(v) { if (this.#mode === WRITE && ALLOWED.includes(v)) this.#allowed = v; }
    getData(f) {
      const x = this.#mode < PEEK && this.#find(format(f));
      // `url` means the first address of the list.
      return !x ? '' : `${f}`.toLowerCase() === 'url' ? dataOf(x).split(/\r?\n/).find((l) => l && !l.startsWith('#')) ?? '' : dataOf(x);
    }
    setData(f, data) {
      if (this.#mode !== WRITE) return;
      this.clearData(f);
      this.#items.add(`${data}`, format(f));
    }
    clearData(f) {
      if (this.#mode !== WRITE) return;
      const all = [...this.#items];
      for (let i = all.length - 1; i >= 0; i--) if (kindOf(all[i]) === 'string' && (f === undefined || all[i].type === format(f))) this.#items.remove(i);
    }
    setDragImage() {}
    #find(type) { return [...this.#items].find((x) => kindOf(x) === 'string' && x.type === type); }
    static mode(t) { return t.#mode; }
    static open(mode, texts, files, allowed, effect) {
      const t = new DataTransfer();
      for (let i = 0; i < texts.length; i += 2) putIn(t.#items, 'string', texts[i], mode < PEEK ? texts[i + 1] : '');
      for (const f of files) putIn(t.#items, 'file', f.type, mode < PEEK ? f : null);
      t.#mode = mode; t.#allowed = allowed; t.#drop = effect;
      return t;
    }
    static close(t) {
      const out = [t.#allowed, t.#drop, ...[...t.#items].filter((x) => kindOf(x) === 'string').flatMap((x) => [x.type, dataOf(x)])];
      t.#mode = GONE;
      emptied(t.#items);
      return out;
    }
  }
  const { mode: modeOf, open: openTransfer, close: closeTransfer } = DataTransfer;
  delete DataTransfer.mode;
  delete DataTransfer.open;
  delete DataTransfer.close;
  /** A transfer for one event. Files come as five values each: a number or bytes, name, type, size and time. */
  const transfer = (mode, texts, flat, allowed, effect) => openTransfer(mode, texts, flat.length ? $.use('filesOf')(flat) : [], allowed, effect);

  class ClipboardItem {
    #data; #style;
    constructor(data, { presentationStyle = 'unspecified' } = {}) {
      this.#data = { ...data };
      this.#style = presentationStyle;
      if (!Object.keys(this.#data).length) throw new TypeError("Failed to construct 'ClipboardItem': Empty dictionary argument");
    }
    get types() { return Object.freeze(Object.keys(this.#data)); }
    get presentationStyle() { return this.#style; }
    async getType(type) {
      if (!Object.hasOwn(this.#data, type)) throw err('NotFoundError', `The type '${type}' was not found`);
      const v = await this.#data[type], Blob = $.use('Blob');
      return v instanceof Blob ? v : new Blob([v], { type });
    }
    static supports(type) { return ['text/plain', 'text/html', 'image/png'].includes(type); }
  }
  class Clipboard extends EventTarget {
    constructor(key) { only(key); super(); }
    // Writing is allowed right after the user has done something. Nobody may read what the user has copied elsewhere.
    async writeText(text) {
      if (!$.copy(`${text}`)) throw err('NotAllowedError', "Failed to execute 'writeText' on 'Clipboard': Write permission denied.");
    }
    async write(items) {
      const text = [...items].find((x) => x.types.includes('text/plain'));
      if (!text) throw err('NotAllowedError', 'Only text can be written to the clipboard.');
      await this.writeText(await (await text.getType('text/plain')).text());
    }
    readText() { return refuse('Read permission denied.'); }
    read() { return refuse('Read permission denied.'); }
  }
  // --- Position ---
  class GeolocationPositionError {
    constructor(key) { only(key); }
    get code() { return 1; }
    get message() { return 'User denied Geolocation'; }
  }
  for (const o of [GeolocationPositionError, GeolocationPositionError.prototype]) ['PERMISSION_DENIED', 'POSITION_UNAVAILABLE', 'TIMEOUT'].forEach((k, i) => Object.defineProperty(o, k, { value: i + 1, enumerable: true }));
  class GeolocationPosition { constructor(key) { only(key); } }
  class GeolocationCoordinates { constructor(key) { only(key); } }
  $.attributes(GeolocationPosition, 'coords timestamp');
  $.attributes(GeolocationCoordinates, 'latitude longitude altitude accuracy altitudeAccuracy heading speed');
  let watches = 0;
  const locate = (ok, bad) => {
    if (typeof ok !== 'function') throw new TypeError("Failed to execute on 'Geolocation': parameter 1 is not of type 'Function'.");
    if (typeof bad === 'function') $.task(bad, new GeolocationPositionError($));
  };
  class Geolocation {
    constructor(key) { only(key); }
    getCurrentPosition(ok, bad) { locate(ok, bad); }
    watchPosition(ok, bad) { locate(ok, bad); return ++watches; }
    clearWatch() {}
  }

  // --- Devices, permissions, storage ---
  class MediaDevices extends EventTarget {
    constructor(key) { only(key); super(); }
    async enumerateDevices() { return []; }
    getSupportedConstraints() { return {}; }
    getUserMedia() { return refuse('Permission denied'); }
    getDisplayMedia() { return refuse('Permission denied'); }
  }
  $.handlers(MediaDevices.prototype, 'devicechange');
  // Names of what this browser doesn't have at all are unknown to it, and nothing here is granted without the user's action.
  const NAMES = ['clipboard-write', 'geolocation', 'notifications', 'camera', 'microphone', 'clipboard-read', 'midi', 'push', 'persistent-storage', 'screen-wake-lock', 'local-fonts', 'window-management', 'idle-detection', 'payment-handler'];
  class PermissionStatus extends EventTarget {
    #name;
    constructor(key, name) { only(key); super(); this.#name = name; }
    get name() { return this.#name; }
    get state() { return this.#name === 'clipboard-write' && $.mayCopy() ? 'granted' : 'denied'; }
  }
  $.handlers(PermissionStatus.prototype, 'change');
  class Permissions {
    constructor(key) { only(key); }
    async query(d) {
      const name = `${d?.name}`;
      if (!NAMES.includes(name)) throw new TypeError(`Failed to execute 'query' on 'Permissions': Failed to read the 'name' property from 'PermissionDescriptor': The provided value '${name}' is not a valid enum value of type PermissionName.`);
      return new PermissionStatus($, name);
    }
  }
  class StorageManager {
    constructor(key) { only(key); }
    async estimate() { return $.dbSize(); }
    async persisted() { return false; }
    async persist() { return false; }
  }
  class UserActivation {
    constructor(key) { only(key); }
    get isActive() { return $.active(); }
    get hasBeenActive() { return $.active(true); }
  }

  // --- Locks ---
  class Lock {
    #name; #mode;
    constructor(key, name, mode) { only(key); this.#name = name; this.#mode = mode; }
    get name() { return this.#name; }
    get mode() { return this.#mode; }
  }
  // The locks are shared with other tabs and workers of the site, see `locks.rs`.
  const GRANTED = 0;
  const hold = async (r) => {
    // It may have been given up a moment ago.
    if (r.held) return;
    r.held = true;
    try {
      const v = await r.run(new Lock($, r.name, r.mode));
      $.lockFree(r.id);
      r.done(v);
    } catch (e) {
      $.lockFree(r.id);
      r.fail(e);
    }
  };
  class LockManager {
    constructor(key) { only(key); }
    request(name, o, run) {
      if (run === undefined) [o, run] = [{}, o];
      const { mode = 'exclusive', ifAvailable = false, steal = false, signal } = o ?? {};
      return new Promise((done, fail) => {
        if (typeof run !== 'function') throw new TypeError("Failed to execute 'request' on 'LockManager': parameter 2 is not of type 'Function'.");
        if (mode !== 'exclusive' && mode !== 'shared') throw new TypeError(`The provided value '${mode}' is not a valid enum value of type LockMode.`);
        name = `${name}`;
        if (name.startsWith('-') || steal && (ifAvailable || mode === 'shared') || signal && (steal || ifAvailable)) throw err('NotSupportedError', 'These options of a lock do not go together.');
        signal?.throwIfAborted();
        const r = { name, mode, run, done, fail, held: false };
        const news = (what) => {
          if (what === GRANTED) hold(r);
          else { $.lockFree(r.id); fail(err('AbortError', "Lock broken by another request with the 'steal' option.")); }
        };
        const id = $.lockAsk(['w' + name], mode === 'shared', steal ? 2 : ifAvailable ? 1 : 0, news);
        r.id = Math.abs(id);
        if (id >= 0) $.task(async () => { if (id) hold(r); else done((async () => run(null))()); });
        if (signal) $.onAbort(signal, () => { if (!r.held) { $.lockFree(r.id); r.held = true; fail(signal.reason); } });
      });
    }
    async query() {
      const all = $.lockList().filter(([name]) => name[0] === 'w').map(([name, shared, held, clientId]) => ({ held, show: { name: name.slice(1), mode: shared ? 'shared' : 'exclusive', clientId } }));
      const pick = (held) => all.filter((x) => x.held === held).map((x) => x.show);
      return { held: pick(true), pending: pick(false) };
    }
  }

  // --- Tasks ---
  const LEVELS = ['user-blocking', 'user-visible', 'background'];
  const tasks = LEVELS.map(() => []);
  const runTask = () => tasks.find((q) => q.length)?.shift()();
  class Scheduler {
    constructor(key) { only(key); }
    postTask(f, { priority = 'user-visible', signal, delay = 0 } = {}) {
      return new Promise((done, fail) => {
        if (typeof f !== 'function') throw new TypeError("Failed to execute 'postTask' on 'Scheduler': parameter 1 is not of type 'Function'.");
        const level = LEVELS.indexOf(priority);
        if (level < 0) throw new TypeError(`The provided value '${priority}' is not a valid enum value of type TaskPriority.`);
        signal?.throwIfAborted();
        if (signal) $.onAbort(signal, () => fail(signal.reason));
        const add = () => {
          tasks[level].push(() => { if (!signal?.aborted) done((async () => f())()); });
          $.task(runTask);
        };
        if (delay > 0) setTimeout(add, delay); else add();
      });
    }
    yield() { return new Promise((done) => { tasks[0].push(done); $.task(runTask); }); }
  }

  // --- Windows ---
  const windows = new Map(), nothing = () => {};
  /** Another tab, seen by a page that opened it or was opened by it. Its page can't be reached, only told something. */
  const windowOf = (id) => {
    if (windows.has(id)) return windows.get(id);
    const go = (url) => $.farDo(id, 'go', `${url}`);
    const at = () => $.farURL(id) ?? (() => { throw err('SecurityError', `Blocked a frame with origin "${window.origin}" from accessing a cross-origin frame.`); })();
    const location = { assign: go, replace: go, reload() { at(); $.farDo(id, 'reload'); }, get href() { return at(); }, set href(url) { go(url); }, toString: at };
    for (const part of ['origin', 'protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash']) Object.defineProperty(location, part, { get: () => new ($.use('URL'))(at())[part], enumerable: true });
    const w = {
      get closed() { return !$.farOpen(id); }, get opener() { return null; }, set opener(v) { if (v === null) $.farCut(id); }, length: 0,
      close() { $.farDo(id, 'close'); }, focus() { $.farDo(id, 'focus'); }, blur: nothing, addEventListener: nothing, removeEventListener: nothing,
      postMessage(...args) { if (!args.length) throw new TypeError("Failed to execute 'postMessage' on 'Window': 1 argument required, but only 0 present."); $.farPost(id, ...args); },
      get location() { return location; }, set location(url) { go(url); },
      get document() { const url = at(); return { URL: url, documentURI: url, location, domain: location.hostname }; },
    };
    w.window = w.self = w.top = w.parent = w.frames = w;
    windows.set(id, w);
    return w;
  };

  $.brand(DataTransferItem, DataTransferItemList, DataTransfer, ClipboardItem, Clipboard, GeolocationPositionError, GeolocationPosition, GeolocationCoordinates, Geolocation, MediaDevices, PermissionStatus, Permissions, StorageManager, UserActivation, Lock, LockManager, Scheduler);
  return {
    DataTransferItem, DataTransferItemList, DataTransfer, ClipboardItem, Clipboard, GeolocationPositionError, GeolocationPosition, GeolocationCoordinates, Geolocation, MediaDevices, PermissionStatus, Permissions, StorageManager, UserActivation, Lock, LockManager, Scheduler, scheduler: new Scheduler($),
    transfer, closeTransfer, clipboard: new Clipboard($), geolocation: new Geolocation($), mediaDevices: new MediaDevices($), permissions: new Permissions($), storage: new StorageManager($), userActivation: new UserActivation($), locks: new LockManager($), windowOf
  };
})
