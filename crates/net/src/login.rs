//! Names and passwords for servers that ask with `WWW-Authenticate: Basic`, as routers do.
//!
//! They live in memory only and belong to one origin. Other browsers send them with anything that asks for that origin, so
//! a page from the internet can order a router around by naming it in an `<img>`. Here only the origin's own pages can.

use crate::{
    Credentials, Request, Response, Url,
    cookies::trusted,
    cors::is_question,
    http::{Client, encode64},
};
use std::{collections::HashMap, sync::Mutex};

/// The header `Authorization` for every origin the reader signed in to.
pub(crate) type Logins = Mutex<HashMap<String, String>>;

/// Whether a header `WWW-Authenticate` offers `Basic`. It may offer more ways in one line, with commas also inside quotes.
fn offers_basic(line: &str) -> bool {
    let mut quoted = false;
    let mut parts = line.split(|c| {
        quoted ^= c == '"';
        c == ',' && !quoted
    });
    parts.any(|p| p.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("basic")))
}

impl Response {
    /// Whether the server wants a name and a password that we can give.
    pub fn wants_login(&self) -> bool {
        self.status == 401 && self.url.is_http() && self.headers.iter().any(|h| h.0.eq_ignore_ascii_case("www-authenticate") && offers_basic(&h.1))
    }
}

impl Url {
    /// Whether nobody on the way can read what is sent there.
    pub fn is_private(&self) -> bool {
        trusted(self)
    }
}

impl Request {
    /// Whether nobody but the server's own pages, or the reader following a link, stands behind the request.
    fn is_own(&self) -> bool {
        let far = self.crosses() || self.strayed;
        self.credentials != Credentials::Omit && !is_question(self) && self.within.iter().all(|w| w.origin() == self.url.origin()) && (!far || self.navigation && self.reads())
    }
}

impl Client {
    /// Remembers a name and a password for the origin of `url`, until the program ends.
    pub fn sign_in(&self, url: &Url, name: &str, password: &str) {
        let value = format!("Basic {}", encode64(format!("{name}:{password}").as_bytes()));
        self.logins.lock().unwrap().insert(url.origin(), value);
    }

    /// The header `Authorization` of a request.
    pub(crate) fn login_for(&self, req: &Request) -> Option<String> {
        self.logins.lock().unwrap().get(&req.url.origin()).filter(|_| req.is_own()).cloned()
    }

    /// Forgets a login that the server has just refused to a page.
    pub(crate) fn refused(&self, req: &Request, status: u16) {
        if status == 401 && req.navigation && let Some(sent) = self.login_for(req) {
            self.logins.lock().unwrap().retain(|o, v| *o != req.url.origin() || *v != sent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ways_to_sign_in() {
        for yes in ["Basic realm=\"x\"", "basic", "Digest realm=\"a, b\", nonce=\"c\", Basic realm=\"d\"", "Negotiate, Basic"] {
            assert!(offers_basic(yes), "{yes}");
        }
        for no in ["", "Digest realm=\"x\"", "Digest realm=\"a, Basic b\"", "Bearer basic", "Digest a=1, basic=2"] {
            assert!(!offers_basic(no), "{no}");
        }
    }

    #[test]
    fn a_login_goes_to_its_own_origin_only() {
        let (c, at) = (Client::default(), |s: &str| Url::parse(s).unwrap());
        let router = at("http://192.168.1.1/x");
        c.sign_in(&router, "ż", "a:b");
        let page: Request = router.clone().into();
        assert_eq!(c.login_for(&page).as_deref(), Some("Basic xbw6YTpi"));
        for other in ["http://192.168.1.1:8080/", "https://192.168.1.1/", "http://192.168.1.10/"] {
            assert_eq!(c.login_for(&at(other).into()), None, "{other}");
        }
        let (own, far) = (at("http://192.168.1.1/"), at("https://strona.pl/"));
        let near = at("http://192.168.1.1:8080/");
        let yes = |r: Request| c.login_for(&r).is_some();
        assert!(yes(Request::part(router.clone(), &own)));
        for page in [&far, &near] {
            assert!(!yes(Request::part(router.clone(), page)));
            assert!(!yes(Request { credentials: Credentials::Include, cors: true, ..Request::part(router.clone(), page) }));
            // A link is the reader's own step, while a form of another page is not.
            assert!(yes(Request { from: Some(page.clone()), ..router.clone().into() }));
            assert!(!yes(Request { from: Some(page.clone()), ..Request::post(router.clone(), "text/plain", b"x".to_vec()) }));
            assert!(!yes(Request { within: vec![page.clone(), own.clone()].into(), ..Request::part(router.clone(), &own) }));
        }
        assert!(!yes(Request { strayed: true, ..Request::part(router.clone(), &own) }));
        assert!(!yes(Request { credentials: Credentials::Omit, ..Request::part(router.clone(), &own) }));
        // A picture that is refused says nothing about the page.
        c.refused(&Request::part(router.clone(), &own), 401);
        assert!(yes(page.clone()));
        c.refused(&page, 401);
        assert!(!yes(page.clone()));
        c.sign_in(&router, "a", "b");
        c.wipe_cookies();
        assert!(!yes(page));
    }
}
