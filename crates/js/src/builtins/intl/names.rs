//! `Intl.DisplayNames`: names of languages, regions, scripts, currencies, calendars and fields of dates.
//!
//! The data are in `names.txt`, made by `tools/names.mjs`.

use super::*;

const KINDS: [&str; 6] = ["language", "region", "script", "currency", "calendar", "dateTimeField"];
const FALLBACK: [&str; 2] = ["code", "none"];
const DIALECT: [&str; 2] = ["dialect", "standard"];

#[derive(Clone, Copy)]
pub(super) struct Names {
    style: u8,
    kind: u8,
    /// An unknown code gives nothing instead of itself.
    none: bool,
    /// Dialects are a language with a region in brackets, also when they have a name.
    standard: bool,
}

fn table(kind: &str, lang: &str) -> Option<&'static str> {
    include_str!("names.txt").lines().find_map(|l| l.strip_prefix(kind)?.strip_prefix(' ')?.strip_prefix(lang)?.strip_prefix(' '))
}
/// Codes of currencies that have a name, in order.
pub(super) fn currencies() -> Vec<&'static str> {
    table("currency", "en").unwrap_or("").split(';').filter_map(|e| Some(e.split_once('=')?.0)).collect()
}
/// Finds a name in the table of a kind in a language.
fn look(kind: &str, lang: &str, code: &str, short: bool) -> Option<&'static str> {
    let name = table(kind, lang)?.split(';').find_map(|e| e.strip_prefix(code)?.strip_prefix('='))?;
    let (long, brief) = name.split_once('|').unwrap_or((name, name));
    Some(if short { brief } else { long })
}
/// The name of a language in itself.
fn own(lang: &str) -> Option<&'static str> {
    look("own", "*", lang, false)
}

impl Names {
    /// The code in its usual form, or `None` when it can't be one.
    fn canonical(self, code: &str) -> Option<String> {
        match KINDS[self.kind as usize] {
            "language" => {
                let plain = !code.contains('_') && code.split('-').all(|p| p.len() > 1);
                Tag::parse(code).filter(|_| plain).map(|t| t.base())
            }
            "region" => locale::is_region(code).then(|| code.to_ascii_uppercase()),
            "script" => locale::is_script(code).then(|| locale::title(code)),
            "currency" => (code.len() == 3 && code.bytes().all(|c| c.is_ascii_alphabetic())).then(|| code.to_ascii_uppercase()),
            "calendar" => locale::is_type(code).then(|| code.to_ascii_lowercase()),
            _ => look("dateTimeField", "en", code, false).map(|_| code.into()),
        }
    }
    fn of(self, locale: &str, code: &str) -> Option<String> {
        let (kind, short) = (KINDS[self.kind as usize], self.style != 2);
        let lang = lang(locale).code.split('-').next().unwrap_or("en");
        if kind != "language" {
            return look(kind, lang, code, short).map(String::from);
        }
        let t = Tag::parse(code)?;
        let whole = |code: &str| {
            let mine = locale.split('-').next() == Some(code);
            own(code).filter(|_| mine).or_else(|| look(kind, lang, code, false))
        };
        // The longest part with a name, and the rest in brackets.
        let (script, region) = (!t.script.is_empty(), !t.region.is_empty());
        let tries = [(script, region), (false, region), (script, false)].into_iter().filter(|_| !self.standard);
        let (name, (s, r)) = tries.chain([(false, false)]).find_map(|(s, r)| {
            let part: Vec<&str> = [Some(&t.lang), Some(&t.script).filter(|_| s), Some(&t.region).filter(|_| r)].into_iter().flatten().map(|x| x.as_str()).collect();
            Some((whole(&part.join("-"))?, (s, r)))
        })?;
        let script = (script && !s).then(|| look("script", lang, &t.script, short).unwrap_or(&t.script));
        let region = (region && !r).then(|| look("region", lang, &t.region, short).unwrap_or(&t.region));
        let rest: Vec<String> = script.into_iter().chain(region).map(|x| x.replace('(', "[").replace(')', "]")).chain(t.variants.iter().map(|v| v.to_uppercase())).collect();
        Some(if rest.is_empty() { name.into() } else { format!("{name} ({})", rest.join(", ")) })
    }
    pub(super) fn describe(self, locale: String) -> Vec<(&'static str, Option<String>)> {
        let at = |list: &[&str], i: usize| some(list[i]);
        let mut v = vec![("locale", Some(locale)), ("style", at(&WIDTHS, self.style as usize)), ("type", at(&KINDS, self.kind as usize)), ("fallback", at(&FALLBACK, self.none as usize))];
        if self.kind == 0 {
            v.push(("languageDisplay", at(&DIALECT, self.standard as usize)));
        }
        v
    }
}

/// `resolvedOptions`, only of these objects.
pub(super) fn resolved(vm: &mut Vm, a: Args) -> JsResult {
    match data(vm, a.this) {
        Some(IntlData { kind: IntlKind::Names(_), .. }) => super::resolved(vm, a),
        _ => Err(vm.incompatible("Intl.DisplayNames.prototype.resolvedOptions", a.this)),
    }
}

pub(super) fn init(vm: &mut Vm, intl: ObjId) {
    let p = class(vm, intl, "DisplayNames", I::DisplayNamesProto, 2, |vm, a| {
        vm.need_new(&a, "Intl.DisplayNames")?;
        let nt = a.new_target;
        // The prototype comes first here, before the languages are read.
        let proto = vm.proto_from_ctor(nt, I::DisplayNamesProto)?;
        let list = requested(vm, a.at(vm, 0))?;
        // A language whose other formats we don't have still knows its own name, so lists of languages are complete.
        let t = list.into_iter().find(|t| supported(t) || own(&t.lang).is_some()).or_else(|| Tag::parse(&vm.locale)).unwrap_or_default();
        let v = a.at(vm, 1);
        if !v.is_object() {
            return Err(vm.type_error("Options must be an object"));
        }
        let o = v.as_obj();
        matcher(vm, o)?;
        let style = choice(vm, o, "style", &WIDTHS)?.unwrap_or(2);
        let Some(kind) = choice(vm, o, "type", &KINDS)? else {
            return Err(vm.type_error("Required option \"type\" must not be undefined"));
        };
        let none = choice(vm, o, "fallback", &FALLBACK)? == Some(1);
        let standard = choice(vm, o, "languageDisplay", &DIALECT)? == Some(1);
        let kind = IntlKind::Names(Names { style, kind, none, standard });
        Ok(vm.heap.new_obj(proto, Kind::Intl(Box::new(IntlData { kind, locale: t.base(), bound: Value::EMPTY }))).into())
    });
    vm.method(p, &("of", 1, |vm, a| {
        let Some(IntlData { kind: IntlKind::Names(n), locale, .. }) = data(vm, a.this) else {
            return Err(vm.incompatible("Intl.DisplayNames.prototype.of", a.this));
        };
        let (n, locale) = (*n, locale.clone());
        let code = vm.to_text(a.at(vm, 0))?;
        let Some(code) = n.canonical(&code) else {
            return Err(vm.range_error(&format!("Invalid argument to Intl.DisplayNames.prototype.of: {code}")));
        };
        match n.of(&locale, &code) {
            Some(name) => Ok(vm.string(name)),
            None if n.none => Ok(Value::UNDEFINED),
            None => Ok(vm.string(code)),
        }
    }));
}
