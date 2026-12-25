//! The headers `Sec-Fetch-*`: they tell a server who asks and what for, so that it can refuse a request forged by
//! another site. (W3C Fetch Metadata Request Headers)

use crate::{Request, cookies::trusted, site::same_site};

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
