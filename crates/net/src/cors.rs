//! What a page may ask other servers for and what it may read from them, and when its cookies go along (CORS).

use crate::{
    Url,
    body::Body,
    cache::Headers,
    cancel::Cancel,
    date,
    http::{Client, Request, bad, find, token},
};
use std::{collections::HashMap, io, sync::Mutex};

/// Whether the cookies of a server go with a request to it and whether those from its answer are kept. Cookies of other
/// sites stay blocked in every case.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Credentials {
    /// Never, not even with the server of the page.
    Omit,
    /// Only with the server of the page.
    Same,
    /// With other servers of the same site too. With CORS those servers have to agree.
    #[default]
    Include,
}

impl Credentials {
    /// What the attribute `crossorigin` means: whether the request needs the consent of another server, and its cookies.
    pub fn of(attribute: Option<&str>) -> (bool, Credentials) {
        (attribute.is_some(), if attribute.is_none() { Credentials::Include } else { Credentials::module(attribute) })
    }

    /// The same for a module, which always needs the consent.
    pub fn module(attribute: Option<&str>) -> Credentials {
        if attribute.is_some_and(|a| a.eq_ignore_ascii_case("use-credentials")) { Credentials::Include } else { Credentials::Same }
    }
}

/// What a request does when the server sends it elsewhere.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Redirects {
    #[default]
    Follow,
    /// Only the server asked may answer: a redirect to another one is an error, and that one learns nothing.
    Near,
    /// Any redirect is an error.
    Never,
}

/// The error of an answer that its server doesn't let the page read. Asking again won't help.
pub const REFUSED: &str = "the server does not let this page read the answer (CORS)";

/// A header that may be sent to another server without asking.
fn plain(name: &str, value: &str) -> bool {
    let unsafe_byte = |b: u8| b < 0x20 && b != b'\t' || b == 0x7F || b"\"():<>?@[\\]{}".contains(&b);
    match &*name.to_ascii_lowercase() {
        "accept" => value.len() <= 128 && !value.bytes().any(unsafe_byte),
        "accept-language" | "content-language" => value.len() <= 128 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b" *,-.;=".contains(&b)),
        "content-type" => {
            let m = value.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
            value.len() <= 128 && !value.bytes().any(unsafe_byte) && matches!(&*m, "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain")
        }
        "range" => value.strip_prefix("bytes=").and_then(|r| r.split_once('-')).is_some_and(|(a, b)| {
            let number = |s: &str| s.parse::<u64>().ok().filter(|_| !s.starts_with('+'));
            number(a).is_some_and(|a| b.is_empty() || number(b).is_some_and(|b| a <= b))
        }),
        _ => false,
    }
}

/// Whether forms could always send such a request to other servers, so nobody has to be asked before.
pub fn is_simple(method: &str, headers: &[(String, String)]) -> bool {
    matches!(method, "GET" | "HEAD" | "POST") && unusual(headers).is_empty()
}

/// The names of the headers that need permission, as a server gets them.
fn unusual(headers: &[(String, String)]) -> Vec<String> {
    let mut names: Vec<String> = headers.iter().filter(|(k, v)| !plain(k, v)).map(|h| h.0.to_ascii_lowercase()).collect();
    names.sort();
    names.dedup();
    names
}

/// Whether the server lets the sender read its answer. Without a sender it needs no permission. When cookies may go
/// along, a permission for everybody is not enough.
pub(crate) fn allows(headers: &Headers, sender: Option<&str>, credentials: Credentials) -> bool {
    // Two answers to one question are no answer.
    let get = |name: &str| {
        let mut all = headers.iter().filter(|h| h.0.eq_ignore_ascii_case(name)).map(|h| h.1.trim_matches([' ', '\t']));
        all.next().filter(|_| all.next().is_none())
    };
    let allowed = get("access-control-allow-origin");
    match credentials {
        _ if sender.is_none() => true,
        Credentials::Include => allowed == sender && get("access-control-allow-credentials") == Some("true"),
        _ => allowed == Some("*") || allowed == sender,
    }
}

/// The names that a server lists in all its headers called `name`, or nothing at all when one of them can't be a name.
pub fn listed(headers: &Headers, name: &str) -> Option<Vec<String>> {
    let all = headers.iter().filter(|h| h.0.eq_ignore_ascii_case(name)).flat_map(|h| h.1.split(',')).map(|s| s.trim_matches([' ', '\t'])).filter(|s| !s.is_empty());
    all.map(|s| token(s).then(|| s.to_owned())).collect()
}

/// Whether the target of a redirect names a user. That may be a guess at a password, so it must not lead to other servers.
pub(crate) fn names_user(location: &str) -> bool {
    location.split_once("//").is_some_and(|(_, l)| l.split(['/', '\\', '?', '#']).next().unwrap_or_default().contains('@'))
}

/// How long a permission lasts when the server doesn't say, and at most. The numbers of Chrome.
const LASTS: u64 = 5;
const LONGEST: u64 = 7200;
/// More permissions than that are forgotten all at once.
const MOST: usize = 500;

/// What a server agreed to.
struct Permit {
    until: u64,
    methods: Vec<String>,
    headers: Vec<String>,
}

impl Permit {
    fn read(headers: &Headers, now: u64) -> Option<Permit> {
        let lasts = find(headers, "access-control-max-age").map_or(LASTS, |a| a.trim().parse().unwrap_or(0)).min(LONGEST);
        let names = listed(headers, "access-control-allow-headers")?.iter().map(|h| h.to_ascii_lowercase()).collect();
        Some(Permit { until: now + lasts, methods: listed(headers, "access-control-allow-methods")?, headers: names })
    }

    fn covers(&self, method: &str, headers: &[String], credentials: Credentials) -> bool {
        // With cookies an asterisk is only a strange name.
        let any = |l: &[String]| credentials != Credentials::Include && l.iter().any(|x| x == "*");
        let method = matches!(method, "GET" | "HEAD" | "POST") || any(&self.methods) || self.methods.iter().any(|m| m == method);
        method && headers.iter().all(|h| self.headers.contains(h) || any(&self.headers) && h != "authorization")
    }
}

/// The permissions that servers gave: to whom, for which address, and whether with cookies.
#[derive(Default)]
pub(crate) struct Permits(Mutex<HashMap<(String, String, bool), Permit>>);

impl Permits {
    pub fn forget(&self) {
        self.0.lock().unwrap().clear();
    }
}

impl Client {
    /// Asks the server whether `sender` may send it `req`, unless it said so a moment ago or needs no asking.
    pub(crate) fn permit(&self, req: &Request, sender: &str, cancel: &Cancel) -> io::Result<()> {
        let unusual = unusual(&req.headers);
        if is_simple(&req.method, &req.headers) {
            return Ok(());
        }
        let key = (sender.to_owned(), Url { fragment: None, ..req.url.clone() }.to_string(), req.credentials == Credentials::Include);
        let known = |p: &Permit| p.until > date::now() && p.covers(&req.method, &unusual, req.credentials);
        if self.permits.0.lock().unwrap().get(&key).is_some_and(known) {
            return Ok(());
        }
        let mut headers = vec![("Accept".into(), "*/*".into()), (ASK.into(), req.method.clone())];
        if !unusual.is_empty() {
            headers.push(("Access-Control-Request-Headers".into(), unusual.join(",")));
        }
        let ask = Request { method: "OPTIONS".into(), headers, body: Body::default(), asks: false, redirects: Redirects::Never, ..req.clone() };
        let r = self.send(ask, cancel)?;
        let permit = Permit::read(&r.headers, date::now()).filter(|p| (200..300).contains(&r.status) && p.covers(&req.method, &unusual, req.credentials));
        let permit = permit.ok_or_else(|| bad(REFUSED))?;
        let mut all = self.permits.0.lock().unwrap();
        if all.len() >= MOST {
            all.clear();
        }
        all.insert(key, permit);
        Ok(())
    }
}

const ASK: &str = "Access-Control-Request-Method";

/// Whether a request only asks for permission. Scripts can't set this header.
pub(crate) fn is_question(req: &Request) -> bool {
    req.method == "OPTIONS" && find(&req.headers, ASK).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{answer, serve};

    fn at(host: &str, port: u16, path: &str) -> Url {
        Url::parse(&format!("http://{host}:{port}{path}")).unwrap()
    }

    const HOST: &str = "127.0.0.1";

    /// What `fetch()` on the page `from` sends.
    fn asked(from: &Url, to: Url, credentials: Credentials) -> Request {
        Request { cors: true, asks: true, credentials, ..Request::part(to, from) }
    }

    fn agreed(who: &str, more: &str) -> String {
        format!("Access-Control-Allow-Origin: {who}\r\n{more}")
    }

    /// Every method but GET takes a new connection, and these servers serve one at a time.
    const COOKIES: &str = "Access-Control-Allow-Credentials: true\r\nConnection: close\r\n";

    /// A client that already has a cookie of 127.0.0.1, which ports don't tell apart.
    fn known() -> Client {
        let (port, server) = serve(vec![answer("200 OK", "Set-Cookie: id=7\r\n", "")]);
        let client = Client::default();
        client.get(&at(HOST, port, "/")).unwrap();
        server.join().unwrap();
        client
    }

    #[test]
    fn cookies_by_mode() {
        use Credentials::*;
        // The page's own server, another one of the same site, and one of another site.
        for (page, credentials, sent) in [
            (HOST, Omit, false), (HOST, Same, true), (HOST, Include, true),
            ("near", Omit, false), ("near", Same, false), ("near", Include, true),
            ("localhost", Omit, false), ("localhost", Same, false), ("localhost", Include, false),
        ] {
            let client = known();
            let page = |port| match page {
                HOST => at(HOST, port, "/page"),
                "near" => at(HOST, 1234, "/page"),
                other => at(other, 1234, "/page"),
            };
            // The permission needs the port, which is known only once the server runs, but only for the own server.
            let who = page(1234).origin();
            let (port, server) = serve(vec![answer("200 OK", &(agreed(&who, COOKIES) + "Set-Cookie: new=1\r\n"), "x"), answer("200 OK", "", "")]);
            client.send(asked(&page(port), at(HOST, port, "/a"), credentials), &Cancel::default()).unwrap();
            client.get(&at(HOST, port, "/b")).unwrap();
            let seen = server.join().unwrap();
            assert_eq!(seen[0].contains("Cookie: id=7"), sent, "{who} {credentials:?}");
            assert_eq!(seen[1].contains("new=1"), sent, "{who} {credentials:?}: kept");
        }
    }

    #[test]
    fn consent_with_cookies_names_the_page() {
        use Credentials::*;
        let page = at(HOST, 1234, "/");
        for (headers, plain, strict) in [
            (agreed("*", ""), true, false),
            (agreed("*", COOKIES), true, false),
            (agreed("http://127.0.0.1:1234", ""), true, false),
            (agreed("http://127.0.0.1:1234", COOKIES), true, true),
            (agreed("http://127.0.0.1:1234", "Access-Control-Allow-Credentials: TRUE\r\n"), true, false),
            (agreed("http://127.0.0.1:99", COOKIES), false, false),
        ] {
            for (credentials, ok) in [(Same, plain), (Include, strict)] {
                let (port, server) = serve(vec![answer("200 OK", &headers, "x")]);
                let r = Client::default().send(asked(&page, at(HOST, port, "/"), credentials), &Cancel::default());
                assert_eq!(r.is_ok(), ok, "{headers} {credentials:?}");
                server.join().unwrap();
            }
        }
    }

    #[test]
    fn questions_carry_no_cookies_and_are_remembered() {
        let page = at(HOST, 1234, "/");
        let who = page.origin();
        let client = known();
        let yes = agreed(&who, &format!("{COOKIES}Access-Control-Allow-Methods: PUT\r\nAccess-Control-Allow-Headers: X-A\r\nAccess-Control-Max-Age: 60\r\n"));
        let ok = || answer("200 OK", &agreed(&who, COOKIES), "x");
        let (port, server) = serve(vec![answer("204 x", &(yes.clone() + "Set-Cookie: no=1\r\n"), ""), ok(), ok(), answer("204 x", &yes, ""), ok()]);
        let put = |credentials| Request { method: "PUT".into(), headers: vec![("X-A".into(), "1".into())], ..asked(&page, at(HOST, port, "/"), credentials) };
        for credentials in [Credentials::Include, Credentials::Include, Credentials::Same] {
            client.send(put(credentials), &Cancel::default()).unwrap();
        }
        let seen = server.join().unwrap();
        let methods: Vec<&str> = seen.iter().map(|s| s.split(' ').next().unwrap()).collect();
        assert_eq!(methods, ["OPTIONS", "PUT", "PUT", "OPTIONS", "PUT"]);
        assert!(seen[0].contains("Access-Control-Request-Method: PUT\r\n") && seen[0].contains("Access-Control-Request-Headers: x-a\r\n"));
        assert_eq!(seen.iter().map(|s| s.contains("Cookie: ")).collect::<Vec<_>>(), [false, true, true, false, false]);
        assert!(!seen.iter().any(|s| s.contains("no=1")));
    }

    #[test]
    fn an_asterisk_is_only_a_name_with_cookies() {
        let page = at(HOST, 1234, "/");
        let any = agreed(&page.origin(), &format!("{COOKIES}Access-Control-Allow-Methods: *\r\nAccess-Control-Allow-Headers: *\r\n"));
        for (method, header, credentials, ok) in [
            ("PUT", "X-A", Credentials::Same, true),
            ("PUT", "X-A", Credentials::Include, false),
            ("GET", "X-A", Credentials::Include, false),
            // Not even without cookies does an asterisk mean this one.
            ("GET", "Authorization", Credentials::Same, false),
        ] {
            let mut answers = vec![answer("204 x", &any, "")];
            answers.extend(ok.then(|| answer("200 OK", &any, "x")));
            let (port, server) = serve(answers);
            let req = Request { method: method.into(), headers: vec![(header.into(), "1".into())], ..asked(&page, at(HOST, port, "/"), credentials) };
            assert_eq!(Client::default().send(req, &Cancel::default()).is_ok(), ok, "{method} {header} {credentials:?}");
            server.join().unwrap();
        }
    }

    #[test]
    fn answers_with_and_without_cookies_stay_apart() {
        let page = at(HOST, 1234, "/");
        let head = agreed(&page.origin(), &format!("{COOKIES}Cache-Control: max-age=60\r\n"));
        let (port, server) = serve(vec![answer("200 OK", &head, "private"), answer("200 OK", &head, "public")]);
        let client = known();
        let get = |c| client.send(asked(&page, at(HOST, port, "/"), c), &Cancel::default()).unwrap().body.to_vec();
        for _ in 0..2 {
            assert_eq!(get(Credentials::Include), b"private");
            assert_eq!(get(Credentials::Same), b"public");
        }
        server.join().unwrap();
    }

    #[test]
    fn a_redirect_through_another_server() {
        let own = |port| at(HOST, port, "/page");
        // Back to the page's own server: it has to agree now, and hears "null" from nobody in particular.
        for (allow, ok) in [("", false), ("null", true)] {
            let (port, home) = serve(vec![answer("200 OK", &if allow.is_empty() { String::new() } else { agreed(allow, "") }, "x")]);
            let (far, other) = serve(vec![answer("302 x", &agreed("*", &format!("Location: http://127.0.0.1:{port}/b\r\n")), "")]);
            let r = known().send(asked(&own(port), at(HOST, far, "/a"), Credentials::Same), &Cancel::default());
            assert_eq!(r.is_ok(), ok);
            assert!(other.join().unwrap()[0].contains(&format!("Origin: http://127.0.0.1:{port}\r\n")));
            let seen = home.join().unwrap();
            assert!(seen[0].contains("Origin: null\r\n") && !seen[0].contains("Cookie: "));
        }
        let (port, server) = serve(vec![answer("302 x", "Location: /b\r\n", "")]);
        let never = Request { redirects: Redirects::Never, ..asked(&own(port), at(HOST, port, "/a"), Credentials::Same) };
        assert!(Client::default().send(never, &Cancel::default()).is_err());
        assert_eq!(server.join().unwrap().len(), 1);
    }

    #[test]
    fn a_redirect_with_a_user() {
        for (user, ok) in [("", true), ("user@", false), (":word@", false)] {
            let (far, _) = serve(vec![answer("200 OK", &agreed("*", ""), "x")]);
            let (near, _) = serve(vec![answer("302 x", &format!("Location: http://{user}localhost:{far}/b\r\n"), "")]);
            let r = Client::default().send(asked(&at(HOST, near, "/page"), at(HOST, near, "/a"), Credentials::Same), &Cancel::default());
            assert_eq!(r.is_ok(), ok, "{user}");
        }
        assert!(names_user("http://a@b/") && names_user("//a:b@c") && !names_user("/a@b") && !names_user("http://b/?a//c@d") && !names_user("http:/x"));
    }

    #[test]
    fn lists_and_doubled_headers() {
        let h = |l: &[(&str, &str)]| l.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Headers>();
        assert_eq!(listed(&h(&[("X", "a,, b"), ("x", ""), ("X", "c")]), "x").unwrap(), ["a", "b", "c"]);
        assert!(listed(&h(&[("X", "a"), ("X", "b c")]), "x").is_none() && listed(&h(&[("X", "a\u{c}")]), "x").is_none());
        let origin = "Access-Control-Allow-Origin";
        assert!(allows(&h(&[(origin, " * ")]), Some("a"), Credentials::Same));
        assert!(!allows(&h(&[(origin, "*"), (origin, "a")]), Some("a"), Credentials::Same));
    }

    #[test]
    fn the_attribute() {
        use Credentials::*;
        assert_eq!([None, Some(""), Some("anonymous"), Some("USE-credentials")].map(Credentials::of), [(false, Include), (true, Same), (true, Same), (true, Include)]);
        assert_eq!([None, Some("use-credentials")].map(Credentials::module), [Same, Include]);
    }
}
