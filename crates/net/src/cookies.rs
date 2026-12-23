//! Ciasteczka według RFC 6265bis, trzymane tylko w pamięci procesu.

use crate::{
    Url, date,
    site::{is_ip, registrable},
};

const MAX_PAIR: usize = 4096;
const MAX_ATTRIBUTE: usize = 1024;
const MAX_AGE: u64 = 400 * 86_400;
/// Limity takie jak w Chrome.
const PER_SITE: usize = 180;
const TOTAL: usize = 3300;
/// Tak długo ciasteczko bez `SameSite` trafia też do formularzy wysyłanych z innych stron. Chrome robi
/// ten wyjątek dla logowania przez zewnętrzne serwisy.
const LAX_GRACE: u64 = 120;

#[derive(Clone, Copy, PartialEq, Debug)]
enum SameSite {
    None,
    Lax,
    /// Serwer nic nie podał. Działa jak `Lax` z wyjątkiem opisanym przy `LAX_GRACE`.
    Unset,
    Strict,
}

/// Skąd pochodzi żądanie.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Access {
    /// Ta sama strona albo adres wpisany przez człowieka.
    Same,
    /// Przejście z innej strony zwykłym odnośnikiem.
    CrossLink,
    /// Przejście z innej strony formularzem POST.
    CrossPost,
}

struct Cookie {
    name: String,
    value: String,
    /// Host albo cała domena, zależnie od `host_only`.
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
    http_only: bool,
    same_site: SameSite,
    /// Brak oznacza ciasteczko sesji.
    expires: Option<u64>,
    created: u64,
    /// Kolejność utworzenia i ostatniego użycia.
    order: u64,
    used: u64,
}

#[derive(Default)]
pub struct Jar {
    list: Vec<Cookie>,
    clock: u64,
}

/// Połączenie, którego nikt po drodze nie podejrzy. Własny komputer liczy się jak HTTPS.
fn trusted(url: &Url) -> bool {
    url.scheme == "https" || url.host == "localhost" || url.host.ends_with(".localhost") || url.host == "[::1]" || url.host.starts_with("127.") && is_ip(&url.host)
}

fn domain_match(host: &str, domain: &str) -> bool {
    host == domain || !is_ip(host) && host.strip_suffix(domain).is_some_and(|h| h.ends_with('.'))
}

fn path_match(path: &str, own: &str) -> bool {
    path.strip_prefix(own).is_some_and(|rest| rest.is_empty() || own.ends_with('/') || rest.starts_with('/'))
}

impl Cookie {
    fn covers(&self, url: &Url) -> bool {
        (if self.host_only { url.host == self.domain } else { domain_match(&url.host, &self.domain) }) && path_match(plain_path(url), &self.path)
    }

    fn site(&self) -> &str {
        registrable(&self.domain).unwrap_or(&self.domain)
    }
}

fn plain_path(url: &Url) -> &str {
    url.path.split('?').next().unwrap_or("/")
}

impl Jar {
    /// Wartość nagłówka `Cookie`. `script` oznacza odczyt przez `document.cookie`.
    pub fn read(&mut self, url: &Url, access: Access, script: bool, now: u64) -> Option<String> {
        self.list.retain(|c| c.expires.is_none_or(|e| e > now));
        self.clock += 1;
        let clock = self.clock;
        let allowed = |c: &Cookie| match (c.same_site, access) {
            (SameSite::None, _) | (_, Access::Same) => true,
            (SameSite::Strict, _) => false,
            (_, Access::CrossLink) => true,
            (s, Access::CrossPost) => s == SameSite::Unset && now < c.created + LAX_GRACE,
        };
        let mut found: Vec<&mut Cookie> =
            self.list.iter_mut().filter(|c| c.covers(url) && (!c.secure || trusted(url)) && !(script && c.http_only) && allowed(c)).collect();
        // Najpierw dłuższe ścieżki, potem starsze ciasteczka.
        found.sort_by_key(|c| (std::cmp::Reverse(c.path.len()), c.order));
        let pairs: Vec<String> = found
            .into_iter()
            .map(|c| {
                c.used = clock;
                if c.name.is_empty() { c.value.clone() } else { format!("{}={}", c.name, c.value) }
            })
            .collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }

    /// Przyjmuje jeden nagłówek `Set-Cookie`. Nieprawidłowe ciasteczko przepada bez śladu, jak każe specyfikacja.
    pub fn store(&mut self, url: &Url, line: &str, script: bool, now: u64) {
        if let Some(c) = parse(url, line, now).filter(|c| !(script && c.http_only)) {
            self.insert(url, c, script, now);
        }
    }

    fn insert(&mut self, url: &Url, mut c: Cookie, script: bool, now: u64) {
        // Zwykłe HTTP nie może podmienić ciasteczka ustawionego przez HTTPS.
        let shadows = |o: &Cookie| o.secure && o.name == c.name && (domain_match(&o.domain, &c.domain) || domain_match(&c.domain, &o.domain)) && path_match(&c.path, &o.path);
        if !trusted(url) && self.list.iter().any(shadows) {
            return;
        }
        self.clock += 1;
        (c.order, c.used) = (self.clock, self.clock);
        if let Some(i) = self.list.iter().position(|o| (&o.name, &o.domain, o.host_only, &o.path) == (&c.name, &c.domain, c.host_only, &c.path)) {
            if script && self.list[i].http_only {
                return;
            }
            let old = self.list.swap_remove(i);
            (c.order, c.created) = (old.order, old.created);
        }
        // Data z przeszłości to sposób na usunięcie ciasteczka.
        if c.expires.is_some_and(|e| e <= now) {
            return;
        }
        let site = c.site().to_owned();
        self.list.push(c);
        self.trim(PER_SITE, |c| c.site() == site);
        self.trim(TOTAL, |_| true);
    }

    /// Gdy ciasteczek jest za dużo, usuwa najdawniej używane.
    fn trim(&mut self, limit: usize, of: impl Fn(&Cookie) -> bool) {
        if self.list.len() > limit && self.list.iter().filter(|c| of(c)).count() > limit {
            let oldest = (0..self.list.len()).filter(|&i| of(&self.list[i])).min_by_key(|&i| self.list[i].used);
            oldest.map(|i| self.list.swap_remove(i));
        }
    }
}

fn parse(url: &Url, line: &str, now: u64) -> Option<Cookie> {
    if line.bytes().any(|b| b < 0x20 && b != b'\t' || b == 0x7F) {
        return None;
    }
    let mut parts = line.split(';');
    let pair = parts.next()?;
    let (name, value) = pair.split_once('=').unwrap_or(("", pair));
    let (name, value) = (name.trim(), value.trim());
    if name.is_empty() && value.is_empty() || name.len() + value.len() > MAX_PAIR {
        return None;
    }
    let (mut domain, mut path, mut max_age, mut expires) = (None, None, None, None);
    let (mut secure, mut http_only, mut same_site) = (false, false, SameSite::Unset);
    for part in parts {
        let (key, v) = part.split_once('=').unwrap_or((part, ""));
        let (key, v) = (key.trim(), v.trim());
        if v.len() > MAX_ATTRIBUTE {
            continue;
        }
        match key.to_ascii_lowercase().as_str() {
            "domain" => domain = Some(v.strip_prefix('.').unwrap_or(v).to_ascii_lowercase()),
            "path" => path = Some(v),
            "max-age" => {
                let digits = v.strip_prefix('-').unwrap_or(v);
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                    max_age = Some(if v.starts_with('-') { 0 } else { digits.parse().unwrap_or(MAX_AGE) });
                }
            }
            "expires" => expires = date::parse(v).or(expires),
            "secure" => secure = true,
            "httponly" => http_only = true,
            "samesite" => {
                same_site = match v.to_ascii_lowercase().as_str() {
                    "none" => SameSite::None,
                    "lax" => SameSite::Lax,
                    "strict" => SameSite::Strict,
                    _ => SameSite::Unset,
                }
            }
            _ => {}
        }
    }
    let domain = domain.filter(|d| !d.is_empty());
    let host_only = match &domain {
        None => true,
        // Ciasteczko dla całego `com.pl` albo `github.io` śledziłoby ludzi między cudzymi stronami.
        Some(d) if is_ip(d) || registrable(d).is_none() => {
            if *d != url.host {
                return None;
            }
            true
        }
        Some(d) => {
            if !domain_match(&url.host, d) {
                return None;
            }
            false
        }
    };
    let given = path.filter(|p| p.starts_with('/'));
    let path = given.unwrap_or_else(|| {
        let p = plain_path(url);
        p.rfind('/').filter(|&i| i > 0).map_or("/", |i| &p[..i])
    });
    let prefixed = |p: &str| {
        let own = if name.is_empty() { value } else { name };
        own.get(..p.len()).is_some_and(|n| n.eq_ignore_ascii_case(p))
    };
    let (host, safe) = (prefixed("__Host-"), prefixed("__Secure-"));
    let broken = (host || safe) && (!secure || name.is_empty()) || host && (domain.is_some() || given != Some("/"));
    if broken || secure && !trusted(url) || same_site == SameSite::None && !secure {
        return None;
    }
    Some(Cookie {
        name: name.to_owned(),
        value: value.to_owned(),
        domain: if host_only { url.host.clone() } else { domain? },
        host_only,
        path: path.to_owned(),
        secure,
        http_only,
        same_site,
        expires: max_age.map(|a| now + a.min(MAX_AGE)).or(expires.map(|e| e.min(now + MAX_AGE))),
        created: now,
        order: 0,
        used: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    /// Ustawia ciasteczka z jednego adresu i czyta je z drugiego.
    fn get(from: &str, lines: &[&str], to: &str) -> String {
        let mut jar = Jar::default();
        lines.iter().for_each(|l| jar.store(&url(from), l, false, 1000));
        jar.read(&url(to), Access::Same, false, 1000).unwrap_or_default()
    }

    #[test]
    fn domena_i_sciezka() {
        let a = "https://www.kowalski.pl/koszyk/lista?x=/y/z";
        assert_eq!(get(a, &["a=1"], "https://www.kowalski.pl/koszyk"), "a=1");
        assert_eq!(get(a, &["a=1"], "https://www.kowalski.pl/koszyki"), "");
        assert_eq!(get(a, &["a=1; Path=/"], "https://kowalski.pl/"), "", "bez Domain tylko ten host");
        assert_eq!(get(a, &["a=1; Path=/; Domain=.Kowalski.pl"], "https://x.kowalski.pl/"), "a=1");
        assert_eq!(get(a, &["a=1; Path=/; Domain=kowalski.pl"], "https://zlykowalski.pl/"), "");
        assert_eq!(get(a, &["a=1; Domain=inny.pl"], "https://inny.pl/"), "");
        assert_eq!(get("https://a.com.pl/", &["a=1; Domain=com.pl"], "https://b.com.pl/"), "", "domena publiczna");
        assert_eq!(get("https://a.github.io/", &["a=1; Domain=github.io"], "https://b.github.io/"), "");
        assert_eq!(get("https://github.io/", &["a=1; Domain=github.io"], "https://github.io/"), "a=1");
        assert_eq!(get("https://github.io/", &["a=1; Domain=github.io"], "https://b.github.io/"), "");
        assert_eq!(get("http://10.0.0.1/", &["a=1; Domain=0.0.1"], "http://10.0.0.1/"), "");
        assert_eq!(get(a, &["b=2; Path=/", "a=1; Path=/koszyk", "c=3; Path=/", "b=4; Path=/"], a), "a=1; b=4; c=3");
        assert_eq!(get(a, &["bez nazwy; Path=/", "=", "c = d e ;path=/", "x\u{1}=1"], a), "bez nazwy; c=d e");
    }

    #[test]
    fn bezpieczenstwo() {
        let (s, p) = ("https://a.pl/", "http://a.pl/");
        assert_eq!(get(s, &["a=1; Secure"], p), "");
        assert_eq!(get(p, &["a=1; Secure"], s), "");
        assert_eq!(get("http://127.0.0.1:8080/", &["a=1; Secure"], "http://127.0.0.1:8080/"), "a=1");
        assert_eq!(get(s, &["a=1; SameSite=None"], s), "");
        assert_eq!(get(s, &["__Host-a=1; Secure; Path=/", "__host-b=1; Secure", "__Host-c=1; Secure; Path=/; Domain=a.pl", "__Secure-d=1", "__Secure-e=1; Secure"], s), "__Host-a=1; __Secure-e=1");
        assert_eq!(get(s, &["__Host-a; Secure; Path=/"], s), "", "nazwa ukryta w wartości");
        let mut jar = Jar::default();
        jar.store(&url(s), "a=1; Secure; HttpOnly; Path=/", false, 0);
        jar.store(&url(p), "a=2; Path=/", false, 0);
        jar.store(&url(s), "a=3; Path=/", true, 0);
        jar.store(&url(s), "b=4; HttpOnly", true, 0);
        assert_eq!(jar.read(&url(s), Access::Same, false, 0).as_deref(), Some("a=1"));
        assert_eq!(jar.read(&url(s), Access::Same, true, 0), None, "skrypt nie widzi HttpOnly");
    }

    #[test]
    fn miedzy_stronami() {
        let u = url("https://a.pl/");
        let mut jar = Jar::default();
        for c in ["s=1; SameSite=Strict", "l=1; SameSite=Lax", "u=1", "n=1; SameSite=None; Secure"] {
            jar.store(&u, c, false, 0);
        }
        let mut read = |a, now| jar.read(&u, a, false, now).unwrap();
        assert_eq!(read(Access::Same, 0), "s=1; l=1; u=1; n=1");
        assert_eq!(read(Access::CrossLink, 0), "l=1; u=1; n=1");
        assert_eq!(read(Access::CrossPost, 0), "u=1; n=1");
        assert_eq!(read(Access::CrossPost, 500), "n=1");
    }

    #[test]
    fn czas_i_limity() {
        let u = url("https://a.pl/");
        let mut jar = Jar::default();
        jar.store(&u, "a=1; Max-Age=10; Expires=Thu, 01 Jan 1970 00:00:00 GMT", false, 100);
        jar.store(&u, "b=1; Expires=Thu, 01 Jan 1970 00:03:20 GMT", false, 100);
        jar.store(&u, "c=1; Max-Age=99999999999999999999999", false, 100);
        jar.store(&u, "d=1; Max-Age=x", false, 100);
        assert_eq!(jar.read(&u, Access::Same, false, 109).unwrap(), "a=1; b=1; c=1; d=1");
        assert_eq!(jar.read(&u, Access::Same, false, 110).unwrap(), "b=1; c=1; d=1");
        assert_eq!(jar.read(&u, Access::Same, false, 200).unwrap(), "c=1; d=1");
        jar.store(&u, "d=; Max-Age=0", false, 200);
        jar.store(&u, "c=; Expires=Thu, 01 Jan 1970 00:00:00 GMT", false, 200);
        assert_eq!(jar.read(&u, Access::Same, false, 200), None);
        for i in 0..200 {
            jar.store(&u, &format!("n{i}=1"), false, 200);
        }
        assert_eq!(jar.list.len(), PER_SITE);
        jar.store(&u, &format!("x={}", "a".repeat(MAX_PAIR)), false, 200);
        assert!(!jar.read(&u, Access::Same, false, 200).unwrap().contains("x="));
    }
}
