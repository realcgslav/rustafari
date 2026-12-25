// What `navigator` and `window` offer beyond the page itself: clipboard, position, devices, locks, tasks and windows.
// Anything that would need the user's consent answers like in a browser in which the user refused.
(function ($, window) {
  'use strict';
  const DOMException = $.use('DOMException');
  const only = (key) => { if (key !== $) throw new TypeError('Illegal constructor'); };
  const err = (name, msg) => new DOMException(msg, name);
  const refuse = (msg) => Promise.reject(err('NotAllowedError', msg));

  // --- Clipboard ---
  class DataTransferItem {
    #kind; #type; #data;
    constructor(key, kind, type, data) { only(key); this.#kind = kind; this.#type = type; this.#data = data; }
    get kind() { return this.#kind; }
    get type() { return this.#type; }
    getAsString(f) { if (this.#kind === 'string' && f) $.task(f, this.#data); }
    getAsFile() { return this.#kind === 'file' ? this.#data : null; }
    webkitGetAsEntry() { return null; }
    static data(i) { return i.#data; }
  }
  const { data: dataOf } = DataTransferItem;
  delete DataTransferItem.data;
  class DataTransferItemList {
    #all = [];
    constructor(key) { only(key); }
    get length() { return this.#all.length; }
    add(data, type) {
      const file = data instanceof $.use('File'), kind = file ? 'file' : 'string';
      type = file ? data.type : `${type}`.toLowerCase();
      if (!file && this.#all.some((x) => x.kind === kind && x.type === type)) throw err('NotSupportedError', `An item already exists for type '${type}'.`);
      const item = new DataTransferItem($, kind, type, file ? data : `${data}`);
      this.#all.push(item);
      this.#show();
      return item;
    }
    remove(i) { this.#all.splice(i, 1); this.#show(); }
    clear() { this.#all = []; this.#show(); }
    [Symbol.iterator]() { return this.#all.values(); }
    #show() {
      for (const k of Object.keys(this)) delete this[k];
      this.#all.forEach((x, i) => { this[i] = x; });
    }
  }
  const format = (f) => { f = `${f}`.toLowerCase(); return f === 'text' ? 'text/plain' : f === 'url' ? 'text/uri-list' : f; };
  class DataTransfer {
    #items = new DataTransferItemList($); #drop = 'none'; #allowed = 'none';
    get items() { return this.#items; }
    get types() { return Object.freeze([...new Set([...this.#items].map((x) => x.kind === 'file' ? 'Files' : x.type))]); }
    get files() { return $.use('fileList')([...this.#items].filter((x) => x.kind === 'file').map(dataOf)); }
    get dropEffect() { return this.#drop; }
    set dropEffect(v) { if (['none', 'copy', 'link', 'move'].includes(v)) this.#drop = v; }
    get effectAllowed() { return this.#allowed; }
    set effectAllowed(v) { if (['none', 'copy', 'copyLink', 'copyMove', 'link', 'linkMove', 'move', 'all', 'uninitialized'].includes(v)) this.#allowed = v; }
    getData(f) { const x = this.#find(format(f)); return x ? dataOf(x) : ''; }
    setData(f, data) { this.clearData(f); this.#items.add(`${data}`, format(f)); }
    clearData(f) {
      const all = [...this.#items];
      for (let i = all.length - 1; i >= 0; i--) if (all[i].kind === 'string' && (f === undefined || all[i].type === format(f))) this.#items.remove(i);
    }
    setDragImage() {}
    #find(type) { return [...this.#items].find((x) => x.kind === 'string' && x.type === type); }
  }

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
  /** `document.execCommand`. Only copying works. */
  const execCommand = (command) => {
    if (`${command}`.toLowerCase() !== 'copy' || !$.active()) return false;
    const at = document.activeElement, field = at?.matches('input, textarea') && at.selectionStart !== null;
    const text = field ? at.value.slice(at.selectionStart, at.selectionEnd) : `${getSelection()}`, data = new DataTransfer();
    if ($.fire(field ? at : getSelection().anchorNode ?? document.body, 'ClipboardEvent', 'copy', { clipboardData: data }, true, true)) return text !== '' && $.copy(text);
    return $.copy(data.getData('text/plain'));
  };

  // --- Position ---
  class GeolocationPositionError {
    constructor(key) { only(key); }
    get code() { return 1; }
    get message() { return 'User denied Geolocation'; }
  }
  for (const o of [GeolocationPositionError, GeolocationPositionError.prototype]) ['PERMISSION_DENIED', 'POSITION_UNAVAILABLE', 'TIMEOUT'].forEach((k, i) => Object.defineProperty(o, k, { value: i + 1, enumerable: true }));
  class GeolocationPosition { constructor(key) { only(key); } }
  class GeolocationCoordinates { constructor(key) { only(key); } }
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
  /** Locks held and waited for, only within this page. */
  let held = [], queue = [];
  const fits = (r, before) => !held.concat(before).some((x) => x.name === r.name && (x.mode === 'exclusive' || r.mode === 'exclusive'));
  const grant = () => {
    for (const r of [...queue]) {
      if (!fits(r, queue.slice(0, queue.indexOf(r)))) continue;
      queue = queue.filter((x) => x !== r);
      hold(r);
    }
  };
  const hold = (r) => {
    held.push(r);
    const free = () => { held = held.filter((x) => x !== r); grant(); };
    r.work = (async () => r.run(new Lock($, r.name, r.mode)))();
    r.work.then((v) => { free(); r.done(v); }, (e) => { free(); r.fail(e); });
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
        const r = { name, mode, run, done, fail };
        if (steal) {
          for (const x of held.filter((x) => x.name === name)) x.fail(err('AbortError', "Lock broken by another request with the 'steal' option."));
          held = held.filter((x) => x.name !== name);
          queue.unshift(r);
        } else if (ifAvailable && !fits(r, queue)) {
          done((async () => run(null))());
          return;
        } else queue.push(r);
        if (signal) $.onAbort(signal, () => { if (queue.includes(r)) { queue = queue.filter((x) => x !== r); fail(signal.reason); grant(); } });
        $.task(grant);
      });
    }
    async query() {
      const show = ({ name, mode }) => ({ name, mode, clientId: '' });
      return { held: held.map(show), pending: queue.map(show) };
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
  /** What a page gets for a window opened in another tab. It can't reach the other page. When it gave no address, it may still give one, once. */
  const opened = (open, begun) => {
    const go = (url) => { if (!begun) { begun = true; open(url); } };
    const location = { assign: go, replace: go, get href() { return 'about:blank'; }, set href(url) { go(url); }, toString: () => 'about:blank' };
    const nothing = () => {};
    return { closed: false, opener: null, close() { this.closed = true; }, focus: nothing, blur: nothing, postMessage: nothing, addEventListener: nothing, removeEventListener: nothing, get location() { return location; }, set location(url) { go(url); } };
  };

  $.brand(DataTransferItem, DataTransferItemList, DataTransfer, ClipboardItem, Clipboard, GeolocationPositionError, GeolocationPosition, GeolocationCoordinates, Geolocation, MediaDevices, PermissionStatus, Permissions, StorageManager, UserActivation, Lock, LockManager, Scheduler);
  return {
    DataTransferItem, DataTransferItemList, DataTransfer, ClipboardItem, Clipboard, GeolocationPositionError, GeolocationPosition, GeolocationCoordinates, Geolocation, MediaDevices, PermissionStatus, Permissions, StorageManager, UserActivation, Lock, LockManager, Scheduler, scheduler: new Scheduler($),
    clipboard: new Clipboard($), geolocation: new Geolocation($), mediaDevices: new MediaDevices($), permissions: new Permissions($), storage: new StorageManager($), userActivation: new UserActivation($), locks: new LockManager($), execCommand, opened
  };
})
