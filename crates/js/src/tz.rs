//! Time zones: reading TZif files and the POSIX rules at their end.
//!
//! On Linux the data come from `/usr/share/zoneinfo`. Where there are none (Windows) the host can give them with
//! [`crate::Vm::set_time_zone`]; without them local time is UTC.

#[derive(Clone, Debug, PartialEq)]
struct Kind {
    offset: i32,
    dst: bool,
    abbr: String,
}
#[derive(Clone, Copy, Debug)]
enum Day {
    /// Month, week (5 is the last one), day of the week.
    Month(i64, i64, i64),
    /// Number of the day, 1..365, without February 29.
    Julian(i64),
    Zero(i64),
}
#[derive(Clone, Debug)]
struct Rule {
    std: Kind,
    dst: Option<(Kind, (Day, i64), (Day, i64))>,
}
#[derive(Debug)]
pub struct Zone {
    pub name: String,
    /// The moment of a change (seconds of UTC) and the kind of time that begins then.
    trans: Vec<(i64, usize)>,
    kinds: Vec<Kind>,
    rule: Option<Rule>,
}

pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y + (m - 1).div_euclid(12);
    let m = (m - 1).rem_euclid(12) + 1;
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}
/// Year, month 1..12 and day.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, doy - (153 * mp + 2) / 5 + 1)
}
fn leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

impl Day {
    /// The day since 1970-01-01 in the year `y`.
    fn at(self, y: i64) -> i64 {
        let jan = days_from_civil(y, 1, 1);
        match self {
            Day::Julian(n) => jan + n - 1 + (leap(y) && n >= 60) as i64,
            Day::Zero(n) => jan + n,
            Day::Month(m, w, d) => {
                let first = days_from_civil(y, m, 1);
                let shift = (d - (first + 4).rem_euclid(7)).rem_euclid(7);
                let mut day = first + shift + (w - 1) * 7;
                if day >= days_from_civil(y, m + 1, 1) {
                    day -= 7;
                }
                day
            }
        }
    }
}

struct Posix<'a>(&'a [u8]);
impl Posix<'_> {
    fn eat(&mut self, c: u8) -> bool {
        let ok = self.0.first() == Some(&c);
        if ok {
            self.0 = &self.0[1..];
        }
        ok
    }
    fn name(&mut self) -> Option<String> {
        let quoted = self.eat(b'<');
        let end = |c: &u8| if quoted { *c == b'>' } else { !c.is_ascii_alphabetic() };
        let n = self.0.iter().position(end).unwrap_or(self.0.len());
        let s = String::from_utf8(self.0[..n].to_vec()).ok()?;
        self.0 = &self.0[n..];
        if quoted {
            self.eat(b'>');
        }
        (!s.is_empty()).then_some(s)
    }
    fn num(&mut self) -> Option<i64> {
        let n = self.0.iter().take_while(|c| c.is_ascii_digit()).count().min(6);
        let r = std::str::from_utf8(&self.0[..n]).ok()?.parse().ok();
        self.0 = &self.0[n..];
        r
    }
    fn time(&mut self) -> Option<i64> {
        let neg = self.eat(b'-');
        self.eat(b'+');
        let mut t = self.num()? * 3600;
        if self.eat(b':') {
            t += self.num()? * 60;
            if self.eat(b':') {
                t += self.num()?;
            }
        }
        Some(if neg { -t } else { t })
    }
    fn day(&mut self) -> Option<(Day, i64)> {
        self.eat(b',').then_some(())?;
        let d = if self.eat(b'M') {
            let m = self.num()?;
            self.eat(b'.');
            let w = self.num()?;
            self.eat(b'.');
            let d = self.num()?;
            if !(1..=12).contains(&m) || !(1..=5).contains(&w) || d > 6 {
                return None;
            }
            Day::Month(m, w, d)
        } else if self.eat(b'J') {
            Day::Julian(self.num()?.min(365))
        } else {
            Day::Zero(self.num()?.min(365))
        };
        Some((d, if self.eat(b'/') { self.time()? } else { 7200 }))
    }
    fn rule(mut self) -> Option<Rule> {
        let abbr = self.name()?;
        let std = -self.time()?;
        let kind = |offset: i64, dst, abbr| Kind { offset: offset.clamp(-90000, 90000) as i32, dst, abbr };
        let base = kind(std, false, abbr);
        if self.0.is_empty() {
            return Some(Rule { std: base, dst: None });
        }
        let abbr = self.name()?;
        let off = if self.0.first() == Some(&b',') { std + 3600 } else { -self.time()? };
        let (from, to) = (self.day()?, self.day()?);
        Some(Rule { std: base, dst: Some((kind(off, true, abbr), from, to)) })
    }
}
impl Rule {
    fn at(&self, t: i64) -> &Kind {
        let Some((dst, from, to)) = &self.dst else { return &self.std };
        let (y, _, _) = civil_from_days((t + self.std.offset as i64).div_euclid(86400));
        let a = from.0.at(y) * 86400 + from.1 - self.std.offset as i64;
        let b = to.0.at(y) * 86400 + to.1 - dst.offset as i64;
        let summer = if a < b { a <= t && t < b } else { !(b <= t && t < a) };
        if summer { dst } else { &self.std }
    }
}

/// Names of the zones that the system knows, sorted; `old` adds the other names of the same zones.
pub fn names(old: bool) -> Vec<String> {
    let data = std::fs::read_to_string("/usr/share/zoneinfo/tzdata.zi").unwrap_or_default();
    // `Z name rules…` and `L target name`.
    let mut out: Vec<String> = data
        .lines()
        // The names of UTC, which goes in on its own.
        .filter(|l| old || !["Z Etc/UTC ", "Z Etc/GMT "].iter().any(|z| l.starts_with(z)))
        .filter_map(|l| match l.split_once(' ')? {
            ("Z", l) => l.split(' ').next(),
            ("L", l) if old => l.split(' ').nth(1),
            _ => None,
        })
        .map(String::from)
        .collect();
    out.push("UTC".into());
    out.sort();
    out.dedup();
    out
}
impl Zone {
    pub fn utc() -> Zone {
        Zone {
            name: "UTC".into(),
            trans: Vec::new(),
            kinds: vec![Kind { offset: 0, dst: false, abbr: "UTC".into() }],
            rule: None,
        }
    }
    /// A constant offset in minutes, for example for `+02:00`.
    pub fn fixed(name: String, minutes: i32) -> Zone {
        let kinds = vec![Kind { offset: minutes * 60, dst: false, abbr: name.clone() }];
        Zone { name, trans: Vec::new(), kinds, rule: None }
    }
    pub fn parse(name: &str, data: &[u8]) -> Option<Zone> {
        let counts = |at: usize| -> Option<[usize; 6]> {
            let h = data.get(at..at + 44)?;
            if !h.starts_with(b"TZif") {
                return None;
            }
            let n = |i: usize| u32::from_be_bytes([h[20 + i * 4], h[21 + i * 4], h[22 + i * 4], h[23 + i * 4]]) as usize;
            let c = [n(0), n(1), n(2), n(3), n(4), n(5)];
            c.iter().all(|&x| x < 1 << 20).then_some(c)
        };
        let size = |c: [usize; 6], w: usize| c[3] * (w + 1) + c[4] * 6 + c[5] + c[2] * (w + 4) + c[1] + c[0];
        let mut at = 0;
        let mut c = counts(0)?;
        let mut w = 4;
        if data[4] >= b'2' {
            at = 44 + size(c, 4);
            c = counts(at)?;
            w = 8;
        }
        let [_, _, _, timecnt, typecnt, charcnt] = c;
        let body = data.get(at + 44..at + 44 + size(c, w))?;
        let times = |i: usize| -> i64 {
            let b = &body[i * w..i * w + w];
            let neg = b[0] & 128 != 0;
            b.iter().fold(if neg { -1 } else { 0 }, |a, &x| a << 8 | x as i64)
        };
        let idx = &body[timecnt * w..];
        let types = &idx[timecnt..];
        let chars = &types[typecnt * 6..typecnt * 6 + charcnt];
        let kinds: Vec<Kind> = (0..typecnt)
            .map(|i| {
                let t = &types[i * 6..i * 6 + 6];
                let a = chars.get(t[5] as usize..).unwrap_or(&[]);
                let n = a.iter().position(|&c| c == 0).unwrap_or(a.len());
                Kind {
                    offset: i32::from_be_bytes([t[0], t[1], t[2], t[3]]).clamp(-90000, 90000),
                    dst: t[4] != 0,
                    abbr: String::from_utf8_lossy(&a[..n]).into_owned(),
                }
            })
            .collect();
        if kinds.is_empty() {
            return None;
        }
        let trans = (0..timecnt).map(|i| (times(i), (idx[i] as usize).min(kinds.len() - 1))).collect();
        let foot = data.get(at + 44 + size(c, w)..).unwrap_or(&[]);
        let foot = foot.strip_prefix(b"\n").unwrap_or(foot);
        let n = foot.iter().position(|&c| c == b'\n').unwrap_or(foot.len());
        let rule = if w == 8 { Posix(&foot[..n]).rule() } else { None };
        Some(Zone { name: name.into(), trans, kinds, rule })
    }
    /// The zone with an IANA name, from the data of the system.
    pub fn load(name: &str) -> Option<Zone> {
        let ok = |c: char| c.is_ascii_alphanumeric() || "_+-/".contains(c);
        if name.is_empty() || name.len() > 64 || !name.chars().all(ok) || name.starts_with('/') {
            return None;
        }
        let data = std::fs::read(std::path::Path::new("/usr/share/zoneinfo").join(name)).ok()?;
        Zone::parse(name, &data)
    }
    /// The zone set in the system.
    pub fn local() -> Zone {
        if let Ok(tz) = std::env::var("TZ")
            && let Some(z) = Zone::load(tz.trim_start_matches(':'))
        {
            return z;
        }
        let link = std::fs::read_link("/etc/localtime").ok();
        let name = link.as_ref().and_then(|l| l.to_str()).and_then(|l| l.split_once("zoneinfo/")).map(|x| x.1);
        if let Some(z) = name.and_then(Zone::load) {
            return z;
        }
        std::fs::read("/etc/localtime").ok().and_then(|d| Zone::parse("UTC", &d)).unwrap_or_else(Zone::utc)
    }
    fn kind(&self, t: i64) -> &Kind {
        let i = self.trans.partition_point(|x| x.0 <= t);
        if i == self.trans.len()
            && let Some(r) = &self.rule
        {
            return r.at(t);
        }
        match i {
            0 => self.kinds.iter().find(|k| !k.dst).unwrap_or(&self.kinds[0]),
            i => &self.kinds[self.trans[i - 1].1],
        }
    }
    /// Offset from UTC in milliseconds at the moment `t` (ms).
    pub fn offset(&self, t: f64) -> f64 {
        self.kind((t / 1000.0).floor() as i64).offset as f64 * 1000.0
    }
    /// The short name and whether it is summer time.
    pub fn label(&self, t: f64) -> (&str, bool) {
        let k = self.kind((t / 1000.0).floor() as i64);
        (&k.abbr, k.dst)
    }
    /// Local time (ms) to UTC. Of an hour that comes twice the earlier one counts, and one that doesn't exist counts
    /// by the time before the change.
    pub fn to_utc(&self, local: f64) -> f64 {
        const DAY: f64 = 86_400_000.0;
        let before = self.offset(local - DAY);
        for o in [before, self.offset(local + DAY)] {
            if self.offset(local - o) == o {
                return local - o;
            }
        }
        local - before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reguly_posix() {
        let rule = Posix(b"CET-1CEST,M3.5.0,M10.5.0/3").rule();
        let z = Zone { name: "x".into(), trans: Vec::new(), kinds: Zone::utc().kinds, rule };
        let at = |y, m, d, h: i64| (days_from_civil(y, m, d) * 86400 + h * 3600) as f64 * 1000.0;
        assert_eq!(z.offset(at(2030, 3, 31, 0)), 3_600_000.0);
        assert_eq!(z.offset(at(2030, 3, 31, 1)), 7_200_000.0);
        assert_eq!(z.offset(at(2030, 10, 27, 0)), 7_200_000.0);
        assert_eq!(z.offset(at(2030, 10, 27, 1)), 3_600_000.0);
        assert_eq!(z.to_utc(at(2030, 3, 31, 2)), at(2030, 3, 31, 1));
        assert_eq!(z.to_utc(at(2030, 10, 27, 2)), at(2030, 10, 27, 0));
        assert_eq!(civil_from_days(days_from_civil(-5, 2, 28)), (-5, 2, 28));
        assert!(Zone::parse("x", b"TZif2").is_none() && Zone::load("../../etc/passwd").is_none());
    }
}
