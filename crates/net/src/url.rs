//! Adresy URL w zakresie potrzebnym przeglądarce.

use std::borrow::Cow;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Url {
    pub scheme: String,
    pub host: String,
    pub port: Option<u16>,
    /// Ścieżka razem z zapytaniem. Dla `data:` cała treść.
    pub path: String,
    pub fragment: Option<String>,
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.hierarchical() { write!(f, "{}://{}", self.scheme, self.authority())? } else { write!(f, "{}:", self.scheme)? }
        write!(f, "{}", self.path)?;
        self.fragment.as_ref().map_or(Ok(()), |h| write!(f, "#{h}"))
    }
}

/// Koduje znaki niedozwolone w adresie. Istniejące `%xx` zostają.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b <= b' ' || b >= 0x7F || matches!(b, b'"' | b'<' | b'>' | b'`') {
            out += &format!("%{b:02X}");
        } else {
            out.push(b as char);
        }
    }
    out
}

/// Usuwa `.` i `..` ze ścieżki, bez zapytania.
fn normalize(path: &str) -> String {
    let (path, query) = path.find('?').map_or((path, ""), |i| path.split_at(i));
    let mut out: Vec<&str> = Vec::new();
    let mut parts = path.split('/').skip(1).peekable();
    while let Some(p) = parts.next() {
        let last = parts.peek().is_none();
        match p {
            "." | ".." => {
                if p == ".." {
                    out.pop();
                }
                if last {
                    out.push("");
                }
            }
            p => out.push(p),
        }
    }
    format!("/{}{query}", out.join("/"))
}

impl Url {
    fn hierarchical(&self) -> bool {
        matches!(self.scheme.as_str(), "http" | "https" | "file")
    }

    pub fn is_http(&self) -> bool {
        matches!(self.scheme.as_str(), "http" | "https")
    }

    pub fn authority(&self) -> String {
        self.port.map_or(self.host.clone(), |p| format!("{}:{p}", self.host))
    }

    /// Pochodzenie, czyli granica zaufania między serwerami.
    pub fn origin(&self) -> String {
        format!("{}://{}", self.scheme, self.authority())
    }

    pub fn port_or_default(&self) -> u16 {
        self.port.unwrap_or(if self.scheme == "https" { 443 } else { 80 })
    }

    pub fn parse(s: &str) -> Option<Url> {
        let s = s.trim_matches(|c| c <= ' ');
        let gaps = |c| matches!(c, '\t' | '\n' | '\r');
        // A picture written into its address may be hundreds of kilobytes long, and is seldom broken into lines.
        let s = if s.contains(gaps) { Cow::Owned(s.replace(gaps, "")) } else { Cow::Borrowed(s) };
        let (scheme, rest) = s.split_once(':')?;
        if !scheme.starts_with(|c: char| c.is_ascii_alphabetic()) || !scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)) {
            return None;
        }
        let scheme = scheme.to_ascii_lowercase();
        if scheme == "data" {
            return Some(Url { scheme, host: String::new(), port: None, path: rest.to_owned(), fragment: None });
        }
        let (rest, fragment) = rest.split_once('#').map_or((rest, None), |(a, b)| (a, Some(encode(b))));
        let mut url = Url { scheme, host: String::new(), port: None, path: encode(rest), fragment };
        if !url.hierarchical() {
            return Some(url);
        }
        let rest = rest.replace('\\', "/");
        let rest = rest.strip_prefix("//").unwrap_or(&rest);
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(end);
        // Dane logowania w adresie pomijamy, bo służą głównie do podszywania się.
        let authority = authority.rsplit('@').next().unwrap_or_default();
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !p.contains(']') => (h, if p.is_empty() { None } else { Some(p.parse().ok()?) }),
            _ => (authority, None),
        };
        url.host = if url.is_http() { crate::host(host)? } else { host.to_ascii_lowercase() };
        url.port = port.filter(|&p| p != if url.scheme == "https" { 443 } else { 80 });
        url.path = normalize(&encode(&if path.starts_with('/') { path.to_owned() } else { format!("/{path}") }));
        Some(url)
    }

    /// Adres względny wobec tego.
    pub fn join(&self, s: &str) -> Option<Url> {
        let s = s.trim_matches(|c| c <= ' ');
        if let Some(u) = Url::parse(s) {
            return Some(u);
        }
        // With a server that can't exist the address is wrong, not a path on this one.
        if s.split_once(':').is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
            return None;
        }
        if let Some(f) = s.strip_prefix('#') {
            return Some(Url { fragment: Some(encode(f)), ..self.clone() });
        }
        if !self.hierarchical() {
            return None;
        }
        if s.starts_with("//") {
            return Url::parse(&format!("{}:{s}", self.scheme));
        }
        let own = self.path.split('?').next().unwrap_or("/");
        let path = match s.chars().next() {
            None => self.path.clone(),
            Some('/') => s.to_owned(),
            Some('?') => format!("{own}{s}"),
            _ => format!("{}{s}", &own[..own.rfind('/').map_or(0, |i| i + 1)]),
        };
        Url::parse(&format!("{}://{}{path}", self.scheme, self.authority()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adresy() {
        let base = Url::parse("https://Ex.com:443/a/b/c.html?q=1#x").unwrap();
        assert_eq!(base.to_string(), "https://ex.com/a/b/c.html?q=1#x");
        for (rel, want) in [
            ("d.png", "https://ex.com/a/b/d.png"),
            ("../d.png?a=../b", "https://ex.com/a/d.png?a=../b"),
            ("../../../d", "https://ex.com/d"),
            ("/x y/ż", "https://ex.com/x%20y/%C5%BC"),
            ("//cdn.net:8080/z", "https://cdn.net:8080/z"),
            ("?p=2", "https://ex.com/a/b/c.html?p=2"),
            ("#top", "https://ex.com/a/b/c.html?q=1#top"),
            ("http://o.org", "http://o.org/"),
            ("mailto:a@b.c", "mailto:a@b.c"),
            (".", "https://ex.com/a/b/"),
        ] {
            assert_eq!(base.join(rel).unwrap().to_string(), want, "{rel}");
        }
        assert_eq!(Url::parse("https://bank.pl@evil.com/").unwrap().host, "evil.com");
        // One server has one name, however a page writes it.
        for (written, name) in [
            ("bücher.example", "xn--bcher-kva.example"),
            ("ПРИМЕР.example", "xn--e1afmkfd.example"),
            ("例え。example", "xn--r8jz45g.example"),
            ("аpple.example", "xn--pple-43d.example"),
            ("ex%61mple.org", "example.org"),
            ("2130706433", "127.0.0.1"),
            ("0x7f.1", "127.0.0.1"),
            ("[0:0::1]", "[::1]"),
            ("9gag.com", "9gag.com"),
        ] {
            assert_eq!(base.join(&format!("https://{written}/x")).unwrap().to_string(), format!("https://{name}/x"));
        }
        for wrong in ["https://a%2Fb/", "https://a<b/", "https://1.2.3.400/", "http://%zz/", "https://[::1/"] {
            assert_eq!(base.join(wrong), None, "{wrong}");
        }
        assert!(Url::parse("https:///").is_none());
        assert!(Url::parse("https://a b/").is_none());
    }
}
