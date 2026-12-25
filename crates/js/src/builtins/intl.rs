//! The basics of `Intl`.
//!
//! Instead of the whole CLDR data (tens of MB) there is one small table for six languages. A language that is not
//! there gives the default one, as the specification says. Every format makes a list of parts; the text is these
//! joined.

mod names;

use super::date::{Parts, parts};
use super::locale::{self, Table, Tag};
use super::*;
use crate::heap::WEC;
use crate::string::{JsStr, View};
use crate::tz::Zone;
use std::cmp::Ordering;
use std::rc::Rc;

pub struct IntlData {
    kind: IntlKind,
    locale: String,
    /// The bound function that the getter `format` or `compare` gives; for segments their text.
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
    /// Segments of the text in `bound`, and an iterator over them with its place.
    Segments(u8),
    SegmentIterator(u8, usize),
    Locale(Tag),
    Names(names::Names),
}
impl IntlData {
    pub fn trace(&self, m: &mut crate::heap::Marker) {
        m.value(self.bound);
    }
}

type Part = (&'static str, String);
/// A part with what it comes from: the unit, or an end of a range.
type Tagged = (Part, &'static str);

struct Lang {
    code: &'static str,
    dec: &'static str,
    group: &'static str,
    /// How many digits the highest group needs for grouping to begin.
    min_group: usize,
    /// The sign of a currency behind the number; the same goes for the space before `%`.
    after: bool,
    months: &'static str,
    alone: &'static str,
    short: &'static str,
    days: &'static str,
    days_short: &'static str,
    /// Patterns of dates: d day, m month, y year. First in digits, then in words.
    numeric: &'static str,
    /// What gets a zero in dates written with digits: 0 nothing, 1 the month, 2 also the day.
    pad: u8,
    long: &'static str,
    /// What stands behind the name of a weekday, and between a date and a time.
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
        numeric: "m/d/y", pad: 0, long: "m d, y", weekday: ", ", time: ", ", time_long: " at ", and: "and", or: "or",
    },
    Lang {
        code: "en-GB", dec: ".", group: ",", min_group: 1, after: false, months: EN_M, alone: EN_M,
        short: "Jan Feb Mar Apr May Jun Jul Aug Sept Oct Nov Dec",
        days: "Sunday Monday Tuesday Wednesday Thursday Friday Saturday", days_short: "Sun Mon Tue Wed Thu Fri Sat",
        numeric: "d/m/y", pad: 2, long: "d m y", weekday: " ", time: ", ", time_long: " at ", and: "and", or: "or",
    },
    Lang {
        code: "pl", dec: ",", group: "\u{a0}", min_group: 2, after: true,
        months: "stycznia lutego marca kwietnia maja czerwca lipca sierpnia września października listopada grudnia",
        alone: "styczeń luty marzec kwiecień maj czerwiec lipiec sierpień wrzesień październik listopad grudzień",
        short: "sty lut mar kwi maj cze lip sie wrz paź lis gru",
        days: "niedziela poniedziałek wtorek środa czwartek piątek sobota", days_short: "niedz. pon. wt. śr. czw. pt. sob.",
        numeric: "d.m.y", pad: 1, long: "d m y", weekday: ", ", time: ", ", time_long: " ", and: "i", or: "lub",
    },
    Lang {
        code: "de", dec: ",", group: ".", min_group: 1, after: true,
        months: "Januar Februar März April Mai Juni Juli August September Oktober November Dezember",
        alone: "Januar Februar März April Mai Juni Juli August September Oktober November Dezember",
        short: "Jan. Feb. März Apr. Mai Juni Juli Aug. Sept. Okt. Nov. Dez.",
        days: "Sonntag Montag Dienstag Mittwoch Donnerstag Freitag Samstag", days_short: "So Mo Di Mi Do Fr Sa",
        numeric: "d.m.y", pad: 0, long: "d. m y", weekday: ", ", time: ", ", time_long: " um ", and: "und", or: "oder",
    },
    Lang {
        code: "fr", dec: ",", group: "\u{202f}", min_group: 1, after: true,
        months: "janvier février mars avril mai juin juillet août septembre octobre novembre décembre",
        alone: "janvier février mars avril mai juin juillet août septembre octobre novembre décembre",
        short: "janv. févr. mars avr. mai juin juil. août sept. oct. nov. déc.",
        days: "dimanche lundi mardi mercredi jeudi vendredi samedi", days_short: "dim. lun. mar. mer. jeu. ven. sam.",
        numeric: "d/m/y", pad: 2, long: "d m y", weekday: " ", time: " ", time_long: " à ", and: "et", or: "ou",
    },
    Lang {
        code: "es", dec: ",", group: ".", min_group: 2, after: true,
        months: "enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre",
        alone: "enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre",
        short: "ene feb mar abr may jun jul ago sept oct nov dic",
        days: "domingo lunes martes miércoles jueves viernes sábado", days_short: "dom lun mar mié jue vie sáb",
        numeric: "d/m/y", pad: 0, long: "d de m de y", weekday: ", ", time: ", ", time_long: ", ", and: "y", or: "o",
    },
    Lang {
        code: "it", dec: ",", group: ".", min_group: 2, after: true,
        months: "gennaio febbraio marzo aprile maggio giugno luglio agosto settembre ottobre novembre dicembre",
        alone: "gennaio febbraio marzo aprile maggio giugno luglio agosto settembre ottobre novembre dicembre",
        short: "gen feb mar apr mag giu lug ago set ott nov dic",
        days: "domenica lunedì martedì mercoledì giovedì venerdì sabato", days_short: "dom lun mar mer gio ven sab",
        numeric: "d/m/y", pad: 2, long: "d m y", weekday: " ", time: ", ", time_long: " alle ore ", and: "e", or: "o",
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

// ----- languages -----

fn requested(vm: &mut Vm, v: Value) -> JsResult<Vec<Tag>> {
    if v.is_undefined() {
        return Ok(Vec::new());
    }
    if v.is_string() || locale_of(vm, v).is_some() {
        return Ok(vec![read_tag(vm, v)?]);
    }
    let o = vm.to_object(v)?;
    let n = vm.length_of(o)?;
    let mut out: Vec<Tag> = Vec::new();
    let mut i = 0.0;
    while i < n {
        let k = vm.num_key(i);
        if vm.has_property(o, k)? {
            let v = vm.get(o, k)?;
            let t = read_tag(vm, v)?;
            if !out.contains(&t) {
                out.push(t);
            }
        }
        i += 1.0;
        vm.tick()?;
    }
    Ok(out)
}
fn read_tag(vm: &mut Vm, v: Value) -> JsResult<Tag> {
    if !v.is_string() && !v.is_object() {
        return Err(vm.type_error("Language ID should be string or object."));
    }
    if let Some(t) = locale_of(vm, v) {
        return Ok(t);
    }
    let s = vm.to_text(v)?;
    Tag::parse(&s).ok_or_else(|| vm.range_error(&format!("Incorrect locale information provided: {s}")))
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
/// The first supported language of the list or the default one, with these of its extension keys that matter.
fn resolve(vm: &mut Vm, v: Value, keys: &[&str]) -> JsResult<Tag> {
    let list = requested(vm, v)?;
    let mut t = list.into_iter().find(supported).or_else(|| Tag::parse(&vm.locale)).unwrap_or_default();
    t.keep_only(keys);
    Ok(t)
}
/// Picks a value from the option and the extension of the tag. The key stays in the tag only when its value counts.
fn settle(t: &mut Tag, key: &str, option: Option<String>, known: impl Fn(&str) -> bool) -> Option<String> {
    let asked = t.key(key).map(|v| if v.is_empty() { "true".to_string() } else { v.into() }).filter(|v| known(v));
    let option = option.filter(|v| known(v));
    if asked.is_none() || option.is_some() && option != asked {
        t.keys.retain(|k| k.0 != key);
    }
    option.or(asked)
}
/// An option that has to look like a value of an extension key.
fn type_opt(vm: &mut Vm, o: Option<ObjId>, name: &str) -> JsResult<Option<String>> {
    match text_opt(vm, o, name)? {
        Some(s) if !locale::is_type(&s) => Err(vm.range_error(&format!("Invalid {name} : {s}"))),
        s => Ok(s.map(|s| s.to_ascii_lowercase())),
    }
}
fn matcher(vm: &mut Vm, o: Option<ObjId>) -> JsResult<()> {
    choice(vm, o, "localeMatcher", &["lookup", "best fit"]).map(|_| ())
}

// ----- digits -----

/// A system of digits: its name and zero.
type Digits = (&'static str, char);
const LATIN: Digits = ("latn", '0');
fn digits_named(name: &str) -> Option<Digits> {
    let (n, zero) = locale::entries(Table::Digits).find(|d| d.0 == name)?;
    Some((n, zero.chars().next()?))
}
fn digits_opt(vm: &mut Vm, o: Option<ObjId>, t: &mut Tag) -> JsResult<Digits> {
    let option = type_opt(vm, o, "numberingSystem")?;
    let name = settle(t, "nu", option, |n| digits_named(n).is_some());
    Ok(name.and_then(|n| digits_named(&n)).unwrap_or(LATIN))
}
/// Writes the digits of the text with the ones of the system.
fn with_digits(s: &mut String, d: Digits) {
    if d == LATIN || !s.bytes().any(|c| c.is_ascii_digit()) {
        return;
    }
    let one = |c: char| match c.to_digit(10) {
        // The only system whose digits don't stand next to each other.
        Some(n) if d.0 == "hanidec" => "〇一二三四五六七八九".chars().nth(n as usize).unwrap_or(c),
        Some(n) => char::from_u32(d.1 as u32 + n).unwrap_or(c),
        None => c,
    };
    *s = s.chars().map(one).collect();
}
/// The separators that go with Arabic digits.
fn separators(l: &Lang, d: Digits) -> (&'static str, &'static str) {
    if d.0.starts_with("arab") { ("٫", "٬") } else { (l.dec, l.group) }
}
pub(crate) fn requested_language(vm: &mut Vm, v: Value) -> JsResult<String> {
    Ok(requested(vm, v)?.into_iter().next().map(|t| t.lang).unwrap_or_default())
}

// ----- options -----

/// Options of the newer constructors, which don't turn other values into objects.
fn strict_options(vm: &mut Vm, v: Value) -> JsResult<Option<ObjId>> {
    if v.is_undefined() || v.is_object() { Ok(v.as_obj()) } else { Err(vm.type_error("Options must be an object")) }
}
fn options(vm: &mut Vm, v: Value) -> JsResult<Option<ObjId>> {
    if v.is_undefined() { Ok(None) } else { Ok(Some(vm.to_object(v)?)) }
}
/// The number of a value on the list of allowed ones; `None` when the option was not given.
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
    in_range(vm, v, name, min, max)
}
fn in_range(vm: &mut Vm, v: Value, name: &str, min: f64, max: f64) -> JsResult<Option<usize>> {
    if v.is_undefined() {
        return Ok(None);
    }
    let f = vm.to_number(v)?;
    if !(min..=max).contains(&f) {
        return Err(vm.range_error(&format!("{name} value is out of range.")));
    }
    Ok(Some(f as usize))
}
/// The object that `resolvedOptions()` gives.
fn described(vm: &mut Vm, list: Vec<(&str, Option<String>)>) -> Value {
    let o = vm.new_object();
    for (k, v) in list {
        if let Some(v) = v {
            let k = vm.key(k);
            // Numbers, booleans and lists are marked, no text begins this way.
            let list = v.strip_prefix('[').map(|l| l.split(' ').map(|s| vm.string(s)).collect());
            let v = match v.strip_prefix('#') {
                _ if let Some(l) = list => vm.new_array(l).into(),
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
fn to_parts(vm: &mut Vm, p: Vec<Part>) -> Value {
    tagged_parts(vm, "", p.into_iter().map(|p| (p, "")).collect())
}
/// Parts with one more property, left out where it is empty.
fn tagged_parts(vm: &mut Vm, name: &str, p: Vec<Tagged>) -> Value {
    let mut out = Vec::new();
    for ((t, s), tag) in p {
        let (kt, kv) = (vm.key("type"), atoms::value);
        let (t, s) = (vm.string(t), vm.string(s));
        let o = vm.object_with(&[(kt, t), (kv, s)]);
        if !tag.is_empty() {
            let (k, u) = (vm.key(name), vm.string(tag));
            vm.heap.add_prop(o, k, u, WEC);
        }
        out.push(o.into());
    }
    vm.new_array(out).into()
}

// ----- numbers -----

/// A decimal number: 0.digits * 10^exp.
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
    /// Product with a small number.
    fn times(mut self, k: u32) -> Dec {
        let mut carry = 0;
        for d in self.digits.iter_mut().rev() {
            carry += *d as u32 * k;
            *d = (carry % 10) as u8;
            carry /= 10;
        }
        while carry > 0 {
            self.digits.insert(0, (carry % 10) as u8);
            self.exp += 1;
            carry /= 10;
        }
        self.trim()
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
    /// Keeps the first `n` digits and rounds in the given mode.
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
    /// The digits before and after the point.
    fn split(&self) -> (String, String) {
        let at = |i: i32| usize::try_from(i).ok().and_then(|i| self.digits.get(i)).map_or('0', |d| (d + 48) as char);
        let int = if self.exp <= 0 || self.is_zero() { "0".into() } else { (0..self.exp).map(at).collect() };
        let len = self.digits.len() as i32;
        let frac = if self.is_zero() { String::new() } else { (self.exp.min(len).min(self.exp)..len).map(at).collect() };
        (int, if self.exp < 0 && !self.is_zero() { (self.exp..len).map(at).collect() } else { frac })
    }
}
/// A number to write, as exact as it was given.
#[derive(Clone)]
struct Amount {
    dec: Dec,
    nan: bool,
    infinite: bool,
}
impl Amount {
    fn new(f: f64) -> Amount {
        let dec = Dec::from_f64(if f.is_finite() { f } else { 1f64.copysign(f) });
        Amount { dec, nan: f.is_nan(), infinite: f.is_infinite() }
    }
    fn exact(dec: Dec) -> Amount {
        Amount { dec, nan: false, infinite: false }
    }
    /// Reads what a script gave. Text can have more digits than a number holds.
    fn read(vm: &mut Vm, v: Value) -> JsResult<Amount> {
        let v = vm.to_primitive(v, crate::ops::Hint::Number)?;
        if let Some(b) = v.as_big() {
            return Ok(Amount::exact(Dec::from_text(&vm.heap.bigs[b].to_string_radix(10))));
        }
        let f = vm.to_number(v)?;
        if !v.is_string() || f.is_nan() {
            return Ok(Amount::new(f));
        }
        let s = vm.to_text(v)?;
        let s = s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        let (m, e) = s.split_once(['e', 'E']).unwrap_or((s, "0"));
        let digits = m.trim_start_matches(['+', '-']);
        let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
        let plain = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
        // Other notations and numbers out of all proportion go through `f64`.
        match e.parse::<i32>() {
            Ok(e) if e.abs() <= 400 && f.is_finite() && plain(int) && plain(frac) => {
                let mut d = Dec::from_text(&format!("{int}{frac}"));
                if !d.is_zero() {
                    d.exp += e - frac.len() as i32;
                }
                d.neg = m.starts_with('-');
                Ok(Amount::exact(d))
            }
            _ => Ok(Amount::new(f)),
        }
    }
}
const MODES: [&str; 9] =
    ["ceil", "floor", "expand", "trunc", "halfCeil", "halfFloor", "halfExpand", "halfTrunc", "halfEven"];

#[derive(Clone)]
struct NumberFormat {
    lang: &'static Lang,
    digits: Digits,
    /// Groups of two digits above a thousand, as in India.
    pairs: bool,
    style: u8,
    currency: String,
    currency_display: u8,
    accounting: bool,
    unit: String,
    unit_display: u8,
    min_int: usize,
    /// The least and greatest number of digits: of the fraction and significant. When both are given,
    /// `priority` decides: 0 auto, 1 more precise, 2 less.
    frac: Option<(usize, usize)>,
    sig: Option<(usize, usize)>,
    priority: u8,
    increment: u32,
    /// 0 none, 1 auto, 2 always, 3 min2.
    group: u8,
    notation: u8,
    long: bool,
    sign: u8,
    mode: u8,
    strip: bool,
}
const PRIORITIES: [&str; 3] = ["auto", "morePrecision", "lessPrecision"];
const INCREMENTS: [usize; 15] = [1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 2500, 5000];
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
    // The second result: whether a space stands before the unit.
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
        if let Some((a, b)) = unit.split_once("-per-") {
            return (format!("{} per {b}", unit_text(l, a, display, one).0), true);
        }
        return (if one { unit.into() } else { format!("{unit}s") }, true);
    }
    let s = if display == 1 && l.code.starts_with("en") { short.trim_end_matches("ec").trim_end_matches('r') } else { short };
    (s.into(), display != 1 || matches!(l.code, "de" | "pl"))
}

impl NumberFormat {
    fn plain(t: &Tag) -> NumberFormat {
        NumberFormat {
            lang: lang(&t.base()),
            digits: LATIN,
            pairs: t.region == "IN",
            style: 0,
            currency: String::new(),
            currency_display: 0,
            accounting: false,
            unit: String::new(),
            unit_display: 0,
            min_int: 1,
            frac: Some((0, 3)),
            sig: None,
            priority: 0,
            increment: 1,
            group: 1,
            notation: 0,
            long: false,
            sign: 0,
            mode: 6,
            strip: false,
        }
    }
    fn new(vm: &mut Vm, t: &mut Tag, o: Option<ObjId>) -> JsResult<NumberFormat> {
        let mut f = NumberFormat::plain(t);
        matcher(vm, o)?;
        f.digits = digits_opt(vm, o, t)?;
        if o.is_none() {
            return Ok(f);
        }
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
        f.rounding(vm, o, min, max)?;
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
    /// Reads how many digits to write. `min` and `max` are the usual digits of the fraction.
    fn rounding(&mut self, vm: &mut Vm, o: Option<ObjId>, min: usize, max: usize) -> JsResult<()> {
        self.min_int = num_opt(vm, o, "minimumIntegerDigits", 1.0, 21.0)?.unwrap_or(1);
        const NAMES: [&str; 4] =
            ["minimumFractionDigits", "maximumFractionDigits", "minimumSignificantDigits", "maximumSignificantDigits"];
        let mut given = [Value::UNDEFINED; 4];
        for (v, name) in given.iter_mut().zip(NAMES) {
            *v = raw_opt(vm, o, name)?;
        }
        let increment = num_opt(vm, o, "roundingIncrement", 1.0, 5000.0)?.unwrap_or(1);
        if !INCREMENTS.contains(&increment) {
            return Err(vm.range_error("roundingIncrement value is out of range."));
        }
        self.increment = increment as u32;
        self.mode = choice(vm, o, "roundingMode", &MODES)?.unwrap_or(6);
        self.priority = choice(vm, o, "roundingPriority", &PRIORITIES)?.unwrap_or(0);
        self.strip = choice(vm, o, "trailingZeroDisplay", &["auto", "stripIfInteger"])? == Some(1);

        let max = if increment == 1 { max } else { min };
        let has = |i: usize| !given[i].is_undefined() || !given[i + 1].is_undefined();
        let auto = self.priority == 0;
        let compact = self.notation == 3 && !has(0);
        let need_sig = !auto || has(2);
        let need_frac = !auto || !need_sig && !compact;
        self.sig = None;
        self.frac = None;
        if need_sig {
            let lo = in_range(vm, given[2], NAMES[2], 1.0, 21.0)?.unwrap_or(1);
            let hi = in_range(vm, given[3], NAMES[3], lo as f64, 21.0)?.unwrap_or(21);
            self.sig = Some((lo, hi));
        }
        if need_frac {
            let a = in_range(vm, given[0], NAMES[0], 0.0, 100.0)?;
            let b = in_range(vm, given[1], NAMES[1], 0.0, 100.0)?;
            let hi = b.unwrap_or(max.max(a.unwrap_or(0)));
            let lo = a.unwrap_or(min.min(hi));
            if lo > hi {
                return Err(vm.range_error("maximumFractionDigits value is out of range."));
            }
            self.frac = Some((lo, hi));
        }
        if !need_sig && !need_frac {
            (self.frac, self.sig, self.priority) = (Some((0, 0)), Some((1, 2)), 1);
        }
        if increment != 1 {
            match (self.sig, self.frac) {
                (None, Some((lo, hi))) if lo == hi => {}
                (None, _) => return Err(vm.range_error("maximumFractionDigits not equal to minimumFractionDigits")),
                _ => return Err(vm.type_error("roundingIncrement value is invalid.")),
            }
        }
        Ok(())
    }
    /// Rounds; gives also the least numbers of digits to write: of the fraction and significant.
    fn rounded(&self, d: Dec) -> (Dec, usize, usize) {
        let by_frac = |d: Dec, (lo, hi): (usize, usize)| {
            // Every step divides 10,000, so dividing by it is multiplying.
            let d = match self.increment {
                1 => d.round_frac(hi as i32, self.mode),
                step => {
                    let mut q = d.times(10_000 / step);
                    q.exp -= 4;
                    q.round_frac(hi as i32, self.mode).times(step)
                }
            };
            (d, lo, 0)
        };
        match (self.frac, self.sig) {
            (Some(f), None) => by_frac(d, f),
            (f, Some((lo, hi))) => {
                let s = d.clone().keep(hi as i32, self.mode);
                match f {
                    // Which of the two rounds at a further place?
                    Some(f) if (f.1 as i32 > hi as i32 - s.exp) == (self.priority == 1) => by_frac(d, f),
                    _ => (s, 0, lo),
                }
            }
            (None, None) => (d, 0, 0),
        }
    }
    fn round(&self, d: Dec) -> Dec {
        self.rounded(d).0
    }
    /// The digits after rounding, filled up with zeros.
    fn text(&self, d: Dec) -> (String, String) {
        let (d, frac_min, sig_min) = self.rounded(d);
        let (int, mut frac) = d.split();
        let e = if d.is_zero() { 1 } else { d.exp };
        let want = frac_min.max((sig_min as i32 - e).max(0) as usize);
        while frac.len() < want {
            frac.push('0');
        }
        if self.strip && frac.bytes().all(|c| c == b'0') {
            frac.clear();
        }
        (format!("{int:0>w$}", w = self.min_int), frac)
    }
    /// The power of a thousand that the short notation counts in.
    fn thousands(&self, d: &Dec) -> i32 {
        let k = ((d.exp - 1) / 3).clamp(0, 4);
        let mut x = d.clone();
        x.exp -= 3 * k;
        if self.round(x).exp > 3 && k < 4 { k + 1 } else { k }
    }
    fn parts(&self, v: &Amount) -> Vec<Part> {
        let l = self.lang;
        let mut d = v.dec.clone();
        let (dec, group) = separators(l, self.digits);
        let mut out: Vec<Part> = Vec::new();
        let mut exp = None;
        let mut suffix = "";
        if self.style == 1 && !d.is_zero() {
            d.exp += 2;
        }
        let mut one = false;
        if v.nan {
            out.push(("nan", "NaN".into()));
        } else if v.infinite {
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
                    // Forms for the plural categories: `one/other` or `one/few/many/other`.
                    let names: &[&str] = match (l.code, self.long) {
                        ("en" | "en-GB", false) => &["", "K", "M", "B", "T"],
                        ("en" | "en-GB", true) => &["", " thousand", " million", " billion", " trillion"],
                        ("pl", false) => &["", "\u{a0}tys.", "\u{a0}mln", "\u{a0}mld", "\u{a0}bln"],
                        ("pl", true) => &[
                            "",
                            " tysiąc/ tysiące/ tysięcy/ tysiąca",
                            " milion/ miliony/ milionów/ miliona",
                            " miliard/ miliardy/ miliardów/ miliarda",
                            " bilion/ biliony/ bilionów/ biliona",
                        ],
                        ("de", true) => &["", " Tausend", " Million/ Millionen", " Milliarde/ Milliarden", " Billion/ Billionen"],
                        ("fr", true) => &["", " millier/ mille", " million/ millions", " milliard/ milliards", " billion/ billions"],
                        ("es", true) => &["", " mil", " millón/ millones", " mil millones", " billón/ billones"],
                        ("it", true) => &["", " mila", " milione/ milioni", " miliardo/ miliardi", " mila miliardi"],
                        ("de", false) => &["", "", "\u{a0}Mio.", "\u{a0}Mrd.", "\u{a0}Bio."],
                        ("fr", false) => &["", "\u{a0}k", "\u{a0}M", "\u{a0}Md", "\u{a0}Bn"],
                        ("es", false) => &["", "\u{a0}mil", "\u{a0}M", "000\u{a0}M", "\u{a0}B"],
                        ("it", false) => &["", "", "\u{a0}Mln", "\u{a0}Mrd", "\u{a0}Bln"],
                        _ => &["", " k", " M", " G", " T"],
                    };
                    let mut k = self.thousands(&d);
                    if names[k as usize].is_empty() {
                        k = 0;
                    }
                    d.exp -= 3 * k;
                    suffix = names[k as usize];
                }
                _ => {}
            }
            let (int, frac) = self.text(d.clone());
            if let Some((first, rest)) = suffix.split_once('/') {
                let forms: Vec<&str> = rest.split('/').collect();
                suffix = match self.category(&int, &frac, false) {
                    "one" => first,
                    "few" => forms[0],
                    "many" if forms.len() > 1 => forms[1],
                    _ => forms[forms.len() - 1],
                };
            }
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
                let last = int.len() - 3;
                let size = if self.pairs { 2 } else { 3 };
                let first = (last - 1) % size + 1;
                out.push(("integer", int[..first].into()));
                for i in (first..last).step_by(size).chain([last]) {
                    out.push(("group", group.into()));
                    out.push(("integer", int[i..if i == last { i + 3 } else { i + size }].into()));
                }
            }
            if !frac.is_empty() {
                out.push(("decimal", dec.into()));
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
        // The sign of a number rounded to zero depends on the mode.
        out.iter_mut().for_each(|p| with_digits(&mut p.1, self.digits));
        let zero = !v.nan && !v.infinite && self.round(d.clone()).is_zero();
        let neg = d.neg && !v.nan;
        let sign = match self.sign {
            0 => if neg { "-" } else { "" },
            1 => "",
            2 => if neg { "-" } else { "+" },
            3 => if zero || v.nan { "" } else if neg { "-" } else { "+" },
            _ => if neg && !zero { "-" } else { "" },
        };
        let before = !l.after;
        match self.style {
            1 => {
                if l.after && !matches!(l.code, "it" | "pl") {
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
                    let s = match (l.code, self.unit_display) {
                        _ if self.unit == "percent" => "\u{a0}",
                        ("fr", 2) => "\u{a0}",
                        ("fr", _) => "\u{202f}",
                        _ => " ",
                    };
                    out.push(("literal", s.into()));
                }
                out.push(("unit", u));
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
        let (frac, sig) = (self.frac, self.sig);
        vec![
            ("locale", Some(locale)),
            ("numberingSystem", some(self.digits.0)),
            ("style", some(STYLES[self.style as usize])),
            ("currency", cur.then(|| self.currency.clone())),
            ("currencyDisplay", cur.then(|| DISPLAYS[self.currency_display as usize].into())),
            ("currencySign", cur.then(|| if self.accounting { "accounting" } else { "standard" }.into())),
            ("unit", unit.then(|| self.unit.clone())),
            ("unitDisplay", unit.then(|| WIDTHS[self.unit_display as usize].into())),
            ("minimumIntegerDigits", n(self.min_int)),
            ("minimumFractionDigits", frac.and_then(|s| n(s.0))),
            ("maximumFractionDigits", frac.and_then(|s| n(s.1))),
            ("minimumSignificantDigits", sig.and_then(|s| n(s.0))),
            ("maximumSignificantDigits", sig.and_then(|s| n(s.1))),
            ("useGrouping", some(["#false", "auto", "always", "min2"][self.group as usize])),
            ("notation", some(NOTATIONS[self.notation as usize])),
            ("compactDisplay", (self.notation == 3).then(|| if self.long { "long" } else { "short" }.into())),
            ("signDisplay", some(SIGNS[self.sign as usize])),
            ("roundingIncrement", n(self.increment as usize)),
            ("roundingMode", some(MODES[self.mode as usize])),
            ("roundingPriority", some(PRIORITIES[self.priority as usize])),
            ("trailingZeroDisplay", some(if self.strip { "stripIfInteger" } else { "auto" })),
        ]
    }
    /// The plural category.
    fn plural(&self, v: &Amount, ordinal: bool) -> &'static str {
        if v.nan || v.infinite {
            return "other";
        }
        let mut d = v.dec.clone();
        // Some languages have a separate form for whole millions, also in the short notation.
        let millions = self.notation == 3 && !d.is_zero() && self.thousands(&d) >= 2;
        if self.notation == 3 && !d.is_zero() {
            d.exp -= 3 * self.thousands(&d);
        }
        if millions && matches!(&self.lang.code[..2], "es" | "fr" | "it") && !ordinal {
            return "many";
        }
        let (int, frac) = self.text(d);
        self.category(&int, &frac, ordinal)
    }
    fn category(&self, int: &str, frac: &str, ordinal: bool) -> &'static str {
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
            ("it", true) if ["8", "11", "80", "800"].contains(&int) => "many",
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
    let mut t = resolve(vm, locales, &["nu"])?;
    let o = options(vm, opts)?;
    let f = NumberFormat::new(vm, &mut t, o)?;
    let v = Amount::read(vm, v)?;
    text(vm, f.parts(&v))
}

// ----- dates -----

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Need {
    Any,
    Date,
    Time,
}
struct DateFormat {
    lang: &'static Lang,
    digits: Digits,
    /// The calendar `iso8601`: the year first.
    iso: bool,
    zone: Rc<Zone>,
    h12: bool,
    /// Index into `CYCLES`.
    cycle: u8,
    /// Styles (1 full, 2 long, 3 medium, 4 short), 0 when fields were given.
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
const CALENDARS: [&str; 2] = ["gregory", "iso8601"];
const DATE_STYLES: [&str; 4] = ["full", "long", "medium", "short"];
const CYCLES: [&str; 4] = ["h11", "h12", "h23", "h24"];
const ZONES: [&str; 6] = ["short", "long", "shortOffset", "longOffset", "shortGeneric", "longGeneric"];

impl DateFormat {
    fn new(vm: &mut Vm, t: &mut Tag, o: Option<ObjId>, need: Need, default: Need) -> JsResult<DateFormat> {
        let lang = lang(&t.base());
        matcher(vm, o)?;
        let calendar = type_opt(vm, o, "calendar")?;
        let iso = settle(t, "ca", calendar, |c| CALENDARS.contains(&c)).as_deref() == Some("iso8601");
        let digits = digits_opt(vm, o, t)?;
        let h12 = bool_opt(vm, o, "hour12")?;
        let hc = choice(vm, o, "hourCycle", &CYCLES)?.map(|i| CYCLES[i as usize].to_string());
        if h12.is_some() {
            t.keys.retain(|k| k.0 != "hc");
        }
        let hc = settle(t, "hc", hc, |c| CYCLES.contains(&c));
        let hc = hc.and_then(|h| CYCLES.iter().position(|c| *c == h)).map(|i| i as u8);
        let zone = match text_opt(vm, o, "timeZone")? {
            None => vm.zone(),
            Some(z) => match time_zone(&z) {
                Some(z) => Rc::new(z),
                None => return Err(vm.range_error(&format!("Invalid time zone specified: {z}"))),
            },
        };
        let mut f = DateFormat {
            lang,
            digits,
            iso,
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
        choice(vm, o, "formatMatcher", &["basic", "best fit"])?;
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
        let (date, clock) = self.halves(t);
        self.glue(date, clock)
    }
    /// The date and the time of day.
    fn halves(&self, t: f64) -> (Vec<Part>, Vec<Part>) {
        let p = parts(t + self.zone.offset(t));
        let (mut date, mut clock) = (self.date(&p), self.clock(&p, t));
        date.iter_mut().chain(&mut clock).for_each(|p| with_digits(&mut p.1, self.digits));
        (date, clock)
    }
    /// Two dates, without repeating what they have in common: `Jan 3 – 5, 2019`.
    fn range(&self, a: f64, b: f64) -> Vec<Tagged> {
        let ((date1, clock1), (date2, clock2)) = (self.halves(a), self.halves(b));
        let (mut a, mut b) = (self.glue(date1.clone(), clock1.clone()), self.glue(date2.clone(), clock2.clone()));
        let (mut before, mut after) = (Vec::new(), Vec::new());
        if a == b {
            before = std::mem::take(&mut a);
            b.clear();
        } else if date1 == date2 && !date1.is_empty() {
            // One day: the date and what stands behind it is common.
            before = a.drain(..a.len() - clock1.len()).collect();
            b.drain(..before.len());
        } else if clock1.is_empty() && date1.iter().any(|p| p.0 == "month" && !p.1.starts_with(char::is_numeric)) {
            let value = |p: &[Part], name: &str| p.iter().find(|x| x.0 == name).map(|x| x.1.clone());
            let year = value(&a, "year") == value(&b, "year");
            let month = year && value(&a, "month") == value(&b, "month");
            let common = |x: &Part, y: &Part| x == y && match x.0 {
                "literal" => true,
                "year" | "era" => year,
                "month" => month,
                _ => false,
            };
            while let (Some(x), Some(y)) = (a.last(), b.last()) && common(x, y) {
                after.extend(a.pop());
                b.pop();
            }
            after.reverse();
            let n = a.iter().zip(&b).take_while(|(x, y)| common(x, y)).count();
            before = a.drain(..n).collect();
            b.drain(..n);
        }
        between(before, a, b, after)
    }
    fn glue(&self, mut out: Vec<Part>, clock: Vec<Part>) -> Vec<Part> {
        if !out.is_empty() && !clock.is_empty() {
            let long = matches!(self.date_style, 1 | 2) || self.month == 5;
            let glue = match self.lang.time {
                _ if long => self.lang.time_long,
                " " if self.date_style == 3 || self.month > 2 => ", ",
                usual => usual,
            };
            out.push(("literal", glue.into()));
        }
        out.extend(clock);
        out
    }
    fn date(&self, p: &Parts) -> Vec<Part> {
        let l = self.lang;
        let (mut weekday, mut year, mut month, mut day) = (self.weekday, self.year, self.month, self.day);
        if self.date_style != 0 {
            weekday = if self.date_style == 1 { 3 } else { 0 };
            year = if self.date_style == 4 && matches!(l.code, "en" | "de" | "es" | "it") { 1 } else { 2 };
            month = [5, 5, 4, 2][self.date_style as usize - 1];
            day = 2;
            if l.code == "de" && self.date_style > 2 {
                (month, day) = (1, 1);
            }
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
            // A short German name ends with a dot in front of a date.
            if l.code == "de" && weekday == 2 {
                out[0].1.push('.');
            }
            let full = l.code == "en-GB" && month == 5 && year != 0;
            out.push(("literal", if full { ", " } else { l.weekday }.into()));
        }
        if year | month | day == 0 {
            return out;
        }
        let text = month > 2;
        // Years before Christ count from 1.
        let y = if self.era != 0 && p.y <= 0 { 1 - p.y } else { p.y };
        let pad = if self.iso { 2 } else { l.pad };
        let two = |x: i64, pad: bool| if pad { format!("{x:02}") } else { x.to_string() };
        let field = |c: char| -> Option<Part> {
            match c {
                'd' if day != 0 => Some(("day", two(p.d, day == 1 || !text && pad == 2 && month != 0))),
                'm' if month != 0 => Some((
                    "month",
                    match month {
                        5 => word(if day == 0 { l.alone } else { l.months }, p.mo),
                        4 => word(l.short, p.mo),
                        3 => word(l.alone, p.mo).chars().take(1).collect::<String>().to_uppercase(),
                        m => two(p.mo + 1, m == 1 || pad > 0 && (day | year != 0)),
                    },
                )),
                'y' if year != 0 => Some(("year", if year == 1 { two(y.rem_euclid(100), true) } else { y.to_string() })),
                _ => None,
            }
        };
        let mut lit = String::new();
        let mut first = true;
        let pattern = match (self.iso, text) {
            (false, true) => l.long,
            (false, false) => l.numeric,
            (true, true) => "y m d",
            (true, false) => "y-m-d",
        };
        // Spanish joins only the full names of months with `de`.
        let pattern = if l.code == "es" && month == 4 { "d m y" } else { pattern }.replace("de", "\u{1}\u{2}");
        for c in pattern.chars() {
            if "dmy".contains(c) {
                let Some(x) = field(c) else {
                    // The space before a left out field disappears, but not the one behind it.
                    if first {
                        lit.clear();
                    }
                    continue;
                };
                if !first {
                    let s = if day == 0 && text { if l.code == "es" { " de ".into() } else { " ".into() } } else { lit.replace('\u{1}', "d").replace('\u{2}', "e") };
                    let s = if day == 0 && l.code == "de" && !text { "/".into() } else { s };
                    out.push(("literal", s));
                }
                lit.clear();
                out.push(x);
                first = false;
            } else {
                lit.push(c);
            }
        }
        if l.code == "de" && !text && year == 0 && day != 0 && month != 0 {
            out.push(("literal", ".".into()));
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
            out.push(("hour", if hour == 1 || !self.h12 && self.lang.code != "es" { format!("{h:02}") } else { h.to_string() }));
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
            sep(&mut out, separators(self.lang, self.digits).0);
            out.push(("fractionalSecond", format!("{:03}", p.ms)[..self.frac as usize].into()));
        }
        let lone = self.period != 0 && out.is_empty();
        if hour != 0 && self.h12 || lone {
            let en = self.lang.code.starts_with("en");
            let name = match p.h {
                _ if self.period == 0 || !en => if p.h < 12 { "AM" } else { "PM" },
                12 if minute == 0 || p.mi == 0 => if self.period == 1 { "n" } else { "noon" },
                6..12 => "in the morning",
                12..18 => "in the afternoon",
                18..21 => "in the evening",
                _ => "at night",
            };
            sep(&mut out, if self.period != 0 && en { " " } else { "\u{202f}" });
            out.push(("dayPeriod", name.into()));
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
            ("calendar", some(CALENDARS[self.iso as usize])),
            ("numberingSystem", some(self.digits.0)),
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
    if let Some(name) = ["UTC", "GMT", "Etc/UTC", "Etc/GMT"].iter().find(|x| x.eq_ignore_ascii_case(s)) {
        return Some(Zone::fixed(name.to_string(), 0));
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
    // The case of letters matters for files, but not for names.
    Zone::load(s).or_else(|| Zone::load(crate::tz::names(true).iter().find(|n| n.eq_ignore_ascii_case(s))?))
}
pub(crate) fn format_date(vm: &mut Vm, t: f64, locales: Value, opts: Value, need: Need) -> JsResult {
    let mut tag = resolve(vm, locales, &["ca", "hc", "nu"])?;
    let o = options(vm, opts)?;
    let f = DateFormat::new(vm, &mut tag, o, need, need)?;
    if t.is_nan() {
        return Ok(vm.string("Invalid Date"));
    }
    let s = joined(f.parts(t));
    Ok(vm.string(s))
}

// ----- comparing text -----

#[derive(Clone)]
pub(crate) struct Collator {
    polish: bool,
    /// `ä` counts as `ae`, as in German phone books.
    phonebook: bool,
    collation: &'static str,
    numeric: bool,
    /// 0 base, 1 accent, 2 case, 3 variant.
    sensitivity: u8,
    ignore_punctuation: bool,
    /// Index into `CASE_FIRST`.
    case_first: u8,
    search: bool,
}
const CASE_FIRST: [&str; 3] = ["upper", "lower", "false"];
const SENSITIVITY: [&str; 4] = ["base", "accent", "case", "variant"];
/// The order of punctuation, which goes before digits and letters.
const PUNCT: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

/// Primary weight, accent and case.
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
                // In Polish the ogonek, the stroke and the dot make separate letters.
                let own = self.polish
                    && matches!((base, c), (97 | 101, 0x328) | (99 | 110 | 111 | 115 | 122, 0x301) | (122, 0x307));
                if let Some(w) = out.last_mut() {
                    if self.phonebook && c == 0x308 && matches!(base, 97 | 111 | 117) {
                        out.push(((0x2000 + 101) * 8, 1, 0));
                    } else if own {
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
                c if c.is_whitespace() && self.ignore_punctuation => continue,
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
            r = r.then(if self.case_first == 0 { c.reverse() } else { c });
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
fn new_collator(vm: &mut Vm, t: &mut Tag, opts: Value) -> JsResult<Collator> {
    let o = options(vm, opts)?;
    let search = choice(vm, o, "usage", &["sort", "search"])? == Some(1);
    matcher(vm, o)?;
    let collation = type_opt(vm, o, "collation")?;
    let numeric = bool_opt(vm, o, "numeric")?.map(|b| b.to_string());
    let first = choice(vm, o, "caseFirst", &CASE_FIRST)?.map(|i| CASE_FIRST[i as usize].to_string());
    let german = t.lang == "de";
    let phonebook = settle(t, "co", collation, |c| german && c == "phonebk").is_some();
    let numeric = settle(t, "kn", numeric, |v| v == "true" || v == "false").as_deref() == Some("true");
    let first = settle(t, "kf", first, |v| CASE_FIRST.contains(&v));
    let sensitivity = choice(vm, o, "sensitivity", &SENSITIVITY)?.unwrap_or(3);
    let ignore_punctuation = bool_opt(vm, o, "ignorePunctuation")?.unwrap_or(false);
    Ok(Collator {
        polish: t.lang == "pl",
        phonebook: phonebook || german && search,
        collation: if phonebook { "phonebk" } else { "default" },
        numeric,
        sensitivity,
        ignore_punctuation,
        case_first: first.and_then(|f| CASE_FIRST.iter().position(|c| *c == f)).unwrap_or(2) as u8,
        search,
    })
}
pub(crate) fn collator(vm: &mut Vm, locales: Value, opts: Value) -> JsResult<Collator> {
    let mut t = resolve(vm, locales, &["co", "kf", "kn"])?;
    new_collator(vm, &mut t, opts)
}

// ----- segments of text -----

fn is_mark(c: u32) -> bool {
    use std::sync::OnceLock;
    static M: OnceLock<Option<&'static crate::unicode::Ranges>> = OnceLock::new();
    c >= 0x300
        && (c == 0x200D
            || (0x1F3FB..=0x1F3FF).contains(&c)
            || (0xE0020..=0xE007F).contains(&c)
            || M.get_or_init(|| crate::unicode::property("M", None)).is_some_and(|r| crate::unicode::contains(r, c)))
}
/// The end of the segment that begins at `i`.
fn segment_end(v: View, i: usize, kind: u8) -> usize {
    if kind == 0 {
        return grapheme_end(v, i);
    }
    let ch = |i: usize| char::from_u32(v.code_point(i).0).unwrap_or('\u{FFFD}');
    let mut j = i;
    if kind == 2 {
        // A sentence: up to a dot, a question mark or an exclamation mark, with the spaces after it.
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
        // A dot or an apostrophe inside of a word does not divide it.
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

// ----- relative time and lists -----

const REL_UNITS: [&str; 8] = ["second", "minute", "hour", "day", "week", "month", "quarter", "year"];
/// Polish forms: 1 (accusative), 2–4, 5+, fraction.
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

fn relative(f: &NumberFormat, v: f64, unit: usize, auto: bool, style: u8) -> Vec<Part> {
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
    let v = Amount::new(v.abs());
    let cat = f.plural(&v, false);
    let one = cat == "one";
    let form = |t: &str| word(t, !one as i64);
    let name = match l {
        "pl" if style != 2 && unit != 3 && unit != 7 => match (unit, style, one) {
            (0, 1, _) => "s",
            (0, ..) => "sek.",
            (1, ..) => "min",
            (2, 1, _) => "g.",
            (2, ..) => "godz.",
            (4, _, true) => "tydz.",
            (4, ..) => "tyg.",
            (5, ..) => "mies.",
            _ => "kw.",
        }.into(),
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
    out.extend(f.parts(&v));
    out.push(("literal", format!(" {name}{after}")));
    out
}
fn list_parts(l: &Lang, kind: u8, style: u8, items: Vec<String>) -> Vec<Part> {
    let n = items.len();
    let en = l.code == "en";
    let word = if kind == 1 { l.or } else { l.and };
    let last = match (kind, style) {
        (2, 1) => " ".into(),
        (2, _) if l.code == "es" && (n == 2 || style == 2) => " y ".into(),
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

// ----- the object Intl -----

fn data(vm: &Vm, v: Value) -> Option<&IntlData> {
    match &vm.heap.objs[v.as_obj()?.0].kind {
        Kind::Intl(d) => Some(d),
        _ => None,
    }
}
fn make(vm: &mut Vm, a: Args, i: I, locale: String, kind: IntlKind) -> JsResult {
    let nt = if a.is_new() { a.new_target } else { a.callee.into() };
    let p = vm.proto_from_ctor(nt, i)?;
    let d = IntlData { kind, locale, bound: Value::EMPTY };
    Ok(vm.heap.new_obj(p, Kind::Intl(Box::new(d))).into())
}
/// An object that works on a text, without a constructor of its own.
fn over_text(vm: &mut Vm, i: I, kind: IntlKind, text: Value) -> Value {
    let p = vm.intr(i);
    vm.heap.new_obj(p, Kind::Intl(Box::new(IntlData { kind, locale: String::new(), bound: text }))).into()
}
/// A getter that gives a function bound to the object, always the same one.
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
/// Older constructors called without `new` on an object that already inherits from them put the new one inside of it.
fn make_or_wrap(vm: &mut Vm, a: Args, i: I, locale: String, kind: IntlKind) -> JsResult {
    let new = make(vm, a, i, locale, kind)?;
    let Some(o) = a.this.as_obj().filter(|_| !a.is_new()) else { return Ok(new) };
    if !vm.ordinary_has_instance(a.callee.into(), a.this)? {
        return Ok(new);
    }
    let k = fallback_symbol(vm);
    vm.define_or_throw(o, k, &crate::props::Desc::data(new, 0))?;
    Ok(a.this)
}
fn fallback_symbol(vm: &mut Vm) -> PropKey {
    let r = vm.realm;
    if vm.realms[r].intl_symbol.is_undefined() {
        let text = vm.heap.str_from("IntlLegacyConstructedSymbol");
        let s = vm.heap.new_symbol(Some(text), false, false);
        vm.realms[r].intl_symbol = s;
    }
    PropKey(vm.realms[r].intl_symbol.as_sym().unwrap_or(0))
}
/// The object of the class `i` that `this` is or carries inside.
fn unwrapped(vm: &mut Vm, this: Value, i: I) -> JsResult {
    let Some(o) = this.as_obj().filter(|_| data(vm, this).is_none()) else { return Ok(this) };
    let proto = vm.intr(i);
    let mut p = vm.get_proto(o)?;
    while let Some(q) = p.filter(|q| *q != proto) {
        p = vm.get_proto(q)?;
    }
    if p.is_none() {
        return Ok(this);
    }
    let k = fallback_symbol(vm);
    vm.get(o, k)
}
fn number_parts(vm: &mut Vm, this: Value, v: Value) -> JsResult<Vec<Part>> {
    let v = Amount::read(vm, v)?;
    match data(vm, this).map(|d| &d.kind) {
        Some(IntlKind::Number(f)) => Ok(f.parts(&v)),
        _ => Err(vm.incompatible("Intl.NumberFormat method", this)),
    }
}
/// Both ends of a range, which have to be given.
fn ends(vm: &mut Vm, a: Args) -> JsResult<(Value, Value)> {
    let (x, y) = (a.at(vm, 0), a.at(vm, 1));
    if x.is_undefined() || y.is_undefined() { Err(vm.type_error("Range start and end must be given")) } else { Ok((x, y)) }
}
fn amounts(vm: &mut Vm, a: Args) -> JsResult<(Amount, Amount)> {
    let (x, y) = ends(vm, a)?;
    let (x, y) = (Amount::read(vm, x)?, Amount::read(vm, y)?);
    if x.nan || y.nan { Err(vm.range_error("Range start and end can't be NaN")) } else { Ok((x, y)) }
}
fn number_range(vm: &mut Vm, a: Args) -> JsResult<Vec<Tagged>> {
    if !matches!(data(vm, a.this).map(|d| &d.kind), Some(IntlKind::Number(_))) {
        return Err(vm.incompatible("Intl.NumberFormat method", a.this));
    }
    let (x, y) = amounts(vm, a)?;
    let Some(IntlKind::Number(f)) = data(vm, a.this).map(|d| &d.kind) else { return Ok(Vec::new()) };
    let (mut x, y) = (f.parts(&x), f.parts(&y));
    if x == y {
        x.insert(0, ("approximatelySign", "~".into()));
        return Ok(between(x, Vec::new(), Vec::new(), Vec::new()));
    }
    let mut out = between(Vec::new(), x, y, Vec::new());
    // Nothing but digits: the dash needs no spaces.
    if out.iter().all(|p| matches!(p.0.0, "integer" | "group" | "decimal" | "fraction" | "literal")) {
        out.iter_mut().filter(|p| p.1 == "shared").for_each(|p| p.0.1 = "–".into());
    }
    Ok(out)
}
fn date_arg(vm: &mut Vm, v: Value) -> JsResult<f64> {
    let t = if v.is_undefined() { super::date::now() } else { super::date::time_clip(vm.to_number(v)?) };
    if t.is_nan() { Err(vm.range_error("Invalid time value")) } else { Ok(t) }
}
fn need_date(vm: &mut Vm, this: Value) -> JsResult<()> {
    match data(vm, this).map(|d| &d.kind) {
        Some(IntlKind::Date(_)) => Ok(()),
        _ => Err(vm.incompatible("Intl.DateTimeFormat method", this)),
    }
}
fn date_parts(vm: &mut Vm, this: Value, v: Value) -> JsResult<Vec<Part>> {
    need_date(vm, this)?;
    let t = date_arg(vm, v)?;
    match data(vm, this).map(|d| &d.kind) {
        Some(IntlKind::Date(f)) => Ok(f.parts(t)),
        _ => Ok(Vec::new()),
    }
}
fn date_range(vm: &mut Vm, a: Args) -> JsResult<Vec<Tagged>> {
    need_date(vm, a.this)?;
    let (x, y) = ends(vm, a)?;
    let (x, y) = (vm.to_number(x)?, vm.to_number(y)?);
    let (x, y) = (date_arg(vm, Value::num(x))?, date_arg(vm, Value::num(y))?);
    match data(vm, a.this).map(|d| &d.kind) {
        Some(IntlKind::Date(f)) => Ok(f.range(x, y)),
        _ => Ok(Vec::new()),
    }
}
/// A range from its pieces: the common beginning, both ends and the common rest.
fn between(before: Vec<Part>, a: Vec<Part>, b: Vec<Part>, after: Vec<Part>) -> Vec<Tagged> {
    let dash = if a.is_empty() && b.is_empty() { None } else { Some(("literal", " – ".to_string())) };
    let tag = |p: Vec<Part>, t: &'static str| p.into_iter().map(move |p| (p, t));
    tag(before, "shared")
        .chain(tag(a, "startRange"))
        .chain(dash.map(|d| (d, "shared")))
        .chain(tag(b, "endRange"))
        .chain(tag(after, "shared"))
        .collect()
}
fn plain_text(vm: &mut Vm, p: Vec<Tagged>) -> JsResult {
    text(vm, p.into_iter().map(|p| p.0).collect())
}
fn text(vm: &mut Vm, p: Vec<Part>) -> JsResult {
    let s = joined(p);
    Ok(vm.string(s))
}
fn supported_locales(vm: &mut Vm, a: Args) -> JsResult {
    let list = requested(vm, a.at(vm, 0))?;
    let o = options(vm, a.at(vm, 1))?;
    matcher(vm, o)?;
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
        Some(IntlKind::Relative { style, auto, fmt }) => Ok((relative(fmt, v, i, *auto, *style), i)),
        _ => Ok((Vec::new(), i)),
    }
}
fn plural_of(vm: &mut Vm, a: Args, v: &Amount) -> JsResult<&'static str> {
    match data(vm, a.this).map(|d| &d.kind) {
        Some(IntlKind::Plural { ordinal, fmt }) => Ok(fmt.plural(v, *ordinal)),
        _ => Err(vm.incompatible("Intl.PluralRules method", a.this)),
    }
}
/// The forms that a language has, in the order of CLDR.
fn plural_categories(lang: &str, ordinal: bool) -> &'static str {
    match (&lang[..2], ordinal) {
        ("en", true) => "one two few other",
        ("fr", true) => "one other",
        ("it", true) => "many other",
        (_, true) => "other",
        ("pl", _) => "one few many other",
        ("es" | "fr" | "it", _) => "one many other",
        _ => "one other",
    }
}
fn resolved(vm: &mut Vm, mut a: Args) -> JsResult {
    for i in [I::NumberFormatProto, I::DateTimeFormatProto] {
        a.this = unwrapped(vm, a.this, i)?;
    }
    let Some(d) = data(vm, a.this) else { return Err(vm.incompatible("resolvedOptions", a.this)) };
    let loc = d.locale.clone();
    if let IntlKind::Plural { ordinal, fmt } = &d.kind {
        let names = plural_categories(fmt.lang.code, *ordinal);
        let mut v = fmt.describe(loc);
        v.insert(1, ("type", some(if *ordinal { "ordinal" } else { "cardinal" })));
        if let Some(i) = v.iter().position(|x| x.0 == "notation") {
            let (notation, compact) = (v.remove(i), v.remove(i));
            v.splice(2..2, [notation, compact]);
        }
        let own = |n: &str| {
            matches!(n, "locale" | "type" | "notation" | "compactDisplay" | "trailingZeroDisplay") || n.ends_with("Digits") || n.starts_with("rounding")
        };
        v.retain(|x| own(x.0));
        let at = v.iter().position(|x| x.0 == "roundingIncrement").unwrap_or(v.len());
        v.insert(at, ("pluralCategories", Some(format!("[{names}"))));
        return Ok(described(vm, v));
    }
    let list = match &d.kind {
        IntlKind::Number(f) => f.describe(loc),
        IntlKind::Date(f) => f.describe(loc),
        IntlKind::Collator(c) => vec![
            ("locale", Some(loc)),
            ("usage", some(if c.search { "search" } else { "sort" })),
            ("sensitivity", some(SENSITIVITY[c.sensitivity as usize])),
            ("ignorePunctuation", Some(format!("#{}", c.ignore_punctuation))),
            ("collation", some(c.collation)),
            ("numeric", Some(format!("#{}", c.numeric))),
            ("caseFirst", some(CASE_FIRST[c.case_first as usize])),
        ],
        IntlKind::Relative { style, auto, fmt } => vec![
            ("locale", Some(loc)),
            ("style", some(WIDTHS[*style as usize])),
            ("numeric", some(if *auto { "auto" } else { "always" })),
            ("numberingSystem", some(fmt.digits.0)),
        ],
        IntlKind::List { kind, style } => vec![
            ("locale", Some(loc)),
            ("type", some(["conjunction", "disjunction", "unit"][*kind as usize])),
            ("style", some(WIDTHS[*style as usize])),
        ],
        IntlKind::Segmenter(k) => {
            vec![("locale", Some(loc)), ("granularity", some(["grapheme", "word", "sentence"][*k as usize]))]
        }
        IntlKind::Names(n) => n.describe(loc),
        _ => return Err(vm.incompatible("resolvedOptions", a.this)),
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
        vm.method(p, &("resolvedOptions", 0, if name == "DisplayNames" { names::resolved } else { resolved }));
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
                let zones;
                let list: Vec<&str> = match k.as_str() {
                    "calendar" => CALENDARS.to_vec(),
                    "collation" => vec!["phonebk"],
                    "currency" => vec!["CHF", "CZK", "EUR", "GBP", "JPY", "PLN", "UAH", "USD"],
                    "numberingSystem" => locale::entries(Table::Digits).map(|d| d.0).collect(),
                    "timeZone" => {
                        zones = crate::tz::names(false);
                        zones.iter().map(String::as_str).collect()
                    }
                    "unit" => UNITS.split_ascii_whitespace().collect(),
                    _ => return Err(vm.range_error(&format!("Invalid key : {k}"))),
                };
                let v = list.into_iter().map(|s| vm.string(s)).collect();
                Ok(vm.new_array(v).into())
            }),
        ],
    );
    let p = class(vm, intl, "Collator", I::CollatorProto, 0, |vm, a| {
        let mut t = resolve(vm, a.at(vm, 0), &["co", "kf", "kn"])?;
        let c = new_collator(vm, &mut t, a.at(vm, 1))?;
        make(vm, a, I::CollatorProto, t.full(), IntlKind::Collator(c))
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
        let mut t = resolve(vm, a.at(vm, 0), &["nu"])?;
        let o = options(vm, a.at(vm, 1))?;
        let f = NumberFormat::new(vm, &mut t, o)?;
        make_or_wrap(vm, a, I::NumberFormatProto, t.full(), IntlKind::Number(Box::new(f)))
    });
    vm.getters(p, &[("format", |vm, mut a| {
        a.this = unwrapped(vm, a.this, I::NumberFormatProto)?;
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
                Ok(to_parts(vm, p))
            }),
            ("formatRange", 2, |vm, a| {
                let p = number_range(vm, a)?;
                plain_text(vm, p)
            }),
            ("formatRangeToParts", 2, |vm, a| {
                let p = number_range(vm, a)?;
                Ok(tagged_parts(vm, "source", p))
            }),
        ],
    );

    let p = class(vm, intl, "DateTimeFormat", I::DateTimeFormatProto, 0, |vm, a| {
        let mut t = resolve(vm, a.at(vm, 0), &["ca", "hc", "nu"])?;
        let o = options(vm, a.at(vm, 1))?;
        let f = DateFormat::new(vm, &mut t, o, Need::Any, Need::Date)?;
        make_or_wrap(vm, a, I::DateTimeFormatProto, t.full(), IntlKind::Date(Box::new(f)))
    });
    vm.getters(p, &[("format", |vm, mut a| {
        a.this = unwrapped(vm, a.this, I::DateTimeFormatProto)?;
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
                Ok(to_parts(vm, p))
            }),
            ("formatRange", 2, |vm, a| {
                let p = date_range(vm, a)?;
                plain_text(vm, p)
            }),
            ("formatRangeToParts", 2, |vm, a| {
                let p = date_range(vm, a)?;
                Ok(tagged_parts(vm, "source", p))
            }),
        ],
    );

    let p = class(vm, intl, "PluralRules", I::PluralRulesProto, 0, |vm, a| {
        vm.need_new(&a, "Intl.PluralRules")?;
        let t = resolve(vm, a.at(vm, 0), &[])?;
        let o = options(vm, a.at(vm, 1))?;
        matcher(vm, o)?;
        let ordinal = choice(vm, o, "type", &["cardinal", "ordinal"])? == Some(1);
        let mut f = NumberFormat::plain(&t);
        f.notation = choice(vm, o, "notation", &NOTATIONS)?.unwrap_or(0);
        f.long = choice(vm, o, "compactDisplay", &["short", "long"])? == Some(1);
        f.rounding(vm, o, 0, if f.notation == 3 { 0 } else { 3 })?;
        make(vm, a, I::PluralRulesProto, t.base(), IntlKind::Plural { ordinal, fmt: Box::new(f) })
    });
    vm.methods(
        p,
        &[
            ("select", 1, |vm, a| {
                plural_of(vm, a, &Amount::new(0.0))?;
                let v = Amount::read(vm, a.at(vm, 0))?;
                let s = plural_of(vm, a, &v)?;
                Ok(vm.string(s))
            }),
            ("selectRange", 2, |vm, a| {
                plural_of(vm, a, &Amount::new(0.0))?;
                let (_, y) = amounts(vm, a)?;
                let s = plural_of(vm, a, &y)?;
                Ok(vm.string(s))
            }),
        ],
    );

    let p = class(vm, intl, "RelativeTimeFormat", I::RelativeTimeFormatProto, 0, |vm, a| {
        vm.need_new(&a, "Intl.RelativeTimeFormat")?;
        let mut t = resolve(vm, a.at(vm, 0), &["nu"])?;
        let o = options(vm, a.at(vm, 1))?;
        matcher(vm, o)?;
        let digits = digits_opt(vm, o, &mut t)?;
        let style = choice(vm, o, "style", &WIDTHS)?.unwrap_or(2);
        let auto = choice(vm, o, "numeric", &["always", "auto"])? == Some(1);
        let fmt = Box::new(NumberFormat { digits, ..NumberFormat::plain(&t) });
        make(vm, a, I::RelativeTimeFormatProto, t.full(), IntlKind::Relative { style, auto, fmt })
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
                let of = |p: Part| (REL_UNITS[u], p);
                let p = p.into_iter().map(of).map(|(u, p)| if p.0 == "literal" { (p, "") } else { (p, u) }).collect();
                Ok(tagged_parts(vm, "unit", p))
            }),
        ],
    );

    let p = class(vm, intl, "ListFormat", I::ListFormatProto, 0, |vm, a| {
        vm.need_new(&a, "Intl.ListFormat")?;
        let t = resolve(vm, a.at(vm, 0), &[])?;
        let o = strict_options(vm, a.at(vm, 1))?;
        matcher(vm, o)?;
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
                Ok(to_parts(vm, p))
            }),
        ],
    );

    names::init(vm, intl);

    let p = class(vm, intl, "Segmenter", I::SegmenterProto, 0, |vm, a| {
        vm.need_new(&a, "Intl.Segmenter")?;
        let t = resolve(vm, a.at(vm, 0), &[])?;
        let o = strict_options(vm, a.at(vm, 1))?;
        matcher(vm, o)?;
        let k = choice(vm, o, "granularity", &["grapheme", "word", "sentence"])?.unwrap_or(0);
        make(vm, a, I::SegmenterProto, t.base(), IntlKind::Segmenter(k))
    });
    vm.method(p, &("segment", 1, |vm, a| {
        let Some(IntlData { kind: IntlKind::Segmenter(k), .. }) = data(vm, a.this) else {
            return Err(vm.incompatible("Intl.Segmenter.prototype.segment", a.this));
        };
        let kind = IntlKind::Segments(*k);
        let s = vm.to_str(a.at(vm, 0))?;
        Ok(over_text(vm, I::SegmentsProto, kind, s.into()))
    }));
    let p = vm.proto(I::SegmentsProto, I::ObjectProto);
    vm.methods(
        p,
        &[
            ("containing", 1, |vm, a| {
                let Some(&IntlData { kind: IntlKind::Segments(k), bound: input, .. }) = data(vm, a.this) else {
                    return Err(vm.incompatible("%SegmentsPrototype%.containing", a.this));
                };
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
            }),
            ("@@iterator", 0, |vm, a| {
                let Some(&IntlData { kind: IntlKind::Segments(k), bound: input, .. }) = data(vm, a.this) else {
                    return Err(vm.incompatible("%SegmentsPrototype%[Symbol.iterator]", a.this));
                };
                Ok(over_text(vm, I::SegmentIteratorProto, IntlKind::SegmentIterator(k, 0), input))
            }),
        ],
    );
    let p = vm.proto(I::SegmentIteratorProto, I::IteratorProto);
    vm.tag(p, "Segmenter String Iterator");
    vm.method(p, &("next", 0, |vm, a| {
        let Some(&IntlData { kind: IntlKind::SegmentIterator(k, i), bound: input, .. }) = data(vm, a.this) else {
            return Err(vm.incompatible("%SegmentIteratorPrototype%.next", a.this));
        };
        let s = vm.to_js(input)?;
        if i >= s.len() {
            return Ok(vm.iter_result(Value::UNDEFINED, true));
        }
        let (v, end) = segment_data(vm, input, &s, i, k);
        if let Some(o) = a.this.as_obj()
            && let Kind::Intl(d) = &mut vm.heap.objs[o.0].kind
        {
            d.kind = IntlKind::SegmentIterator(k, end);
        }
        Ok(vm.iter_result(v, false))
    }));

    let p = class(vm, intl, "Locale", I::LocaleProto, 1, |vm, a| {
        vm.need_new(&a, "Intl.Locale")?;
        let v = a.at(vm, 0);
        if !v.is_string() && !v.is_object() {
            return Err(vm.type_error("First argument to Intl.Locale constructor can't be empty or missing"));
        }
        let mut t = read_tag(vm, v)?;
        let o = options(vm, a.at(vm, 1))?;
        let bad = |vm: &mut Vm, name: &str| vm.range_error(&format!("Incorrect locale information provided: {name}"));
        let parts: [(&str, fn(&str) -> bool); 3] =
            [("language", locale::is_language), ("script", locale::is_script), ("region", locale::is_region)];
        for (i, (name, ok)) in parts.into_iter().enumerate() {
            match text_opt(vm, o, name)? {
                Some(s) if !ok(&s) => return Err(bad(vm, name)),
                Some(s) => match i {
                    0 => t.lang = s.to_ascii_lowercase(),
                    1 => t.script = locale::title(&s),
                    _ => t.region = s.to_ascii_uppercase(),
                },
                None => {}
            }
        }
        if let Some(s) = text_opt(vm, o, "variants")? {
            t.variants = locale::variants(&s).ok_or_else(|| bad(vm, "variants"))?;
        }
        t.replace_old();
        let mut keys = [("ca", None), ("co", None), ("hc", None), ("kf", None), ("kn", None), ("nu", None)];
        keys[0].1 = type_opt(vm, o, "calendar")?;
        keys[1].1 = type_opt(vm, o, "collation")?;
        keys[2].1 = choice(vm, o, "hourCycle", &CYCLES)?.map(|i| CYCLES[i as usize].into());
        keys[3].1 = choice(vm, o, "caseFirst", &CASE_FIRST)?.map(|i| CASE_FIRST[i as usize].into());
        keys[4].1 = bool_opt(vm, o, "numeric")?.map(|b| b.to_string());
        keys[5].1 = type_opt(vm, o, "numberingSystem")?;
        for (k, v) in keys {
            if let Some(v) = v {
                t.set_key(k, &v);
            }
        }
        make(vm, a, I::LocaleProto, t.full(), IntlKind::Locale(t))
    });
    /// A new `Locale` with the language, script or region changed.
    fn other(vm: &mut Vm, a: Args, f: fn(&mut Tag)) -> JsResult {
        let Some(mut t) = locale_of(vm, a.this) else { return Err(vm.incompatible("Intl.Locale method", a.this)) };
        f(&mut t);
        let proto = vm.intr(I::LocaleProto);
        let full = t.full();
        Ok(vm.heap.new_obj(proto, Kind::Intl(Box::new(IntlData { kind: IntlKind::Locale(t), locale: full, bound: Value::EMPTY }))).into())
    }
    fn given(s: &str) -> Option<String> {
        (!s.is_empty()).then(|| s.into())
    }
    fn field(vm: &mut Vm, a: Args, f: fn(&Tag) -> Option<String>) -> JsResult {
        match locale_of(vm, a.this) {
            Some(t) => Ok(f(&t).map_or(Value::UNDEFINED, |s| vm.string(s))),
            None => Err(vm.incompatible("Intl.Locale getter", a.this)),
        }
    }
    vm.getters(
        p,
        &[
            ("baseName", |vm, a| field(vm, a, |t| Some(t.base()))),
            ("language", |vm, a| field(vm, a, |t| Some(t.lang.clone()))),
            ("script", |vm, a| field(vm, a, |t| given(&t.script))),
            ("region", |vm, a| field(vm, a, |t| given(&t.region))),
            ("variants", |vm, a| field(vm, a, |t| given(&t.variants.join("-")))),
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
    vm.method(p, &("maximize", 0, |vm, a| other(vm, a, Tag::maximize)));
    vm.method(p, &("minimize", 0, |vm, a| other(vm, a, Tag::minimize)));
}
