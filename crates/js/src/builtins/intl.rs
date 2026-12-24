//! Podstawy `Intl`.
//!
//! Zamiast pełnych danych CLDR (dziesiątki MB) jest jedna mała tabela dla
//! sześciu języków. Nieobsługiwany język daje, zgodnie ze specyfikacją, język
//! domyślny. Każdy format powstaje jako lista części; tekst to ich złączenie.

use super::date::{Parts, parts};
use super::*;
use crate::heap::WEC;
use crate::string::{JsStr, View};
use crate::tz::Zone;
use std::cmp::Ordering;
use std::rc::Rc;

pub struct IntlData {
    kind: IntlKind,
    locale: String,
    /// Funkcja związana, którą oddaje getter `format` albo `compare`.
    bound: Value,
}
enum IntlKind {
    Collator(Collator),
    Number(Box<NumberFormat>),
    Date(Box<DateFormat>),
    Plural { ordinal: bool, fmt: Box<NumberFormat> },
    Relative { style: u8, auto: bool, fmt: Box<NumberFormat> },
    List { kind: u8, style: u8 },
    Segmenter(u8),
    Locale(Tag),
}
impl IntlData {
    pub fn trace(&self, m: &mut crate::heap::Marker) {
        m.value(self.bound);
    }
}

type Part = (&'static str, String);

struct Lang {
    code: &'static str,
    dec: &'static str,
    group: &'static str,
    /// Od ilu cyfr w najwyższej grupie zaczyna się grupowanie.
    min_group: usize,
    /// Znak waluty po liczbie; to samo dotyczy odstępu przed `%`.
    after: bool,
    months: &'static str,
    alone: &'static str,
    short: &'static str,
    days: &'static str,
    days_short: &'static str,
    /// Wzory dat: d dzień, m miesiąc, y rok. Kolejno: cyframi, słownie.
    numeric: &'static str,
    pad: bool,
    long: &'static str,
    /// Co stoi po nazwie dnia tygodnia oraz między datą a godziną.
    weekday: &'static str,
    time: &'static str,
    time_long: &'static str,
    and: &'static str,
    or: &'static str,
}
const EN_M: &str = "January February March April May June July August September October November December";
const EN_S: &str = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec";
const LANGS: [Lang; 7] = [
    Lang {
        code: "en", dec: ".", group: ",", min_group: 1, after: false, months: EN_M, alone: EN_M, short: EN_S,
        days: "Sunday Monday Tuesday Wednesday Thursday Friday Saturday", days_short: "Sun Mon Tue Wed Thu Fri Sat",
        numeric: "m/d/y", pad: false, long: "m d, y", weekday: ", ", time: ", ", time_long: " at ", and: "and", or: "or",
    },
    Lang {
        code: "en-GB", dec: ".", group: ",", min_group: 1, after: false, months: EN_M, alone: EN_M,
        short: "Jan Feb Mar Apr May Jun Jul Aug Sept Oct Nov Dec",
        days: "Sunday Monday Tuesday Wednesday Thursday Friday Saturday", days_short: "Sun Mon Tue Wed Thu Fri Sat",
        numeric: "d/m/y", pad: true, long: "d m y", weekday: " ", time: ", ", time_long: " at ", and: "and", or: "or",
    },
    Lang {
        code: "pl", dec: ",", group: "\u{a0}", min_group: 2, after: true,
        months: "stycznia lutego marca kwietnia maja czerwca lipca sierpnia września października listopada grudnia",
        alone: "styczeń luty marzec kwiecień maj czerwiec lipiec sierpień wrzesień październik listopad grudzień",
        short: "sty lut mar kwi maj cze lip sie wrz paź lis gru",
        days: "niedziela poniedziałek wtorek środa czwartek piątek sobota", days_short: "niedz. pon. wt. śr. czw. pt. sob.",
        numeric: "d.m.y", pad: true, long: "d m y", weekday: ", ", time: ", ", time_long: " o ", and: "i", or: "lub",
    },
    Lang {
        code: "de", dec: ",", group: ".", min_group: 1, after: true,
        months: "Januar Februar März April Mai Juni Juli August September Oktober November Dezember",
        alone: "Januar Februar März April Mai Juni Juli August September Oktober November Dezember",
        short: "Jan. Feb. März Apr. Mai Juni Juli Aug. Sept. Okt. Nov. Dez.",
        days: "Sonntag Montag Dienstag Mittwoch Donnerstag Freitag Samstag", days_short: "So Mo Di Mi Do Fr Sa",
        numeric: "d.m.y", pad: false, long: "d. m y", weekday: ", ", time: ", ", time_long: " um ", and: "und", or: "oder",
    },
    Lang {
        code: "fr", dec: ",", group: "\u{202f}", min_group: 1, after: true,
        months: "janvier février mars avril mai juin juillet août septembre octobre novembre décembre",
        alone: "janvier février mars avril mai juin juillet août septembre octobre novembre décembre",
        short: "janv. févr. mars avr. mai juin juil. août sept. oct. nov. déc.",
        days: "dimanche lundi mardi mercredi jeudi vendredi samedi", days_short: "dim. lun. mar. mer. jeu. ven. sam.",
        numeric: "d/m/y", pad: true, long: "d m y", weekday: " ", time: " ", time_long: " à ", and: "et", or: "ou",
    },
    Lang {
        code: "es", dec: ",", group: ".", min_group: 2, after: true,
        months: "enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre",
        alone: "enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre",
        short: "ene feb mar abr may jun jul ago sept oct nov dic",
        days: "domingo lunes martes miércoles jueves viernes sábado", days_short: "dom lun mar mié jue vie sáb",
        numeric: "d/m/y", pad: false, long: "d de m de y", weekday: ", ", time: ", ", time_long: ", ", and: "y", or: "o",
    },
    Lang {
        code: "it", dec: ",", group: ".", min_group: 1, after: true,
        months: "gennaio febbraio marzo aprile maggio giugno luglio agosto settembre ottobre novembre dicembre",
        alone: "gennaio febbraio marzo aprile maggio giugno luglio agosto settembre ottobre novembre dicembre",
        short: "gen feb mar apr mag giu lug ago set ott nov dic",
        days: "domenica lunedì martedì mercoledì giovedì venerdì sabato", days_short: "dom lun mar mer gio ven sab",
        numeric: "d/m/y", pad: false, long: "d m y", weekday: " ", time: ", ", time_long: " alle ore ", and: "e", or: "o",
    },
];
fn word(list: &str, i: i64) -> String {
    list.split(' ').nth(i as usize).unwrap_or("").into()
}
fn lang(locale: &str) -> &'static Lang {
    if locale == "en-GB" {
        return &LANGS[1];
    }
    let l = locale.split('-').next().unwrap_or("");
    LANGS.iter().find(|x| x.code == l).unwrap_or(&LANGS[0])
}

// ----- znaczniki języków -----

#[derive(Clone, Default)]
struct Tag {
    lang: String,
    script: String,
    region: String,
    variants: Vec<String>,
    /// Rozszerzenia: `-u-` osobno, bo zmienia działanie.
    ext: Vec<String>,
    keys: Vec<(String, String)>,
}
impl Tag {
    fn parse(s: &str) -> Option<Tag> {
        let alpha = |p: &str, a: usize, b: usize| (a..=b).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_alphabetic());
        let alnum = |p: &str, a: usize, b: usize| (a..=b).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_alphanumeric());
        let low = s.to_ascii_lowercase();
        let mut it = low.split('-').peekable();
        let first = it.next()?;
        if !alpha(first, 2, 3) && !alpha(first, 5, 8) {
            return None;
        }
        let mut t = Tag { lang: first.into(), ..Default::default() };
        if let Some(p) = it.next_if(|p| alpha(p, 4, 4)) {
            t.script = p[..1].to_ascii_uppercase() + &p[1..];
        }
        if let Some(p) = it.next_if(|p| alpha(p, 2, 2) || p.len() == 3 && p.bytes().all(|c| c.is_ascii_digit())) {
            t.region = p.to_ascii_uppercase();
        }
        while let Some(p) = it.next_if(|p| alnum(p, 5, 8) || alnum(p, 4, 4) && p.as_bytes()[0].is_ascii_digit()) {
            if t.variants.iter().any(|v| v == p) {
                return None;
            }
            t.variants.push(p.into());
        }
        t.variants.sort();
        let mut seen = String::new();
        while let Some(p) = it.next() {
            if !alnum(p, 1, 1) || seen.contains(p) {
                return None;
            }
            seen += p;
            let min = if p == "x" { 1 } else { 2 };
            let mut sub = Vec::new();
            while let Some(q) = it.next_if(|q| alnum(q, min, 8)) {
                sub.push(q);
            }
            if sub.is_empty() {
                return None;
            }
            if p != "u" {
                t.ext.push(format!("{p}-{}", sub.join("-")));
                if p == "x" && it.peek().is_some() {
                    return None;
                }
                continue;
            }
            for q in sub {
                if q.len() == 2 {
                    if !t.keys.iter().any(|k| k.0 == q) {
                        t.keys.push((q.into(), String::new()));
                    }
                } else if let Some(k) = t.keys.last_mut() {
                    if !k.1.is_empty() {
                        k.1.push('-');
                    }
                    k.1 += q;
                }
            }
            t.keys.iter_mut().filter(|k| matches!(k.1.as_str(), "true" | "yes")).for_each(|k| k.1.clear());
            t.keys.sort();
        }
        t.ext.sort_by_key(|e| (e.starts_with("x-"), e.clone()));
        Some(t)
    }
    fn base(&self) -> String {
        let mut s = self.lang.clone();
        for p in [&self.script, &self.region].into_iter().chain(&self.variants).filter(|p| !p.is_empty()) {
            s.push('-');
            s += p;
        }
        s
    }
    fn full(&self) -> String {
        let mut ext = self.ext.clone();
        if !self.keys.is_empty() {
            let keys = self.keys.iter().map(|(k, v)| if v.is_empty() { k.clone() } else { format!("{k}-{v}") });
            ext.push(format!("u-{}", keys.collect::<Vec<_>>().join("-")));
            ext.sort_by_key(|e| (e.starts_with("x-"), e.clone()));
        }
        ext.into_iter().fold(self.base(), |s, e| s + "-" + &e)
    }
    fn key(&self, k: &str) -> Option<&str> {
        self.keys.iter().find(|x| x.0 == k).map(|x| x.1.as_str())
    }
}
fn requested(vm: &mut Vm, v: Value) -> JsResult<Vec<Tag>> {
    if v.is_undefined() {
        return Ok(Vec::new());
    }
    let list = if v.is_string() || locale_of(vm, v).is_some() {
        vec![v]
    } else {
        let o = vm.to_object(v)?;
        let n = vm.length_of(o)?;
        let mut out = Vec::new();
        let mut i = 0.0;
        while i < n {
            let k = vm.num_key(i);
            if vm.has_property(o, k)? {
                out.push(vm.get(o, k)?);
            }
            i += 1.0;
            vm.tick()?;
        }
        out
    };
    let mut out: Vec<Tag> = Vec::new();
    for v in list {
        if !v.is_string() && !v.is_object() {
            return Err(vm.type_error("Language ID should be string or object."));
        }
        let t = match locale_of(vm, v) {
            Some(t) => t,
            None => {
                let s = vm.to_text(v)?;
                match Tag::parse(&s) {
                    Some(t) => t,
                    None => return Err(vm.range_error(&format!("Incorrect locale information provided: {s}"))),
                }
            }
        };
        if !out.iter().any(|x| x.full() == t.full()) {
            out.push(t);
        }
    }
    Ok(out)
}
fn locale_of(vm: &Vm, v: Value) -> Option<Tag> {
    match &vm.heap.objs[v.as_obj()?.0].kind {
        Kind::Intl(d) => match &d.kind {
            IntlKind::Locale(t) => Some(t.clone()),
            _ => None,
        },
        _ => None,
    }
}
fn supported(t: &Tag) -> bool {
    LANGS.iter().any(|l| l.code == t.lang)
}
/// Pierwszy obsługiwany język z listy albo domyślny.
fn resolve(vm: &mut Vm, v: Value) -> JsResult<Tag> {
    let list = requested(vm, v)?;
    let mut t = list.into_iter().find(supported).or_else(|| Tag::parse(&vm.locale)).unwrap_or_default();
    t.ext.clear();
    t.variants.clear();
    Ok(t)
}
pub(crate) fn requested_language(vm: &mut Vm, v: Value) -> JsResult<String> {
    Ok(requested(vm, v)?.into_iter().next().map(|t| t.lang).unwrap_or_default())
}

// ----- opcje -----

fn options(vm: &mut Vm, v: Value) -> JsResult<Option<ObjId>> {
    if v.is_undefined() { Ok(None) } else { Ok(Some(vm.to_object(v)?)) }
}
/// Numer wartości na liście dozwolonych; `None`, gdy opcji nie podano.
fn choice(vm: &mut Vm, o: Option<ObjId>, name: &str, of: &[&str]) -> JsResult<Option<u8>> {
    let Some(s) = text_opt(vm, o, name)? else { return Ok(None) };
    match of.iter().position(|x| *x == s) {
        Some(i) => Ok(Some(i as u8)),
        None => Err(vm.range_error(&format!("Value {s} out of range for Intl options property {name}"))),
    }
}
fn text_opt(vm: &mut Vm, o: Option<ObjId>, name: &str) -> JsResult<Option<String>> {
    let v = raw_opt(vm, o, name)?;
    if v.is_undefined() { Ok(None) } else { Ok(Some(vm.to_text(v)?)) }
}
fn raw_opt(vm: &mut Vm, o: Option<ObjId>, name: &str) -> JsResult {
    let Some(o) = o else { return Ok(Value::UNDEFINED) };
    let k = vm.key(name);
    vm.get(o, k)
}
fn bool_opt(vm: &mut Vm, o: Option<ObjId>, name: &str) -> JsResult<Option<bool>> {
    let v = raw_opt(vm, o, name)?;
    Ok(if v.is_undefined() { None } else { Some(vm.truthy(v)) })
}
fn num_opt(vm: &mut Vm, o: Option<ObjId>, name: &str, min: f64, max: f64) -> JsResult<Option<usize>> {
    let v = raw_opt(vm, o, name)?;
    if v.is_undefined() {
        return Ok(None);
    }
    let f = vm.to_number(v)?;
    if !(min..=max).contains(&f) {
        return Err(vm.range_error(&format!("{name} value is out of range.")));
    }
    Ok(Some(f as usize))
}
/// Obiekt z wynikami `resolvedOptions()`.
fn described(vm: &mut Vm, list: Vec<(&str, Option<String>)>) -> Value {
    let o = vm.new_object();
    for (k, v) in list {
        if let Some(v) = v {
            let k = vm.key(k);
            // Liczby i wartości logiczne mają zapis nie do pomylenia z tekstem.
            let v = match v.strip_prefix('#') {
                Some("true") => Value::TRUE,
                Some("false") => Value::FALSE,
                Some(n) => Value::num(n.parse().unwrap_or(0.0)),
                None => vm.string(v),
            };
            vm.heap.add_prop(o, k, v, WEC);
        }
    }
    o.into()
}
fn some(s: impl Into<String>) -> Option<String> {
    Some(s.into())
}
fn joined(p: Vec<Part>) -> String {
    p.into_iter().map(|x| x.1).collect()
}
fn to_parts(vm: &mut Vm, p: Vec<Part>, unit: Option<&str>) -> Value {
    let mut out = Vec::new();
    for (t, s) in p {
        let literal = t == "literal";
        let (kt, kv) = (vm.key("type"), atoms::value);
        let (t, s) = (vm.string(t), vm.string(s));
        let o = vm.object_with(&[(kt, t), (kv, s)]);
        if let Some(u) = unit.filter(|_| !literal) {
            let (k, u) = (vm.key("unit"), vm.string(u));
            vm.heap.add_prop(o, k, u, WEC);
        }
        out.push(o.into());
    }
    vm.new_array(out).into()
}

// ----- liczby -----

/// Liczba dziesiętna: 0.cyfry * 10^exp.
#[derive(Clone)]
struct Dec {
    neg: bool,
    digits: Vec<u8>,
    exp: i32,
}
impl Dec {
    fn from_f64(f: f64) -> Dec {
        let s = format!("{:e}", f.abs());
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let digits = m.bytes().filter(|c| *c != b'.').map(|c| c - 48).collect();
        let d = Dec { neg: f.is_sign_negative(), digits, exp: e.parse::<i32>().unwrap_or(0) + 1 };
        d.trim()
    }
    fn from_text(s: &str) -> Dec {
        let t = s.trim_start_matches('-');
        Dec { neg: t.len() != s.len(), digits: t.bytes().map(|c| c - 48).collect(), exp: t.len() as i32 }.trim()
    }
    fn trim(mut self) -> Dec {
        while self.digits.last() == Some(&0) {
            self.digits.pop();
        }
        let z = self.digits.iter().take_while(|d| **d == 0).count();
        self.digits.drain(..z);
        self.exp = if self.digits.is_empty() { 1 } else { self.exp - z as i32 };
        self
    }
    fn is_zero(&self) -> bool {
        self.digits.is_empty()
    }
    /// Zostawia `n` pierwszych cyfr i zaokrągla według trybu.
    fn keep(mut self, n: i32, mode: u8) -> Dec {
        if n >= self.digits.len() as i32 {
            return self;
        }
        let next = if n >= 0 { self.digits[n as usize] } else { 0 };
        let more = n < 0 || self.digits[n as usize + 1..].iter().any(|d| *d != 0);
        let odd = n > 0 && self.digits[n as usize - 1] % 2 == 1;
        let half = next == 5 && !more;
        let up = match MODES[mode as usize] {
            "ceil" => !self.neg,
            "floor" => self.neg,
            "expand" => true,
            "trunc" => false,
            _ if !half => next >= 5,
            "halfCeil" => !self.neg,
            "halfFloor" => self.neg,
            "halfTrunc" => false,
            "halfEven" => odd,
            _ => true,
        };
        self.digits.truncate(n.max(0) as usize);
        if up {
            let last = self.exp - n;
            let mut one = Dec { neg: self.neg, digits: vec![1], exp: last + 1 };
            let mut i = self.digits.len();
            while i > 0 && self.digits[i - 1] == 9 {
                self.digits.pop();
                i -= 1;
            }
            match self.digits.last_mut() {
                Some(d) => *d += 1,
                None => {
                    one.exp = if n > 0 { self.exp + 1 } else { last + 1 };
                    return one;
                }
            }
        }
        self.trim()
    }
    fn round_frac(self, n: i32, mode: u8) -> Dec {
        let e = self.exp;
        self.keep(e + n, mode)
    }
    /// Cyfry całkowite i ułamkowe.
    fn split(&self) -> (String, String) {
        let at = |i: i32| usize::try_from(i).ok().and_then(|i| self.digits.get(i)).map_or('0', |d| (d + 48) as char);
        let int = if self.exp <= 0 || self.is_zero() { "0".into() } else { (0..self.exp).map(at).collect() };
        let len = self.digits.len() as i32;
        let frac = if self.is_zero() { String::new() } else { (self.exp.min(len).min(self.exp)..len).map(at).collect() };
        (int, if self.exp < 0 && !self.is_zero() { (self.exp..len).map(at).collect() } else { frac })
    }
}
const MODES: [&str; 9] =
    ["ceil", "floor", "expand", "trunc", "halfCeil", "halfFloor", "halfExpand", "halfTrunc", "halfEven"];

#[derive(Clone)]
struct NumberFormat {
    lang: &'static Lang,
    style: u8,
    currency: String,
    currency_display: u8,
    accounting: bool,
    unit: String,
    unit_display: u8,
    min_int: usize,
    min_frac: usize,
    max_frac: usize,
    sig: Option<(usize, usize)>,
    /// 0 bez, 1 auto, 2 zawsze, 3 min2.
    group: u8,
    notation: u8,
    long: bool,
    sign: u8,
    mode: u8,
    /// Zaokrąglenie zapisu skróconego: do 2 cyfr znaczących poniżej 100.
    compact_auto: bool,
    strip: bool,
}
const STYLES: [&str; 4] = ["decimal", "percent", "currency", "unit"];
const NOTATIONS: [&str; 4] = ["standard", "scientific", "engineering", "compact"];
const SIGNS: [&str; 5] = ["auto", "never", "always", "exceptZero", "negative"];
const DISPLAYS: [&str; 4] = ["symbol", "narrowSymbol", "code", "name"];
const WIDTHS: [&str; 3] = ["short", "narrow", "long"];
const UNITS: &str = "acre bit byte celsius centimeter day degree fahrenheit fluid-ounce foot gallon gigabit \
    gigabyte gram hectare hour inch kilobit kilobyte kilogram kilometer liter megabit megabyte meter microsecond mile \
    mile-scandinavian milliliter millimeter millisecond minute month nanosecond ounce percent petabyte pound second \
    stone terabit terabyte week yard year";

fn currency_digits(c: &str) -> usize {
    match c {
        "JPY" | "KRW" | "CLP" | "VND" | "ISK" | "PYG" | "UGX" | "XAF" | "XOF" | "XPF" | "RWF" | "BIF" | "DJF" | "GNF"
        | "KMF" | "VUV" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        "CLF" | "UYW" => 4,
        _ => 2,
    }
}
fn currency_text(l: &Lang, c: &str, display: u8) -> String {
    if display == 2 {
        return c.into();
    }
    let s = match (c, l.code) {
        ("USD", "en") => "$",
        ("USD", "en-GB") => "US$",
        ("USD", "pl" | "it") => "USD",
        ("USD", "fr") if display == 0 => "$US",
        ("USD", "es") if display == 0 => "US$",
        ("USD", _) => "$",
        ("PLN", "pl") => "zł",
        ("PLN", _) if display == 1 => "zł",
        ("EUR", _) => "€",
        ("GBP", "fr") if display == 0 => "£GB",
        ("GBP", "es") if display == 0 => "GBP",
        ("GBP", _) => "£",
        ("JPY", "en" | "es" | "it") => "¥",
        ("JPY", "en-GB") => "JP¥",
        ("INR", _) => "₹",
        ("KRW", _) => "₩",
        ("ILS", _) => "₪",
        ("VND", _) => "₫",
        ("CNY", "en" | "en-GB") => "CN¥",
        ("BRL", "en" | "en-GB") => "R$",
        ("CAD", "en" | "en-GB") => "CA$",
        ("AUD", "en" | "en-GB") => "A$",
        ("MXN", "en" | "en-GB") => "MX$",
        _ => c,
    };
    s.into()
}
fn unit_text(l: &Lang, unit: &str, display: u8, one: bool) -> (String, bool) {
    // Drugi wynik: czy przed jednostką stoi odstęp.
    let short = match unit {
        "celsius" => return (if display == 2 && l.code.starts_with("en") { if one { "degree Celsius" } else { "degrees Celsius" }.into() } else { "°C".into() }, display == 2 || l.after),
        "fahrenheit" => return ("°F".into(), l.after),
        "degree" if display == 1 => return ("°".into(), false),
        "degree" => "deg",
        "percent" => return ("%".into(), l.after && l.code != "it"),
        "kilometer" => "km",
        "meter" => "m",
        "centimeter" => "cm",
        "millimeter" => "mm",
        "kilogram" => "kg",
        "gram" => "g",
        "liter" => "l",
        "milliliter" => "ml",
        "byte" => "byte",
        "kilobyte" => "kB",
        "megabyte" => "MB",
        "gigabyte" => "GB",
        "terabyte" => "TB",
        "petabyte" => "PB",
        "bit" => "bit",
        "kilobit" => "kb",
        "megabit" => "Mb",
        "gigabit" => "Gb",
        "terabit" => "Tb",
        "millisecond" => "ms",
        "microsecond" => "μs",
        "nanosecond" => "ns",
        "second" if l.code.starts_with("en") => "sec",
        "second" => "s",
        "minute" => "min",
        "hour" if l.code.starts_with("en") => "hr",
        "hour" => if l.code == "pl" { "godz." } else { "h" },
        "mile" => "mi",
        "foot" => "ft",
        "inch" => "in",
        "yard" => "yd",
        "pound" => "lb",
        "ounce" => "oz",
        u => u,
    };
    if display != 2 && let Some((a, b)) = unit.split_once("-per-") {
        let (a, sp) = unit_text(l, a, display, one);
        let b = unit_text(l, b, display, true).0;
        let b = if b == "hr" { "h".into() } else { b };
        return (if (a.as_str(), b.as_str()) == ("mi", "h") { "mph".into() } else { format!("{a}/{b}") }, sp);
    }
    if display == 2 && l.code.starts_with("en") {
        return (if one { unit.into() } else { format!("{unit}s") }, true);
    }
    let s = if display == 1 && l.code.starts_with("en") { short.trim_end_matches("ec").trim_end_matches('r') } else { short };
    (s.into(), display != 1)
}

impl NumberFormat {
    fn plain(lang: &'static Lang, min_frac: usize, max_frac: usize) -> NumberFormat {
        NumberFormat {
            lang,
            style: 0,
            currency: String::new(),
            currency_display: 0,
            accounting: false,
            unit: String::new(),
            unit_display: 0,
            min_int: 1,
            min_frac,
            max_frac,
            sig: None,
            group: 1,
            notation: 0,
            long: false,
            sign: 0,
            mode: 6,
            compact_auto: false,
            strip: false,
        }
    }
    fn new(vm: &mut Vm, lang: &'static Lang, o: Option<ObjId>) -> JsResult<NumberFormat> {
        let mut f = NumberFormat::plain(lang, 0, 3);
        if o.is_none() {
            return Ok(f);
        }
        choice(vm, o, "localeMatcher", &["lookup", "best fit"])?;
        f.style = choice(vm, o, "style", &STYLES)?.unwrap_or(0);
        if let Some(c) = text_opt(vm, o, "currency")? {
            if c.len() != 3 || !c.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Err(vm.range_error(&format!("Invalid currency code : {c}")));
            }
            f.currency = c.to_ascii_uppercase();
        } else if f.style == 2 {
            return Err(vm.type_error("Currency code is required with currency style."));
        }
        f.currency_display = choice(vm, o, "currencyDisplay", &DISPLAYS)?.unwrap_or(0);
        f.accounting = choice(vm, o, "currencySign", &["standard", "accounting"])? == Some(1);
        if let Some(u) = text_opt(vm, o, "unit")? {
            let ok = |x: &str| UNITS.split_ascii_whitespace().any(|k| k == x);
            if !(ok(&u) || u.split_once("-per-").is_some_and(|(a, b)| ok(a) && ok(b))) {
                return Err(vm.range_error(&format!("Invalid unit argument for Intl.NumberFormat() '{u}'")));
            }
            f.unit = u;
        } else if f.style == 3 {
            return Err(vm.type_error("Unit is required with unit style."));
        }
        f.unit_display = choice(vm, o, "unitDisplay", &WIDTHS)?.unwrap_or(0);
        f.notation = choice(vm, o, "notation", &NOTATIONS)?.unwrap_or(0);
        let (min, max) = match f.style {
            2 if f.notation == 0 => (currency_digits(&f.currency), currency_digits(&f.currency)),
            1 => (0, 0),
            _ => (0, if f.notation == 3 { 0 } else { 3 }),
        };
        f.digits(vm, o, min, max)?;
        f.long = choice(vm, o, "compactDisplay", &["short", "long"])? == Some(1);
        let g = raw_opt(vm, o, "useGrouping")?;
        f.group = if g.is_undefined() {
            if f.notation == 3 { 3 } else { 1 }
        } else if g == Value::TRUE {
            2
        } else if !vm.truthy(g) {
            0
        } else {
            let s = vm.to_text(g)?;
            match s.as_str() {
                "min2" => 3,
                "always" => 2,
                "auto" | "true" | "false" => 1,
                _ => return Err(vm.range_error(&format!("Value {s} out of range for Intl.NumberFormat options property useGrouping"))),
            }
        };
        f.sign = choice(vm, o, "signDisplay", &SIGNS)?.unwrap_or(0);
        Ok(f)
    }
    fn digits(&mut self, vm: &mut Vm, o: Option<ObjId>, min: usize, max: usize) -> JsResult<()> {
        self.min_int = num_opt(vm, o, "minimumIntegerDigits", 1.0, 21.0)?.unwrap_or(1);
        let a = num_opt(vm, o, "minimumFractionDigits", 0.0, 100.0)?;
        let b = num_opt(vm, o, "maximumFractionDigits", 0.0, 100.0)?;
        let c = num_opt(vm, o, "minimumSignificantDigits", 1.0, 21.0)?;
        let d = num_opt(vm, o, "maximumSignificantDigits", 1.0, 21.0)?;
        if let Some(m) = choice(vm, o, "roundingMode", &MODES)? {
            self.mode = m;
        }
        self.strip = choice(vm, o, "trailingZeroDisplay", &["auto", "stripIfInteger"])? == Some(1);
        if c.is_some() || d.is_some() {
            let lo = c.unwrap_or(1);
            let hi = d.unwrap_or(21);
            if lo > hi {
                return Err(vm.range_error("maximumSignificantDigits value is out of range."));
            }
            self.sig = Some((lo, hi));
        }
        self.compact_auto = self.notation == 3 && self.sig.is_none() && a.is_none() && b.is_none();
        self.max_frac = b.unwrap_or(max.max(a.unwrap_or(0)));
        self.min_frac = a.unwrap_or(min.min(self.max_frac));
        if self.min_frac > self.max_frac {
            return Err(vm.range_error("maximumFractionDigits value is out of range."));
        }
        Ok(())
    }
    fn round(&self, d: Dec) -> Dec {
        if self.compact_auto && d.exp < 2 {
            return d.keep(2, self.mode);
        }
        match self.sig {
            Some((_, hi)) => d.keep(hi as i32, self.mode),
            None => d.round_frac(self.max_frac as i32, self.mode),
        }
    }
    /// Cyfry po zaokrągleniu, z dopełnieniem zerami.
    fn text(&self, d: &Dec) -> (String, String) {
        let (int, mut frac) = d.split();
        let want = match self.sig {
            Some((lo, _)) if d.is_zero() => lo - 1,
            Some((lo, _)) => (lo as i32 - d.exp).max(0) as usize,
            None => self.min_frac,
        };
        while frac.len() < want {
            frac.push('0');
        }
        if self.strip && frac.bytes().all(|c| c == b'0') {
            frac.clear();
        }
        (format!("{int:0>w$}", w = self.min_int), frac)
    }
    fn parts(&self, vm: &Vm, v: Value) -> Vec<Part> {
        let l = self.lang;
        let mut d = match v.as_big() {
            Some(b) => Dec::from_text(&vm.heap.bigs[b].to_string_radix(10)),
            None => Dec::from_f64(v.as_num().unwrap_or(0.0)),
        };
        let f = v.as_num().unwrap_or(0.0);
        let mut out: Vec<Part> = Vec::new();
        let mut exp = None;
        let mut suffix = "";
        if self.style == 1 && !d.is_zero() {
            d.exp += 2;
        }
        let mut one = false;
        if f.is_nan() {
            out.push(("nan", "NaN".into()));
        } else if f.is_infinite() {
            out.push(("infinity", "∞".into()));
        } else {
            match self.notation {
                1 | 2 if d.is_zero() => exp = Some(0),
                1 | 2 => {
                    let step = if self.notation == 1 { 1 } else { 3 };
                    let scale = |d: &Dec| (d.exp - 1).div_euclid(step) * step;
                    let mut e = scale(&d);
                    let mut x = d.clone();
                    x.exp -= e;
                    let r = self.round(x);
                    if scale(&r) != 0 {
                        e += step;
                    }
                    d.exp -= e;
                    exp = Some(e);
                }
                3 if !d.is_zero() => {
                    let names: &[&str] = match (l.code, self.long) {
                        ("en" | "en-GB", false) => &["", "K", "M", "B", "T"],
                        ("en" | "en-GB", true) => &["", " thousand", " million", " billion", " trillion"],
                        ("pl", false) => &["", "\u{a0}tys.", "\u{a0}mln", "\u{a0}mld", "\u{a0}bln"],
                        ("pl", true) => &["", " tysiąca", " miliona", " miliarda", " biliona"],
                        ("de", false) => &["", "", "\u{a0}Mio.", "\u{a0}Mrd.", "\u{a0}Bio."],
                        ("fr", false) => &["", "\u{a0}k", "\u{a0}M", "\u{a0}Md", "\u{a0}Bn"],
                        ("es", false) => &["", "\u{a0}mil", "\u{a0}M", "000\u{a0}M", "\u{a0}B"],
                        ("it", false) => &["", "", "\u{a0}Mln", "\u{a0}Mrd", "\u{a0}Bln"],
                        _ => &["", " k", " M", " G", " T"],
                    };
                    let mut k = ((d.exp - 1) / 3).clamp(0, 4);
                    let mut x = d.clone();
                    x.exp -= 3 * k;
                    if self.round(x).exp > 3 && k < 4 {
                        k += 1;
                    }
                    if names[k as usize].is_empty() {
                        k = 0;
                    }
                    d.exp -= 3 * k;
                    suffix = names[k as usize];
                }
                _ => {}
            }
            let d = self.round(d.clone());
            let (int, frac) = self.text(&d);
            one = int == "1" && frac.is_empty();
            let min = match self.group {
                0 => usize::MAX,
                1 => 3 + l.min_group,
                2 => 4,
                _ => 5,
            };
            if int.len() < min {
                out.push(("integer", int));
            } else {
                let first = (int.len() - 1) % 3 + 1;
                out.push(("integer", int[..first].into()));
                for i in (first..int.len()).step_by(3) {
                    out.push(("group", l.group.into()));
                    out.push(("integer", int[i..i + 3].into()));
                }
            }
            if !frac.is_empty() {
                out.push(("decimal", l.dec.into()));
                out.push(("fraction", frac));
            }
            if let Some(e) = exp {
                out.push(("exponentSeparator", "E".into()));
                if e < 0 {
                    out.push(("exponentMinusSign", "-".into()));
                }
                out.push(("exponentInteger", e.abs().to_string()));
            }
            if !suffix.is_empty() {
                let t = suffix.trim_start_matches([' ', '\u{a0}']);
                if t.len() != suffix.len() {
                    out.push(("literal", suffix[..suffix.len() - t.len()].into()));
                }
                out.push(("compact", t.into()));
            }
        }
        // Po zaokrągleniu do zera znak zależy od trybu.
        let zero = !f.is_nan() && !f.is_infinite() && self.round(d.clone()).is_zero();
        let neg = d.neg && !f.is_nan();
        let sign = match self.sign {
            0 => if neg { "-" } else { "" },
            1 => "",
            2 => if neg { "-" } else { "+" },
            3 => if zero || f.is_nan() { "" } else if neg { "-" } else { "+" },
            _ => if neg && !zero { "-" } else { "" },
        };
        let before = !l.after;
        match self.style {
            1 => {
                if l.after && l.code != "it" {
                    out.push(("literal", "\u{a0}".into()));
                }
                out.push(("percentSign", "%".into()));
            }
            2 => {
                let c = currency_text(l, &self.currency, self.currency_display);
                if self.currency_display == 3 {
                    out.push(("literal", " ".into()));
                    out.push(("currency", self.currency.clone()));
                } else if before {
                    if c.ends_with(|c: char| c.is_ascii_alphabetic()) {
                        out.insert(0, ("literal", "\u{a0}".into()));
                    }
                    out.insert(0, ("currency", c));
                } else {
                    out.push(("literal", "\u{a0}".into()));
                    out.push(("currency", c));
                }
            }
            3 => {
                let (u, space) = unit_text(l, &self.unit, self.unit_display, one);
                if space {
                    out.push(("literal", if l.after { "\u{a0}" } else { " " }.into()));
                }
                out.push((if self.unit == "percent" { "percentSign" } else { "unit" }, u));
            }
            _ => {}
        }
        if sign == "-" && self.accounting && self.style == 2 && before {
            out.insert(0, ("literal", "(".into()));
            out.push(("literal", ")".into()));
        } else if !sign.is_empty() {
            out.insert(0, (if sign == "-" { "minusSign" } else { "plusSign" }, sign.into()));
        }
        out
    }
    fn describe(&self, locale: String) -> Vec<(&'static str, Option<String>)> {
        let n = |x: usize| Some(format!("#{x}"));
        let cur = self.style == 2;
        let unit = self.style == 3;
        vec![
            ("locale", Some(locale)),
            ("numberingSystem", some("latn")),
            ("style", some(STYLES[self.style as usize])),
            ("currency", cur.then(|| self.currency.clone())),
            ("currencyDisplay", cur.then(|| DISPLAYS[self.currency_display as usize].into())),
            ("currencySign", cur.then(|| if self.accounting { "accounting" } else { "standard" }.into())),
            ("unit", unit.then(|| self.unit.clone())),
            ("unitDisplay", unit.then(|| WIDTHS[self.unit_display as usize].into())),
            ("minimumIntegerDigits", n(self.min_int)),
            ("minimumFractionDigits", if self.sig.is_none() { n(self.min_frac) } else { None }),
            ("maximumFractionDigits", if self.sig.is_none() { n(self.max_frac) } else { None }),
            ("minimumSignificantDigits", self.sig.and_then(|s| n(s.0))),
            ("maximumSignificantDigits", self.sig.and_then(|s| n(s.1))),
            ("useGrouping", some(["#false", "auto", "always", "min2"][self.group as usize])),
            ("notation", some(NOTATIONS[self.notation as usize])),
            ("compactDisplay", (self.notation == 3).then(|| if self.long { "long" } else { "short" }.into())),
            ("signDisplay", some(SIGNS[self.sign as usize])),
            ("roundingIncrement", n(1)),
            ("roundingMode", some(MODES[self.mode as usize])),
            ("roundingPriority", some("auto")),
            ("trailingZeroDisplay", some(if self.strip { "stripIfInteger" } else { "auto" })),
        ]
    }
    /// Kategoria liczby mnogiej.
    fn plural(&self, f: f64, ordinal: bool) -> &'static str {
        if !f.is_finite() {
            return "other";
        }
        let (int, frac) = self.text(&self.round(Dec::from_f64(f)));
        let v = frac.len();
        let tail = |k: usize| int[int.len().saturating_sub(k)..].parse::<u32>().unwrap_or(0);
        let (n10, n100) = (tail(1), tail(2));
        let is = |s: &str| int == s && v == 0;
        match (&self.lang.code[..2], ordinal) {
            ("en", true) => match (n10, n100) {
                (1, x) if x != 11 => "one",
                (2, x) if x != 12 => "two",
                (3, x) if x != 13 => "few",
                _ => "other",
            },
            ("fr", true) if is("1") => "one",
            ("it", true) if ["8", "11", "80", "800"].contains(&int.as_str()) => "many",
            (_, true) => "other",
            ("pl", _) if v > 0 => "other",
            ("pl", _) => match (n10, n100) {
                _ if is("1") => "one",
                (2..=4, x) if !(12..=14).contains(&x) => "few",
                _ => "many",
            },
            ("fr", _) if int == "0" || int == "1" => "one",
            ("es", _) if int == "1" && frac.bytes().all(|c| c == b'0') => "one",
            ("es" | "fr" | "it", _) if v == 0 && int.len() > 6 && int.ends_with("000000") => "many",
            _ if is("1") => "one",
            _ => "other",
        }
    }
}
pub(crate) fn format_number(vm: &mut Vm, v: Value, locales: Value, opts: Value) -> JsResult {
    let t = resolve(vm, locales)?;
    let o = options(vm, opts)?;
    let f = NumberFormat::new(vm, lang(&t.base()), o)?;
    let s = joined(f.parts(vm, v));
    Ok(vm.string(s))
}

// ----- daty -----

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Need {
    Any,
    Date,
    Time,
}
struct DateFormat {
    lang: &'static Lang,
    zone: Rc<Zone>,
    h12: bool,
    /// Godzina 0 zapisywana jako 24 albo 12-godzinna od 0.
    cycle: u8,
    /// Style (1 full, 2 long, 3 medium, 4 short), 0 gdy podano pola.
    date_style: u8,
    time_style: u8,
    weekday: u8,
    era: u8,
    year: u8,
    month: u8,
    day: u8,
    period: u8,
    hour: u8,
    minute: u8,
    second: u8,
    frac: u8,
    zone_name: u8,
}
const TEXT: [&str; 3] = ["narrow", "short", "long"];
const DIGITS: [&str; 2] = ["2-digit", "numeric"];
const MONTH: [&str; 5] = ["2-digit", "numeric", "narrow", "short", "long"];
const DATE_STYLES: [&str; 4] = ["full", "long", "medium", "short"];
const CYCLES: [&str; 4] = ["h11", "h12", "h23", "h24"];
const ZONES: [&str; 6] = ["short", "long", "shortOffset", "longOffset", "shortGeneric", "longGeneric"];

impl DateFormat {
    fn new(vm: &mut Vm, t: &Tag, o: Option<ObjId>, need: Need, default: Need) -> JsResult<DateFormat> {
        let lang = lang(&t.base());
        choice(vm, o, "localeMatcher", &["lookup", "best fit"])?;
        let h12 = bool_opt(vm, o, "hour12")?;
        let hc = choice(vm, o, "hourCycle", &CYCLES)?;
        let hc = hc.or_else(|| CYCLES.iter().position(|c| Some(*c) == t.key("hc")).map(|i| i as u8));
        let zone = match text_opt(vm, o, "timeZone")? {
            None => vm.zone(),
            Some(z) => match time_zone(&z) {
                Some(z) => Rc::new(z),
                None => return Err(vm.range_error(&format!("Invalid time zone specified: {z}"))),
            },
        };
        let mut f = DateFormat {
            lang,
            zone,
            h12: false,
            cycle: 0,
            date_style: 0,
            time_style: 0,
            weekday: 0,
            era: 0,
            year: 0,
            month: 0,
            day: 0,
            period: 0,
            hour: 0,
            minute: 0,
            second: 0,
            frac: 0,
            zone_name: 0,
        };
        let us = lang.code == "en";
        f.cycle = match (h12, hc) {
            (Some(true), _) => 1,
            (Some(false), _) => 2,
            (None, Some(c)) => c,
            (None, None) => if us { 1 } else { 2 },
        };
        f.h12 = f.cycle < 2;
        let get = |vm: &mut Vm, name: &str, of: &[&str]| choice(vm, o, name, of).map(|x| x.map_or(0, |i| i + 1));
        f.weekday = get(vm, "weekday", &TEXT)?;
        f.era = get(vm, "era", &TEXT)?;
        f.year = get(vm, "year", &DIGITS)?;
        f.month = get(vm, "month", &MONTH)?;
        f.day = get(vm, "day", &DIGITS)?;
        f.period = get(vm, "dayPeriod", &TEXT)?;
        f.hour = get(vm, "hour", &DIGITS)?;
        f.minute = get(vm, "minute", &DIGITS)?;
        f.second = get(vm, "second", &DIGITS)?;
        f.frac = num_opt(vm, o, "fractionalSecondDigits", 1.0, 3.0)?.unwrap_or(0) as u8;
        f.zone_name = get(vm, "timeZoneName", &ZONES)?;
        f.date_style = get(vm, "dateStyle", &DATE_STYLES)?;
        f.time_style = get(vm, "timeStyle", &DATE_STYLES)?;
        let date = f.weekday | f.year | f.month | f.day != 0;
        let time = f.period | f.hour | f.minute | f.second | f.frac != 0;
        if f.date_style | f.time_style != 0 {
            if date || time || f.era | f.zone_name != 0 {
                return Err(vm.type_error("Can't set option when dateStyle or timeStyle is used"));
            }
            if need == Need::Date && f.time_style != 0 || need == Need::Time && f.date_style != 0 {
                return Err(vm.type_error("Invalid option : dateStyle or timeStyle"));
            }
            return Ok(f);
        }
        let missing = match need {
            Need::Any => !date && !time,
            Need::Date => !date,
            Need::Time => !time,
        };
        if missing && default != Need::Time {
            (f.year, f.month, f.day) = (2, 2, 2);
        }
        if missing && default != Need::Date {
            (f.hour, f.minute, f.second) = (2, 2, 2);
        }
        Ok(f)
    }
    fn parts(&self, t: f64) -> Vec<Part> {
        let p = parts(t + self.zone.offset(t));
        let mut out = self.date(&p);
        let clock = self.clock(&p, t);
        if !out.is_empty() && !clock.is_empty() {
            let long = matches!(self.date_style, 1 | 2);
            out.push(("literal", if long { self.lang.time_long } else { self.lang.time }.into()));
        }
        out.extend(clock);
        out
    }
    fn date(&self, p: &Parts) -> Vec<Part> {
        let l = self.lang;
        let (mut weekday, mut year, mut month, mut day) = (self.weekday, self.year, self.month, self.day);
        if self.date_style != 0 {
            weekday = if self.date_style == 1 { 3 } else { 0 };
            year = if self.date_style == 4 && l.code == "en" { 1 } else { 2 };
            month = [5, 5, 4, 2][self.date_style as usize - 1];
            day = 2;
        }
        let mut out: Vec<Part> = Vec::new();
        if weekday != 0 {
            let mut w = word(if weekday == 3 { l.days } else { l.days_short }, p.wd);
            if weekday == 1 {
                w = w.chars().take(1).collect::<String>().to_uppercase();
            }
            out.push(("weekday", w));
            if year | month | day == 0 {
                return out;
            }
            out.push(("literal", if month < 3 { ", " } else { l.weekday }.into()));
        }
        if year | month | day == 0 {
            return out;
        }
        let text = month > 2;
        // Rok przed naszą erą liczy się od 1.
        let y = if self.era != 0 && p.y <= 0 { 1 - p.y } else { p.y };
        let two = |x: i64, pad: bool| if pad { format!("{x:02}") } else { x.to_string() };
        let field = |c: char| -> Option<Part> {
            match c {
                'd' if day != 0 => Some(("day", two(p.d, day == 1 || !text && l.pad && month != 0))),
                'm' if month != 0 => Some((
                    "month",
                    match month {
                        5 => word(if day == 0 { l.alone } else { l.months }, p.mo),
                        4 => word(l.short, p.mo),
                        3 => word(l.alone, p.mo).chars().take(1).collect::<String>().to_uppercase(),
                        m => two(p.mo + 1, m == 1 || l.pad && (day | year != 0)),
                    },
                )),
                'y' if year != 0 => Some(("year", if year == 1 { two(y.rem_euclid(100), true) } else { y.to_string() })),
                _ => None,
            }
        };
        let mut lit = String::new();
        let mut first = true;
        let pattern = if text { l.long } else { l.numeric };
        let pattern = pattern.replace("de", "\u{1}\u{2}");
        for c in pattern.chars() {
            if "dmy".contains(c) {
                let Some(x) = field(c) else {
                    // Z opuszczonym polem znika odstęp przed nim, ale nie po.
                    if first {
                        lit.clear();
                    }
                    continue;
                };
                if !first {
                    let s = if day == 0 && text { if l.code == "es" { " de ".into() } else { " ".into() } } else { lit.replace('\u{1}', "d").replace('\u{2}', "e") };
                    let s = if day == 0 && l.code == "de" && !text { ".".into() } else { s };
                    out.push(("literal", s));
                }
                lit.clear();
                out.push(x);
                first = false;
            } else {
                lit.push(c);
            }
        }
        if self.era != 0 {
            out.push(("literal", " ".into()));
            let bc = p.y <= 0;
            out.push(("era", match (self.era, bc) {
                (3, true) => "Before Christ",
                (3, false) => "Anno Domini",
                (1, true) => "B",
                (1, false) => "A",
                (_, true) => "BC",
                _ => "AD",
            }.into()));
        }
        out
    }
    fn clock(&self, p: &Parts, t: f64) -> Vec<Part> {
        let (mut hour, mut minute, mut second, mut zone) = (self.hour, self.minute, self.second, self.zone_name);
        if self.time_style != 0 {
            (hour, minute) = (2, 2);
            second = (self.time_style < 4) as u8 * 2;
            zone = [2, 1, 0, 0][self.time_style as usize - 1];
        }
        let mut out: Vec<Part> = Vec::new();
        let sep = |out: &mut Vec<Part>, s: &str| {
            if !out.is_empty() {
                out.push(("literal", s.into()));
            }
        };
        if hour != 0 {
            let h = match self.cycle {
                0 => p.h % 12,
                1 => (p.h + 11) % 12 + 1,
                2 => p.h,
                _ => if p.h == 0 { 24 } else { p.h },
            };
            out.push(("hour", if hour == 1 || !self.h12 { format!("{h:02}") } else { h.to_string() }));
        }
        if minute != 0 {
            sep(&mut out, ":");
            let alone = hour | second == 0;
            out.push(("minute", if alone { p.mi.to_string() } else { format!("{:02}", p.mi) }));
        }
        if second != 0 {
            sep(&mut out, ":");
            let alone = hour | minute == 0;
            out.push(("second", if alone { p.s.to_string() } else { format!("{:02}", p.s) }));
        }
        if self.frac != 0 {
            sep(&mut out, self.lang.dec);
            out.push(("fractionalSecond", format!("{:03}", p.ms)[..self.frac as usize].into()));
        }
        if hour != 0 && self.h12 {
            sep(&mut out, "\u{202f}");
            out.push(("dayPeriod", if p.h < 12 { "AM" } else { "PM" }.into()));
        }
        if zone != 0 {
            sep(&mut out, " ");
            let m = (self.zone.offset(t) / 60_000.0) as i64;
            let (s, a) = (if m < 0 { '-' } else { '+' }, m.abs());
            let label = self.zone.label(t).0;
            let short = match (m, a % 60) {
                (0, _) => "GMT".into(),
                (_, 0) => format!("GMT{s}{}", a / 60),
                (_, r) => format!("GMT{s}{}:{r:02}", a / 60),
            };
            out.push(("timeZoneName", match zone {
                2 | 6 => super::date::zone_name(label),
                4 if m != 0 => format!("GMT{s}{:02}:{:02}", a / 60, a % 60),
                1 | 5 if label == "UTC" || self.lang.code == "en" && "EST EDT CST CDT MST MDT PST PDT".contains(label) => label.into(),
                1 | 5 if self.lang.code != "en" && label.starts_with(['C', 'W', 'E']) && label.ends_with(['T']) && a <= 180 => label.into(),
                _ => short,
            }));
        }
        out
    }
    fn describe(&self, locale: String) -> Vec<(&'static str, Option<String>)> {
        let pick = |list: &[&str], i: u8| (i != 0).then(|| list[i as usize - 1].to_string());
        let clock = self.hour != 0 || self.time_style != 0;
        vec![
            ("locale", Some(locale)),
            ("calendar", some("gregory")),
            ("numberingSystem", some("latn")),
            ("timeZone", some(self.zone.name.clone())),
            ("hourCycle", clock.then(|| CYCLES[self.cycle as usize].into())),
            ("hour12", clock.then(|| format!("#{}", self.h12))),
            ("weekday", pick(&TEXT, self.weekday)),
            ("era", pick(&TEXT, self.era)),
            ("year", pick(&DIGITS, self.year)),
            ("month", pick(&MONTH, self.month)),
            ("day", pick(&DIGITS, self.day)),
            ("dayPeriod", pick(&TEXT, self.period)),
            ("hour", pick(&DIGITS, self.hour)),
            ("minute", pick(&DIGITS, self.minute)),
            ("second", pick(&DIGITS, self.second)),
            ("fractionalSecondDigits", (self.frac != 0).then(|| format!("#{}", self.frac))),
            ("timeZoneName", pick(&ZONES, self.zone_name)),
            ("dateStyle", pick(&DATE_STYLES, self.date_style)),
            ("timeStyle", pick(&DATE_STYLES, self.time_style)),
        ]
    }
}
fn time_zone(s: &str) -> Option<Zone> {
    if ["UTC", "GMT", "Etc/UTC", "Etc/GMT"].iter().any(|x| x.eq_ignore_ascii_case(s)) {
        return Some(Zone::utc());
    }
    if let Some(r) = s.strip_prefix(['+', '-']) {
        let d: Vec<u8> = r.bytes().filter(|c| *c != b':').collect();
        let shape = r.len() == 2 || r.len() == 4 && !r.contains(':') || r.len() == 5 && r.as_bytes()[2] == b':';
        if !shape || !d.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let n = |i: usize| d.get(i).map_or(0, |c| (c - 48) as i32);
        let (h, m) = (n(0) * 10 + n(1), n(2) * 10 + n(3));
        if h > 23 || m > 59 {
            return None;
        }
        let t = if s.starts_with('-') { -(h * 60 + m) } else { h * 60 + m };
        let sign = if t < 0 { '-' } else { '+' };
        return Some(Zone::fixed(format!("{sign}{h:02}:{m:02}"), t));
    }
    // Nazwy nie rozróżniają wielkości liter, a pliki tak.
    let title = |w: &str| w.get(..1).map(|a| a.to_ascii_uppercase() + &w[1..].to_ascii_lowercase()).unwrap_or_default();
    let fixed = s.split('/').map(|p| p.split('_').map(title).collect::<Vec<_>>().join("_")).collect::<Vec<_>>().join("/");
    Zone::load(s).or_else(|| Zone::load(&fixed))
}
pub(crate) fn format_date(vm: &mut Vm, t: f64, locales: Value, opts: Value, need: Need) -> JsResult {
    let tag = resolve(vm, locales)?;
    let o = options(vm, opts)?;
    let f = DateFormat::new(vm, &tag, o, need, need)?;
    if t.is_nan() {
        return Ok(vm.string("Invalid Date"));
    }
    let s = joined(f.parts(t));
    Ok(vm.string(s))
}

// ----- porównywanie napisów -----

#[derive(Clone)]
pub(crate) struct Collator {
    polish: bool,
    numeric: bool,
    /// 0 base, 1 accent, 2 case, 3 variant.
    sensitivity: u8,
    ignore_punctuation: bool,
    upper_first: bool,
    search: bool,
}
const SENSITIVITY: [&str; 4] = ["base", "accent", "case", "variant"];
/// Kolejność znaków przestankowych przed cyframi i literami.
const PUNCT: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

/// Waga podstawowa, akcent i wielkość litery.
type Weight = (u32, u32, u8);
impl Collator {
    fn weights(&self, v: View) -> Vec<Weight> {
        let ascii = matches!(v, View::L(b) if b.is_ascii());
        let units;
        let v = if ascii {
            v
        } else {
            units = crate::unicode::normalize(v, false, false);
            View::W(&units)
        };
        let mut out: Vec<Weight> = Vec::with_capacity(v.len());
        let mut base = 0;
        for c in v.code_points() {
            if (0x300..0x370).contains(&c) {
                // W polskim ogonek, kreska i kropka tworzą osobne litery.
                let own = self.polish
                    && matches!((base, c), (97 | 101, 0x328) | (99 | 110 | 111 | 115 | 122, 0x301) | (122, 0x307));
                if let Some(w) = out.last_mut() {
                    if own {
                        w.0 += if c == 0x307 { 2 } else { 1 };
                    } else {
                        w.1 = w.1 * 64 + c - 0x2FF;
                    }
                }
                continue;
            }
            let ch = char::from_u32(c).unwrap_or('\u{FFFD}');
            let low = ch.to_lowercase().next().unwrap_or(ch);
            let upper = (low != ch) as u8;
            base = low as u32;
            let (key, accent) = match low {
                c if c < ' ' && !c.is_whitespace() => continue,
                c if c.is_whitespace() => (1 << 8, 0),
                'ł' => ((0x2000 + 108) * 8 + if self.polish { 1 } else { 0 }, if self.polish { 0 } else { 1 }),
                'ß' => {
                    out.push(((0x2000 + 115) * 8, 1, 0));
                    ((0x2000 + 115) * 8, 1)
                }
                'æ' => {
                    out.push(((0x2000 + 97) * 8, 1, upper));
                    ((0x2000 + 101) * 8, 1)
                }
                'ø' => ((0x2000 + 111) * 8, 1),
                'đ' => ((0x2000 + 100) * 8, 1),
                'ı' => ((0x2000 + 105) * 8, 1),
                '0'..='9' => (0x1000 * 8 + c, 0),
                c if c.is_alphabetic() => ((0x2000 + c as u32) * 8, 0),
                c if self.ignore_punctuation && c.is_ascii_punctuation() => continue,
                c => match PUNCT.find(c) {
                    Some(i) => (2 * 256 + i as u32, 0),
                    None => (0x300 + (c as u32).min(0x7000), 0),
                },
            };
            out.push((key, accent, upper));
        }
        out
    }
    pub(crate) fn compare(&self, a: View, b: View) -> Ordering {
        let (x, y) = (self.weights(a), self.weights(b));
        let mut r = self.primary(&x, &y);
        if matches!(self.sensitivity, 1 | 3) {
            r = r.then_with(|| x.iter().map(|w| w.1).cmp(y.iter().map(|w| w.1)));
        }
        if self.sensitivity >= 2 {
            let c = x.iter().map(|w| w.2).cmp(y.iter().map(|w| w.2));
            r = r.then(if self.upper_first { c.reverse() } else { c });
        }
        r
    }
    fn primary(&self, x: &[Weight], y: &[Weight]) -> Ordering {
        if !self.numeric {
            return x.iter().map(|w| w.0).cmp(y.iter().map(|w| w.0));
        }
        let digit = |w: &Weight| (0x8030..0x803A).contains(&w.0);
        let (mut i, mut j) = (0, 0);
        while i < x.len() && j < y.len() {
            if digit(&x[i]) && digit(&y[j]) {
                let run = |s: &[Weight], mut i: usize| {
                    while i < s.len() && s[i].0 == 0x8030 {
                        i += 1;
                    }
                    let n = s[i..].iter().take_while(|w| digit(w)).count();
                    (i, i + n)
                };
                let ((a, ae), (b, be)) = (run(x, i), run(y, j));
                let r = (ae - a).cmp(&(be - b)).then_with(|| x[a..ae].iter().map(|w| w.0).cmp(y[b..be].iter().map(|w| w.0)));
                if r.is_ne() {
                    return r;
                }
                (i, j) = (ae, be);
            } else {
                let r = x[i].0.cmp(&y[j].0);
                if r.is_ne() {
                    return r;
                }
                i += 1;
                j += 1;
            }
        }
        (x.len() - i).cmp(&(y.len() - j))
    }
}
fn new_collator(vm: &mut Vm, t: &Tag, opts: Value) -> JsResult<Collator> {
    let o = options(vm, opts)?;
    let search = choice(vm, o, "usage", &["sort", "search"])? == Some(1);
    choice(vm, o, "localeMatcher", &["lookup", "best fit"])?;
    let numeric = bool_opt(vm, o, "numeric")?.unwrap_or(t.key("kn").is_some_and(|v| v != "false"));
    let first = choice(vm, o, "caseFirst", &["upper", "lower", "false"])?;
    let sensitivity = choice(vm, o, "sensitivity", &SENSITIVITY)?.unwrap_or(3);
    let ignore_punctuation = bool_opt(vm, o, "ignorePunctuation")?.unwrap_or(false);
    let upper_first = first.map_or(t.key("kf") == Some("upper"), |f| f == 0);
    Ok(Collator { polish: t.lang == "pl", numeric, sensitivity, ignore_punctuation, upper_first, search })
}
pub(crate) fn collator(vm: &mut Vm, locales: Value, opts: Value) -> JsResult<Collator> {
    let t = resolve(vm, locales)?;
    new_collator(vm, &t, opts)
}

// ----- podział tekstu -----

fn is_mark(c: u32) -> bool {
    use std::sync::OnceLock;
    static M: OnceLock<Option<&'static crate::unicode::Ranges>> = OnceLock::new();
    c >= 0x300
        && (c == 0x200D
            || (0x1F3FB..=0x1F3FF).contains(&c)
            || (0xE0020..=0xE007F).contains(&c)
            || M.get_or_init(|| crate::unicode::property("M", None)).is_some_and(|r| crate::unicode::contains(r, c)))
}
/// Koniec segmentu zaczynającego się w `i`.
fn segment_end(v: View, i: usize, kind: u8) -> usize {
    if kind == 0 {
        return grapheme_end(v, i);
    }
    let ch = |i: usize| char::from_u32(v.code_point(i).0).unwrap_or('\u{FFFD}');
    let mut j = i;
    if kind == 2 {
        // Zdanie: do kropki, pytajnika lub wykrzyknika ze spacjami po nim.
        while j < v.len() {
            let c = ch(j);
            j += v.code_point(j).1;
            if c == '\n' || ".!?…。！？".contains(c) {
                while j < v.len() && ".!?\"')]".contains(ch(j)) {
                    j += 1;
                }
                if c == '\n' || j >= v.len() || ch(j).is_whitespace() || (c as u32) > 0x3000 {
                    while j < v.len() && ch(j).is_whitespace() {
                        j += 1;
                    }
                    break;
                }
            }
        }
        return j;
    }
    let wordy = |c: char| c.is_alphanumeric() || c == '_' || is_mark(c as u32);
    let cjk = |c: char| matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF);
    if !wordy(ch(i)) || cjk(ch(i)) {
        return grapheme_end(v, i);
    }
    while j < v.len() {
        let c = ch(j);
        let n = v.code_point(j).1;
        // Kropka lub apostrof wewnątrz słowa nie dzielą go.
        let inner = "'’.,:".contains(c) && j > i && j + n < v.len() && {
            let (a, b) = (ch(j - 1), ch(j + n));
            if a.is_ascii_digit() { b.is_ascii_digit() && c != ':' } else { a.is_alphabetic() && b.is_alphabetic() && c != ',' }
        };
        if !(wordy(c) && !cjk(c)) && !inner {
            break;
        }
        j += n;
    }
    j
}
fn grapheme_end(v: View, i: usize) -> usize {
    let (mut prev, n) = v.code_point(i);
    let mut j = i + n;
    if prev == 13 && j < v.len() && v.at(j) == 10 {
        return j + 1;
    }
    if prev < 32 {
        return j;
    }
    let flag = |c: u32| (0x1F1E6..=0x1F1FF).contains(&c);
    let mut flags = flag(prev) as u32;
    while j < v.len() {
        let (c, n) = v.code_point(j);
        let hangul = (0x1100..0x1200).contains(&prev) && ((0x1100..0x1200).contains(&c) || (0xAC00..0xD7A4).contains(&c))
            || (0xAC00..0xD7A4).contains(&prev) && (0x1160..0x1200).contains(&c);
        let glued = is_mark(c) || prev == 0x200D && c >= 0x2190 || flags == 1 && flag(c) || hangul;
        if !glued {
            break;
        }
        flags += flag(c) as u32;
        prev = c;
        j += n;
    }
    j
}
fn segment_data(vm: &mut Vm, input: Value, s: &JsStr, i: usize, kind: u8) -> (Value, usize) {
    let end = segment_end(s.view(), i, kind);
    let t = vm.string(s.slice(i, end));
    let k = vm.key("segment");
    let o = vm.object_with(&[(k, t), (atoms::index, Value::num(i as f64)), (atoms::input, input)]);
    if kind == 1 {
        let c = char::from_u32(s.view().code_point(i).0).unwrap_or(' ');
        let k = vm.key("isWordLike");
        vm.heap.add_prop(o, k, Value::bool(c.is_alphanumeric() || c == '_'), WEC);
    }
    (o.into(), end)
}

// ----- czas względny i listy -----

const REL_UNITS: [&str; 8] = ["second", "minute", "hour", "day", "week", "month", "quarter", "year"];
/// Formy polskie: 1 (biernik), 2–4, 5+, ułamek.
const REL_PL: [&str; 8] = [
    "sekundę sekundy sekund sekundy",
    "minutę minuty minut minuty",
    "godzinę godziny godzin godziny",
    "dzień dni dni dnia",
    "tydzień tygodnie tygodni tygodnia",
    "miesiąc miesiące miesięcy miesiąca",
    "kwartał kwartały kwartałów kwartału",
    "rok lata lat roku",
];
const REL_DE: [&str; 8] = ["Sekunde Sekunden", "Minute Minuten", "Stunde Stunden", "Tag Tagen", "Woche Wochen", "Monat Monaten", "Quartal Quartalen", "Jahr Jahren"];
const REL_FR: [&str; 8] = ["seconde secondes", "minute minutes", "heure heures", "jour jours", "semaine semaines", "mois mois", "trimestre trimestres", "an ans"];
const REL_ES: [&str; 8] = ["segundo segundos", "minuto minutos", "hora horas", "día días", "semana semanas", "mes meses", "trimestre trimestres", "año años"];
const REL_IT: [&str; 8] = ["secondo secondi", "minuto minuti", "ora ore", "giorno giorni", "settimana settimane", "mese mesi", "trimestre trimestri", "anno anni"];

fn relative(vm: &Vm, f: &NumberFormat, v: f64, unit: usize, auto: bool, style: u8) -> Vec<Part> {
    let l = &f.lang.code[..2];
    if auto {
        let day = |a: [&'static str; 3]| (unit == 3 && v.abs() <= 1.0 && v == v.trunc()).then(|| a[(v + 1.0) as usize]);
        let s = match l {
            "en" => match (unit, v) {
                (0, 0.0) => Some("now".into()),
                (3, _) => day(["yesterday", "today", "tomorrow"]).map(String::from),
                (_, 0.0) => Some(format!("this {}", REL_UNITS[unit])),
                (4.., 1.0) => Some(format!("next {}", REL_UNITS[unit])),
                (4.., -1.0) => Some(format!("last {}", REL_UNITS[unit])),
                _ => None,
            },
            "pl" => day(["wczoraj", "dzisiaj", "jutro"]).map(String::from).or(match (unit, v) {
                (0, 0.0) => Some("teraz".into()),
                (4, 0.0) => Some("w tym tygodniu".into()),
                (4, 1.0) => Some("w przyszłym tygodniu".into()),
                (4, -1.0) => Some("w zeszłym tygodniu".into()),
                (5, 0.0) => Some("w tym miesiącu".into()),
                (5, 1.0) => Some("w przyszłym miesiącu".into()),
                (5, -1.0) => Some("w zeszłym miesiącu".into()),
                (7, 0.0) => Some("w tym roku".into()),
                (7, 1.0) => Some("w przyszłym roku".into()),
                (7, -1.0) => Some("w zeszłym roku".into()),
                _ => None,
            }),
            "de" => day(["gestern", "heute", "morgen"]).map(String::from),
            "fr" => day(["hier", "aujourd’hui", "demain"]).map(String::from),
            "es" => day(["ayer", "hoy", "mañana"]).map(String::from),
            "it" => day(["ieri", "oggi", "domani"]).map(String::from),
            _ => None,
        };
        if let Some(s) = s {
            return vec![("literal", s)];
        }
    }
    let past = v.is_sign_negative();
    let cat = f.plural(v.abs(), false);
    let one = cat == "one";
    let form = |t: &str| word(t, !one as i64);
    let name = match l {
        "pl" => word(REL_PL[unit], match cat { "one" => 0, "few" => 1, "many" => 2, _ => 3 }),
        "de" => form(REL_DE[unit]),
        "fr" => form(REL_FR[unit]),
        "es" => form(REL_ES[unit]),
        "it" => form(REL_IT[unit]),
        _ if style != 2 => ["sec.", "min.", "hr.", "day", "wk.", "mo.", "qtr.", "yr."][unit].to_string() + if !one && (unit == 3 || unit == 6) { "s" } else { "" },
        _ => format!("{}{}", REL_UNITS[unit], if one { "" } else { "s" }),
    }
    .replace("qtr.s", "qtrs.");
    let (before, after) = match (l, past) {
        ("pl", true) | ("en", true) | ("it", true) => ("", if l == "pl" { " temu" } else if l == "en" { " ago" } else { " fa" }),
        ("pl", _) => ("za ", ""),
        ("de", true) => ("vor ", ""),
        ("de", _) => ("in ", ""),
        ("fr", true) => ("il y a ", ""),
        ("fr", _) => ("dans ", ""),
        ("es", true) => ("hace ", ""),
        ("es", _) => ("dentro de ", ""),
        ("it", _) => ("tra ", ""),
        _ => ("in ", ""),
    };
    let mut out = Vec::new();
    if !before.is_empty() {
        out.push(("literal", before.into()));
    }
    out.extend(f.parts(vm, Value::num(v.abs())));
    out.push(("literal", format!(" {name}{after}")));
    out
}
fn list_parts(l: &Lang, kind: u8, style: u8, items: Vec<String>) -> Vec<Part> {
    let n = items.len();
    let en = l.code == "en";
    let word = if kind == 1 { l.or } else { l.and };
    let last = match (kind, style) {
        (2, 1) => " ".into(),
        (2, _) if l.code == "es" => " y ".into(),
        (2, _) => ", ".into(),
        (0, 1) if en => ", ".into(),
        (0, 0) if en => if n > 2 { ", & ".into() } else { " & ".into() },
        _ if en && n > 2 => format!(", {word} "),
        _ => format!(" {word} "),
    };
    let mut out = Vec::new();
    for (i, s) in items.into_iter().enumerate() {
        if i > 0 {
            let mid = if kind == 2 && style == 1 { " " } else { ", " };
            out.push(("literal", if i == n - 1 { last.clone() } else { mid.into() }));
        }
        out.push(("element", s));
    }
    out
}

// ----- obiekt Intl -----

fn data(vm: &Vm, v: Value) -> Option<&IntlData> {
    match &vm.heap.objs[v.as_obj()?.0].kind {
        Kind::Intl(d) => Some(d),
        _ => None,
    }
}
/// Najczęstsze pismo i region języka, z danych CLDR „likely subtags”.
fn likely(lang: &str) -> (&'static str, &'static str) {
    const LATIN: &str = "en-US pl-PL de-DE fr-FR es-ES it-IT pt-BR nl-NL cs-CZ sk-SK hu-HU ro-RO sv-SE da-DK nb-NO no-NO nn-NO fi-FI is-IS et-EE lv-LV lt-LT sl-SI hr-HR bs-BA sq-AL tr-TR az-AZ vi-VN id-ID ms-MY fil-PH sw-TZ af-ZA ca-ES eu-ES gl-ES ga-IE cy-GB mt-MT";
    match lang {
        "ru" => ("Cyrl", "RU"),
        "uk" => ("Cyrl", "UA"),
        "be" => ("Cyrl", "BY"),
        "bg" => ("Cyrl", "BG"),
        "sr" => ("Cyrl", "RS"),
        "mk" => ("Cyrl", "MK"),
        "kk" => ("Cyrl", "KZ"),
        "el" => ("Grek", "GR"),
        "he" => ("Hebr", "IL"),
        "ar" => ("Arab", "EG"),
        "fa" => ("Arab", "IR"),
        "ur" => ("Arab", "PK"),
        "hi" => ("Deva", "IN"),
        "mr" => ("Deva", "IN"),
        "bn" => ("Beng", "BD"),
        "ta" => ("Taml", "IN"),
        "te" => ("Telu", "IN"),
        "th" => ("Thai", "TH"),
        "zh" => ("Hans", "CN"),
        "ja" => ("Jpan", "JP"),
        "ko" => ("Kore", "KR"),
        "ka" => ("Geor", "GE"),
        "hy" => ("Armn", "AM"),
        _ => LATIN.split(' ').filter_map(|p| p.split_once('-')).find(|p| p.0 == lang).map_or(("", ""), |p| ("Latn", p.1)),
    }
}
fn make(vm: &mut Vm, a: Args, i: I, locale: String, kind: IntlKind) -> JsResult {
    let nt = if a.is_new() { a.new_target } else { a.callee.into() };
    let p = vm.proto_from_ctor(nt, i)?;
    let d = IntlData { kind, locale, bound: Value::EMPTY };
    Ok(vm.heap.new_obj(p, Kind::Intl(Box::new(d))).into())
}
/// Getter oddający funkcję związaną z obiektem, zawsze tę samą.
fn bound(vm: &mut Vm, a: Args, len: u8, f: NativeFn) -> JsResult {
    let Some(d) = data(vm, a.this) else { return Err(vm.incompatible("Intl getter", a.this)) };
    if !d.bound.is_empty() {
        return Ok(d.bound);
    }
    let b: Value = vm.native_with(f, atoms::empty, len, vec![a.this]).into();
    if let Some(o) = a.this.as_obj()
        && let Kind::Intl(d) = &mut vm.heap.objs[o.0].kind
    {
        d.bound = b;
    }
    Ok(b)
}
fn numeric_arg(vm: &mut Vm, v: Value) -> JsResult {
    let v = vm.to_primitive(v, crate::ops::Hint::Number)?;
    if v.is_bigint() { Ok(v) } else { Ok(Value::num(vm.to_number(v)?)) }
}
fn number_parts(vm: &mut Vm, this: Value, v: Value) -> JsResult<Vec<Part>> {
    let v = numeric_arg(vm, v)?;
    match data(vm, this).map(|d| &d.kind) {
        Some(IntlKind::Number(f)) => Ok(f.parts(vm, v)),
        _ => Err(vm.incompatible("Intl.NumberFormat method", this)),
    }
}
fn date_arg(vm: &mut Vm, v: Value) -> JsResult<f64> {
    let t = if v.is_undefined() { super::date::now() } else { super::date::time_clip(vm.to_number(v)?) };
    if t.is_nan() { Err(vm.range_error("Invalid time value")) } else { Ok(t) }
}
fn date_parts(vm: &mut Vm, this: Value, v: Value) -> JsResult<Vec<Part>> {
    if !matches!(data(vm, this).map(|d| &d.kind), Some(IntlKind::Date(_))) {
        return Err(vm.incompatible("Intl.DateTimeFormat method", this));
    }
    let t = date_arg(vm, v)?;
    match data(vm, this).map(|d| &d.kind) {
        Some(IntlKind::Date(f)) => Ok(f.parts(t)),
        _ => Ok(Vec::new()),
    }
}
fn range(a: Vec<Part>, b: Vec<Part>) -> Vec<Part> {
    if a == b {
        return a;
    }
    let mut out = a;
    out.push(("literal", " – ".into()));
    out.extend(b);
    out
}
fn text(vm: &mut Vm, p: Vec<Part>) -> JsResult {
    let s = joined(p);
    Ok(vm.string(s))
}
fn supported_locales(vm: &mut Vm, a: Args) -> JsResult {
    let list = requested(vm, a.at(vm, 0))?;
    let o = options(vm, a.at(vm, 1))?;
    choice(vm, o, "localeMatcher", &["lookup", "best fit"])?;
    let out = list.iter().filter(|t| supported(t)).map(|t| vm.string(t.full())).collect();
    Ok(vm.new_array(out).into())
}
fn list_items(vm: &mut Vm, v: Value) -> JsResult<Vec<String>> {
    if v.is_undefined() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut it = vm.iter_open(v)?;
    while let Some(x) = vm.iter_next(&mut it)? {
        match x.as_str() {
            Some(s) => out.push(vm.text(s)),
            None => {
                let e = vm.type_error("Iterable yielded a non-String value");
                return Err(vm.close_with(&it, e));
            }
        }
        vm.tick()?;
    }
    Ok(out)
}
fn list_of(vm: &mut Vm, a: Args) -> JsResult<Vec<Part>> {
    let items = list_items(vm, a.at(vm, 0))?;
    match data(vm, a.this) {
        Some(IntlData { kind: IntlKind::List { kind, style }, locale, .. }) => Ok(list_parts(lang(locale), *kind, *style, items)),
        _ => Err(vm.incompatible("Intl.ListFormat method", a.this)),
    }
}
fn relative_of(vm: &mut Vm, a: Args) -> JsResult<(Vec<Part>, usize)> {
    if !matches!(data(vm, a.this).map(|d| &d.kind), Some(IntlKind::Relative { .. })) {
        return Err(vm.incompatible("Intl.RelativeTimeFormat method", a.this));
    }
    let v = vm.to_number(a.at(vm, 0))?;
    let u = vm.to_text(a.at(vm, 1))?;
    if !v.is_finite() {
        return Err(vm.range_error("Invalid time value"));
    }
    let Some(i) = REL_UNITS.iter().position(|x| *x == u.strip_suffix('s').unwrap_or(&u)) else {
        return Err(vm.range_error(&format!("Invalid unit argument for format() '{u}'")));
    };
    match data(vm, a.this).map(|d| &d.kind) {
        Some(IntlKind::Relative { style, auto, fmt }) => Ok((relative(vm, fmt, v, i, *auto, *style), i)),
        _ => Ok((Vec::new(), i)),
    }
}
fn plural_of(vm: &mut Vm, a: Args, v: Value) -> JsResult<&'static str> {
    let f = vm.to_number(v)?;
    match data(vm, a.this).map(|d| &d.kind) {
        Some(IntlKind::Plural { ordinal, fmt }) => Ok(fmt.plural(f, *ordinal)),
        _ => Err(vm.incompatible("Intl.PluralRules method", a.this)),
    }
}
fn resolved(vm: &mut Vm, a: Args) -> JsResult {
    let Some(d) = data(vm, a.this) else { return Err(vm.incompatible("resolvedOptions", a.this)) };
    let loc = d.locale.clone();
    let list = match &d.kind {
        IntlKind::Number(f) => f.describe(loc),
        IntlKind::Date(f) => f.describe(loc),
        IntlKind::Collator(c) => vec![
            ("locale", Some(loc)),
            ("usage", some(if c.search { "search" } else { "sort" })),
            ("sensitivity", some(SENSITIVITY[c.sensitivity as usize])),
            ("ignorePunctuation", Some(format!("#{}", c.ignore_punctuation))),
            ("collation", some("default")),
            ("numeric", Some(format!("#{}", c.numeric))),
            ("caseFirst", some(if c.upper_first { "upper" } else { "false" })),
        ],
        IntlKind::Plural { ordinal, fmt } => {
            let mut v = vec![("locale", Some(loc)), ("type", some(if *ordinal { "ordinal" } else { "cardinal" }))];
            v.extend(fmt.describe(String::new()).into_iter().filter(|x| x.0.ends_with("Digits") || x.0.starts_with("rounding")));
            v
        }
        IntlKind::Relative { style, auto, .. } => vec![
            ("locale", Some(loc)),
            ("style", some(WIDTHS[*style as usize])),
            ("numeric", some(if *auto { "auto" } else { "always" })),
            ("numberingSystem", some("latn")),
        ],
        IntlKind::List { kind, style } => vec![
            ("locale", Some(loc)),
            ("type", some(["conjunction", "disjunction", "unit"][*kind as usize])),
            ("style", some(WIDTHS[*style as usize])),
        ],
        IntlKind::Segmenter(k) => {
            vec![("locale", Some(loc)), ("granularity", some(["grapheme", "word", "sentence"][*k as usize]))]
        }
        IntlKind::Locale(_) => return Err(vm.incompatible("resolvedOptions", a.this)),
    };
    Ok(described(vm, list))
}
fn class(vm: &mut Vm, intl: ObjId, name: &str, i: I, len: u8, f: NativeFn) -> ObjId {
    let p = vm.proto(i, I::ObjectProto);
    let c = vm.ctor_hidden(name, len, f, p, WC);
    let k = vm.heap.key(name);
    vm.heap.add_prop(intl, k, c.into(), WC);
    vm.tag(p, &format!("Intl.{name}"));
    if name != "Locale" {
        vm.method(c, &("supportedLocalesOf", 1, supported_locales));
        vm.method(p, &("resolvedOptions", 0, resolved));
    }
    p
}

pub(crate) fn init(vm: &mut Vm) {
    let intl = vm.namespace_obj("Intl");
    vm.methods(
        intl,
        &[
            ("getCanonicalLocales", 1, |vm, a| {
                let list = requested(vm, a.at(vm, 0))?;
                let v = list.iter().map(|t| vm.string(t.full())).collect();
                Ok(vm.new_array(v).into())
            }),
            ("supportedValuesOf", 1, |vm, a| {
                let k = vm.to_text(a.at(vm, 0))?;
                let list: Vec<&str> = match k.as_str() {
                    "calendar" => vec!["gregory"],
                    "collation" => vec!["default"],
                    "currency" => vec!["CHF", "CZK", "EUR", "GBP", "JPY", "PLN", "UAH", "USD"],
                    "numberingSystem" => vec!["latn"],
                    "timeZone" => vec!["Europe/London", "Europe/Paris", "Europe/Warsaw", "UTC"],
                    "unit" => UNITS.split_ascii_whitespace().collect(),
                    _ => return Err(vm.range_error(&format!("Invalid key : {k}"))),
                };
                let v = list.into_iter().map(|s| vm.string(s)).collect();
                Ok(vm.new_array(v).into())
            }),
        ],
    );
    let p = class(vm, intl, "Collator", I::CollatorProto, 0, |vm, a| {
        let t = resolve(vm, a.at(vm, 0))?;
        let c = new_collator(vm, &t, a.at(vm, 1))?;
        make(vm, a, I::CollatorProto, t.base(), IntlKind::Collator(c))
    });
    vm.getters(p, &[("compare", |vm, a| {
        bound(vm, a, 2, |vm, a| {
            let (x, y) = (vm.to_js(a.at(vm, 0))?, vm.to_js(a.at(vm, 1))?);
            let this = vm.captured(a.callee, 0);
            match data(vm, this).map(|d| &d.kind) {
                Some(IntlKind::Collator(c)) => Ok(Value::int(c.compare(x.view(), y.view()) as i32)),
                _ => Ok(Value::ZERO),
            }
        })
    })]);

    let p = class(vm, intl, "NumberFormat", I::NumberFormatProto, 0, |vm, a| {
        let t = resolve(vm, a.at(vm, 0))?;
        let o = options(vm, a.at(vm, 1))?;
        let f = NumberFormat::new(vm, lang(&t.base()), o)?;
        make(vm, a, I::NumberFormatProto, t.base(), IntlKind::Number(Box::new(f)))
    });
    vm.getters(p, &[("format", |vm, a| {
        bound(vm, a, 1, |vm, a| {
            let this = vm.captured(a.callee, 0);
            let p = number_parts(vm, this, a.at(vm, 0))?;
            text(vm, p)
        })
    })]);
    vm.methods(
        p,
        &[
            ("formatToParts", 1, |vm, a| {
                let p = number_parts(vm, a.this, a.at(vm, 0))?;
                Ok(to_parts(vm, p, None))
            }),
            ("formatRange", 2, |vm, a| {
                let (x, y) = (number_parts(vm, a.this, a.at(vm, 0))?, number_parts(vm, a.this, a.at(vm, 1))?);
                text(vm, range(x, y))
            }),
            ("formatRangeToParts", 2, |vm, a| {
                let (x, y) = (number_parts(vm, a.this, a.at(vm, 0))?, number_parts(vm, a.this, a.at(vm, 1))?);
                Ok(to_parts(vm, range(x, y), None))
            }),
        ],
    );

    let p = class(vm, intl, "DateTimeFormat", I::DateTimeFormatProto, 0, |vm, a| {
        let t = resolve(vm, a.at(vm, 0))?;
        let o = options(vm, a.at(vm, 1))?;
        let f = DateFormat::new(vm, &t, o, Need::Any, Need::Date)?;
        make(vm, a, I::DateTimeFormatProto, t.base(), IntlKind::Date(Box::new(f)))
    });
    vm.getters(p, &[("format", |vm, a| {
        bound(vm, a, 1, |vm, a| {
            let this = vm.captured(a.callee, 0);
            let p = date_parts(vm, this, a.at(vm, 0))?;
            text(vm, p)
        })
    })]);
    vm.methods(
        p,
        &[
            ("formatToParts", 1, |vm, a| {
                let p = date_parts(vm, a.this, a.at(vm, 0))?;
                Ok(to_parts(vm, p, None))
            }),
            ("formatRange", 2, |vm, a| {
                let (x, y) = (date_parts(vm, a.this, a.at(vm, 0))?, date_parts(vm, a.this, a.at(vm, 1))?);
                text(vm, range(x, y))
            }),
            ("formatRangeToParts", 2, |vm, a| {
                let (x, y) = (date_parts(vm, a.this, a.at(vm, 0))?, date_parts(vm, a.this, a.at(vm, 1))?);
                Ok(to_parts(vm, range(x, y), None))
            }),
        ],
    );

    let p = class(vm, intl, "PluralRules", I::PluralRulesProto, 0, |vm, a| {
        vm.need_new(&a, "Intl.PluralRules")?;
        let t = resolve(vm, a.at(vm, 0))?;
        let o = options(vm, a.at(vm, 1))?;
        choice(vm, o, "localeMatcher", &["lookup", "best fit"])?;
        let ordinal = choice(vm, o, "type", &["cardinal", "ordinal"])? == Some(1);
        let mut f = NumberFormat::plain(lang(&t.base()), 0, 3);
        f.digits(vm, o, 0, 3)?;
        make(vm, a, I::PluralRulesProto, t.base(), IntlKind::Plural { ordinal, fmt: Box::new(f) })
    });
    vm.methods(
        p,
        &[
            ("select", 1, |vm, a| {
                let s = plural_of(vm, a, a.at(vm, 0))?;
                Ok(vm.string(s))
            }),
            ("selectRange", 2, |vm, a| {
                plural_of(vm, a, a.at(vm, 0))?;
                let s = plural_of(vm, a, a.at(vm, 1))?;
                Ok(vm.string(s))
            }),
        ],
    );

    let p = class(vm, intl, "RelativeTimeFormat", I::RelativeTimeFormatProto, 0, |vm, a| {
        vm.need_new(&a, "Intl.RelativeTimeFormat")?;
        let t = resolve(vm, a.at(vm, 0))?;
        let o = options(vm, a.at(vm, 1))?;
        choice(vm, o, "localeMatcher", &["lookup", "best fit"])?;
        let style = choice(vm, o, "style", &WIDTHS)?.unwrap_or(2);
        let auto = choice(vm, o, "numeric", &["always", "auto"])? == Some(1);
        let fmt = Box::new(NumberFormat::plain(lang(&t.base()), 0, 3));
        make(vm, a, I::RelativeTimeFormatProto, t.base(), IntlKind::Relative { style, auto, fmt })
    });
    vm.methods(
        p,
        &[
            ("format", 2, |vm, a| {
                let (p, _) = relative_of(vm, a)?;
                text(vm, p)
            }),
            ("formatToParts", 2, |vm, a| {
                let (p, u) = relative_of(vm, a)?;
                Ok(to_parts(vm, p, Some(REL_UNITS[u])))
            }),
        ],
    );

    let p = class(vm, intl, "ListFormat", I::ListFormatProto, 0, |vm, a| {
        vm.need_new(&a, "Intl.ListFormat")?;
        let t = resolve(vm, a.at(vm, 0))?;
        let o = options(vm, a.at(vm, 1))?;
        choice(vm, o, "localeMatcher", &["lookup", "best fit"])?;
        let kind = choice(vm, o, "type", &["conjunction", "disjunction", "unit"])?.unwrap_or(0);
        let style = choice(vm, o, "style", &WIDTHS)?.unwrap_or(2);
        make(vm, a, I::ListFormatProto, t.base(), IntlKind::List { kind, style })
    });
    vm.methods(
        p,
        &[
            ("format", 1, |vm, a| {
                let p = list_of(vm, a)?;
                text(vm, p)
            }),
            ("formatToParts", 1, |vm, a| {
                let p = list_of(vm, a)?;
                Ok(to_parts(vm, p, None))
            }),
        ],
    );

    let p = class(vm, intl, "Segmenter", I::SegmenterProto, 0, |vm, a| {
        vm.need_new(&a, "Intl.Segmenter")?;
        let t = resolve(vm, a.at(vm, 0))?;
        let o = options(vm, a.at(vm, 1))?;
        choice(vm, o, "localeMatcher", &["lookup", "best fit"])?;
        let k = choice(vm, o, "granularity", &["grapheme", "word", "sentence"])?.unwrap_or(0);
        make(vm, a, I::SegmenterProto, t.base(), IntlKind::Segmenter(k))
    });
    vm.method(p, &("segment", 1, |vm, a| {
        let Some(IntlData { kind: IntlKind::Segmenter(k), .. }) = data(vm, a.this) else {
            return Err(vm.incompatible("Intl.Segmenter.prototype.segment", a.this));
        };
        let k = *k;
        let s = vm.to_str(a.at(vm, 0))?;
        let o = vm.new_object();
        let list = vec![s.into(), Value::int(k as i32)];
        let containing: Value = vm.native_with(|vm, a| {
            let (input, k) = (vm.captured(a.callee, 0), vm.captured(a.callee, 1).as_int().unwrap_or(0) as u8);
            let n = vm.to_integer(a.at(vm, 0))?;
            let s = vm.to_js(input)?;
            if n < 0.0 || n >= s.len() as f64 {
                return Ok(Value::UNDEFINED);
            }
            let mut i = 0;
            loop {
                let end = segment_end(s.view(), i, k);
                if end > n as usize {
                    return Ok(segment_data(vm, input, &s, i, k).0);
                }
                i = end;
                vm.tick()?;
            }
        }, atoms::empty, 1, list.clone()).into();
        let key = vm.key("containing");
        vm.heap.add_prop(o, key, containing, WC);
        // Iterator jako zwykły obiekt z `next` i pozycją w przechwyconych wartościach.
        let iter: Value = vm.native_with(|vm, a| {
            let list = vec![vm.captured(a.callee, 0), vm.captured(a.callee, 1), Value::ZERO];
            let next: Value = vm.native_with(|vm, a| {
                let input = vm.captured(a.callee, 0);
                let k = vm.captured(a.callee, 1).as_int().unwrap_or(0) as u8;
                let i = vm.captured(a.callee, 2).as_int().unwrap_or(0) as usize;
                let s = vm.to_js(input)?;
                if i >= s.len() {
                    return Ok(vm.iter_result(Value::UNDEFINED, true));
                }
                let (v, end) = segment_data(vm, input, &s, i, k);
                vm.set_captured(a.callee, 2, Value::int(end as i32));
                Ok(vm.iter_result(v, false))
            }, atoms::next, 0, list).into();
            let p = vm.intr(I::IteratorProto);
            let it = vm.heap.new_obj(p, Kind::Ordinary);
            vm.heap.add_prop(it, atoms::next, next, WC);
            Ok(it.into())
        }, atoms::empty, 0, list).into();
        vm.heap.add_prop(o, atoms::sym_iterator, iter, WC);
        Ok(o.into())
    }));

    let p = class(vm, intl, "Locale", I::LocaleProto, 1, |vm, a| {
        vm.need_new(&a, "Intl.Locale")?;
        let v = a.at(vm, 0);
        if !v.is_string() && !v.is_object() {
            return Err(vm.type_error("First argument to Intl.Locale constructor can't be empty or missing"));
        }
        let mut t = match locale_of(vm, v) {
            Some(t) => t,
            None => {
                let s = vm.to_text(v)?;
                match Tag::parse(&s) {
                    Some(t) => t,
                    None => return Err(vm.range_error("Incorrect locale information provided")),
                }
            }
        };
        let o = options(vm, a.at(vm, 1))?;
        choice(vm, o, "localeMatcher", &["lookup", "best fit"])?;
        for (name, slot) in [("language", &mut t.lang), ("script", &mut t.script), ("region", &mut t.region)] {
            if let Some(s) = text_opt(vm, o, name)? {
                *slot = s;
            }
        }
        for (name, key) in [("calendar", "ca"), ("collation", "co"), ("hourCycle", "hc"), ("caseFirst", "kf"), ("numeric", "kn"), ("numberingSystem", "nu")] {
            if let Some(s) = text_opt(vm, o, name)? {
                t.keys.retain(|k| k.0 != key);
                t.keys.push((key.into(), s));
            }
        }
        // Ponowny odczyt sprawdza i porządkuje wartości z opcji.
        match Tag::parse(&t.full()) {
            Some(t) => make(vm, a, I::LocaleProto, t.full(), IntlKind::Locale(t)),
            None => Err(vm.range_error("Incorrect locale information provided")),
        }
    });
    /// Nowy `Locale` po zmianie języka, pisma albo regionu.
    fn other(vm: &mut Vm, a: Args, f: fn(&mut Tag)) -> JsResult {
        let Some(mut t) = locale_of(vm, a.this) else { return Err(vm.incompatible("Intl.Locale method", a.this)) };
        f(&mut t);
        let proto = vm.intr(I::LocaleProto);
        let full = t.full();
        Ok(vm.heap.new_obj(proto, Kind::Intl(Box::new(IntlData { kind: IntlKind::Locale(t), locale: full, bound: Value::EMPTY }))).into())
    }
    fn field(vm: &mut Vm, a: Args, f: fn(&Tag) -> Option<String>) -> JsResult {
        match locale_of(vm, a.this) {
            Some(t) => Ok(f(&t).filter(|s| !s.is_empty()).map_or(Value::UNDEFINED, |s| vm.string(s))),
            None => Err(vm.incompatible("Intl.Locale getter", a.this)),
        }
    }
    vm.getters(
        p,
        &[
            ("baseName", |vm, a| field(vm, a, |t| Some(t.base()))),
            ("language", |vm, a| field(vm, a, |t| Some(t.lang.clone()))),
            ("script", |vm, a| field(vm, a, |t| Some(t.script.clone()))),
            ("region", |vm, a| field(vm, a, |t| Some(t.region.clone()))),
            ("calendar", |vm, a| field(vm, a, |t| t.key("ca").map(String::from))),
            ("collation", |vm, a| field(vm, a, |t| t.key("co").map(String::from))),
            ("hourCycle", |vm, a| field(vm, a, |t| t.key("hc").map(String::from))),
            ("caseFirst", |vm, a| field(vm, a, |t| t.key("kf").map(String::from))),
            ("numberingSystem", |vm, a| field(vm, a, |t| t.key("nu").map(String::from))),
            ("numeric", |vm, a| match locale_of(vm, a.this) {
                Some(t) => Ok(t.key("kn").is_some_and(|v| v != "false").into()),
                None => Err(vm.incompatible("Intl.Locale getter", a.this)),
            }),
        ],
    );
    vm.method(p, &("toString", 0, |vm, a| field(vm, a, |t| Some(t.full()))));
    vm.method(p, &("maximize", 0, |vm, a| other(vm, a, |t| {
        let (script, region) = likely(&t.lang);
        for (slot, v) in [(&mut t.script, script), (&mut t.region, region)] {
            if slot.is_empty() {
                *slot = v.into();
            }
        }
    })));
    vm.method(p, &("minimize", 0, |vm, a| other(vm, a, |t| {
        let (script, region) = likely(&t.lang);
        if t.script == script {
            t.script.clear();
        }
        if t.region == region {
            t.region.clear();
        }
    })));
}
