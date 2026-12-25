//! Granice stron: domena, którą ktoś naprawdę zarejestrował, według Public Suffix List.
//!
//! Lista leży w pliku programu jako posortowany tekst i nie zajmuje pamięci, dopóki nikt jej nie czyta.

use crate::Url;

const RULES: &str = include_str!("../data/public_suffix.txt");

fn listed(rule: &str) -> bool {
    let all = RULES.as_bytes();
    let (mut lo, mut hi) = (0, all.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        let start = all[..mid].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        let end = all[mid..].iter().position(|&b| b == b'\n').map_or(all.len(), |i| mid + i);
        match RULES[start..end].cmp(rule) {
            std::cmp::Ordering::Equal => return true,
            std::cmp::Ordering::Less => lo = end + 1,
            std::cmp::Ordering::Greater => hi = start,
        }
    }
    false
}

pub fn is_ip(host: &str) -> bool {
    host.starts_with('[') || host.rsplit('.').next().is_some_and(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()))
}

/// `example.co.uk` dla `a.b.example.co.uk`. Brak oznacza, że sam host jest wspólną końcówką, np. `co.uk` albo `github.io`.
pub fn registrable(host: &str) -> Option<&str> {
    // Kropka na końcu tworzy osobny świat. Nie dzielimy go dalej.
    if is_ip(host) || host.ends_with('.') {
        return Some(host);
    }
    let mut previous = None;
    let mut suffix = host;
    loop {
        if listed(&format!("!{suffix}")) {
            return Some(suffix);
        }
        let Some((_, parent)) = suffix.split_once('.') else { return previous };
        if listed(suffix) || listed(&format!("*.{parent}")) {
            return previous;
        }
        previous = Some(suffix);
        suffix = parent;
    }
}

/// Zwraca część adresu, która wyznacza „tę samą stronę” dla ciasteczek i pamięci podręcznej.
pub fn site(url: &Url) -> (&str, &str) {
    (&url.scheme, registrable(&url.host).unwrap_or(&url.host))
}

/// Whether two addresses belong to the same site. Most of the time the hosts are equal and nothing has to be looked up.
pub fn same_site(a: &Url, b: &Url) -> bool {
    a.scheme == b.scheme && (a.host == b.host || site(a) == site(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domeny() {
        assert!(RULES.is_ascii() && RULES.lines().is_sorted());
        for (host, want) in [
            ("com", None),
            ("example.com", Some("example.com")),
            ("a.b.example.com", Some("example.com")),
            ("co.uk", None),
            ("www.bbc.co.uk", Some("bbc.co.uk")),
            ("sklep.com.pl", Some("sklep.com.pl")),
            ("github.io", None),
            ("ktos.github.io", Some("ktos.github.io")),
            // Reguły `*.ck` i `!www.ck`.
            ("a.ck", None),
            ("b.a.ck", Some("b.a.ck")),
            ("www.ck", Some("www.ck")),
            ("a.www.ck", Some("www.ck")),
            ("nieznana.koncowka", Some("nieznana.koncowka")),
            ("localhost", None),
            ("127.0.0.1", Some("127.0.0.1")),
            ("[::1]", Some("[::1]")),
        ] {
            assert_eq!(registrable(host), want, "{host}");
        }
    }
}
