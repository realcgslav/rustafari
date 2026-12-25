// Connections that stay open: WebSocket and EventSource.
(function ($, window) {
  'use strict';
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);
  const states = (list, ...classes) => classes.forEach((c) => [c, c.prototype].forEach((o) => list.forEach((k, value) => Object.defineProperty(o, k, { value, enumerable: true }))));

  const token = /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/;
  class WebSocket extends EventTarget {
    #id; #url; #origin; #state = 0; #protocol = ''; #type = 'blob';
    // What a script sent after the end still counts as waiting.
    #lost = 0;
    // What waited after the last `send()`. It doesn't change before the script ends.
    #held = null;
    constructor(url, protocols = []) {
      if (!arguments.length) throw new TypeError("Failed to construct 'WebSocket': 1 argument required, but only 0 present.");
      super();
      const fail = (msg) => { throw err(`Failed to construct 'WebSocket': ${msg}`, 'SyntaxError'); };
      let p = $.url(`${url}`, $.baseURL());
      if (!p) fail(`The URL '${url}' is invalid.`);
      if (/^https?:/.test(p[0])) p = $.url(p[0].replace('http', 'ws'), null);
      if (!/^wss?:/.test(p[0])) fail(`The URL's scheme must be either 'http', 'https', 'ws', or 'wss'. '${p[2].slice(0, -1)}' is not allowed.`);
      if (p[0].includes('#')) fail(`The URL contains a fragment identifier ('${p[10].slice(1)}'). Fragment identifiers are not allowed in WebSocket URLs.`);
      if (typeof protocols === 'object' && protocols && !protocols[Symbol.iterator]) protocols = protocols.protocols ?? [];
      const list = typeof protocols === 'object' && protocols?.[Symbol.iterator] ? [...protocols].map((s) => `${s}`) : [`${protocols}`];
      for (const s of list) if (!token.test(s)) fail(`The subprotocol '${s}' is invalid.`);
      if (new Set(list.map((s) => s.toLowerCase())).size < list.length) fail('The subprotocols contain a duplicate.');
      this.#url = p[0];
      this.#origin = p[1];
      this.#id = $.socket((what, ...a) => [this.#open, this.#message, this.#end][what].apply(this, a), p[0].replace('ws', 'http'), list);
      if (this.#id === null) throw err("Failed to construct 'WebSocket': An insecure WebSocket connection may not be initiated from a secure page.", 'SecurityError');
    }
    #open(protocol) {
      if (this.#state) return;
      this.#state = 1;
      this.#protocol = protocol;
      $.fire(this, 'Event', 'open');
    }
    #message(data) {
      if (this.#state !== 1) return;
      if (typeof data !== 'string' && this.#type === 'blob') data = new ($.use('Blob'))([data]);
      $.fire(this, 'MessageEvent', 'message', { data, origin: this.#origin });
    }
    #end(code, reason, wasClean, unsent) {
      this.#state = 3;
      this.#held = null;
      this.#lost += unsent;
      if (!wasClean) $.fire(this, 'Event', 'error');
      $.fire(this, 'CloseEvent', 'close', { code, reason, wasClean });
    }
    // The connection ends at once, and the page learns it a moment later.
    #drop() {
      const unsent = $.socketSize(this.#id);
      this.#held = null;
      this.#state = 2;
      $.abort(this.#id);
      $.task(() => this.#end(1006, '', false, unsent));
    }
    get url() { return this.#url; }
    get readyState() { return this.#state; }
    get bufferedAmount() { return this.#lost + (this.#held ?? $.socketSize(this.#id)); }
    get extensions() { return this.#url && ''; }
    get protocol() { return this.#protocol; }
    get binaryType() { return this.#type; }
    set binaryType(v) { v = `${v}`; if (this.#url && (v === 'blob' || v === 'arraybuffer')) this.#type = v; }
    send(data) {
      if (!arguments.length) throw new TypeError("Failed to execute 'send' on 'WebSocket': 1 argument required, but only 0 present.");
      if (data instanceof $.use('Blob')) data = $.use('blobBytes')(data);
      else if (!(data instanceof ArrayBuffer || ArrayBuffer.isView(data))) data = `${data}`;
      if (!this.#state) throw err("Failed to execute 'send' on 'WebSocket': Still in CONNECTING state.", 'InvalidStateError');
      const size = typeof data === 'string' ? $.encode(data).length : data.byteLength;
      if (this.#state > 1) { this.#lost += size; return; }
      if (this.#held === null) {
        this.#held = $.socketSize(this.#id);
        $.task(() => { this.#held = null; });
      }
      this.#held += size;
      if (!$.socketSend(this.#id, data)) this.#drop();
    }
    close(...[code, reason]) {
      if (code !== undefined) {
        code = +code;
        code = Number.isNaN(code) ? 0 : Math.round(Math.min(65535, Math.max(0, code)));
        if (code !== 1000 && !(code >= 3000 && code <= 4999)) throw err(`Failed to execute 'close' on 'WebSocket': The close code must be either 1000, or between 3000 and 4999. ${code} is neither.`, 'InvalidAccessError');
      }
      reason = reason === undefined ? '' : `${reason}`;
      if ($.encode(reason).length > 123) throw err("Failed to execute 'close' on 'WebSocket': The close reason must not be greater than 123 UTF-8 bytes.", 'SyntaxError');
      if (this.#state > 1) return;
      if (!this.#state) return this.#drop();
      this.#state = 2;
      $.socketClose(this.#id, reason && code === undefined ? 1000 : code, reason);
    }
  }
  $.handlers(WebSocket.prototype, 'open error close message');
  states(['CONNECTING', 'OPEN', 'CLOSING', 'CLOSED'], WebSocket);

  /** The longest pause between attempts, when a server is gone for longer. */
  const PATIENCE = 60000;
  class EventSource extends EventTarget {
    #url; #credentials; #state = 0; #id = null; #timer = 0;
    #wait = 3000; #failed = 0; #last = ''; #from;
    // The line and the event that are not whole yet.
    #line = ''; #cr = false; #data = []; #type = ''; #next = '';
    constructor(url, o) {
      if (!arguments.length) throw new TypeError("Failed to construct 'EventSource': 1 argument required, but only 0 present.");
      super();
      const p = $.url(`${url}`, $.baseURL());
      if (!p) throw err(`Failed to construct 'EventSource': Cannot open an EventSource to '${url}'. The URL is invalid.`, 'SyntaxError');
      this.#url = p[0];
      this.#credentials = !!o?.withCredentials;
      this.#connect();
    }
    get url() { return this.#url; }
    get withCredentials() { return this.#credentials; }
    get readyState() { return this.#state; }
    #connect() {
      const headers = ['Accept', 'text/event-stream', 'Cache-Control', 'no-cache'];
      if (this.#last) headers.push('Last-Event-ID', this.#last);
      this.#line = this.#type = '';
      this.#data = [];
      this.#next = this.#last;
      this.#cr = false;
      const decoder = new ($.use('TextDecoder'))();
      this.#id = $.fetch((e, status, to, list, buffer, type, rest) => {
        if (this.#state === 2) return;
        if (e !== null) return status ? this.#fail() : this.#lose();
        const kind = list[list.indexOf('content-type') + 1] ?? '';
        if (status !== 200 || !list.includes('content-type') || !/^\s*text\/event-stream\s*(;|$)/i.test(kind)) return this.#fail();
        this.#from = $.url(to, null)[1];
        this.#state = 1;
        this.#failed = 0;
        $.fire(this, 'Event', 'open');
        if (rest === undefined) {
          this.#read(decoder.decode(buffer));
          return $.task(() => this.#lose());
        }
        const more = () => {
          if (this.#state !== 2) $.pull(rest, (b) => {
            if (!b) return $.task(() => this.#lose());
            this.#read(decoder.decode(b, { stream: true }));
            more();
          }, false);
        };
        more();
      }, this.#url.split('#')[0], 'GET', headers, null, 'events', true, this.#credentials ? 'include' : 'same-origin');
    }
    #fail() {
      this.close();
      $.fire(this, 'Event', 'error');
    }
    // The connection is gone, so there will be another. When it can't be made, the pauses grow.
    #lose() {
      if (this.#state === 2) return;
      this.#state = 0;
      this.#timer = setTimeout(() => this.#connect(), Math.max(this.#wait, Math.min(PATIENCE, this.#wait * 2 ** this.#failed++)));
      $.fire(this, 'Event', 'error');
    }
    #read(s) {
      if (this.#cr && s) { this.#cr = false; if (s[0] === '\n') s = s.slice(1); }
      const end = /\r\n?|\n/g;
      let at = 0;
      for (let m; (m = end.exec(s));) {
        this.#take(this.#line + s.slice(at, m.index));
        this.#line = '';
        at = end.lastIndex;
        this.#cr = m[0] === '\r' && at === s.length;
      }
      this.#line += s.slice(at);
    }
    #take(line) {
      if (!line) {
        const id = this.#next, type = this.#type || 'message', data = this.#data, origin = this.#from;
        this.#type = '';
        this.#data = [];
        $.task(() => {
          if (this.#state === 2) return;
          this.#last = id;
          if (data.length) $.fire(this, 'MessageEvent', type, { data: data.join('\n'), origin, lastEventId: id });
        });
        return;
      }
      const i = line.indexOf(':'), name = i < 0 ? line : line.slice(0, i), value = i < 0 ? '' : line.slice(line[i + 1] === ' ' ? i + 2 : i + 1);
      switch (name) {
        case 'data': this.#data.push(value); break;
        case 'event': this.#type = value; break;
        case 'id': if (!value.includes('\0')) this.#next = value; break;
        case 'retry': if (/^[0-9]+$/.test(value)) this.#wait = +value;
      }
    }
    close() {
      this.#state = 2;
      clearTimeout(this.#timer);
      if (this.#id !== null) $.abort(this.#id);
      this.#id = null;
    }
  }
  $.handlers(EventSource.prototype, 'open message error');
  states(['CONNECTING', 'OPEN', 'CLOSED'], EventSource);

  $.brand(WebSocket, EventSource);
  return { WebSocket, EventSource };
})
