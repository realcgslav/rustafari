//! Adresy według WHATWG URL dla klasy `URL`, odnośników i `location`.
//! `rf_net::Url` przyjmuje więcej i gubi szczegóły, które skrypt ma prawo zobaczyć.

use crate::world::{R, arg_opt, arg_text};
use rf_js::{Args, Value, Vm};

#[derive(Clone, Default, Debug, PartialEq)]
pub(crate) struct Parts {
    scheme: String,
    user: String,
    pass: String,
    host: Option<String>,
    port: Option<u16>,
    /// Ścieżka z ukośnikami albo dowolny tekst, gdy `opaque`.
    path: Vec<String>,
    opaque: Option<String>,
    query: Option<String>,
    fragment: Option<String>,
}

fn default_port(scheme: &str) -> Option<u16> {
    Some(match scheme {
        "http" | "ws" => 80,
        "https" | "wss" => 443,
        "ftp" => 21,
        _ => return None,
    })
}
fn special(scheme: &str) -> bool {
    scheme == "file" || default_port(scheme).is_some()
}

const FRAGMENT: &[u8] = b" \"<>`";
const QUERY: &[u8] = b" \"#<>";
const SPECIAL_QUERY: &[u8] = b" \"#<>'";
const PATH: &[u8] = b" \"#<>?^`{}";
const USER: &[u8] = b" \"#<>?`{}/:;=@[\\]^|";

fn encode(s: &str, set: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b < 0x20 || b > 0x7E || set.contains(&b) {
            out += &format!("%{b:02X}");
        } else {
            out.push(b as char);
        }
    }
    out
}

/// Punycode jednej części nazwy (RFC 3492).
fn punycode(label: &str) -> Option<String> {
    let chars: Vec<u32> = label.chars().map(u32::from).collect();
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias, mut done) = (128u32, 0u32, 72u32, basic);
    while (done as usize) < chars.len() {
        let m = *chars.iter().filter(|&&c| c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(done + 1)?)?;
        n = m;
        for &c in &chars {
            if c < n {
                delta += 1;
            }
            if c != n {
                continue;
            }
            let (mut q, mut k) = (delta, 36);
            loop {
                let t = if k <= bias { 1 } else { (k - bias).min(26) };
                if q < t {
                    break;
                }
                out.push(char::from_digit_36(t + (q - t) % (36 - t)));
                q = (q - t) / (36 - t);
                k += 36;
            }
            out.push(char::from_digit_36(q));
            // Dostosowanie progu do rozkładu znaków.
            delta = if done == basic { delta / 700 } else { delta / 2 };
            delta += delta / (done + 1);
            let mut k = 0;
            while delta > 455 {
                delta /= 35;
                k += 36;
            }
            bias = k + 36 * delta / (delta + 38);
            delta = 0;
            done += 1;
        }
        delta += 1;
        n += 1;
    }
    Some(out)
}

trait Digit36 {
    fn from_digit_36(d: u32) -> char;
}
impl Digit36 for char {
    fn from_digit_36(d: u32) -> char {
        (if d < 26 { b'a' + d as u8 } else { b'0' + (d - 26) as u8 }) as char
    }
}

fn ipv4_number(s: &str) -> Option<u64> {
    let (digits, radix) = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => (h, 16),
        None if s.len() > 1 && s.starts_with('0') => (&s[1..], 8),
        None => (s, 10),
    };
    if digits.is_empty() { (radix != 10).then_some(0) } else { u64::from_str_radix(digits, radix).ok() }
}

/// `Ok(None)`, gdy nazwa nie wygląda na adres IPv4.
fn ipv4(host: &str) -> Result<Option<String>, ()> {
    let mut parts: Vec<&str> = host.split('.').collect();
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    let last = parts.last().unwrap();
    let numeric = !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()) || (last.starts_with("0x") || last.starts_with("0X")) && ipv4_number(last).is_some();
    if !numeric {
        return Ok(None);
    }
    if parts.len() > 4 {
        return Err(());
    }
    let nums: Vec<u64> = parts.iter().map(|p| ipv4_number(p).ok_or(())).collect::<Result<_, _>>()?;
    let (tail, head) = nums.split_last().unwrap();
    if head.iter().any(|&n| n > 255) || *tail >= 256u64.pow(5 - nums.len() as u32) {
        return Err(());
    }
    let v = head.iter().enumerate().fold(*tail, |v, (i, n)| v + (n << (8 * (3 - i))));
    Ok(Some(std::net::Ipv4Addr::from(v as u32).to_string()))
}

/// IPv6 zapisany najkrócej, bez części dziesiętnej.
fn ipv6(s: &str) -> Option<String> {
    let seg = s.parse::<std::net::Ipv6Addr>().ok()?.segments();
    let (mut best, mut len) = (0, 1);
    let mut i = 0;
    while i < 8 {
        let run = seg[i..].iter().take_while(|&&x| x == 0).count();
        if run > len {
            (best, len) = (i, run);
        }
        i += run.max(1);
    }
    let hex = |s: &[u16]| s.iter().map(|x| format!("{x:x}")).collect::<Vec<_>>().join(":");
    Some(if len > 1 { format!("[{}::{}]", hex(&seg[..best]), hex(&seg[best + len..])) } else { format!("[{}]", hex(&seg)) })
}

fn parse_host(s: &str, special: bool) -> Option<String> {
    if let Some(v6) = s.strip_prefix('[') {
        return ipv6(v6.strip_suffix(']')?);
    }
    const BAD: &[char] = &['\0', '\t', '\n', '\r', ' ', '#', '/', ':', '<', '>', '?', '@', '[', '\\', ']', '^', '|'];
    if !special {
        return if s.contains(BAD) { None } else { Some(encode(s, b"")) };
    }
    let raw = String::from_utf8(rf_net::percent_decode(s)).ok()?;
    let mut labels = Vec::new();
    // Zapis pełnej szerokości i kropki ideograficzne znaczą to samo co ASCII.
    let raw: String = raw.chars().filter(|&c| c != '\u{AD}').map(|c| match c {
        '\u{3002}' | '\u{FF0E}' | '\u{FF61}' => '.',
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap(),
        c => c,
    }).flat_map(char::to_lowercase).collect();
    for l in raw.split('.') {
        labels.push(if l.is_ascii() { l.to_owned() } else { format!("xn--{}", punycode(l)?) });
    }
    let host = labels.join(".");
    if host.is_empty() || host.contains(BAD) || host.contains('%') || host.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return None;
    }
    match ipv4(&host) {
        Ok(Some(ip)) => Some(ip),
        Ok(None) => Some(host),
        Err(()) => None,
    }
}

fn dots(s: &str) -> usize {
    match &*s.to_ascii_lowercase() {
        "." | "%2e" => 1,
        ".." | ".%2e" | "%2e." | "%2e%2e" => 2,
        _ => 0,
    }
}

fn drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && matches!(b[1], b':' | b'|')
}

impl Parts {
    fn special(&self) -> bool {
        special(&self.scheme)
    }
    /// Dokłada kolejne części ścieżki.
    fn walk(&mut self, s: &str) {
        let special = self.special();
        let split = |c: char| c == '/' || special && c == '\\';
        let mut it = s.split(split).peekable();
        while let Some(p) = it.next() {
            let last = it.peek().is_none();
            match dots(p) {
                2 => {
                    if !(self.scheme == "file" && self.path.len() == 1 && drive(&self.path[0])) {
                        self.path.pop();
                    }
                    if last {
                        self.path.push(String::new());
                    }
                }
                1 if last => self.path.push(String::new()),
                1 => {}
                _ => {
                    let mut p = encode(p, PATH);
                    if self.scheme == "file" && self.path.is_empty() && drive(&p) {
                        p.replace_range(1..2, ":");
                    }
                    self.path.push(p);
                }
            }
        }
    }
    fn authority(&mut self, s: &str) -> Option<()> {
        let (login, host) = s.rsplit_once('@').map_or((None, s), |(l, h)| (Some(l), h));
        if let Some(l) = login {
            let (u, p) = l.split_once(':').unwrap_or((l, ""));
            (self.user, self.pass) = (encode(u, USER), encode(p, USER));
        }
        self.host_port(host, login.is_some())
    }
    fn host_port(&mut self, s: &str, login: bool) -> Option<()> {
        let colon = s.rfind(':').filter(|&i| !s[i..].contains(']'));
        let (host, port) = colon.map_or((s, ""), |i| (&s[..i], &s[i + 1..]));
        if host.is_empty() && (self.special() || login || colon.is_some()) {
            return None;
        }
        self.host = Some(if host.is_empty() { String::new() } else { parse_host(host, self.special())? });
        self.port = if port.is_empty() { None } else { Some(port.bytes().all(|b| b.is_ascii_digit()).then(|| port.parse::<u32>().ok())??).filter(|&p| p < 65536).map(|p| p as u16).map(Some)?.filter(|&p| Some(p) != default_port(&self.scheme)) };
        Some(())
    }
    fn tail(&mut self, query: Option<&str>, fragment: Option<&str>) {
        self.query = query.map(|q| encode(q, if self.special() { SPECIAL_QUERY } else { QUERY }));
        self.fragment = fragment.map(|f| encode(f, FRAGMENT));
    }

    pub fn parse(input: &str, base: Option<&Parts>) -> Option<Parts> {
        let s: String = input.trim_matches(|c: char| c <= ' ').chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
        let (rest, fragment) = s.split_once('#').map_or((&*s, None), |(a, b)| (a, Some(b)));
        let scheme = rest.split_once(':').filter(|(s, _)| s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)));
        let mut u = Parts::default();
        let slash = |s: &str, special: bool| s.starts_with('/') || special && s.starts_with('\\');
        if let Some((name, after)) = scheme {
            u.scheme = name.to_ascii_lowercase();
            let sp = u.special();
            // `https:ścieżka` przy podstawie z tym samym schematem jest względne.
            let relative = sp && base.is_some_and(|b| b.scheme == u.scheme) && !(slash(after, true) && slash(&after[1..], true));
            if !(relative && (u.scheme != "file" || !slash(after, true))) {
                let (body, query) = after.split_once('?').map_or((after, None), |(a, b)| (a, Some(b)));
                if sp {
                    let body = if u.scheme == "file" {
                        let n = body.bytes().take(2).take_while(|b| matches!(b, b'/' | b'\\')).count();
                        if n < 2 {
                            u.host = Some(String::new());
                            u.walk(&body[n..]);
                            u.tail(query, fragment);
                            return Some(u);
                        }
                        &body[2..]
                    } else {
                        body.trim_start_matches(['/', '\\'])
                    };
                    let end = body.find(['/', '\\']).unwrap_or(body.len());
                    let (auth, path) = body.split_at(end);
                    if u.scheme == "file" {
                        if drive(auth) {
                            u.host = Some(String::new());
                            u.walk(body);
                            u.tail(query, fragment);
                            return Some(u);
                        }
                        let h = if auth.is_empty() { String::new() } else { parse_host(auth, true)? };
                        u.host = Some(if h == "localhost" { String::new() } else { h });
                    } else {
                        u.authority(auth)?;
                    }
                    u.walk(path.get(1..).unwrap_or(""));
                } else if let Some(body) = body.strip_prefix("//") {
                    let end = body.find('/').unwrap_or(body.len());
                    let (auth, path) = body.split_at(end);
                    u.authority(auth)?;
                    if !path.is_empty() {
                        u.walk(&path[1..]);
                    }
                } else if let Some(body) = body.strip_prefix('/') {
                    u.walk(body);
                } else {
                    u.opaque = Some(encode(body, b""));
                }
                u.tail(query, fragment);
                return Some(u);
            }
            return Parts::relative(after, fragment, base?);
        }
        Parts::relative(rest, fragment, base?)
    }

    fn relative(rest: &str, fragment: Option<&str>, base: &Parts) -> Option<Parts> {
        let mut u = Parts { fragment: None, ..base.clone() };
        if base.opaque.is_some() {
            if !rest.is_empty() || fragment.is_none() {
                return None;
            }
            u.fragment = fragment.map(|f| encode(f, FRAGMENT));
            return Some(u);
        }
        let sp = base.special();
        let slash = |c: Option<char>| c == Some('/') || sp && c == Some('\\');
        let (body, query) = rest.split_once('?').map_or((rest, None), |(a, b)| (a, Some(b)));
        let mut it = body.chars();
        let (first, second) = (it.next(), it.next());
        if slash(first) && slash(second) {
            return Parts::parse(&format!("{}:{rest}{}", base.scheme, fragment.map_or(String::new(), |f| format!("#{f}"))), None);
        }
        if body.is_empty() {
            let q = query.map(|q| encode(q, if sp { SPECIAL_QUERY } else { QUERY })).or(base.query.clone());
            u.tail(None, fragment);
            u.query = q;
            return Some(u);
        }
        if slash(first) {
            u.path.clear();
            u.walk(&body[1..]);
        } else {
            u.path.pop();
            u.walk(body);
        }
        u.tail(query, fragment);
        Some(u)
    }

    fn pathname(&self) -> String {
        match &self.opaque {
            Some(p) => p.clone(),
            None => self.path.iter().map(|p| format!("/{p}")).collect(),
        }
    }
    fn authority_text(&self) -> String {
        let host = self.host.clone().unwrap_or_default();
        self.port.map_or(host.clone(), |p| format!("{host}:{p}"))
    }
    fn href(&self) -> String {
        let mut s = format!("{}:", self.scheme);
        if self.host.is_some() {
            s += "//";
            if !self.user.is_empty() || !self.pass.is_empty() {
                s += &self.user;
                if !self.pass.is_empty() {
                    s += &format!(":{}", self.pass);
                }
                s.push('@');
            }
            s += &self.authority_text();
        } else if self.opaque.is_none() && self.path.len() > 1 && self.path[0].is_empty() {
            s += "/.";
        }
        s += &self.pathname();
        if let Some(q) = &self.query {
            s += &format!("?{q}");
        }
        if let Some(f) = &self.fragment {
            s += &format!("#{f}");
        }
        s
    }
    fn origin(&self) -> String {
        match &*self.scheme {
            "blob" => Parts::parse(&self.pathname(), None).filter(|u| u.scheme == "http" || u.scheme == "https").map_or("null".into(), |u| u.origin()),
            "file" => "null".into(),
            s if default_port(s).is_some() => format!("{s}://{}", self.authority_text()),
            _ => "null".into(),
        }
    }

    /// Ustawia część adresu. Zła wartość nic nie zmienia.
    fn set(&mut self, part: &str, v: &str) {
        let v: String = v.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
        let v = &*v;
        let no_login = self.host.as_deref().unwrap_or_default().is_empty() || self.scheme == "file";
        match part {
            "protocol" => {
                let s = v.split(':').next().unwrap_or_default().to_ascii_lowercase();
                let ok = s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
                if ok && special(&s) == self.special() && !(s == "file" && (self.port.is_some() || !self.user.is_empty())) && !(self.scheme == "file" && no_login && s != "file") {
                    self.scheme = s;
                    self.port = self.port.filter(|&p| Some(p) != default_port(&self.scheme));
                }
            }
            "username" if !no_login => self.user = encode(v, USER),
            "password" if !no_login => self.pass = encode(v, USER),
            "host" | "hostname" if self.opaque.is_none() => {
                let end = v.find(|c| matches!(c, '/' | '?' | '#') || self.special() && c == '\\').unwrap_or(v.len());
                let v = &v[..end];
                let colon = v.rfind(':').filter(|&i| !v[i..].contains(']'));
                let (h, p) = colon.map_or((v, None), |i| (&v[..i], Some(&v[i + 1..])));
                if part == "hostname" && colon.is_some() || h.is_empty() && self.special() && self.scheme != "file" {
                    return;
                }
                if let Some(h) = if h.is_empty() { Some(String::new()) } else { parse_host(h, self.special()) } {
                    self.host = Some(h);
                    if let Some(p) = p.filter(|_| part == "host") {
                        self.set("port", p);
                    }
                }
            }
            "port" if !no_login => {
                let digits = &v[..v.bytes().take_while(u8::is_ascii_digit).count()];
                if v.is_empty() {
                    self.port = None;
                } else if let Ok(p) = digits.parse::<u16>() {
                    self.port = Some(p).filter(|&p| Some(p) != default_port(&self.scheme));
                }
            }
            "pathname" if self.opaque.is_none() => {
                self.path.clear();
                let v = if v.starts_with('/') || self.special() && v.starts_with('\\') { &v[1..] } else { v };
                if !v.is_empty() || self.special() {
                    self.walk(v);
                }
            }
            "search" => {
                let q = v.strip_prefix('?').unwrap_or(v);
                self.query = (!v.is_empty()).then(|| encode(q, if self.special() { SPECIAL_QUERY } else { QUERY }));
            }
            "hash" => self.fragment = (!v.is_empty()).then(|| encode(v.strip_prefix('#').unwrap_or(v), FRAGMENT)),
            _ => {}
        }
    }
}

/// `$.url(adres, podstawa)`: `[href, origin, protocol, username, password, host, hostname, port, pathname, search, hash]` albo `null`.
pub(crate) fn parse(vm: &mut Vm, a: Args) -> R {
    let (s, base) = (arg_text(vm, &a, 0, "URL")?, arg_opt(vm, &a, 1)?);
    let base = match base.map(|b| Parts::parse(&b, None)) {
        Some(None) => return Ok(Value::NULL),
        b => b.flatten(),
    };
    Ok(list(vm, Parts::parse(&s, base.as_ref())))
}

/// `$.urlSet(adres, część, wartość)`: jak `$.url`, ale po zmianie jednej części.
pub(crate) fn set(vm: &mut Vm, a: Args) -> R {
    let [s, part, v] = [0, 1, 2].map(|i| arg_text(vm, &a, i, "URL"));
    let (part, v) = (part?, v?);
    let mut u = Parts::parse(&s?, None);
    if let Some(u) = &mut u {
        u.set(&part, &v);
    }
    Ok(list(vm, u))
}

fn list(vm: &mut Vm, u: Option<Parts>) -> Value {
    let Some(u) = u else { return Value::NULL };
    let sign = |c: &str, v: &Option<String>| v.as_ref().filter(|v| !v.is_empty()).map_or(String::new(), |v| format!("{c}{v}"));
    let all = [
        u.href(),
        u.origin(),
        format!("{}:", u.scheme),
        u.user.clone(),
        u.pass.clone(),
        u.authority_text(),
        u.host.clone().unwrap_or_default(),
        u.port.map_or(String::new(), |p| p.to_string()),
        u.pathname(),
        sign("?", &u.query),
        sign("#", &u.fragment),
    ];
    let v = all.into_iter().map(|s| vm.string(s)).collect();
    vm.array(v).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adresy_wedlug_whatwg() {
        let base = Parts::parse("http://example.org/foo/bar?q#f", None);
        for (s, want) in [
            ("http://user:pass@foo:21/bar;par?b#c", "http://user:pass@foo:21/bar;par?b#c"),
            ("http:foo", "http://example.org/foo/foo"),
            ("../x/./y", "http://example.org/x/y"),
            ("?a=b c", "http://example.org/foo/bar?a=b%20c"),
            ("#ż", "http://example.org/foo/bar?q#%C5%BC"),
            ("//h:80/", "http://h/"),
            ("http://0x7f.1/", "http://127.0.0.1/"),
            ("http://[::1:0:0]:8080/a", "http://[::1:0:0]:8080/a"),
            ("https://ŻÓŁW.pl", "https://xn--w-uga1v8h.pl/"),
            ("mailto:a@b.c", "mailto:a@b.c"),
            ("javascript:alert(1)", "javascript:alert(1)"),
            ("file:///C|/a/../..", "file:///C:/"),
            ("data:text/plain,a b#c", "data:text/plain,a b#c"),
            ("\\\\x\\hello", "http://x/hello"),
            ("https:\\\\a\\b?c\\d", "https://a/b?c\\d"),
            ("non-special://h/../a", "non-special://h/a"),
        ] {
            assert_eq!(Parts::parse(s, base.as_ref()).map(|u| u.href()).as_deref(), Some(want), "{s}");
        }
        for s in ["http://a b/", "http://[1::2::3]", "http://256.256.256.256.256", "https://x:99999/", "http://@/", "http://a%/"] {
            assert_eq!(Parts::parse(s, None), None, "{s}");
        }
        assert_eq!(Parts::parse("x", None), None);
        let mut u = Parts::parse("https://a.b/c", None).unwrap();
        u.set("port", "8080x");
        u.set("host", "z.pl:443");
        u.set("search", "?");
        u.set("hash", "x y");
        assert_eq!(u.href(), "https://z.pl/c?#x%20y");
    }
}
