//! `Date`.

use super::*;
use crate::string::View;
use crate::tz::{Zone, civil_from_days, days_from_civil};
use std::rc::Rc;

pub(crate) const DAY: f64 = 86_400_000.0;
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Składowe daty; miesiąc 0..11, dzień tygodnia od niedzieli.
#[derive(Clone, Copy, Default)]
pub(crate) struct Parts {
    pub y: i64,
    pub mo: i64,
    pub d: i64,
    pub h: i64,
    pub mi: i64,
    pub s: i64,
    pub ms: i64,
    pub wd: i64,
}
pub(crate) fn parts(t: f64) -> Parts {
    let days = (t / DAY).floor();
    let r = (t - days * DAY) as i64;
    let days = days as i64;
    let (y, m, d) = civil_from_days(days);
    Parts {
        y,
        mo: m - 1,
        d,
        h: r / 3_600_000,
        mi: r / 60_000 % 60,
        s: r / 1000 % 60,
        ms: r % 1000,
        wd: (days + 4).rem_euclid(7),
    }
}
fn make_time(h: f64, m: f64, s: f64, ms: f64) -> f64 {
    if ![h, m, s, ms].iter().all(|x| x.is_finite()) {
        return f64::NAN;
    }
    h.trunc() * 3_600_000.0 + m.trunc() * 60_000.0 + s.trunc() * 1000.0 + ms.trunc()
}
fn make_day(y: f64, m: f64, d: f64) -> f64 {
    if ![y, m, d].iter().all(|x| x.is_finite()) || y.abs() > 400_000.0 || m.abs() > 5_000_000.0 {
        return f64::NAN;
    }
    days_from_civil(y as i64, m as i64 + 1, 1) as f64 + d.trunc() - 1.0
}
fn make_date(day: f64, time: f64) -> f64 {
    let t = day * DAY + time;
    if t.is_finite() { t } else { f64::NAN }
}
pub(crate) fn time_clip(t: f64) -> f64 {
    if t.abs() <= 8.64e15 { t.trunc() + 0.0 } else { f64::NAN }
}
pub(crate) fn now() -> f64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_millis() as f64,
        Err(e) => -(e.duration().as_millis() as f64),
    }
}

impl Vm {
    pub(crate) fn zone(&mut self) -> Rc<Zone> {
        self.tz.get_or_insert_with(|| Rc::new(Zone::local())).clone()
    }
    fn local(&mut self, t: f64) -> f64 {
        t + self.zone().offset(t)
    }
    fn utc(&mut self, t: f64) -> f64 {
        if !t.is_finite() || t.abs() > 8.65e15 { f64::NAN } else { self.zone().to_utc(t) }
    }
}

macro_rules! getters {
    ($($name:literal $utc:literal $f:expr),* $(,)?) => {
        [$(($name, 0, (|vm, a| {
            let t = this_time(vm, a)?;
            if t.is_nan() {
                return Ok(Value::num(t));
            }
            let t = if $utc { t } else { vm.local(t) };
            let f: fn(Parts) -> i64 = $f;
            Ok(Value::num(f(parts(t)) as f64))
        }) as NativeFn)),*]
    };
}
macro_rules! setters {
    ($($name:literal $len:literal $first:literal $utc:literal),* $(,)?) => {
        [$(($name, $len, (|vm, a| set_fields(vm, a, $first, $len, $utc)) as NativeFn)),*]
    };
}

pub(crate) fn init(vm: &mut Vm) {
    let p = vm.proto(I::DateProto, I::ObjectProto);
    let c = vm.ctor("Date", 7, construct, p);
    vm.methods(
        c,
        &[
            ("now", 0, |_, _| Ok(Value::num(now()))),
            ("parse", 1, |vm, a| {
                let s = vm.to_js(a.at(vm, 0))?;
                Ok(Value::num(parse(vm, s.view())))
            }),
            ("UTC", 7, |vm, a| {
                let t = from_args(vm, a)?;
                Ok(Value::num(time_clip(t)))
            }),
        ],
    );
    vm.methods(
        p,
        &[
            ("toString", 0, |vm, a| text(vm, a, true, true)),
            ("toDateString", 0, |vm, a| text(vm, a, true, false)),
            ("toTimeString", 0, |vm, a| text(vm, a, false, true)),
            ("toISOString", 0, |vm, a| {
                let t = this_time(vm, a)?;
                if t.is_nan() {
                    return Err(vm.range_error("Invalid time value"));
                }
                Ok(vm.string(iso(t)))
            }),
            ("getTime", 0, |vm, a| Ok(Value::num(this_time(vm, a)?))),
            ("valueOf", 0, |vm, a| Ok(Value::num(this_time(vm, a)?))),
            ("getTimezoneOffset", 0, |vm, a| {
                let t = this_time(vm, a)?;
                Ok(Value::num(if t.is_nan() { t } else { (t - vm.local(t)) / 60_000.0 }))
            }),
            ("setTime", 1, |vm, a| {
                this_time(vm, a)?;
                let t = vm.to_number(a.at(vm, 0))?;
                store(vm, a, time_clip(t))
            }),
            ("getYear", 0, |vm, a| {
                let t = this_time(vm, a)?;
                Ok(Value::num(if t.is_nan() { t } else { (parts(vm.local(t)).y - 1900) as f64 }))
            }),
            ("setYear", 1, |vm, a| {
                let t = this_time(vm, a)?;
                let y = vm.to_number(a.at(vm, 0))?;
                if y.is_nan() {
                    return store(vm, a, y);
                }
                let l = if t.is_nan() { 0.0 } else { vm.local(t) };
                let p = parts(l);
                let day = make_day(full_year(y), p.mo as f64, p.d as f64);
                let t = vm.utc(make_date(day, l.rem_euclid(DAY)));
                store(vm, a, time_clip(t))
            }),
            ("toJSON", 1, |vm, a| {
                let o = vm.to_object(a.this)?;
                let v = vm.to_primitive(o.into(), crate::ops::Hint::Number)?;
                if v.as_num().is_some_and(|f| !f.is_finite()) {
                    return Ok(Value::NULL);
                }
                let k = vm.key("toISOString");
                let f = vm.get(o, k)?;
                vm.call(f, o.into(), &[])
            }),
            ("toLocaleString", 0, |vm, a| {
                let t = this_time(vm, a)?;
                intl::format_date(vm, t, a.at(vm, 0), a.at(vm, 1), intl::Need::Any)
            }),
            ("toLocaleDateString", 0, |vm, a| {
                let t = this_time(vm, a)?;
                intl::format_date(vm, t, a.at(vm, 0), a.at(vm, 1), intl::Need::Date)
            }),
            ("toLocaleTimeString", 0, |vm, a| {
                let t = this_time(vm, a)?;
                intl::format_date(vm, t, a.at(vm, 0), a.at(vm, 1), intl::Need::Time)
            }),
            ("@@toPrimitive", 1, |vm, a| {
                let Some(o) = a.this.as_obj() else {
                    return Err(vm.incompatible("Date.prototype [ @@toPrimitive ]", a.this));
                };
                let h = a.at(vm, 0);
                let h = h.as_str().map(|s| vm.text(s)).unwrap_or_default();
                match h.as_str() {
                    "default" | "string" => vm.ordinary_to_primitive(o, true),
                    "number" => vm.ordinary_to_primitive(o, false),
                    _ => Err(vm.type_error(&format!("Invalid hint: {h}"))),
                }
            }),
        ],
    );
    let f = vm.method(p, &("toUTCString", 0, |vm, a| {
        let t = this_time(vm, a)?;
        if t.is_nan() {
            return Ok(vm.string("Invalid Date"));
        }
        let p = parts(t);
        let (wd, mo) = (DAYS[p.wd as usize], MONTHS[p.mo as usize]);
        Ok(vm.string(format!("{wd}, {:02} {mo} {} {:02}:{:02}:{:02} GMT", p.d, year(p.y), p.h, p.mi, p.s)))
    }));
    let k = vm.heap.key("toGMTString");
    vm.heap.add_prop(p, k, f.into(), WC);
    vm.methods(
        p,
        &getters![
            "getDate" false |p| p.d, "getDay" false |p| p.wd, "getFullYear" false |p| p.y,
            "getHours" false |p| p.h, "getMilliseconds" false |p| p.ms, "getMinutes" false |p| p.mi,
            "getMonth" false |p| p.mo, "getSeconds" false |p| p.s,
            "getUTCDate" true |p| p.d, "getUTCDay" true |p| p.wd, "getUTCFullYear" true |p| p.y,
            "getUTCHours" true |p| p.h, "getUTCMilliseconds" true |p| p.ms, "getUTCMinutes" true |p| p.mi,
            "getUTCMonth" true |p| p.mo, "getUTCSeconds" true |p| p.s,
        ],
    );
    // Numer pierwszego pola: 0 rok, 1 miesiąc, ... 6 milisekundy.
    vm.methods(
        p,
        &setters![
            "setFullYear" 3 0 false, "setMonth" 2 1 false, "setDate" 1 2 false, "setHours" 4 3 false,
            "setMinutes" 3 4 false, "setSeconds" 2 5 false, "setMilliseconds" 1 6 false,
            "setUTCFullYear" 3 0 true, "setUTCMonth" 2 1 true, "setUTCDate" 1 2 true, "setUTCHours" 4 3 true,
            "setUTCMinutes" 3 4 true, "setUTCSeconds" 2 5 true, "setUTCMilliseconds" 1 6 true,
        ],
    );
}

fn this_time(vm: &mut Vm, a: Args) -> JsResult<f64> {
    match a.this.as_obj().map(|o| &vm.heap.objs[o.0].kind) {
        Some(Kind::Date(t)) => Ok(*t),
        _ => Err(vm.type_error("this is not a Date object.")),
    }
}
fn store(vm: &mut Vm, a: Args, t: f64) -> JsResult {
    if let Some(o) = a.this.as_obj()
        && let Kind::Date(x) = &mut vm.heap.objs[o.0].kind
    {
        *x = t;
    }
    Ok(Value::num(t))
}
fn full_year(y: f64) -> f64 {
    let i = y.trunc();
    if (0.0..=99.0).contains(&i) { 1900.0 + i } else { y }
}
fn from_args(vm: &mut Vm, a: Args) -> JsResult<f64> {
    let mut f = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    for (i, x) in f.iter_mut().enumerate().take(a.len().max(1)) {
        *x = vm.to_number(a.at(vm, i))?;
    }
    Ok(make_date(make_day(full_year(f[0]), f[1], f[2]), make_time(f[3], f[4], f[5], f[6])))
}
fn construct(vm: &mut Vm, a: Args) -> JsResult {
    if !a.is_new() {
        let s = to_text(vm, now(), true, true);
        return Ok(vm.string(s));
    }
    let t = match a.len() {
        0 => now(),
        1 => {
            let v = a.at(vm, 0);
            if let Some(Kind::Date(t)) = v.as_obj().map(|o| &vm.heap.objs[o.0].kind) {
                *t
            } else {
                let p = vm.to_primitive(v, crate::ops::Hint::Default)?;
                match p.as_str() {
                    Some(s) => {
                        let s = vm.heap.str(s);
                        parse(vm, s.view())
                    }
                    None => time_clip(vm.to_number(p)?),
                }
            }
        }
        _ => {
            let t = from_args(vm, a)?;
            time_clip(vm.utc(t))
        }
    };
    let p = vm.proto_from_ctor(a.new_target, I::DateProto)?;
    Ok(vm.heap.new_obj(p, Kind::Date(t)).into())
}
fn set_fields(vm: &mut Vm, a: Args, first: usize, count: usize, utc: bool) -> JsResult {
    let t = this_time(vm, a)?;
    let mut args = [None; 4];
    for (i, x) in args.iter_mut().enumerate().take(count.min(a.len().max(1))) {
        *x = Some(vm.to_number(a.at(vm, i))?);
    }
    let l = match t.is_nan() {
        true if first == 0 => 0.0,
        true => return Ok(Value::num(t)),
        false if utc => t,
        false => vm.local(t),
    };
    let p = parts(l);
    let mut f = [p.y as f64, p.mo as f64, p.d as f64, p.h as f64, p.mi as f64, p.s as f64, p.ms as f64];
    for (i, x) in args.into_iter().enumerate() {
        if let Some(x) = x {
            f[first + i] = x;
        }
    }
    let r = make_date(make_day(f[0], f[1], f[2]), make_time(f[3], f[4], f[5], f[6]));
    let r = if utc { r } else { vm.utc(r) };
    store(vm, a, time_clip(r))
}

fn year(y: i64) -> String {
    if y < 0 { format!("-{:04}", -y) } else { format!("{y:04}") }
}
fn iso(t: f64) -> String {
    let p = parts(t);
    let y = match p.y {
        0..=9999 => format!("{:04}", p.y),
        y if y < 0 => format!("-{:06}", -y),
        y => format!("+{y:06}"),
    };
    format!("{y}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", p.mo + 1, p.d, p.h, p.mi, p.s, p.ms)
}
fn text(vm: &mut Vm, a: Args, date: bool, time: bool) -> JsResult {
    let t = this_time(vm, a)?;
    let s = to_text(vm, t, date, time);
    Ok(vm.string(s))
}
pub(crate) fn to_text(vm: &mut Vm, t: f64, date: bool, time: bool) -> String {
    if t.is_nan() {
        return "Invalid Date".into();
    }
    let zone = vm.zone();
    let off = zone.offset(t);
    let p = parts(t + off);
    let mut out = Vec::new();
    if date {
        out.push(format!("{} {} {:02} {}", DAYS[p.wd as usize], MONTHS[p.mo as usize], p.d, year(p.y)));
    }
    if time {
        let m = (off / 60_000.0) as i64;
        let sign = if m < 0 { '-' } else { '+' };
        let m = m.abs();
        let name = zone_name(zone.label(t).0);
        out.push(format!("{:02}:{:02}:{:02} GMT{sign}{:02}{:02} ({name})", p.h, p.mi, p.s, m / 60, m % 60));
    }
    out.join(" ")
}
/// Pełna angielska nazwa czasu dla najczęstszych skrótów.
pub(crate) fn zone_name(abbr: &str) -> String {
    match abbr {
        "UTC" => "Coordinated Universal Time",
        "GMT" => "Greenwich Mean Time",
        "BST" => "British Summer Time",
        "WET" => "Western European Standard Time",
        "WEST" => "Western European Summer Time",
        "CET" => "Central European Standard Time",
        "CEST" => "Central European Summer Time",
        "EET" => "Eastern European Standard Time",
        "EEST" => "Eastern European Summer Time",
        "MSK" => "Moscow Standard Time",
        "EST" => "Eastern Standard Time",
        "EDT" => "Eastern Daylight Time",
        "CST" => "Central Standard Time",
        "CDT" => "Central Daylight Time",
        "MST" => "Mountain Standard Time",
        "MDT" => "Mountain Daylight Time",
        "PST" => "Pacific Standard Time",
        "PDT" => "Pacific Daylight Time",
        "JST" => "Japan Standard Time",
        a if a.starts_with(['+', '-']) => return format!("GMT{a}"),
        a => a,
    }
    .into()
}

// ----- odczyt tekstu -----

fn parse(vm: &mut Vm, s: View) -> f64 {
    let (a, b) = crate::string::trim(s, true, true);
    let b: Vec<u8> = s.slice(a, b).iter().map(|c| u8::try_from(c).unwrap_or(b'?')).collect();
    if b.starts_with(b"-000000") {
        return f64::NAN;
    }
    let (t, local) = match parse_iso(&b).or_else(|| parse_loose(&b)) {
        Some(x) => x,
        None => return f64::NAN,
    };
    time_clip(if local { vm.utc(t) } else { t })
}
struct Scan<'a>(&'a [u8]);
impl Scan<'_> {
    fn eat(&mut self, c: u8) -> bool {
        let ok = self.0.first() == Some(&c);
        if ok {
            self.0 = &self.0[1..];
        }
        ok
    }
    /// Dokładnie `n` cyfr.
    fn fixed(&mut self, n: usize) -> Option<f64> {
        let d = self.0.get(..n)?;
        if !d.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.0 = &self.0[n..];
        Some(d.iter().fold(0.0, |a, c| a * 10.0 + (c - 48) as f64))
    }
}
/// Format ECMAScript; drugi wynik mówi, czy to czas lokalny.
fn parse_iso(b: &[u8]) -> Option<(f64, bool)> {
    let mut s = Scan(b);
    let y = match b.first()? {
        b'+' | b'-' => {
            let neg = b[0] == b'-';
            s.0 = &b[1..];
            let y = s.fixed(6)?;
            if neg && y == 0.0 {
                return None;
            }
            if neg { -y } else { y }
        }
        _ => s.fixed(4)?,
    };
    let (mut mo, mut d) = (1.0, 1.0);
    if s.eat(b'-') {
        mo = s.fixed(2)?;
        if s.eat(b'-') {
            d = s.fixed(2)?;
        }
    }
    let last = make_day(y, mo, 0.0) - make_day(y, mo - 1.0, 0.0);
    if !(1.0..=12.0).contains(&mo) || !(1.0..=last).contains(&d) {
        return None;
    }
    let day = make_day(y, mo - 1.0, d);
    if s.0.is_empty() {
        return Some((make_date(day, 0.0), false));
    }
    if !s.eat(b'T') && !s.eat(b't') && !s.eat(b' ') {
        return None;
    }
    let h = s.fixed(2)?;
    s.eat(b':').then_some(())?;
    let mi = s.fixed(2)?;
    let (mut sec, mut ms) = (0.0, 0.0);
    if s.eat(b':') {
        sec = s.fixed(2)?;
        if s.eat(b'.') || s.eat(b',') {
            let n = s.0.iter().take_while(|c| c.is_ascii_digit()).count();
            if n == 0 {
                return None;
            }
            ms = s.0[..n.min(3)].iter().fold(0.0, |a, c| a * 10.0 + (c - 48) as f64) * [1.0, 100.0, 10.0, 1.0][n.min(3)];
            s.0 = &s.0[n..];
        }
    }
    if h > 24.0 || mi > 59.0 || sec > 59.0 || h == 24.0 && (mi, sec, ms) != (0.0, 0.0, 0.0) {
        return None;
    }
    let t = make_date(day, make_time(h, mi, sec, ms));
    if s.0.is_empty() {
        return Some((t, true));
    }
    if s.eat(b'Z') || s.eat(b'z') {
        return s.0.is_empty().then_some((t, false));
    }
    let neg = s.eat(b'-');
    if !neg {
        s.eat(b'+').then_some(())?;
    }
    let oh = s.fixed(2)?;
    s.eat(b':');
    let om = s.fixed(2)?;
    if !s.0.is_empty() || oh > 23.0 || om > 59.0 {
        return None;
    }
    let off = (oh * 60.0 + om) * 60_000.0;
    Some((if neg { t + off } else { t - off }, false))
}
/// Pozostałe zapisy, które przeglądarki rozumieją: `Mar 1, 2022 10:00 GMT+0100`,
/// `1 March 2022`, `3/1/2022`, `2022/03/01`.
fn parse_loose(b: &[u8]) -> Option<(f64, bool)> {
    let mut i = 0;
    let (mut nums, mut time, mut month) = (Vec::<(f64, usize)>::new(), Vec::<f64>::new(), None);
    let (mut off, mut pm, mut ms) = (None, None, 0.0);
    let mut word_after_number = false;
    while i < b.len() {
        let c = b[i];
        if c == b'(' {
            let mut depth = 0;
            while i < b.len() {
                depth += (b[i] == b'(') as i32 - (b[i] == b')') as i32;
                i += 1;
                if depth == 0 {
                    break;
                }
            }
            continue;
        }
        if c.is_ascii_digit() {
            let n = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
            if n > 9 {
                return None;
            }
            let v = b[i..i + n].iter().fold(0.0, |a, c| a * 10.0 + (c - 48) as f64);
            i += n;
            let next = b.get(i).copied().unwrap_or(0);
            if next == b':' || !time.is_empty() && b.get(i.wrapping_sub(n + 1)) == Some(&b':') {
                time.push(v);
                i += (next == b':') as usize;
                if next == b'.' {
                    let n = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
                    ms = b[i + 1..].iter().take(n.min(3)).fold(0.0, |a, c| a * 10.0 + (c - 48) as f64);
                    ms *= [0.0, 100.0, 10.0, 1.0][n.min(3)];
                    i += 1 + n;
                }
            } else {
                nums.push((v, n));
            }
            continue;
        }
        if (c == b'+' || c == b'-') && (!time.is_empty() || off.is_some()) {
            let digits: Vec<f64> =
                b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).map(|c| (c - 48) as f64).collect();
            i += 1 + digits.len();
            let mut m = match digits[..] {
                [h] => h * 60.0,
                [a, b] => (a * 10.0 + b) * 60.0,
                [a, b, c] => a * 60.0 + b * 10.0 + c,
                [a, b, c, d] => (a * 10.0 + b) * 60.0 + c * 10.0 + d,
                _ => return None,
            };
            if digits.len() <= 2 && b.get(i) == Some(&b':') {
                let mut s = Scan(&b[i + 1..]);
                m += s.fixed(2)?;
                i += 3;
            }
            off = Some(if c == b'-' { -m } else { m });
            continue;
        }
        if c.is_ascii_alphabetic() {
            let n = b[i..].iter().take_while(|c| c.is_ascii_alphabetic()).count();
            let w = b[i..i + n].to_ascii_lowercase();
            i += n;
            let w = std::str::from_utf8(&w).unwrap_or("");
            let zone = match w {
                "gmt" | "utc" | "ut" | "z" => Some(0.0),
                "est" => Some(-300.0),
                "edt" => Some(-240.0),
                "cst" => Some(-360.0),
                "cdt" => Some(-300.0),
                "mst" => Some(-420.0),
                "mdt" => Some(-360.0),
                "pst" => Some(-480.0),
                "pdt" => Some(-420.0),
                _ => None,
            };
            if let Some(z) = zone {
                off = Some(z);
            } else if w == "am" || w == "pm" {
                pm = Some(w == "pm");
            } else if let Some(m) = MONTHS.iter().position(|m| w.len() >= 3 && w.starts_with(&m.to_ascii_lowercase())) {
                month = Some(m as f64);
            } else if w == "t" && !nums.is_empty() || DAYS.iter().any(|d| w.starts_with(&d.to_ascii_lowercase())) {
            } else {
                word_after_number |= !nums.is_empty();
            }
            continue;
        }
        i += 1;
    }
    if word_after_number || time.len() > 3 {
        return None;
    }
    let short = |y: (f64, usize)| match y {
        (v, n) if n <= 2 && v < 50.0 => v + 2000.0,
        (v, n) if n <= 2 => v + 1900.0,
        (v, _) => v,
    };
    let (y, m, d) = match (month, &nums[..]) {
        (Some(m), [d]) if d.0 <= 31.0 => (2001.0, m, d.0),
        (Some(m), [y]) => (y.0, m, 1.0),
        (Some(m), [a, b]) => {
            if a.0 > 31.0 || a.1 > 2 { (a.0, m, b.0) } else { (short(*b), m, a.0) }
        }
        (None, [m, d]) if m.1 <= 2 => (2001.0, m.0 - 1.0, d.0),
        (None, [y, m]) => (y.0, m.0 - 1.0, 1.0),
        (None, [a, b, c]) => {
            if a.0 > 31.0 || a.1 > 2 { (a.0, b.0 - 1.0, c.0) } else { (short(*c), a.0 - 1.0, b.0) }
        }
        _ => return None,
    };
    let at = |i: usize| time.get(i).copied().unwrap_or(0.0);
    let mut h = at(0);
    if let Some(pm) = pm {
        if !(1.0..=12.0).contains(&h) {
            return None;
        }
        h = h % 12.0 + if pm { 12.0 } else { 0.0 };
    }
    if !(0.0..12.0).contains(&m) || !(1.0..=31.0).contains(&d) || h > 24.0 || at(1) > 59.0 || at(2) > 59.0 {
        return None;
    }
    let t = make_date(make_day(y, m, d), make_time(h, at(1), at(2), ms));
    Some(match off {
        Some(o) => (t - o * 60_000.0, false),
        None => (t, true),
    })
}
