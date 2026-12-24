// Sprawdzanie pól, wartości liczbowe i daty, okna dialogowe oraz elementy, których strona jeszcze nie rysuje.
(function ($, window) {
  'use strict';
  const err = (msg, name) => new ($.use('DOMException'))(msg, name);
  const custom = new WeakMap();
  const attr = (el, k) => { const v = el.getAttribute(k); return v === null || v === '' ? null : v; };

  // --- Liczby i daty ---
  const day = 864e5;
  const week = (y, w) => { const jan4 = new Date(Date.UTC(y, 0, 4)); return +jan4 - ((jan4.getUTCDay() + 6) % 7) * day + (w - 1) * 7 * day; };
  const read = {
    number: (s) => /^-?(\d+(\.\d+)?|\.\d+)(e[+-]?\d+)?$/i.test(s) ? +s : NaN,
    date: (s) => /^\d{4,}-\d\d-\d\d$/.test(s) && new Date(`${s}T00:00Z`).toISOString?.call && !isNaN(new Date(`${s}T00:00Z`)) ? +new Date(`${s}T00:00Z`) : NaN,
    month: (s) => { const m = /^(\d{4,})-(0[1-9]|1[0-2])$/.exec(s); return m ? (m[1] - 1970) * 12 + +m[2] - 1 : NaN; },
    week: (s) => { const m = /^(\d{4,})-W(\d\d)$/.exec(s); return m && +m[2] && m[2] <= 53 ? week(+m[1], +m[2]) : NaN; },
    time: (s) => { const m = /^([01]\d|2[0-3]):([0-5]\d)(?::([0-5]\d(?:\.\d{1,3})?))?$/.exec(s); return m ? m[1] * 36e5 + m[2] * 6e4 + (m[3] ?? 0) * 1e3 : NaN; },
    'datetime-local': (s) => /^\d{4,}-\d\d-\d\d[T ]\d\d:\d\d(:\d\d(\.\d{1,3})?)?$/.test(s) ? +new Date(`${s.replace(' ', 'T')}Z`) : NaN
  };
  read.range = read.number;
  const iso = (v) => new Date(v).toISOString();
  const write = {
    number: String, range: String, date: (v) => iso(v).slice(0, 10), month: (v) => `${1970 + Math.floor(v / 12)}-${`${(v % 12 + 12) % 12 + 1}`.padStart(2, '0')}`,
    week: (v) => { const d = new Date(v), th = +d + (3 - (d.getUTCDay() + 6) % 7) * day, y = new Date(th).getUTCFullYear(); return `${y}-W${`${Math.round((v - week(y, 1)) / (7 * day)) + 1}`.padStart(2, '0')}`; },
    time: (v) => iso(v).slice(11, 23).replace(/(:00)?\.000$/, ''), 'datetime-local': (v) => iso(v).slice(0, 23).replace(/(:00)?\.000$/, '')
  };
  const scale = { number: 1, range: 1, date: day, month: 1, week: 7 * day, time: 1e3, 'datetime-local': 1e3 };
  const step = (el) => {
    const s = attr(el, 'step');
    if (s?.toLowerCase() === 'any') return null;
    const n = +s;
    return (n > 0 ? n : el.type === 'time' || el.type === 'datetime-local' ? 60 : 1) * scale[el.type];
  };
  const base = (el) => { const m = read[el.type](attr(el, 'min') ?? ''); return isNaN(m) ? (el.type === 'week' ? -2592e5 : 0) : m; };
  const limit = (el, k) => { const v = read[el.type]?.(attr(el, k) ?? ''); return v === undefined || isNaN(v) ? el.type === 'range' ? (k === 'min' ? 0 : 100) : null : v; };

  // --- Poprawność ---
  const kinds = ['valueMissing', 'typeMismatch', 'patternMismatch', 'tooLong', 'tooShort', 'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError'];
  const texts = {
    valueMissing: (el) => el.type === 'checkbox' ? 'Zaznacz to pole, jeśli chcesz kontynuować.' : el.type === 'radio' ? 'Wybierz jedną z tych opcji.' : el.localName === 'select' ? 'Wybierz element z listy.' : 'Wypełnij to pole.',
    typeMismatch: (el) => el.type === 'email' ? 'Wpisz poprawny adres e-mail.' : 'Wpisz adres URL.', patternMismatch: (el) => `Podaj wartość w wymaganym formacie.${el.title ? ` ${el.title}` : ''}`,
    tooLong: (el) => `Skróć ten tekst do ${el.maxLength} znaków.`, tooShort: (el) => `Wydłuż ten tekst do co najmniej ${el.minLength} znaków.`, rangeUnderflow: (el) => `Wartość musi być nie mniejsza niż ${el.min}.`,
    rangeOverflow: (el) => `Wartość musi być nie większa niż ${el.max}.`, stepMismatch: () => 'Podaj prawidłową wartość.', badInput: () => 'Wpisz liczbę.', customError: (el) => custom.get(el)
  };
  const mail = /^[\w.!#$%&'*+/=?^`{|}~-]+@[a-z\d](?:[a-z\d-]{0,61}[a-z\d])?(?:\.[a-z\d](?:[a-z\d-]{0,61}[a-z\d])?)*$/i;
  const willValidate = (el) => !['output', 'fieldset', 'object'].includes(el.localName) && !el.matches(':disabled') && !['hidden', 'reset', 'button'].includes(el.type) && !(el.readOnly ?? false) && !el.closest('datalist');
  const flags = (el) => {
    const f = Object.fromEntries(kinds.map((k) => [k, false]));
    f.customError = !!custom.get(el);
    if (!willValidate(el)) return f;
    const { type, value: v, localName } = el;
    if (el.required) {
      f.valueMissing = type === 'checkbox' ? !el.checked : type === 'radio' ? !el.checked && ![...(el.form ?? el.getRootNode()).querySelectorAll('input[type=radio i]')].some((r) => r.name === el.name && r.form === el.form && r.checked) : !v;
    }
    if (localName === 'input' && v) {
      if (type === 'email') f.typeMismatch = !(el.multiple ? v.split(',') : [v]).every((x) => mail.test(x.trim()));
      if (type === 'url') f.typeMismatch = !/^[a-z][a-z\d+.-]*:/i.test(v) || $.url(v, null) === null;
      const p = attr(el, 'pattern');
      if (p !== null && ['text', 'search', 'url', 'tel', 'email', 'password'].includes(type)) try { f.patternMismatch = !new RegExp(`^(?:${p})$`, 'v').test(v); } catch {}
      if (read[type]) {
        const n = read[type](v), min = limit(el, 'min'), max = limit(el, 'max'), s = step(el);
        f.badInput = isNaN(n);
        f.rangeUnderflow = min !== null && n < min;
        f.rangeOverflow = max !== null && n > max;
        if (s && type !== 'range' && !isNaN(n)) { const q = (n - base(el)) / s; f.stepMismatch = Math.abs(q - Math.round(q)) > 1e-7 * Math.max(1, Math.abs(q)); }
      }
    }
    if (v && el.minLength > 0 && v.length < el.minLength && v !== el.defaultValue) f.tooShort = true;
    if (v && el.maxLength >= 0 && v.length > el.maxLength && v !== el.defaultValue) f.tooLong = true;
    return f;
  };
  class ValidityState {
    #el;
    constructor(key, el) { if (key !== $) throw new TypeError('Illegal constructor'); this.#el = el; }
    static flags(s) { return flags(s.#el); }
    get valid() { return !Object.values(flags(this.#el)).includes(true); }
  }
  const flagsOf = ValidityState.flags;
  delete ValidityState.flags;
  for (const k of kinds) Object.defineProperty(ValidityState.prototype, k, { get() { return flagsOf(this)[k]; }, enumerable: true, configurable: true });
  const states = new WeakMap();
  const validity = (el) => { let s = states.get(el); if (!s) states.set(el, s = new ValidityState($, el)); return s; };
  const validationMessage = (el) => { const f = flags(el), k = ['customError', ...kinds].find((k) => f[k]); return k ? texts[k](el) : ''; };
  const checkValidity = (el) => {
    if (el.localName === 'form') return [...el.elements].filter((e) => e.localName !== 'fieldset' && e.checkValidity && !checkValidity(e)).length === 0;
    if (!Object.values(flags(el)).includes(true)) return true;
    $.fire(el, 'Event', 'invalid', null, false, true);
    return false;
  };
  const reportValidity = (el) => {
    if (checkValidity(el)) return true;
    const bad = el.localName === 'form' ? [...el.elements].find((e) => e.willValidate && !e.validity.valid) : el;
    bad?.scrollIntoView({ block: 'nearest' });
    bad?.focus();
    return false;
  };

  const valueAsNumber = (el) => read[el.type]?.(el.value) ?? NaN;
  const setValueAsNumber = (el, v) => {
    if (!write[el.type]) throw err("Failed to set the 'valueAsNumber' property on 'HTMLInputElement': This input element does not support Number values.", 'InvalidStateError');
    el.value = isNaN(v) ? '' : write[el.type](+v);
  };
  const dated = ['date', 'month', 'week', 'time'];
  const valueAsDate = (el) => {
    const n = valueAsNumber(el);
    return !dated.includes(el.type) || isNaN(n) ? null : new Date(el.type === 'month' ? Date.UTC(1970, n) : n);
  };
  const setValueAsDate = (el, d) => {
    if (!dated.includes(el.type)) throw err("Failed to set the 'valueAsDate' property on 'HTMLInputElement': This input element does not support Date values.", 'InvalidStateError');
    if (d !== null && !(d instanceof Date)) throw new TypeError("Failed to set the 'valueAsDate' property on 'HTMLInputElement': The provided value is not a Date.");
    el.value = d === null || isNaN(d) ? '' : write[el.type](el.type === 'month' ? (d.getUTCFullYear() - 1970) * 12 + d.getUTCMonth() : el.type === 'time' ? (+d % day + day) % day : +d);
  };
  const move = (el, n) => {
    const s = read[el.type] && step(el);
    if (!s) throw err("Failed to execute 'stepUp' on 'HTMLInputElement': This form element does not have an allowed value step.", 'InvalidStateError');
    const min = limit(el, 'min'), max = limit(el, 'max'), b = base(el);
    let v = valueAsNumber(el);
    if (isNaN(v)) v = 0;
    const q = (v - b) / s;
    let to = Number.isInteger(q) ? v + n * s : b + (n > 0 ? Math.ceil(q) : Math.floor(q)) * s;
    if (max !== null) to = Math.min(to, b + Math.floor((max - b) / s) * s);
    if (min !== null) to = Math.max(to, min);
    const places = `${attr(el, 'step') ?? ''}`.split('.')[1]?.length ?? 0;
    el.value = write[el.type](el.type === 'number' || el.type === 'range' ? +to.toFixed(Math.max(places, (`${b}`.split('.')[1] ?? '').length)) : to);
  };
  const dataList = (el) => { const id = attr(el, 'list'), l = id && el.getRootNode().getElementById?.(id); return l?.localName === 'datalist' ? l : null; };

  // --- dialog i popover ---
  const results = new WeakMap(), before = new WeakMap(), modal = new Set();
  const place = (d) => (d.querySelector('[autofocus]') ?? d.querySelector('button, [href], input:not([type=hidden]), select, textarea, [tabindex]'))?.focus();
  const showDialog = (d) => { if (!d.open) { before.set(d, document.activeElement); d.setAttribute('open', ''); place(d); } };
  const showModal = (d) => {
    if (d.open && modal.has(d)) return;
    if (d.open || !d.isConnected) throw err(`Failed to execute 'showModal' on 'HTMLDialogElement': The element ${d.open ? 'already has an \'open\' attribute' : 'is not in a Document'}, and therefore cannot be opened modally.`, 'InvalidStateError');
    modal.add(d);
    d.setAttribute('data-rf-modal', '');
    showDialog(d);
  };
  const closeDialog = (d, v) => {
    if (!d.open) return;
    modal.delete(d);
    d.removeAttribute('data-rf-modal');
    d.removeAttribute('open');
    if (v !== undefined) results.set(d, `${v}`);
    before.get(d)?.focus?.();
    $.task(() => $.fire(d, 'Event', 'close'));
  };
  window.addEventListener('keydown', (e) => {
    const d = [...modal].at(-1);
    if (e.key === 'Escape' && d && !e.defaultPrevented && $.fire(d, 'Event', 'cancel', null, false, true)) closeDialog(d);
  });
  const open = new Set();
  const toggle = (el, on) => {
    if (!el.hasAttribute('popover')) throw err("Failed to execute 'togglePopover' on 'HTMLElement': Not supported on elements that do not have a valid value for the 'popover' attribute.", 'NotSupportedError');
    if (on === open.has(el)) return;
    const states = on ? { oldState: 'closed', newState: 'open' } : { oldState: 'open', newState: 'closed' };
    if (!$.fire(el, 'ToggleEvent', 'beforetoggle', states, false, on) && on) return;
    if (on) {
      if (el.popover === 'auto') for (const p of [...open]) if (p.popover === 'auto' && !p.contains(el)) toggle(p, false);
      open.add(el);
      el.setAttribute('data-rf-popover-open', '');
      place(el);
    } else { open.delete(el); el.removeAttribute('data-rf-popover-open'); }
    $.task(() => $.fire(el, 'ToggleEvent', 'toggle', states));
  };
  window.addEventListener('pointerdown', (e) => { for (const p of [...open]) if (p.popover === 'auto' && !e.composedPath().includes(p) && !e.target.closest?.('[popovertarget]')) toggle(p, false); });
  const invokeTarget = (b) => {
    const root = b.getRootNode(), p = root.getElementById(b.getAttribute('popovertarget') ?? ''), how = b.getAttribute('popovertargetaction');
    if (p?.hasAttribute('popover')) return toggle(p, how === 'show' ? true : how === 'hide' ? false : !open.has(p));
    const t = root.getElementById(b.getAttribute('commandfor') ?? ''), c = b.getAttribute('command');
    if (!t) return;
    if (c === 'show-modal') showModal(t);
    else if (c === 'close' || c === 'request-close') closeDialog(t, b.value || undefined);
    else if (/^(show|hide|toggle)-popover$/.test(c)) toggle(t, c === 'show-popover' ? true : c === 'hide-popover' ? false : !open.has(t));
  };

  // --- Rzeczy, których jeszcze nie ma ---
  const ranges = { length: 0, start() { throw err('The index provided is out of range.', 'IndexSizeError'); }, end() { throw err('The index provided is out of range.', 'IndexSizeError'); } };
  const decodeImage = (el) => new Promise((ok, no) => {
    const fail = () => no(err('The source image cannot be decoded.', 'EncodingError'));
    const size = $.image(el);
    if (size !== null) return size ? ok() : fail();
    el.addEventListener('load', () => ok(), { once: true });
    el.addEventListener('error', fail, { once: true });
  });

  $.brand(ValidityState);
  return {
    ValidityState, validity, validationMessage, willValidate, checkValidity, reportValidity, setCustomValidity: (el, m) => { custom.set(el, `${m}`); }, valueAsNumber, setValueAsNumber, valueAsDate, setValueAsDate,
    stepUp: (el, n = 1) => move(el, n), stepDown: (el, n = 1) => move(el, -n), dataList, showDialog, showModal, closeDialog, returnValue: (d) => results.get(d) ?? '', setReturnValue: (d, v) => { results.set(d, `${v}`); },
    showPopover: (el) => toggle(el, true), hidePopover: (el) => toggle(el, false), togglePopover: (el, force) => { toggle(el, typeof force === 'boolean' ? force : !open.has(el)); return open.has(el); }, invokeTarget,
    getContext: () => null, toDataURL: () => 'data:,', toBlob: (el, f) => $.task(f, null), mediaPlay: () => Promise.reject(err('The element has no supported sources.', 'NotSupportedError')), mediaState: () => ranges, canPlayType: () => '',
    progressPosition: (el) => el.hasAttribute('value') ? Math.min(1, el.value / el.max) : -1, decodeImage
  };
})
