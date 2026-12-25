// Writes `src/builtins/intl/names.txt`: names of languages, regions, scripts, currencies, calendars and fields of dates.
//
//     node crates/js/tools/names.mjs > crates/js/src/builtins/intl/names.txt
//
// The data come from CLDR (Unicode License v3) as Node's own `Intl` applies it. One table a line: its kind, the language
// it is written in and entries separated with semicolons, each `key=name` or `key=name|short name`.

const LANGS = ['en', 'pl', 'de', 'fr', 'es', 'it'];
const letters = [...'abcdefghijklmnopqrstuvwxyz'];
const two = letters.flatMap(a => letters.map(b => a + b)), three = two.flatMap(a => letters.map(b => a + b));
const canon = t => Intl.getCanonicalLocales(t)[0];
const names = (lang, type, style = 'long') => new Intl.DisplayNames(lang, { type, style, fallback: 'none' });
const usual = 'fil ckb hsb dsb gsw haw csb szl ceb hmn mul und yue ast nds sah sco grc ain chr'.split(' ');
const codes = {
    // Dialects with a name of their own.
    language: [...two.filter(l => canon(l) === l), ...usual, 'en-US', 'en-GB', 'en-AU', 'en-CA', 'pt-BR', 'pt-PT', 'es-ES', 'es-MX', 'es-419', 'fr-CA', 'fr-CH', 'de-AT', 'de-CH', 'nl-BE', 'zh-Hans', 'zh-Hant', 'sr-Latn', 'ar-001'],
    region: [...two.map(r => r.toUpperCase()).filter(r => canon(`xx-${r}`) === `xx-${r}`), '001', '150', '419', '002', '009', '019', '142'],
    script: 'Arab Armn Beng Cyrl Deva Geor Grek Hans Hant Hebr Jpan Kore Latn Taml Thai'.split(' '),
    currency: Intl.supportedValuesOf('currency').filter(c => new Intl.NumberFormat('en', { style: 'currency', currency: c }) && !/\(\d|^X/.test(names('en', 'currency').of(c) + c)),
    calendar: Intl.supportedValuesOf('calendar'),
    dateTimeField: 'era year quarter month weekOfYear weekday day dayPeriod hour minute second timeZoneName'.split(' ')
};
for (const [type, list] of Object.entries(codes)) for (const lang of LANGS) {
    const long = names(lang, type), short = names(lang, type, 'short');
    console.log(type, lang, list.flatMap(c => {
        const [a, b] = [long.of(c), short.of(c)];
        // The sign of a currency comes from the formatter of numbers.
        return a ? [a === b || type === 'currency' ? `${c}=${a}` : `${c}=${a}|${b}`] : [];
    }).join(';'));
}
// Every language in its own words, for lists where people choose theirs.
console.log('own', '*', two.filter(l => canon(l) === l && !LANGS.includes(l) && Intl.DisplayNames.supportedLocalesOf(l).length).map(l => `${l}=${names(l, 'language').of(l)}`).filter(e => !/=(undefined|..)$/.test(e)).join(';'));
