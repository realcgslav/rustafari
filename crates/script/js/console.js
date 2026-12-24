// Formatowanie wartości dla konsoli. Wczytuje się tylko, gdy ktoś ją czyta.
(function ($, window) {
  'use strict';
  const show = (v, depth, seen) => {
    if (typeof v === 'string') return depth ? JSON.stringify(v) : v;
    if (typeof v === 'function') return `ƒ ${v.name || '(anonimowa)'}()`;
    if (typeof v === 'symbol') return v.toString();
    if (typeof v === 'bigint') return `${v}n`;
    if (Object.is(v, -0)) return '-0';
    if (v === null || typeof v !== 'object') return `${v}`;
    if (seen.includes(v)) return '[cykl]';
    if (v instanceof Error) return v.stack || `${v}`;
    if ($.isNode(v)) return v.nodeType === 1 ? v.cloneNode(false).outerHTML : `#${v.nodeName}`;
    seen = [...seen, v];
    try {
      const name = v.constructor?.name ?? '';
      if (Array.isArray(v)) return depth > 2 ? `Array(${v.length})` : `[${v.slice(0, 50).map((x) => show(x, depth + 1, seen)).join(', ')}${v.length > 50 ? ', …' : ''}]`;
      if (v instanceof Date || v instanceof RegExp) return `${v}`;
      if (depth > 2) return `${name || 'Object'} {…}`;
      const keys = Object.keys(v);
      return `${name === 'Object' ? '' : name + ' '}{${keys.slice(0, 30).map((k) => `${k}: ${show(v[k], depth + 1, seen)}`).join(', ')}${keys.length > 30 ? ', …' : ''}}`;
    } catch (e) {
      return '[niedostępne]';
    }
  };
  const format = (args) => {
    if (typeof args[0] === 'string' && args.length > 1 && args[0].includes('%')) {
      let i = 1;
      const s = args[0].replace(/%([sdifoOc%])/g, (m, c) => {
        if (c === '%') return '%';
        if (i >= args.length) return m;
        const v = args[i++];
        return c === 'c' ? '' : c === 'd' || c === 'i' ? `${parseInt(v)}` : c === 'f' ? `${parseFloat(v)}` : show(v, c === 's' ? 0 : 1, []);
      });
      args = [s, ...args.slice(i)];
    }
    return args.map((a) => show(a, 0, [])).join(' ');
  };
  const counts = {}, times = {};
  const inspect = (level, ...args) => {
    const label = args.length ? `${args[0]}` : 'default';
    switch (level) {
      case 'assert': if (!args[0]) $.print('error', `Assertion failed: ${format(args.slice(1))}`); break;
      case 'count': $.print('log', `${label}: ${counts[label] = (counts[label] || 0) + 1}`); break;
      case 'countReset': counts[label] = 0; break;
      case 'time': times[label] = $.now(); break;
      case 'timeLog': case 'timeEnd': if (label in times) $.print('log', `${label}: ${($.now() - times[label]).toFixed(1)} ms`); break;
      case 'groupEnd': case 'clear': case 'timeStamp': case 'profile': case 'profileEnd': break;
      case 'trace': $.print('log', `${format(args)}\n${new Error().stack.split('\n').slice(2).join('\n')}`); break;
      default: $.print(level.startsWith('dir') || level === 'table' || level.startsWith('group') ? 'log' : level, format(args));
    }
  };
  return { inspect };
})
