// Writes the tables of `src/builtins/locales.txt`: aliases of language tags and their likely subtags.
//
//     node crates/js/tools/locales.mjs > crates/js/src/builtins/locales.txt
//
// The data come from CLDR (Unicode License v3) as Node's own `Intl` applies it, so nothing has to be downloaded.
// One table a line, entries separated with spaces, each `key=value`.

const letters = 'abcdefghijklmnopqrstuvwxyz', digits = '0123456789';
const words = (chars, n) => (n ? words(chars, n - 1).flatMap(w => [...chars].map(c => w + c)) : ['']);
const canon = t => Intl.getCanonicalLocales(t)[0];
const max = t => new Intl.Locale(t).maximize();
// In the order of bytes, for searching by halves.
const table = entries => console.log(entries.map(e => e.join('=')).sort((a, b) => (a.split('=')[0] < b.split('=')[0] ? -1 : 1)).join(' '));

// Systems of digits, with their zero.
// `tols` came with Unicode 17, which Node may not know yet.
table(Intl.supportedValuesOf('numberingSystem').map(n => [n, new Intl.NumberFormat(`en-u-nu-${n}`).format(0)]).filter(d => d[0] !== 'tols').concat([['tols', '\u{11de0}']]));

const short = words(letters, 2), long = words(letters, 3);
const regions = [...short.map(r => r.toUpperCase()), ...words(digits, 3)];
const alive = short.filter(l => canon(l) === l && max(l).region && max(l).language === l);

const named = new Intl.DisplayNames('en', { type: 'region', fallback: 'none' });
const known = regions.filter(r => canon(`xx-${r}`) === `xx-${r}` && !/^\d|ZZ/.test(r) && named.of(r)).concat('001', '150', '419');

// Languages: a new language, perhaps with a script or a region.
table([...short, ...long].filter(l => canon(l) !== l).map(l => [l, canon(l)]));
// Regions: the new one, or a list to choose from by the language, the usual one first.
table(regions.flatMap(r => {
    const to = [...new Set(['xx', ...alive].map(l => new Intl.Locale(`${l}-${r}`).region))];
    return to.length > 1 || to[0] !== r ? [[r, to.join(',')]] : [];
}));
// Sign languages of regions.
table(regions.flatMap(r => {
    const c = canon(`sgn-${r}`);
    return c.startsWith('sgn') ? [] : [[r, c]];
}));
// Subdivisions of regions.
const parts = [1, 2, 3].flatMap(n => words(digits + letters, n));
table(known.map(r => r.toLowerCase()).filter(r => r.length === 2).flatMap(r => parts.flatMap(p => {
    const c = canon(`xx-u-sd-${r}${p}`).slice(8);
    return c && c !== r + p ? [[r + p, c]] : [];
})));
// Likely subtags, only where they don't follow from a shorter tag: language-script-region of `und` with something
// known, then of the languages with two letters and a few more.
const more = 'fil jbo hak hsn hyw aae pap yue ceb haw nds gsw'.split(' ');
const langs = [...alive, ...more];
// Shaw and Hani stand for scripts that no language uses by itself.
const scripts = [...new Set(langs.map(l => max(l).script)), 'Hant', 'Hani', 'Shaw'].filter((s, i, a) => a.indexOf(s) === i).sort();
const found = new Map();
const full = l => `${l.language}-${l.script}-${l.region}`;
const guess = (lang, script, region) => {
    const of = [`${lang}-${script}-${region}`, `${lang}-${script}`, `${lang}-${region}`, lang];
    if (script) of.push(`und-${script}`);
    const v = of.map(k => found.get(k.replace(/-(?=-|$)/g, ''))).find(Boolean);
    if (!v) return '';
    const [l, s, r] = v.split('-');
    return `${lang === 'und' ? l : lang}-${script || s}-${region || r}`;
};
const add = (lang, script, region) => {
    const tag = [lang, script, region].filter(Boolean).join('-');
    const m = max(tag);
    if (m.region && m.script && full(m) !== guess(lang, script, region)) found.set(tag, full(m));
};
add('und', '', '');
for (const s of scripts) add('und', s, '');
for (const r of known) add('und', '', r);
for (const s of scripts) for (const r of known) add('und', s, r);
for (const l of langs) add(l, '', '');
for (const l of langs) for (const s of scripts) add(l, s, '');
for (const l of langs) for (const r of known) add(l, '', r);
table([...found]);
