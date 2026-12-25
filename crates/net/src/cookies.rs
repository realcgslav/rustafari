//! Ciasteczka według RFC 6265bis. Sesyjne żyją tylko w pamięci programu, a trwałe trafiają też do pliku,
//! który czyta i zapisuje okno.

use crate::{
    Url, date, record,
    site::{is_ip, registrable},
};
use std::{collections::HashSet, path::PathBuf};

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
    /// Klucze trwałych ciasteczek zmienionych od ostatniego zapisu.
    dirty: Vec<String>,
    wiped: bool,
    /// Plik, którego jeszcze nie wczytano. Czeka na pierwsze żądanie, żeby nie opóźniać startu.
    file: Option<PathBuf>,
}

/// Zmiany do naniesienia na plik. Ma go wspólnie kilka okien, więc nikt nie nadpisuje całości swoim stanem.
#[derive(Default)]
pub struct Changes {
    /// Czy najpierw usunąć wszystko.
    wiped: bool,
    /// Klucze, których stare wiersze przestają obowiązywać.
    keys: HashSet<String>,
    lines: Vec<String>,
}

/// Klucz ciasteczka zapisanego w wierszu: jego pierwsze cztery pola.
fn key_of(line: &str) -> &str {
    &line[..line.match_indices('\t').nth(3).map_or(line.len(), |m| m.0)]
}

impl Changes {
    /// Nowa treść pliku. Przy okazji znikają z niej ciasteczka przeterminowane.
    pub fn apply(&self, old: &str) -> String {
        let now = date::now();
        let alive = |l: &str| l.split('\t').nth(4).and_then(|e| e.parse::<u64>().ok()).is_some_and(|e| e > now);
        let kept = old.lines().filter(|l| !self.wiped && alive(l) && !self.keys.contains(key_of(l)));
        kept.chain(self.lines.iter().map(String::as_str)).flat_map(|l| [l, "\n"]).collect()
    }

    /// Dokłada zmiany, które powstały po tych.
    pub fn join(&mut self, later: Changes) {
        self.wiped |= later.wiped;
        self.lines.retain(|l| !later.wiped && !later.keys.contains(key_of(l)));
        self.keys.extend(later.keys);
        self.lines.extend(later.lines);
    }
}

/// Połączenie, którego nikt po drodze nie podejrzy. Własny komputer liczy się jak HTTPS.
pub(crate) fn trusted(url: &Url) -> bool {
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

    fn key(&self) -> String {
        record::line(&[&self.name, &self.domain, bit(self.host_only), &self.path])
    }

    /// Wiersz pliku. Ciasteczko sesji go nie ma.
    fn line(&self) -> Option<String> {
        let same_site = ["none", "lax", "unset", "strict"][self.same_site as usize];
        let rest = [&*self.expires?.to_string(), &self.created.to_string(), bit(self.secure), bit(self.http_only), same_site, &self.value];
        Some(format!("{}\t{}", self.key(), record::line(&rest)))
    }

    fn from_line(line: &str) -> Option<Cookie> {
        let f = record::fields(line);
        let [name, domain, host_only, path, expires, created, secure, http_only, same_site, value] = <[String; 10]>::try_from(f).ok()?;
        let same_site = match &*same_site {
            "none" => SameSite::None,
            "lax" => SameSite::Lax,
            "strict" => SameSite::Strict,
            _ => SameSite::Unset,
        };
        let (host_only, secure, http_only) = (host_only == "1", secure == "1", http_only == "1");
        Some(Cookie { name, value, domain, host_only, path, secure, http_only, same_site, expires: Some(expires.parse().ok()?), created: created.parse().ok()?, order: 0, used: 0 })
    }
}

fn bit(on: bool) -> &'static str {
    if on { "1" } else { "0" }
}

fn plain_path(url: &Url) -> &str {
    url.path.split('?').next().unwrap_or("/")
}

impl Jar {
    pub fn keep(&mut self, file: PathBuf) {
        self.file = Some(file);
    }

    /// Wczytuje plik, jeśli jeszcze tego nie zrobiono.
    pub fn open(&mut self) -> &mut Jar {
        if let Some(text) = self.file.take().and_then(|f| std::fs::read(f).ok()) {
            // One damaged byte must not sign the user out of everything.
            self.load(&String::from_utf8_lossy(&text), date::now());
        }
        self
    }

    /// Loads cookies from a file. Skips damaged lines.
    pub fn load(&mut self, text: &str, now: u64) {
        let mut list: Vec<Cookie> = text.lines().filter(|l| !l.contains('\u{FFFD}')).filter_map(Cookie::from_line).filter(|c| c.expires.is_some_and(|e| e > now)).collect();
        list.sort_by_key(|c| c.created);
        for mut c in list {
            self.clock += 1;
            (c.order, c.used) = (self.clock, self.clock);
            self.list.push(c);
        }
        let over = self.list.len().saturating_sub(TOTAL);
        self.dirty.extend(self.list.drain(..over).map(|c| c.key()));
    }

    /// Zabiera zmiany od ostatniego pytania.
    pub fn changes(&mut self) -> Option<Changes> {
        let (dirty, wiped) = (std::mem::take(&mut self.dirty), std::mem::take(&mut self.wiped));
        if dirty.is_empty() && !wiped {
            return None;
        }
        let keys: HashSet<String> = dirty.into_iter().collect();
        let mut changed: Vec<&Cookie> = self.list.iter().filter(|c| keys.contains(&c.key())).collect();
        changed.sort_by_key(|c| c.order);
        let lines = changed.into_iter().filter_map(Cookie::line).collect();
        Some(Changes { wiped, keys, lines })
    }

    pub fn sites(&mut self) -> usize {
        self.open().list.iter().map(Cookie::site).collect::<HashSet<_>>().len()
    }

    pub fn is_changed(&self) -> bool {
        self.wiped || !self.dirty.is_empty()
    }

    /// Usuwa wszystkie ciasteczka, także sesyjne.
    pub fn wipe(&mut self) {
        self.file = None;
        self.list.clear();
        self.dirty.clear();
        self.wiped = true;
    }

    /// Removes everything the site of this address has, as `Clear-Site-Data` asks.
    pub fn forget(&mut self, url: &Url) {
        if !trusted(url) {
            return;
        }
        let site = registrable(&url.host).unwrap_or(&url.host);
        let gone = self.open().list.extract_if(.., |c| c.site() == site);
        let keys: Vec<String> = gone.filter(|c| c.expires.is_some()).map(|c| c.key()).collect();
        self.dirty.extend(keys);
    }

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
            // Serwery ustawiają to samo ciasteczko przy każdej odpowiedzi. Przesunięcie terminu o minutę nie jest warte zapisu.
            let near = matches!((old.expires, c.expires), (Some(a), Some(b)) if a.abs_diff(b) < 3600);
            let same = near && (&old.value, old.secure, old.http_only, old.same_site) == (&c.value, c.secure, c.http_only, c.same_site);
            if same {
                c.expires = old.expires;
            } else if old.expires.is_some() || c.expires.is_some() {
                self.dirty.push(c.key());
            }
        } else if c.expires.is_some() {
            self.dirty.push(c.key());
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
            if let Some(c) = oldest.map(|i| self.list.swap_remove(i)).filter(|c| c.expires.is_some()) {
                self.dirty.push(c.key());
            }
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
    fn a_site_clears_its_own_cookies() {
        let (a, b, now) = (url("https://www.a.pl/"), url("https://b.pl/"), date::now());
        let mut jar = Jar::default();
        for (u, c) in [(&a, "one=1; HttpOnly; Max-Age=1000"), (&a, "all=1; Domain=a.pl"), (&b, "other=1; Max-Age=1000")] {
            jar.store(u, c, false, now);
        }
        let file = jar.changes().unwrap().apply("");
        jar.forget(&url("http://www.a.pl/"));
        assert_eq!(jar.read(&a, Access::Same, false, now).unwrap(), "one=1; all=1");
        jar.forget(&url("https://login.a.pl/"));
        assert_eq!(jar.read(&a, Access::Same, false, now), None);
        let file = jar.changes().unwrap().apply(&file);
        assert!(file.starts_with("other") && file.lines().count() == 1, "{file}");
    }

    #[test]
    fn file() {
        let u = url("https://a.pl/");
        let now = date::now();
        let mut jar = Jar::default();
        for c in ["trwale=a\tb; Max-Age=1000; HttpOnly; Secure; SameSite=Strict", "sesja=1", "krotkie=1; Max-Age=1000", "x=1; Max-Age=1000; Path=/x"] {
            jar.store(&u, c, false, now);
        }
        let file = jar.changes().unwrap().apply("");
        assert!(!file.contains("sesja") && file.lines().count() == 3, "{file}");
        assert!(jar.changes().is_none());
        // Drugie okno dopisuje swoje, a pierwsze usuwa jedno i zmienia drugie na sesyjne.
        let mut other = Jar::default();
        other.load(&file, now);
        assert_eq!(other.read(&u, Access::Same, false, now).unwrap(), "trwale=a\tb; krotkie=1");
        assert_eq!(other.read(&u, Access::CrossLink, false, now).unwrap(), "krotkie=1");
        assert_eq!(other.read(&u, Access::Same, true, now).unwrap(), "krotkie=1");
        other.store(&u, "drugie=1; Max-Age=1000", false, now);
        let file = other.changes().unwrap().apply(&file);
        jar.store(&u, "krotkie=; Max-Age=0", false, now);
        jar.store(&u, "x=2; Path=/x", false, now);
        let file = jar.changes().unwrap().apply(&file);
        let mut names: Vec<&str> = file.lines().map(|l| l.split('\t').next().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["drugie", "trwale"]);
        // To samo ciasteczko drugi raz nie wymaga zapisu, a uszkodzony plik niczego nie psuje.
        jar.store(&u, "trwale=a\tb; Max-Age=1005; HttpOnly; Secure; SameSite=Strict", false, now);
        assert!(!jar.is_changed());
        let mut broken = Jar::default();
        broken.load(&format!("śmieci\n\t\t\n{}", &file[..file.len() / 2 + 3]), now);
        assert!(broken.list.len() <= 1);
        // Usunięcie wszystkiego i nowe ciasteczko po nim.
        let mut all = Changes::default();
        jar.wipe();
        all.join(jar.changes().unwrap());
        jar.store(&u, "nowe=1; Max-Age=1000", false, now);
        all.join(jar.changes().unwrap());
        assert!(all.apply(&file).starts_with("nowe\t") && all.apply(&file).lines().count() == 1);
        assert_eq!(Changes::default().apply("stare\ta.pl\t1\t/\t5\t1\t0\t0\tlax\tx\n"), "", "przeterminowane znika z pliku");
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
