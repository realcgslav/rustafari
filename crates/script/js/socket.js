// WebSocket. The connection itself is in `rf_net::Socket`.
(function ($, window) {
  'use strict';
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);
  const [CONNECTING, OPEN, CLOSING, CLOSED] = [0, 1, 2, 3];

  class WebSocket extends EventTarget {
    #url; #id; #state = CONNECTING; #protocol = ''; #type = 'blob'; #given = false;
    constructor(url, protocols = []) {
      if (!arguments.length) throw new TypeError("Failed to construct 'WebSocket': 1 argument required, but only 0 present.");
      super();
      const fail = (why, name = 'SyntaxError') => err(`Failed to construct 'WebSocket': ${why}`, name);
      let u;
      try { u = new URL(url, $.baseURL()); } catch { throw fail(`The URL '${url}' is invalid.`); }
      if (u.protocol === 'http:' || u.protocol === 'https:') u = new URL(u.href.replace('http', 'ws'));
      if (u.protocol !== 'ws:' && u.protocol !== 'wss:') throw fail(`The URL's scheme must be either 'http', 'https', 'ws', or 'wss'. '${u.protocol}' is not allowed.`);
      if (u.hash || u.href.endsWith('#')) throw fail(`The URL contains a fragment identifier ('${u.hash.slice(1)}'). Fragment identifiers are not allowed in WebSocket URLs.`);
      const list = typeof protocols === 'object' && protocols?.[Symbol.iterator] ? [...protocols].map(String) : [`${protocols}`];
      for (const [i, p] of list.entries()) {
        if (!/^[!#$%&'*+\-.^`|~\w]+$/.test(p)) throw fail(`The subprotocol '${p}' is invalid.`);
        if (list.indexOf(p) !== i) throw fail(`The subprotocol '${p}' is duplicated.`);
      }
      const own = /^(localhost|127\.0\.0\.1|\[::1\])$/.test(u.hostname);
      if (u.protocol === 'ws:' && location.protocol === 'https:' && !own) throw fail(`An insecure WebSocket connection may not be initiated from a page loaded over HTTPS.`, 'SecurityError');
      this.#url = u.href;
      this.#id = $.socket((what, ...args) => this.#hear(what, ...args), u.href, list);
    }
    get url() { return this.#url; }
    get readyState() { return this.#state; }
    get protocol() { return this.#protocol; }
    get extensions() { return ''; }
    // Everything goes to the thread of the connection at once, so nothing waits here.
    get bufferedAmount() { return 0; }
    get binaryType() { return this.#type; }
    set binaryType(v) { if (v === 'blob' || v === 'arraybuffer') this.#type = v; }
    send(data) {
      if (!arguments.length) throw new TypeError("Failed to execute 'send' on 'WebSocket': 1 argument required, but only 0 present.");
      if (this.#state === CONNECTING) throw err("Failed to execute 'send' on 'WebSocket': Still in CONNECTING state.", 'InvalidStateError');
      if (this.#state !== OPEN) return;
      if (data instanceof Blob) data = $.use('blobBytes')(data);
      $.say(this.#id, data instanceof ArrayBuffer || ArrayBuffer.isView(data) ? data : `${data}`);
    }
    close(code, reason) {
      if (code !== undefined) {
        code = Math.min(Math.max(Math.round(+code) || 0, 0), 65535);
        if (code !== 1000 && !(code >= 3000 && code <= 4999)) throw err(`Failed to execute 'close' on 'WebSocket': The close code must be either 1000, or between 3000 and 4999. ${code} is neither.`, 'InvalidAccessError');
      }
      reason = reason === undefined ? '' : `${reason}`;
      if (new TextEncoder().encode(reason).length > 123) throw err("Failed to execute 'close' on 'WebSocket': The message must not be greater than 123 bytes.", 'SyntaxError');
      if (this.#state >= CLOSING) return;
      this.#given = this.#state === CONNECTING;
      this.#state = CLOSING;
      $.say(this.#id, null, code ?? (reason ? 1000 : undefined), reason);
    }
    #hear(what, a, reason, wasClean) {
      if (what === 'close') {
        // A line given up before it opened counts as failed, whatever the server said later.
        const clean = wasClean && !this.#given;
        this.#state = CLOSED;
        if (!clean) $.fire(this, 'Event', 'error');
        $.fire(this, 'CloseEvent', 'close', { code: clean ? a : 1006, reason: clean ? reason : '', wasClean: clean });
      } else if (what === 'open') {
        if (this.#state !== CONNECTING) return;
        this.#state = OPEN;
        this.#protocol = a;
        $.fire(this, 'Event', 'open');
      } else if (this.#state === OPEN) {
        const data = typeof a === 'string' || this.#type === 'arraybuffer' ? a : new Blob([a]);
        $.fire(this, 'MessageEvent', 'message', { data, origin: new URL(this.#url).origin });
      }
    }
  }
  for (const [name, value] of Object.entries({ CONNECTING, OPEN, CLOSING, CLOSED })) {
    for (const o of [WebSocket, WebSocket.prototype]) Object.defineProperty(o, name, { value, enumerable: true });
  }
  $.handlers(WebSocket.prototype, 'open message error close');
  return { WebSocket };
})
