//! Daty z nagłówków. Jeden pobłażliwy algorytm z RFC 6265, rozdział 5.1.1, czyta wszystkie spotykane zapisy.

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Sekundy od początku 1970 roku. Wcześniejsze daty dają zero.
pub fn parse(s: &str) -> Option<u64> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    for word in s.split(|c: char| !(c.is_ascii_alphanumeric() || c == ':' || !c.is_ascii())).filter(|w| !w.is_empty()) {
        // Po liczbie mogą stać inne znaki, ale nie kolejna cyfra.
        let number = |s: &str, min: usize, max: usize| -> Option<i64> {
            let n = s.bytes().take_while(u8::is_ascii_digit).count();
            (min..=max).contains(&n).then(|| s[..n].parse().ok())?
        };
        let clock = || {
            let mut p = word.splitn(3, ':');
            let mut part = || number(p.next()?, 1, 2);
            Some((part()?, part()?, part()?))
        };
        if time.is_none() && let Some(t) = clock() {
            time = Some(t);
        } else if day.is_none() && let Some(d) = number(word, 1, 2) {
            day = Some(d);
        } else if month.is_none() && let Some(m) = word.get(..3).and_then(|w| MONTHS.iter().position(|m| m.eq_ignore_ascii_case(w))) {
            month = Some(m as i64 + 1);
        } else if year.is_none() && let Some(y) = number(word, 2, 4) {
            year = Some(match y {
                0..70 => y + 2000,
                70..100 => y + 1900,
                y => y,
            });
        }
    }
    let ((h, min, s), d, m, y) = (time?, day?, month?, year?);
    if !(1..=31).contains(&d) || y < 1601 || h > 23 || min > 59 || s > 59 {
        return None;
    }
    Some((days(y, m, d) * 86_400 + h * 3600 + min * 60 + s).max(0) as u64)
}

/// Dni od 1970-01-01 w kalendarzu gregoriańskim, z rokiem liczonym od marca.
pub fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era_year = y.rem_euclid(400);
    let of_year = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    y.div_euclid(400) * 146_097 + era_year * 365 + era_year / 4 - era_year / 100 + of_year - 719_468
}

/// Rok, miesiąc i dzień, odwrotnie do `days`.
pub fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let of_era = z.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let m = (5 * of_year + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 };
    (z.div_euclid(146_097) * 400 + year + i64::from(month <= 2), month, of_year - (153 * m + 2) / 5 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daty() {
        for s in ["Sun, 06 Nov 1994 08:49:37 GMT", "Sunday, 06-Nov-94 08:49:37 GMT", "Sun Nov  6 08:49:37 1994", "Sun, 6-nov-1994 8:49:37"] {
            assert_eq!(parse(s), Some(784_111_777), "{s}");
        }
        assert_eq!(parse("Thu, 29 Feb 2024 00:00:00 GMT"), Some(1_709_164_800));
        assert_eq!(parse("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        for d in (-800_000..800_000).step_by(17) {
            let (y, m, day) = civil(d);
            assert!(days(y, m, day) == d && (1..=12).contains(&m) && (1..=31).contains(&day));
        }
        assert_eq!((civil(0), civil(19_782), civil(-1)), ((1970, 1, 1), (2024, 2, 29), (1969, 12, 31)));
        for s in ["", "0", "-1", "Sun, 06 Nov 1994", "Sun, 06 Nov 1994 25:00:00", "ż 99 jan 1 1:1:1 ż"] {
            assert_eq!(parse(s), None, "{s}");
        }
    }
}
