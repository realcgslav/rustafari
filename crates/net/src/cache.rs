//! Pamięć podręczna HTTP według RFC 9111, tylko w pamięci procesu.
//!
//! Treść trzymamy tak, jak przyszła z sieci, czyli zwykle spakowaną. Rozpakowanie trwa ułamek milisekundy,
//! a arkusze i skrypty zajmują kilka razy mniej.

use crate::{Url, date, http::find};
use std::{collections::HashMap, sync::Arc};

/// Limit całości. Pojedyncza odpowiedź może zająć najwyżej ćwierć.
const MAX_BYTES: usize = 16 << 20;
pub(crate) const MAX_ENTRY: usize = MAX_BYTES / 4;
/// How many seconds a response fetched ahead of need waits for the page, whatever the server says.
const AHEAD: u64 = 30;
const YEAR: u64 = 365 * 86_400;

pub type Headers = Vec<(String, String)>;

/// Odpowiedź przed rozpakowaniem.
#[derive(Clone)]
pub struct Raw {
    pub status: u16,
    pub headers: Headers,
    pub body: Arc<[u8]>,
}

struct Entry {
    raw: Raw,
    /// Wartości nagłówków żądania, od których zależy odpowiedź.
    vary: Vec<(String, Option<String>)>,
    /// Do kiedy wolno użyć odpowiedzi bez pytania serwera.
    fresh: u64,
    /// Fetched ahead of need, and the server allowed no reuse, so it serves one request.
    once: bool,
    used: u64,
}

#[derive(Default)]
pub struct Cache {
    list: HashMap<String, Entry>,
    bytes: usize,
    clock: u64,
}

fn size(raw: &Raw) -> usize {
    raw.body.len() + raw.headers.iter().map(|h| h.0.len() + h.1.len() + 48).sum::<usize>()
}

/// Wartość dyrektywy `Cache-Control`. Dyrektywa bez wartości daje pusty tekst.
fn directive<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().filter(|h| h.0.eq_ignore_ascii_case("cache-control")).flat_map(|h| h.1.split(',')).find_map(|d| {
        let (k, v) = d.split_once('=').unwrap_or((d, ""));
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim().trim_matches('"'))
    })
}

/// Whether the server asked not to keep the answer.
pub(crate) fn forbidden(headers: &[(String, String)]) -> bool {
    directive(headers, "no-store").is_some()
}

/// Przez ile sekund od teraz odpowiedź pozostaje świeża.
fn lifetime(status: u16, headers: &[(String, String)], now: u64) -> u64 {
    let time = |name: &str| find(headers, name).map(|v| date::parse(v).unwrap_or(0));
    if directive(headers, "no-cache").is_some() || directive(headers, "max-age").is_none() && find(headers, "pragma").is_some_and(|p| p.contains("no-cache")) {
        return 0;
    }
    let sent = time("date").filter(|&d| d > 0).unwrap_or(now);
    let whole = if let Some(v) = directive(headers, "max-age") {
        v.parse().unwrap_or(0)
    } else if let Some(e) = time("expires") {
        e.saturating_sub(sent)
    } else if matches!(status, 301 | 308) {
        YEAR
    } else {
        // Serwer nic nie obiecał: dziesiąta część czasu od ostatniej zmiany.
        time("last-modified").map_or(0, |m| sent.saturating_sub(m) / 10)
    };
    let age = find(headers, "age").and_then(|a| a.trim().parse().ok()).unwrap_or(0);
    whole.min(YEAR).saturating_sub(age)
}

/// Until when a response is fresh, and whether for one use only.
fn keep(life: u64, now: u64, ahead: bool) -> (u64, bool) {
    if ahead && life == 0 { (now + AHEAD, true) } else { (now + life, false) }
}

pub enum Hit {
    Fresh(Raw),
    /// Nagłówki pytania, czy zapisana odpowiedź jest nadal aktualna.
    Stale(Headers),
}

impl Cache {
    fn entry(&mut self, key: &str, request: &[(String, String)]) -> Option<&mut Entry> {
        self.clock += 1;
        let clock = self.clock;
        let e = self.list.get_mut(key).filter(|e| e.vary.iter().all(|(n, v)| find(request, n) == v.as_deref()))?;
        e.used = clock;
        Some(e)
    }

    /// `reload` wymusza pytanie serwera także o świeżą odpowiedź.
    pub fn find(&mut self, key: &str, request: &[(String, String)], reload: bool, now: u64) -> Option<Hit> {
        let e = self.entry(key, request)?;
        if e.fresh > now && !reload {
            let raw = e.raw.clone();
            if std::mem::take(&mut e.once) {
                e.fresh = 0;
                if directive(&raw.headers, "no-store").is_some() {
                    self.remove(key);
                }
            }
            return Some(Hit::Fresh(raw));
        }
        let ask = [("ETag", "If-None-Match"), ("Last-Modified", "If-Modified-Since")];
        Some(Hit::Stale(ask.iter().filter_map(|(have, ask)| Some((ask.to_string(), find(&e.raw.headers, have)?.to_owned()))).collect()))
    }

    /// Po odpowiedzi 304 odświeża nagłówki i oddaje zapisaną treść.
    pub fn confirm(&mut self, key: &str, request: &[(String, String)], headers: Headers, now: u64, ahead: bool) -> Option<Raw> {
        let e = self.entry(key, request)?;
        // Opis treści dotyczy pustej odpowiedzi 304, a nie zapisanej.
        let own = |n: &str| ["content-length", "content-encoding", "transfer-encoding", "content-type"].iter().any(|o| n.eq_ignore_ascii_case(o));
        let headers: Headers = headers.into_iter().filter(|h| !own(&h.0)).collect();
        e.raw.headers.retain(|h| find(&headers, &h.0).is_none());
        e.raw.headers.extend(headers);
        (e.fresh, e.once) = keep(lifetime(e.raw.status, &e.raw.headers, now), now, ahead);
        Some(e.raw.clone())
    }

    pub fn store(&mut self, key: String, request: &[(String, String)], raw: &Raw, now: u64, ahead: bool) {
        self.remove(&key);
        let vary: Vec<String> = raw.headers.iter().filter(|h| h.0.eq_ignore_ascii_case("vary")).flat_map(|h| h.1.split(',')).map(|v| v.trim().to_owned()).collect();
        let (fresh, once) = keep(lifetime(raw.status, &raw.headers, now), now, ahead);
        let useful = fresh > now || find(&raw.headers, "etag").is_some() || find(&raw.headers, "last-modified").is_some();
        let size = size(raw);
        if !matches!(raw.status, 200 | 301 | 308) || !once && forbidden(&raw.headers) || vary.iter().any(|v| v == "*") || !useful || size > MAX_ENTRY {
            return;
        }
        self.clock += 1;
        self.bytes += size;
        let vary = vary.into_iter().map(|n| (find(request, &n).map(str::to_owned), n)).map(|(v, n)| (n, v)).collect();
        self.list.insert(key, Entry { raw: raw.clone(), vary, fresh, once, used: self.clock });
        while self.bytes > MAX_BYTES {
            let Some(oldest) = self.list.iter().min_by_key(|e| e.1.used).map(|e| e.0.clone()) else { break };
            self.remove(&oldest);
        }
    }

    /// Removes the answers of a server kept for the pages of a site. (The keys are made in `Client::fetch`.)
    pub fn clear(&mut self, site: &str, origin: &str) {
        let of = |k: &str| {
            let mut parts = k.splitn(3, ' ');
            parts.next() == Some(site) && parts.nth(1).and_then(Url::parse).is_some_and(|u| u.origin() == origin)
        };
        let gone: Vec<String> = self.list.keys().filter(|k| of(k)).cloned().collect();
        gone.iter().for_each(|k| self.remove(k));
    }

    pub fn remove(&mut self, key: &str) {
        if let Some(e) = self.list.remove(key) {
            self.bytes = self.bytes.saturating_sub(size(&e.raw));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(text: &str) -> Headers {
        text.lines().filter_map(|l| l.split_once(": ")).map(|(a, b)| (a.to_owned(), b.to_owned())).collect()
    }

    #[test]
    fn swiezosc() {
        let now = date::parse("Sun, 06 Nov 1994 10:00:00 GMT").unwrap();
        let date = "Date: Sun, 06 Nov 1994 10:00:00 GMT\n";
        for (h, want) in [
            ("Cache-Control: public, max-age=60", 60),
            ("Cache-Control: max-age=60\nAge: 50", 10),
            ("Cache-Control: max-age=60, no-cache", 0),
            ("Cache-Control: max-age=60\nExpires: 0", 60),
            ("Expires: Sun, 06 Nov 1994 10:01:40 GMT", 100),
            ("Expires: 0", 0),
            ("Last-Modified: Sun, 06 Nov 1994 09:50:00 GMT", 60),
            ("Pragma: no-cache\nLast-Modified: Sun, 06 Nov 1994 09:50:00 GMT", 0),
            ("X: y", 0),
        ] {
            assert_eq!(lifetime(200, &headers(&format!("{date}{h}")), now), want, "{h}");
        }
    }

    #[test]
    fn limit_i_vary() {
        let mut c = Cache::default();
        let raw = |h: &str, n: usize| Raw { status: 200, headers: headers(h), body: vec![0; n].into() };
        let pl = headers("Accept-Language: pl");
        c.store("a".into(), &pl, &raw("Cache-Control: max-age=9\nVary: accept-language", 10), 0, false);
        assert!(matches!(c.find("a", &pl, false, 5), Some(Hit::Fresh(_))));
        assert!(matches!(c.find("a", &pl, true, 5), Some(Hit::Stale(_))));
        assert!(c.find("a", &headers("Accept-Language: en"), false, 5).is_none());
        c.store("b".into(), &pl, &raw("Cache-Control: max-age=9, no-store", 10), 0, false);
        c.store("c".into(), &pl, &raw("Cache-Control: max-age=9", MAX_BYTES / 2), 0, false);
        assert_eq!(c.list.len(), 1);
        for i in 0..20 {
            c.store(format!("d{i}"), &pl, &raw("Cache-Control: max-age=9", 1 << 20), 0, false);
        }
        assert!(c.bytes <= MAX_BYTES && c.list.len() == 15 && c.list.contains_key("d19") && !c.list.contains_key("a"));
        // What was fetched ahead of need serves one request, even against the server's wishes.
        c.store("e".into(), &pl, &raw("Cache-Control: no-store", 10), 0, true);
        assert!(matches!(c.find("e", &pl, false, 5), Some(Hit::Fresh(_))));
        assert!(c.find("e", &pl, false, 5).is_none());
        (0..20).for_each(|i| c.remove(&format!("d{i}")));
        assert_eq!(c.bytes, 0);
    }
}
