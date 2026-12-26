//! The headers `Sec-Fetch-*`: they tell a server who asks and what for, so that it can refuse a request forged by
//! another site. (W3C Fetch Metadata Request Headers) And `Referer`, by which it learns where the reader comes from.

use crate::{Request, Url, cookies::trusted, site::same_site};

/// What a page lets others know about where the reader comes from (`Referrer-Policy`). It can only hide more than we do by
/// ourselves: a policy that would give the full address to other servers counts as the usual one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Refer {
    /// The whole address for its own server, only the server for others.
    #[default]
    Usual,
    /// Only the server, also for its own.
    Server,
    /// Nothing for others.
    Own,
    Nothing,
}

impl Refer {
    /// The last word that we know, as newer ones follow older ones.
    pub fn read(policy: &str) -> Option<Refer> {
        policy.rsplit(',').find_map(|w| match &*w.trim().to_ascii_lowercase() {
            "no-referrer" | "never" => Some(Refer::Nothing),
            "same-origin" => Some(Refer::Own),
            "origin" | "strict-origin" => Some(Refer::Server),
            "no-referrer-when-downgrade" | "origin-when-cross-origin" | "strict-origin-when-cross-origin" | "unsafe-url" | "default" | "always" | "origin-when-crossorigin" => Some(Refer::Usual),
            _ => None,
        })
    }

    /// This one, unless the element or the request has its own.
    pub fn or(self, own: Refer) -> Refer {
        if own == Refer::Usual { self } else { own }
    }

    /// What `to` learns about `from`. After HTTPS nothing goes over an open line.
    pub fn text(self, from: &Url, to: &Url) -> Option<String> {
        let own = from.origin() == to.origin();
        if !from.is_http() || from.scheme == "https" && to.scheme == "http" || self == Refer::Nothing || self == Refer::Own && !own {
            return None;
        }
        Some(if own && self != Refer::Server { Url { fragment: None, ..from.clone() }.to_string() } else { from.origin() + "/" })
    }
}

impl Request {
    /// Whether the page that asks is from another site than the address.
    fn is_foreign(&self) -> bool {
        self.from.as_ref().is_some_and(|f| !same_site(f, &self.url))
    }

    /// Notes where the request has been, before it goes on to another address.
    pub(crate) fn note_hop(&mut self) {
        self.strayed |= self.crosses();
        self.abroad |= self.is_foreign();
    }

    /// The headers for the server at the current address. They go only where nobody on the way can read them.
    pub(crate) fn metadata(&self) -> Vec<(&'static str, &'static str)> {
        if !trusted(&self.url) {
            return vec![];
        }
        let relation = match () {
            _ if self.navigation && self.from.is_none() => "none",
            _ if self.abroad || self.is_foreign() => "cross-site",
            _ if self.strayed || self.crosses() => "same-site",
            _ => "same-origin",
        };
        let mode = match () {
            _ if self.navigation => "navigate",
            _ if self.own => "same-origin",
            _ if self.cors => "cors",
            _ => "no-cors",
        };
        let mut out = vec![("Sec-Fetch-Site", relation), ("Sec-Fetch-Mode", mode), ("Sec-Fetch-Dest", self.dest)];
        // Without a page behind it, it is the reader who asks.
        if self.navigation && (self.activated || self.from.is_none()) {
            out.push(("Sec-Fetch-User", "?1"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Url;

    fn at(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn told(r: &Request) -> String {
        r.metadata().iter().map(|h| h.1).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn what_others_learn_about_the_page() {
        let from = at("https://a.example/x?secret#y");
        let tell = |policy: &str, to: &str| Refer::read(policy).unwrap_or_default().text(&from, &at(to)).unwrap_or_default();
        for (policy, own, other) in [
            ("", "https://a.example/x?secret", "https://a.example/"),
            ("no-referrer", "", ""),
            ("Same-Origin", "https://a.example/x?secret", ""),
            ("strict-origin", "https://a.example/", "https://a.example/"),
            ("unsafe-url", "https://a.example/x?secret", "https://a.example/"),
            ("no-referrer, something-new", "", ""),
            ("no-referrer, strict-origin-when-cross-origin", "https://a.example/x?secret", "https://a.example/"),
        ] {
            assert_eq!((&*tell(policy, "https://a.example/z"), &*tell(policy, "https://b.example/")), (own, other), "{policy}");
            assert_eq!(tell(policy, "http://a.example/"), "", "{policy}");
        }
        assert_eq!(Refer::default().text(&at("file:///x"), &from), None);
    }

    #[test]
    fn who_asks_and_what_for() {
        let (own, near, far) = (at("https://a.pl/"), at("https://b.a.pl/"), at("https://c.pl/"));
        let link = |from: &Url| Request { from: Some(from.clone()), ..own.clone().into() };
        let part = |from: &Url| Request::part(own.clone(), from);
        for (r, want) in [
            (own.clone().into(), "none navigate document ?1"),
            (link(&own), "same-origin navigate document"),
            (Request { activated: true, ..link(&far) }, "cross-site navigate document ?1"),
            (Request { dest: "iframe", ..link(&near) }, "same-site navigate iframe"),
            (part(&own), "same-origin no-cors empty"),
            // Another scheme or port is another origin, and another scheme is another site too.
            (part(&at("https://a.pl:8080/")), "same-site no-cors empty"),
            (part(&at("http://a.pl/")), "cross-site no-cors empty"),
            (Request { cors: true, dest: "font", activated: true, ..part(&far) }, "cross-site cors font"),
            (Request { own: true, cors: true, dest: "worker", ..part(&own) }, "same-origin same-origin worker"),
            (Request { url: at("http://a.pl/"), ..part(&own) }, ""),
            (Request { url: at("http://127.0.0.1:81/"), ..part(&own) }, "cross-site no-cors empty"),
        ] {
            assert_eq!(told(&r), want);
        }
    }

    #[test]
    fn a_redirect_does_not_hide_where_it_led() {
        let hop = |from: Option<&str>, path: &[&str]| {
            let mut r = Request { from: from.map(at), ..at(path[0]).into() };
            for next in &path[1..] {
                r.note_hop();
                r.url = at(next);
            }
            told(&r)
        };
        let (a, b, c) = ("https://a.pl/", "https://b.a.pl/", "https://c.pl/");
        assert_eq!(hop(Some(a), &[a, a]), "same-origin navigate document");
        assert_eq!(hop(Some(a), &[b, a]), "same-site navigate document");
        assert_eq!(hop(Some(a), &[c, a]), "cross-site navigate document");
        assert_eq!(hop(Some(a), &[c, b, a]), "cross-site navigate document");
        assert_eq!(hop(Some(c), &[a, c]), "cross-site navigate document");
        assert_eq!(hop(None, &[c, a]), "none navigate document ?1");
    }
}
