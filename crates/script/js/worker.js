// Workers: the object of a page and what only the inside of a worker has.
(function ($, window) {
  'use strict';
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);

  // From now on every `blob:` address has to be known to other threads too.
  const share = (u, b) => b instanceof $.use('Blob') ? $.shareBlob(u, $.use('blobBytes')(b), b.type) : $.shareBlob(u);
  const openBlobs = () => {
    if ($.shareBlobs) return;
    $.shareBlobs = share;
    $.blobs?.forEach((b, u) => share(u, b));
  };
  if (!window.document) openBlobs();

  class Worker extends EventTarget {
    constructor(url, o = undefined) {
      if (!arguments.length) throw new TypeError("Failed to construct 'Worker': 1 argument required, but only 0 present.");
      url = `${url}`;
      const type = o?.type === undefined ? 'classic' : `${o.type}`, name = o?.name === undefined ? '' : `${o.name}`;
      if (type !== 'classic' && type !== 'module') throw new TypeError(`Failed to construct 'Worker': The provided value '${type}' is not a valid enum value of type WorkerType.`);
      super();
      const p = $.url(url, $.baseURL());
      if (!p) throw err(`Failed to construct 'Worker': '${url}' is not a valid URL.`, 'SyntaxError');
      openBlobs();
      $.worker(this, p[0], name, type === 'module');
    }
    postMessage(data, o) {
      if (!arguments.length) throw new TypeError("Failed to execute 'postMessage' on 'Worker': 1 argument required, but only 0 present.");
      $.portPost(this, data, o);
    }
    terminate() { $.workerStop(this); }
  }
  $.handlers(Worker.prototype, 'message messageerror error');

  class SharedWorker extends EventTarget {
    #port;
    constructor(url, o = undefined) {
      if (!arguments.length) throw new TypeError("Failed to construct 'SharedWorker': 1 argument required, but only 0 present.");
      url = `${url}`;
      if (typeof o !== 'object') o = { name: o };
      o ??= {};
      const type = o.type === undefined ? 'classic' : `${o.type}`, name = o.name === undefined ? '' : `${o.name}`;
      if (type !== 'classic' && type !== 'module') throw new TypeError(`Failed to construct 'SharedWorker': The provided value '${type}' is not a valid enum value of type WorkerType.`);
      super();
      const p = $.url(url, $.baseURL());
      if (!p) throw err(`Failed to construct 'SharedWorker': '${url}' is not a valid URL.`, 'SyntaxError');
      openBlobs();
      $.worker(this, p[0], name, type === 'module', this.#port = $.use('newPort')());
    }
    get port() { return this.#port; }
  }
  $.handlers(SharedWorker.prototype, 'error');

  const only = (key) => { if (key !== $) throw new TypeError('Illegal constructor'); };
  class WorkerLocation {
    constructor(key) { only(key); }
    toString() { return this.href; }
  }
  ['href', 'origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash'].forEach((k, i) => {
    if (k !== 'username' && k !== 'password') Object.defineProperty(WorkerLocation.prototype, k, { get() { return $.url($.pageURL(), null)[i]; }, enumerable: true, configurable: true });
  });
  class WorkerNavigator { constructor(key) { only(key); } }
  const page = Object.getOwnPropertyDescriptors($.use('Navigator').prototype);
  // An open connection gets no `locks` and no `storage`, here as in a page.
  for (const k of ['userAgent', 'appVersion', 'appName', 'appCodeName', 'product', 'platform', 'language', 'languages', 'onLine', 'hardwareConcurrency', 'deviceMemory', 'permissions', 'locks', 'storage']) if (page[k]) Object.defineProperty(WorkerNavigator.prototype, k, page[k]);

  class FileReaderSync {
    readAsArrayBuffer(b) { return $.use('blobBytes')(b).slice().buffer; }
    readAsText(b, label) { return $.decode($.use('blobBytes')(b), $.encoding(`${label ?? 'utf-8'}`) ?? 'utf-8', false, false); }
    readAsDataURL(b) { return `data:${b.type || 'application/octet-stream'};base64,${$.use('base64')($.use('blobBytes')(b))}`; }
    readAsBinaryString(b) { return atob($.use('base64')($.use('blobBytes')(b))); }
  }

  const loadModule = (url) => { import(url).then(() => $.workerReady(true), (e) => $.workerReady(false, e)); };
  $.brand(Worker, SharedWorker, WorkerLocation, WorkerNavigator, FileReaderSync);
  return { Worker, SharedWorker, WorkerLocation, WorkerNavigator, FileReaderSync, workerLocation: new WorkerLocation($), workerNavigator: new WorkerNavigator($), loadModule };
})
