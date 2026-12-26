//! Klient HTTP: żądania, przekierowania i pula połączeń. Tu jest też HTTP/1.1, a HTTP/2 w `h2`.

use crate::{
    Url,
    alive::{self, Moment},
    body::Body,
    budget::{Budget, Share, full},
    cache::{Cache, Headers, Hit, MAX_ENTRY, Raw, forbidden},
    cancel::Cancel,
    cookies::{Access, Changes, Jar, trusted},
    cors::{Credentials, Permits, REFUSED, Redirects, allows, is_question, names_user},
    date,
    h2::{Again, Connection},
    login::Logins,
    metadata::Refer,
    site::{same_site, site},
    trace,
};
use std::{
    collections::{HashMap},
    io::{self, BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// For connecting, and for bytes that the server should take from us.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(20);
/// For the status and the headers of an answer. After them a server may be silent as long as it likes: that is how chats
/// and notifications work. `alive` notices when it is gone.
pub(crate) const HEAD: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 300 });
/// The same when the reader of the page waits for the answer: see [`Request::awaited`].
const BRIEF: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });
/// A connection that nobody used for so long is closed instead of being used again.
pub(crate) const IDLE: Duration = Duration::from_secs(60);
pub(crate) const MAX_BODY: u64 = 64 << 20;
pub(crate) const MAX_HEADERS: u64 = 256 << 10;
const MAX_REDIRECTS: usize = 20;
/// Tyle połączeń HTTP/1.1 naraz do jednego serwera otwierają przeglądarki.
const PER_HOST: usize = 6;
/// Ile razy próbujemy, gdy serwer sam przyznaje, że nie zaczął żądania.
const ATTEMPTS: usize = 3;
/// Przedstawiamy się własną nazwą. Udawanie Chrome szkodzi: łączymy się inaczej niż on i DuckDuckGo bierze nas za robota.
/// Wyjątkiem jest Google Fonts, bo nieznanym przeglądarkom wysyła wielokrotnie większe pliki, a ze starszych
/// adresów takie bez polskich liter.
/// Nazwa przeglądarki wysyłana serwerowi `host`. Skrypty widzą tę samą.
pub fn agent(host: &str) -> String {
    let compat = if host == "fonts.googleapis.com" { "Chrome/143.0.0.0 Safari/537.36 " } else { "" };
    format!("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) {compat}Rustafari/{}", env!("CARGO_PKG_VERSION"))
}

/// Żądanie. Z samego adresu powstaje takie jak po wpisaniu go w pasku.
#[derive(Clone, PartialEq, Debug)]
pub struct Request {
    pub url: Url,
    pub method: String,
    /// Dodatkowe nagłówki. Zastępują domyślne o tej samej nazwie.
    pub headers: Headers,
    pub body: Body,
    /// Strona, z której pochodzi żądanie. Brak oznacza człowieka i pasek adresu.
    pub from: Option<Url>,
    /// Czy odpowiedź zastąpi stronę w oknie, czy jest tylko jej częścią (obraz, styl).
    pub navigation: bool,
    /// Tryb CORS, w którym obcy serwer musi się zgodzić na użycie odpowiedzi. Tak działają fonty i `fetch()`.
    pub cors: bool,
    /// The mode `same-origin`: only the server asked may answer. A redirect to another one is an error, and that one learns nothing.
    pub own: bool,
    /// What the answer is for, in the words of `Sec-Fetch-Dest`.
    pub dest: &'static str,
    pub refer: Refer,
    /// Whether an action of the reader started this navigation.
    pub activated: bool,
    /// The parser stands still until it comes, so a server that says nothing gets less time.
    pub awaited: bool,
    pub credentials: Credentials,
    /// Another server has to agree in advance to a method or headers that forms can't send. Scripts ask like this.
    pub asks: bool,
    pub redirects: Redirects,
    /// `Client` notes here that the request has been at another server than the page's.
    pub strayed: bool,
    /// The same for another site.
    pub abroad: bool,
    /// And that such a server sent it on to yet another one, so nobody can say any more who really asks.
    pub lost: bool,
    /// Raised when another server than the page's takes part, before anything it sends is given to anybody.
    pub foreign: Mark,
    /// Pyta serwer także wtedy, gdy zapisana odpowiedź jest świeża.
    pub reload: bool,
    pub rank: Rank,
    /// Asked for before the page needs it, by `Client::prefetch`.
    pub ahead: bool,
    /// Strony, w których ramkach leży ta, która zamawia, od najwyższej. Z obcych witryn odbierają jej ciasteczka.
    pub within: Arc<[Url]>,
}

/// A note that all copies of a request share. It says what has happened, so requests don't differ by it.
#[derive(Clone, Debug, Default)]
pub struct Mark(Arc<AtomicBool>);

impl Mark {
    pub fn is_on(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    pub fn raise(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl PartialEq for Mark {
    fn eq(&self, _: &Mark) -> bool {
        true
    }
}

/// The order in which a server should send the parts of a page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Rank {
    /// The first picture waits for it: a sheet or a blocking script.
    #[default]
    Now,
    /// The rest of the page waits for it, for example a deferred script.
    Soon,
    /// Waits until everything else has at least been asked for. This is how we order images.
    Late,
}

impl From<Url> for Request {
    fn from(url: Url) -> Self {
        Request { url, method: "GET".into(), headers: vec![], body: Body::default(), from: None, navigation: true, cors: false, own: false, dest: "document", refer: Refer::default(), activated: false, awaited: false, credentials: Credentials::default(), asks: false, redirects: Redirects::default(), strayed: false, abroad: false, lost: false, foreign: Mark::default(), reload: false, rank: Rank::default(), ahead: false, within: Arc::default() }
    }
}

impl Request {
    /// Część strony `page`: arkusz, obraz albo font.
    pub fn part(url: Url, page: &Url) -> Self {
        Request { from: Some(page.clone()), navigation: false, dest: "empty", ..url.into() }
    }

    /// Formularz albo inna treść wysyłana na serwer.
    pub fn post(url: Url, kind: &str, body: impl Into<Body>) -> Self {
        Request { method: "POST".into(), headers: vec![("Content-Type".into(), kind.into())], body: body.into(), ..url.into() }
    }

    pub(crate) fn reads(&self) -> bool {
        matches!(self.method.as_str(), "GET" | "HEAD")
    }

    /// Metoda i treść po przekierowaniu. Nowy adres ustawia wywołujący.
    fn redirect(&mut self, status: u16) {
        if self.method == "POST" && matches!(status, 301 | 302) || !self.reads() && status == 303 {
            self.method = "GET".into();
            self.body.clear();
            self.headers.retain(|h| !h.0.to_ascii_lowercase().starts_with("content-"));
        }
    }

    pub(crate) fn crosses(&self) -> bool {
        self.from.as_ref().is_some_and(|f| f.origin() != self.url.origin())
    }

    /// How long the server may take for the head of the answer.
    pub(crate) fn patience(&self) -> Duration {
        if self.awaited { BRIEF } else { HEAD }
    }

    /// Who asks, as servers see it.
    fn origin(&self) -> String {
        self.from.as_ref().filter(|_| !self.lost).map_or("null".into(), sender)
    }

    /// The one that the server has to allow to read the answer, if it has to.
    fn reader(&self) -> Option<String> {
        (self.cors && self.url.is_http() && (self.crosses() || self.strayed)).then(|| self.origin())
    }

    /// Whether the request is made in the reader's name, so that its answer may change what the browser keeps.
    fn is_personal(&self) -> bool {
        let far = self.crosses() || self.strayed;
        !(self.credentials == Credentials::Omit || self.credentials == Credentials::Same && far || is_question(self))
    }

    /// The pages that ask, from the one of the tab. None when the tab itself goes somewhere.
    fn askers(&self) -> impl Iterator<Item = &Url> {
        self.within.iter().chain(self.from.as_ref().filter(|_| !self.navigation))
    }

    /// The page of the tab the request belongs to. Every such site has its own cache.
    fn top(&self) -> &Url {
        self.askers().next().unwrap_or(&self.url)
    }

    /// A page that came over a secure connection takes nothing over an open one, where anybody on the way could read the
    /// request or put a script into the answer. Other browsers refuse such scripts and move only pictures to HTTPS. One rule
    /// for everything is as safe, and mends more pages.
    fn stay_secure(&mut self) {
        if self.url.scheme == "http" && !trusted(&self.url) && self.askers().any(|u| u.scheme == "https") {
            self.url.scheme = "https".into();
        }
    }

    /// Whether cookies may be sent and taken. Those of third parties are blocked.
    fn access(&self) -> Option<Access> {
        if !self.is_personal() {
            return None;
        }
        if self.within.iter().any(|w| !same_site(w, &self.url)) {
            return None;
        }
        match &self.from {
            Some(f) if !same_site(f, &self.url) => match self.navigation {
                false => None,
                // The reader hasn't gone anywhere: some frame of another site sends itself or its neighbour to this address.
                true if !self.within.is_empty() => Some(Access::CrossFrame),
                true if self.reads() => Some(Access::CrossLink),
                true => Some(Access::CrossPost),
            },
            _ => Some(Access::Same),
        }
    }

    /// Nie przepuszcza znaków, którymi dałoby się dopisać drugie żądanie.
    fn valid(&self) -> bool {
        token(&self.method) && self.headers.iter().all(|h| token(&h.0) && !h.1.contains(['\r', '\n', '\0']))
    }
}

#[derive(Clone)]
pub struct Response {
    /// Adres po przekierowaniach.
    pub url: Url,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// Nieskompresowana treść jest wspólna z pamięcią podręczną, więc obrazy nie leżą w RAM dwa razy.
    pub body: Arc<[u8]>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        find(&self.headers, name)
    }

    /// The type of the content without its parameters.
    pub fn kind(&self) -> String {
        self.header("content-type").unwrap_or_default().split(';').next().unwrap_or_default().trim().to_ascii_lowercase()
    }

    /// Whether the server calls the content a script.
    pub fn is_script(&self) -> bool {
        self.kind().split_once('/').is_some_and(|(a, b)| matches!(a, "text" | "application") && (b.starts_with("javascript") || matches!(b, "x-javascript" | "ecmascript" | "x-ecmascript" | "jscript" | "livescript")))
    }

    /// Whether the server forbids to take the content for anything but what it says.
    fn is_strict(&self) -> bool {
        self.header("x-content-type-options").is_some_and(|o| o.split(',').next().unwrap_or_default().trim().eq_ignore_ascii_case("nosniff"))
    }

    /// Whether the content may run as a script. Many servers give scripts a wrong type, but a picture or a table that somebody
    /// sent to a server must not become one.
    pub fn may_run(&self) -> bool {
        let kind = self.kind();
        !(kind == "text/csv" || ["image/", "audio/", "video/"].iter().any(|k| kind.starts_with(k)) || self.is_strict() && !self.is_script())
    }

    /// Whether the content may be a sheet of the page at `page`. Read as one, a private page of another server would give parts of
    /// its text away.
    pub fn may_style(&self, page: &Url) -> bool {
        let kind = self.kind();
        !self.url.is_http() || kind == "text/css" || !self.is_strict() && (kind.is_empty() || self.url.origin() == page.origin())
    }
}

/// Where the unpacked content of a response goes while it arrives, instead of into `Response::body`.
pub enum Sink {
    /// A file: nothing stays in memory.
    File(Box<dyn Write>),
    /// A page that is read before it has arrived whole. The cache still gets it, packed as it came.
    Page(Box<dyn Write>),
}

/// Picks a sink from the address, the status and the headers. `None` means an ordinary response.
pub type Choose<'a> = dyn FnMut(&Url, u16, &[(String, String)]) -> Option<Sink> + 'a;

/// Jedna odpowiedź i miejsce, do którego trafi jej treść.
pub(crate) struct Out<'a, 'b> {
    url: Url,
    /// The sender that the server has to allow to read the response.
    sender: Option<String>,
    credentials: Credentials,
    choose: &'a mut Choose<'b>,
    asked: bool,
    sink: Option<Sink>,
    /// The packed content of a page, for the cache. `None` when the cache won't take it.
    packed: Option<Vec<u8>>,
}

/// Passes content on and keeps a copy.
struct Tee<'a, R>(R, &'a mut Option<Vec<u8>>);

impl<R: Read> Read for Tee<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        if self.1.as_mut().is_some_and(|v| v.len() + n > MAX_ENTRY) {
            *self.1 = None;
        }
        self.1.iter_mut().for_each(|v| v.extend_from_slice(&buf[..n]));
        Ok(n)
    }
}

impl Out<'_, '_> {
    /// Czy treść ma iść od razu do celu. O przekierowania i potwierdzenia z pamięci podręcznej nie pyta.
    pub fn takes(&mut self, status: u16, headers: &Headers) -> bool {
        if !self.asked && status != 304 && !(moved(status) && find(headers, "location").is_some()) {
            self.asked = true;
            if !allows(headers, self.sender.as_deref(), self.credentials) {
                return false;
            }
            self.sink = (self.choose)(&self.url, status, headers);
        }
        self.sink.is_some()
    }

    /// Czy coś już mogło trafić do celu. Wtedy nie wolno zacząć od nowa.
    pub fn used(&self) -> bool {
        self.sink.is_some()
    }

    /// Przepisuje rozpakowaną treść do celu, porcja po porcji.
    pub fn copy(&mut self, headers: &Headers, mut body: impl Read) -> io::Result<()> {
        let pour = |mut body: &mut dyn Read, to: &mut Box<dyn Write>| {
            io::copy(&mut decoded(headers, &mut body)?, to)?;
            // Some decoders stop before the end of the content, and the connection needs all of it read.
            io::copy(&mut body, &mut io::sink())?;
            to.flush()
        };
        match &mut self.sink {
            None => Ok(()),
            Some(Sink::File(to)) => pour(&mut body, to),
            Some(Sink::Page(to)) => {
                // A stream of messages has no end that would be worth keeping.
                let endless = find(headers, "content-type").is_some_and(|t| t.trim_start().starts_with("text/event-stream"));
                self.packed = self.packed.take().filter(|_| !endless && !forbidden(headers)).map(|_| vec![]);
                pour(&mut Tee(body, &mut self.packed), to)
            }
        }
    }
}

fn moved(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

pub(crate) fn find<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|h| h.0.eq_ignore_ascii_case(name)).map(|h| &*h.1)
}

/// Whether the text can be a method or the name of a header.
pub(crate) fn token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

struct Conn {
    io: BufReader<Box<dyn Stream>>,
    /// To samo gniazdo, żeby inny wątek mógł je zamknąć.
    sock: Arc<TcpStream>,
    /// When its last answer ended.
    used: Moment,
}

/// Serwer, port i czy używa TLS.
type Key = (String, u16, bool);

/// Wynik pierwszego połączenia z serwerem: wspólne HTTP/2 albo nic, czyli HTTP/1.1.
/// Pozostałe żądania czekają na niego, zamiast otwierać własne połączenia. Błąd też jest wspólny.
/// Połączenie należy do swojego wątku odczytu, więc po zamknięciu od razu zwalnia pamięć.
type Line = Arc<OnceLock<Result<Option<Weak<Connection>>, (io::ErrorKind, String)>>>;

#[derive(Default)]
struct Host {
    line: Line,
    /// Wolne połączenia HTTP/1.1 i liczba zajętych.
    idle: Vec<Conn>,
    busy: usize,
}

pub struct Client {
    tls: Arc<rustls::ClientConfig>,
    /// To samo bez propozycji HTTP/2, dla serwerów, które go nie mają.
    pub(crate) plain: Arc<rustls::ClientConfig>,
    hosts: Mutex<HashMap<Key, Host>>,
    /// Zwolniło się połączenie HTTP/1.1.
    freed: Condvar,
    cookies: Mutex<Jar>,
    pub(crate) logins: Logins,
    cache: Mutex<Cache>,
    pub(crate) permits: Permits,
    budget: Arc<Budget>,
    /// Responses being fetched ahead of need. A request for the same thing waits for them instead of asking twice.
    /// With a time: the server said nothing until then.
    ahead: Mutex<HashMap<String, Option<Instant>>>,
    landed: Condvar,
    /// Woła się, gdy wiadomo już, że serwer ma HTTP/2.
    opened: OnceLock<Box<dyn Fn() + Send + Sync>>,
    clearer: OnceLock<Clearer>,
}

impl Default for Client {
    fn default() -> Self {
        Client::trusting(rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Połączenia HTTP/2 mają własne wątki, które inaczej żyłyby dalej.
        for host in self.hosts.get_mut().unwrap_or_else(|e| e.into_inner()).values() {
            if let Some(Ok(Some(c))) = host.line.get()
                && let Some(c) = c.upgrade()
            {
                c.close();
            }
        }
    }
}

/// Ports of services that could take a request for commands of their own. The list comes from the Fetch standard.
const BARRED: &[u16] = &[
    0, 1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102, 103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465, 512, 513, 514, 515, 526, 530, 531, 532,
    540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993, 995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6679, 6697, 10080,
];

/// Pochodzenie w nagłówku `Origin`. Plik z dysku i strona w piaskownicy nie mają własnego.
pub(crate) fn sender(from: &Url) -> String {
    if from.is_http() { from.origin() } else { "null".into() }
}

pub(crate) fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

type Clearer = Box<dyn Fn(&str, &str, Option<&str>) + Send + Sync>;

/// Whether `Clear-Site-Data` names this kind of data.
fn clears(headers: &Headers, kind: &str) -> bool {
    let names = |v: &str| v.split(',').filter_map(|t| t.trim().strip_prefix('"')?.strip_suffix('"')).any(|t| t == kind || t == "*");
    headers.iter().any(|h| h.0.eq_ignore_ascii_case("clear-site-data") && names(&h.1))
}

impl Client {
    /// Klient, który ufa podanym wystawcom certyfikatów.
    pub(crate) fn trusting(roots: rustls::RootCertStore) -> Self {
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("wersje TLS")
            .with_root_certificates(roots)
            .with_no_client_auth();
        let plain = Arc::new(tls.clone());
        tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Client { tls: Arc::new(tls), plain, hosts: Mutex::default(), freed: Condvar::new(), cookies: Mutex::default(), logins: Logins::default(), cache: Mutex::default(), permits: Permits::default(), budget: Arc::default(), ahead: Mutex::default(), landed: Condvar::new(), opened: OnceLock::new(), clearer: OnceLock::new() }
    }

    pub fn get(&self, url: &Url) -> io::Result<Response> {
        self.send(url.clone().into(), &Cancel::default())
    }

    /// `f` działa po każdym nowym połączeniu HTTP/2. Liczy się pierwsze wywołanie.
    pub fn on_open(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.opened.set(Box::new(f));
    }

    /// `f` deletes what an origin has when its server asks for it: `storage`, or what was made out of its `cache`; all of
    /// it, or only what it keeps within pages of the given site. It works before anybody gets the answer. Only the first call counts.
    pub fn on_clear(&self, f: impl Fn(&str, &str, Option<&str>) + Send + Sync + 'static) {
        let _ = self.clearer.set(Box::new(f));
    }

    /// Moves the request to HTTPS when the page or the server wants nothing else. Third parties have no say as servers, or they
    /// could read a sign that they left for themselves in the names of hosts.
    fn secure(&self, req: &mut Request) {
        req.stay_secure();
        if req.url.scheme == "http" && !trusted(&req.url) && req.access().is_some() && self.jar().open().is_secure_only(&req.url, date::now()) {
            req.url.scheme = "https".into();
        }
    }

    /// Fetches into the cache something the page is about to ask for. What the server doesn't let us keep stays only
    /// for a moment and for one use.
    pub fn prefetch(&self, mut req: Request, cancel: &Cancel) {
        self.secure(&mut req);
        self.ahead.lock().unwrap().insert(spot(&req), None);
        let r = self.send(Request { ahead: true, ..req.clone() }, cancel);
        let mut ahead = self.ahead.lock().unwrap();
        match r {
            Err(e) if req.awaited && matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => _ = ahead.insert(spot(&req), Some(Instant::now())),
            _ => _ = ahead.remove(&spot(&req)),
        }
        drop(ahead);
        self.landed.notify_all();
    }

    /// Waits for `prefetch` of the same thing, if one is running.
    fn join(&self, req: &Request, cancel: &Cancel) -> io::Result<()> {
        let mut ahead = self.ahead.lock().unwrap();
        while !req.ahead {
            match ahead.get(&spot(req)) {
                Some(None) => {}
                // The page has waited long enough already.
                Some(Some(t)) if req.awaited && t.elapsed() < req.patience() => return Err(io::ErrorKind::TimedOut.into()),
                _ => break,
            }
            cancel.check()?;
            ahead = self.landed.wait_timeout(ahead, Duration::from_millis(100)).unwrap().0;
        }
        Ok(())
    }

    /// Connects to a server the page is about to need.
    pub fn preconnect(&self, url: &Url) {
        let key = key(url);
        let new = self.hosts.lock().unwrap().get(&key).is_none_or(|h| h.line.get().is_none() && h.busy == 0);
        if key.2 && new && let Ok((Some(c), ..)) = self.line(&key, true) {
            self.hosts.lock().unwrap().entry(key).or_default().idle.push(c);
        }
    }

    /// Czy serwer przyjmuje wiele żądań na jednym połączeniu.
    pub fn many(&self, url: &Url) -> bool {
        let hosts = self.hosts.lock().unwrap();
        hosts.get(&key(url)).is_some_and(|h| matches!(h.line.get(), Some(Ok(Some(_)))))
    }

    /// Wysyła żądanie i podąża za przekierowaniami. Po `Cancel::cancel` kończy się błędem i niczego nie ponawia.
    pub fn send(&self, req: Request, cancel: &Cancel) -> io::Result<Response> {
        self.save(req, cancel, &mut |_, _, _| None)
    }

    /// Jak `send`, ale `choose` może skierować treść gdzie indziej. Odpowiedź ma wtedy pustą, a długość nie ma limitu.
    pub fn save(&self, mut req: Request, cancel: &Cancel, choose: &mut Choose) -> io::Result<Response> {
        if !req.valid() {
            return Err(bad("an invalid request"));
        }
        for _ in 0..=MAX_REDIRECTS {
            self.secure(&mut req);
            let by = req.reader();
            if req.url.is_http() && req.crosses() {
                req.foreign.raise();
            }
            if let Some(by) = by.as_ref().filter(|_| req.asks) {
                self.permit(&req, by, cancel)?;
            }
            let mut out = Out { url: req.url.clone(), sender: by.clone(), credentials: req.credentials, choose: &mut *choose, asked: false, sink: None, packed: None };
            let r = match req.url.scheme.as_str() {
                "http" | "https" => self.budget.run(!req.reads(), cancel, |share| self.fetch(&req, cancel, share, &mut out))?,
                "file" => {
                    let mut file = std::fs::File::open(percent_decode(&req.url.path).as_slice().to_str()?)?;
                    let mut body = Vec::new();
                    if !file.metadata()?.is_file() {
                        return Err(bad("this is not a file"));
                    } else if out.takes(200, &vec![]) {
                        out.copy(&vec![], file)?;
                    } else {
                        file.read_to_end(&mut body)?;
                    }
                    Response { body: body.into(), url: req.url.clone(), status: 200, headers: vec![] }
                }
                "data" => {
                    let r = data(&req.url)?;
                    if out.takes(200, &r.headers) {
                        out.copy(&vec![], &r.body[..])?;
                    }
                    r
                }
                "about" if req.url.path == "blank" => Response { body: Vec::new().into(), url: req.url.clone(), status: 200, headers: vec![("content-type".into(), "text/html".into())] },
                _ => return Err(bad("this kind of address is not supported")),
            };
            if !allows(&r.headers, by.as_deref(), req.credentials) {
                return Err(bad(REFUSED));
            }
            let target = r.header("location").filter(|_| moved(r.status)).and_then(|l| req.url.join(l));
            match target {
                Some(_) if req.redirects == Redirects::Never => return Err(bad("a redirect where none is allowed")),
                Some(t) if req.own && t.origin() != req.url.origin() => return Err(bad("a redirect to another server")),
                Some(t) if req.cors && (by.is_some() || req.from.as_ref().is_some_and(|f| f.origin() != t.origin())) && r.header("location").is_some_and(names_user) => return Err(bad("a redirect that names a user")),
                // Strona z sieci nie może przekierować do pliku na dysku.
                Some(t) if t.is_http() => {
                    let fragment = t.fragment.clone().or(req.url.fragment.take());
                    req.note_hop();
                    if t.origin() != req.url.origin() {
                        req.lost |= req.crosses();
                        req.headers.retain(|h| !h.0.eq_ignore_ascii_case("authorization"));
                    }
                    req.redirect(r.status);
                    req.url = Url { fragment, ..t };
                }
                Some(_) => return Err(bad("a redirect that is not allowed")),
                None => return Ok(r),
            }
        }
        Err(bad("too many redirects"))
    }

    /// Ciasteczka widoczne dla skryptów strony, czyli `document.cookie`.
    pub fn cookies(&self, url: &Url) -> String {
        self.jar().open().read(url, Access::Same, true, date::now()).unwrap_or_default()
    }

    pub fn set_cookie(&self, url: &Url, cookie: &str) {
        self.jar().open().store(url, cookie, true, date::now());
    }

    fn jar(&self) -> MutexGuard<'_, Jar> {
        self.cookies.lock().unwrap()
    }

    /// The files with cookies from earlier runs, the one of session cookies second. Only the first request reads them.
    pub fn keep_cookies(&self, files: [PathBuf; 2]) {
        self.jar().keep(files);
    }

    /// Whether session cookies outlast the program, as the tabs do.
    pub fn keep_sessions(&self, on: bool) {
        self.jar().keep_sessions(on);
    }

    /// Czy jest co zapisać.
    pub fn cookies_changed(&self) -> bool {
        self.jar().is_changed()
    }

    /// Changes in the kept cookies since the last question.
    pub fn cookie_changes(&self) -> Option<Changes> {
        self.jar().changes()
    }

    /// How many sites have cookies here.
    pub fn cookie_sites(&self) -> usize {
        self.jar().sites()
    }

    /// Deletes all cookies and logins, and the cached answers that could have depended on them.
    pub fn wipe_cookies(&self) {
        self.jar().wipe();
        self.logins.lock().unwrap().clear();
        *self.cache.lock().unwrap() = Cache::default();
        self.permits.forget();
    }

    pub(crate) fn headers(&self, req: &Request) -> Headers {
        let mut out = req.headers.clone();
        let mut add = |name: &str, value: String| {
            if find(&out, name).is_none() {
                out.push((name.into(), value));
            }
        };
        add("User-Agent", agent(&req.url.host));
        add("Accept", "text/html,image/png,image/webp,image/jpeg,*/*;q=0.8".into());
        add("Accept-Language", "pl,en;q=0.8".into());
        // Brotli tylko przez HTTPS, jak w Chrome. Stare serwery pośredniczące psują nieznaną kompresję.
        add("Accept-Encoding", if req.url.scheme == "https" { "gzip, deflate, br" } else { "gzip, deflate" }.into());
        let told = req.from.as_ref().and_then(|f| req.refer.text(f, &req.url));
        if req.from.is_some() && (!req.reads() || req.reader().is_some()) {
            // A form says no more about the page than the page allows. A server asked for its consent has to know.
            add("Origin", if told.is_none() && !req.cors { "null".into() } else { req.origin() });
        }
        if let Some(t) = told {
            add("Referer", t);
        }
        req.metadata().into_iter().for_each(|(k, v)| add(k, v.into()));
        if let Some(c) = self.cookies_for(req) {
            add("Cookie", c);
        }
        if let Some(l) = self.login_for(req) {
            add("Authorization", l);
        }
        out
    }

    /// The header `Cookie` of a request.
    pub(crate) fn cookies_for(&self, req: &Request) -> Option<String> {
        self.jar().open().read(&req.url, req.access()?, false, date::now())
    }

    /// Keeps the cookies from the answer to a request, and removes what it tells us to.
    pub(crate) fn keep(&self, req: &Request, headers: &Headers) {
        if req.is_personal() && trusted(&req.url) {
            let origin = req.url.origin();
            if let Some(f) = self.clearer.get() {
                let top = req.askers().any(|u| !same_site(u, &req.url)).then(|| site(req.top()).1);
                ["storage", "cache"].iter().filter(|k| clears(headers, k)).for_each(|k| f(k, &origin, top.as_deref()));
            }
            if clears(headers, "cache") {
                self.cache.lock().unwrap().clear(&site(req.top()).1, &origin);
            }
        }
        if let Some(access) = req.access() {
            let mut jar = self.jar();
            if clears(headers, "cookies") {
                jar.forget(&req.url);
                self.logins.lock().unwrap().remove(&req.url.origin());
            }
            for (_, v) in headers.iter().filter(|h| h.0.eq_ignore_ascii_case("set-cookie")) {
                jar.receive(&req.url, v, access, date::now());
            }
            if req.navigation && req.within.is_empty() && let Some(v) = find(headers, "strict-transport-security") {
                jar.secure_only(&req.url, v, date::now());
            }
        }
    }

    /// Jedno żądanie HTTP bez przekierowań: ciasteczka, pamięć podręczna, sieć.
    fn fetch(&self, req: &Request, cancel: &Cancel, share: &mut Share, out: &mut Out) -> io::Result<Response> {
        let start = Instant::now();
        let mut headers = self.headers(req);
        let now = date::now();
        // Pamięć podręczna jest osobna dla każdej strony. Wspólna zdradzałaby, co otwierano gdzie indziej.
        let site = site(req.top()).1;
        // An answer made for someone the server knows must not serve a request without cookies, nor the other way round.
        let place = |cookies: bool| format!("{site} {} {}", if cookies { '+' } else { '-' }, Url { fragment: None, ..req.url.clone() });
        let key = place(req.access().is_some());
        let own = |h: &(String, String)| h.0.eq_ignore_ascii_case("range") || h.0.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("if-"));
        let cached = req.method == "GET" && !req.headers.iter().any(own);
        if cached {
            self.join(req, cancel)?;
            let hit = self.cache.lock().unwrap().find(&key, &headers, req.reload, now);
            match hit {
                Some(Hit::Fresh(raw)) => return finished(raw, share, out),
                Some(Hit::Stale(ask)) => headers.extend(ask),
                None => {}
            }
        }
        out.packed = cached.then(Vec::new);
        let mut raw = self.request(req, &headers, cancel, share, out)?;
        trace(Some(start), || format!("net {} {} B {}", raw.status, raw.body.len(), req.url));
        self.keep(req, &raw.headers);
        self.refused(req, raw.status);
        let whole = match out.sink {
            Some(Sink::Page(_)) => out.packed.take().map(|p| raw.body = p.into()).is_some(),
            Some(Sink::File(_)) => return Ok(Response { url: req.url.clone(), status: raw.status, headers: raw.headers, body: raw.body }),
            None => true,
        };
        if cached && !whole {
            self.cache.lock().unwrap().remove(&key);
        } else if cached {
            let mut cache = self.cache.lock().unwrap();
            if raw.status == 304 {
                raw = cache.confirm(&key, &headers, raw.headers, now, req.ahead).ok_or_else(|| bad("the server confirmed an answer we don't have"))?;
            } else {
                cache.store(key, &headers, &raw, now, req.ahead);
            }
        } else if !req.reads() {
            // Zmiana na serwerze unieważnia to, co zapisaliśmy.
            let mut cache = self.cache.lock().unwrap();
            cache.remove(&place(true));
            cache.remove(&place(false));
        }
        if out.used() {
            return Ok(Response { url: req.url.clone(), status: raw.status, headers: raw.headers, body: Arc::default() });
        }
        finished(raw, share, out)
    }

    /// Wysyła żądanie i czeka na odpowiedź. Ponawia tylko to, co na pewno nie zmieni niczego dwa razy.
    fn request(&self, req: &Request, headers: &Headers, cancel: &Cancel, share: &mut Share, out: &mut Out) -> io::Result<Raw> {
        let key = key(&req.url);
        let mut attempt = 0;
        while key.2 {
            attempt += 1;
            cancel.check()?;
            share.restart();
            let (first, line, reused) = self.line(&key, req.reads())?;
            let Some(c) = line else { return self.http1(&key, first, req, headers, cancel, share, out) };
            let fail = match c.send(req, headers, cancel, share, out) {
                Ok(r) => return Ok(r),
                Err(f) => f,
            };
            match fail.again {
                _ if out.used() => return Err(fail.into()),
                Again::Safe if attempt < ATTEMPTS => {}
                Again::IfReading if req.reads() && reused && attempt < ATTEMPTS => {}
                Again::Http1 if req.reads() => {
                    self.hosts.lock().unwrap().entry(key.clone()).or_default().line = Arc::new(Ok(None).into());
                    c.retire();
                    break;
                }
                _ => return Err(fail.into()),
            }
        }
        self.http1(&key, None, req, headers, cancel, share, out)
    }

    #[cfg(test)]
    pub(crate) fn shared(&self, url: &Url) -> Option<Arc<Connection>> {
        let hosts = self.hosts.lock().unwrap();
        hosts.get(&key(url))?.line.get()?.as_ref().ok()?.as_ref()?.upgrade()
    }

    /// Ustala, jak rozmawiać z serwerem HTTPS, i w razie potrzeby się z nim łączy. Oddaje połączenie HTTP/1.1,
    /// jeśli właśnie powstało, wspólne połączenie HTTP/2 i informację, czy istniało już wcześniej.
    fn line(&self, key: &Key, repeatable: bool) -> io::Result<(Option<Conn>, Option<Arc<Connection>>, bool)> {
        loop {
            let line = self.hosts.lock().unwrap().entry(key.clone()).or_default().line.clone();
            let (mut first, mut fresh) = (None, None);
            let found = line.get_or_init(|| {
                let (sock, tls) = self.connect(key, &self.tls).map_err(|e| (e.kind(), e.to_string()))?;
                match tls {
                    Some(tls) if tls.alpn_protocol() == Some(b"h2") => {
                        let c = fresh.insert(Connection::start(sock, tls).map_err(|e| (e.kind(), e.to_string()))?);
                        Ok(Some(Arc::downgrade(c)))
                    }
                    tls => {
                        first = Some(buffered(sock, tls).map_err(|e| (e.kind(), e.to_string()))?);
                        Ok(None)
                    }
                }
            });
            if fresh.is_some() {
                trace(None, || format!("http/2 to {}", key.0));
                self.opened.get().iter().for_each(|f| f());
                return Ok((None, fresh, false));
            }
            let old = match found {
                Ok(None) => return Ok((first, None, false)),
                Ok(Some(c)) => c.upgrade(),
                Err(_) => None,
            };
            if old.as_ref().is_some_and(|c| c.accepts(repeatable)) {
                return Ok((None, old, true));
            }
            // Następne żądania mają zacząć od nowego połączenia. Stare dokończy to, co zaczęło.
            let mut hosts = self.hosts.lock().unwrap();
            let host = hosts.entry(key.clone()).or_default();
            if Arc::ptr_eq(&host.line, &line) {
                host.line = Line::default();
            }
            drop(hosts);
            if let Err((kind, text)) = found {
                return Err(io::Error::new(*kind, text.clone()));
            }
            if let Some(c) = old {
                c.retire();
            }
        }
    }

    /// Żądanie po HTTP/1.1. `first` to gotowe połączenie, jeśli właśnie powstało.
    #[allow(clippy::too_many_arguments)]
    fn http1(&self, key: &Key, first: Option<Conn>, req: &Request, headers: &Headers, cancel: &Cancel, share: &mut Share, out: &mut Out) -> io::Result<Raw> {
        let mut hosts = self.hosts.lock().unwrap();
        while first.is_none() && hosts.get(key).is_some_and(|h| h.busy >= PER_HOST) {
            cancel.check()?;
            hosts = self.freed.wait(hosts).unwrap();
        }
        let host = hosts.entry(key.clone()).or_default();
        host.busy += 1;
        // Serwer mógł w międzyczasie zamknąć połączenie. Wtedy próbujemy na nowym. Formularza nie wolno
        // wysłać dwa razy, więc od razu dostaje nowe.
        host.idle.retain(|c| c.used.elapsed() < IDLE);
        let reused = if (req.reads() || is_question(req)) && first.is_none() { host.idle.pop() } else { None };
        drop(hosts);
        let mut run = |c: Conn, out: &mut Out| {
            let sock = c.sock.clone();
            let _watch = cancel.watch(move || drop(sock.shutdown(Shutdown::Both)))?;
            share.restart();
            let done = exchange(c, req, headers, share, out);
            // Zamknięte gniazdo może wyglądać jak zwykły koniec odpowiedzi.
            cancel.check().and(done)
        };
        let done = match reused.map(|c| run(c, out)) {
            // A server that was silent all the time would be silent again.
            Some(Err(e)) if out.used() || cancel.cancelled() || matches!(e.kind(), io::ErrorKind::OutOfMemory | io::ErrorKind::WouldBlock) => Err(e),
            Some(Ok(done)) => Ok(done),
            _ => first.map_or_else(|| self.connect(key, &self.plain).and_then(|(sock, tls)| buffered(sock, tls)), Ok).and_then(|c| run(c, out)),
        };
        let mut hosts = self.hosts.lock().unwrap();
        let host = hosts.entry(key.clone()).or_default();
        host.busy -= 1;
        self.freed.notify_all();
        let (raw, conn) = done?;
        host.idle.extend(conn.filter(|_| host.idle.len() + host.busy < PER_HOST));
        Ok(raw)
    }

    /// Nowe połączenie, dla HTTPS już po uzgodnieniu szyfrowania.
    pub(crate) fn connect(&self, (host, port, secure): &Key, config: &Arc<rustls::ClientConfig>) -> io::Result<(TcpStream, Option<rustls::ClientConnection>)> {
        if BARRED.contains(port) {
            return Err(bad("the port belongs to another service"));
        }
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let mut last = bad("the server was not found");
        let start = Instant::now();
        let found = (bare, *port).to_socket_addrs()?;
        trace(Some(start), || format!("address of {bare}"));
        for addr in found {
            let mut s = match TcpStream::connect_timeout(&addr, TIMEOUT / 4) {
                Ok(s) => s,
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            trace(Some(start), || format!("tcp to {addr}"));
            s.set_read_timeout(Some(TIMEOUT))?;
            s.set_write_timeout(Some(TIMEOUT))?;
            s.set_nodelay(true)?;
            alive::watch(&s);
            if !secure {
                return Ok((s, None));
            }
            let name = rustls::pki_types::ServerName::try_from(bare.to_owned()).map_err(|_| bad("a wrong name of the server"))?;
            let mut session = rustls::ClientConnection::new(config.clone(), name).map_err(io::Error::other)?;
            while session.is_handshaking() {
                session.complete_io(&mut s)?;
            }
            trace(Some(start), || format!("tls to {bare}, {:?}, {:?}", session.protocol_version(), session.handshake_kind()));
            return Ok((s, Some(session)));
        }
        Err(last)
    }
}

fn buffered(sock: TcpStream, tls: Option<rustls::ClientConnection>) -> io::Result<Conn> {
    let same = Arc::new(sock.try_clone()?);
    let stream: Box<dyn Stream> = match tls {
        Some(tls) => Box::new(rustls::StreamOwned::new(tls, sock)),
        None => Box::new(sock),
    };
    Ok(Conn { io: BufReader::with_capacity(16 << 10, stream), sock: same, used: Moment::now() })
}

pub(crate) fn key(url: &Url) -> Key {
    (url.host.clone(), url.port_or_default(), url.scheme == "https")
}

/// What a response fetched ahead can stand in for.
fn spot(req: &Request) -> String {
    format!("{} {} {} {}", req.cors, req.access().is_some(), req.from.as_ref().map(|f| site(f).1).unwrap_or_default(), Url { fragment: None, ..req.url.clone() })
}

/// Jedno żądanie HTTP/1.1. Oddaje też połączenie, jeśli wolno go użyć ponownie.
fn exchange(mut conn: Conn, req: &Request, headers: &Headers, share: &mut Share, out: &mut Out) -> io::Result<(Raw, Option<Conn>)> {
    conn.sock.set_read_timeout(Some(req.patience()))?;
    let c = &mut conn.io;
    let mut head = format!("{} {} HTTP/1.1\r\nHost: {}\r\nConnection: keep-alive\r\n", req.method, req.url.path, req.url.authority());
    for (n, v) in headers {
        head += &format!("{n}: {v}\r\n");
    }
    if !req.reads() || !req.body.is_empty() {
        head += &format!("Content-Length: {}\r\n", req.body.len());
    }
    head += "\r\n";
    c.get_mut().write_all(head.as_bytes())?;
    io::copy(&mut req.body.read(), c.get_mut())?;
    c.get_mut().flush()?;
    let (status, headers, http10) = loop {
        let h = read_head(c)?;
        // Odpowiedzi 1xx tylko zapowiadają właściwą.
        if h.0 >= 200 {
            break h;
        }
    };
    conn.sock.set_read_timeout(None)?;
    let get = |n: &str| find(&headers, n);
    let length = length(&headers)?;
    let chunked = get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let mut left = if req.method == "HEAD" || matches!(status, 204 | 304) {
        Left::Length(0)
    } else if chunked {
        Left::Chunk(0)
    } else {
        length.map_or(Left::Close(true), Left::Length)
    };
    let mut keep = !matches!(left, Left::Close(_)) && !http10 && !get("connection").is_some_and(|v| v.eq_ignore_ascii_case("close"));
    // Nobody reads what comes with a permission, and it may never end.
    if is_question(req) && !matches!(left, Left::Length(0)) {
        (left, keep) = (Left::Length(0), false);
    }
    let mut raw = Vec::new();
    if out.takes(status, &headers) {
        let mut body = Incoming { c, left };
        out.copy(&headers, &mut body)?;
        keep &= matches!(body.left, Left::Length(0));
    } else {
        let whole = if let Left::Length(n) = left { Some(n) } else { None };
        let large = || bad("the answer is too large");
        if whole.is_some_and(|n| n > MAX_BODY) {
            return Err(large());
        }
        read_all(Incoming { c, left }.take(MAX_BODY + 1), &mut raw, whole.map(|n| n as usize), share)?;
        if raw.len() as u64 > MAX_BODY {
            return Err(large());
        }
    }
    // More than was announced, or announced in two ways: the rest would pass for the answer to the next request.
    keep &= conn.io.buffer().is_empty() && !(chunked && length.is_some());
    conn.used = Moment::now();
    Ok((Raw { status, headers, body: raw.into() }, keep.then_some(conn)))
}

/// The announced length of the content. Two different ones mean that somebody on the way has added an answer of their own.
fn length(headers: &Headers) -> io::Result<Option<u64>> {
    let mut all = headers.iter().filter(|h| h.0.eq_ignore_ascii_case("content-length")).flat_map(|h| h.1.split(',')).map(str::trim);
    let first = all.next();
    if all.any(|l| Some(l) != first) {
        return Err(bad("the answer has two different lengths"));
    }
    Ok(first.filter(|l| l.bytes().all(|b| b.is_ascii_digit())).and_then(|l| l.parse().ok()))
}

/// Ile treści jeszcze przyjdzie.
enum Left {
    Length(u64),
    /// Reszta bieżącej porcji. Po zerze jest rozmiar następnej.
    Chunk(u64),
    /// Do zamknięcia połączenia. Mówi, czy nic jeszcze nie przyszło.
    Close(bool),
}

/// Sama treść odpowiedzi HTTP/1.1, bez podziału na porcje.
struct Incoming<'a, R> {
    c: &'a mut R,
    left: Left,
}

impl<R: BufRead> Read for Incoming<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Left::Chunk(0) = self.left {
            let line = read_line(self.c)?;
            let size = u64::from_str_radix(line.split(';').next().unwrap_or_default().trim(), 16).map_err(|_| bad("a chunk of a wrong size"))?;
            self.left = Left::Chunk(size);
            if size == 0 {
                while !read_line(self.c)?.is_empty() {}
                self.left = Left::Length(0);
            }
        }
        match &mut self.left {
            Left::Close(empty) => match self.c.read(buf) {
                // Wiele serwerów zrywa TLS bez pożegnania. Bez podanej długości to normalny koniec.
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && !*empty => Ok(0),
                r => {
                    *empty &= !matches!(r, Ok(1..));
                    r
                }
            },
            Left::Length(0) => Ok(0),
            Left::Length(left) | Left::Chunk(left) => {
                let most = buf.len().min((*left).min(1 << 20) as usize);
                let n = self.c.read(&mut buf[..most])?;
                if n == 0 && most > 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                *left -= n as u64;
                if let Left::Chunk(0) = self.left {
                    read_line(self.c)?;
                }
                Ok(n)
            }
        }
    }
}

/// Odpowiedź z rozpakowaną treścią, która trafia do pamięci albo tam, gdzie każe `out`.
fn finished(raw: Raw, share: &mut Share, out: &mut Out) -> io::Result<Response> {
    let mut body = raw.body;
    if out.takes(raw.status, &raw.headers) {
        out.copy(&raw.headers, &body[..])?;
        body = Arc::default();
    } else if find(&raw.headers, "content-encoding").is_some() {
        let mut plain = Vec::new();
        // Limit chroni przed małym plikiem, który rozpakowuje się do gigabajtów.
        read_all(decoded(&raw.headers, &body[..])?.take(MAX_BODY * 2), &mut plain, None, share)?;
        body = plain.into();
    }
    Ok(Response { url: out.url.clone(), status: raw.status, headers: raw.headers, body })
}

/// Rozpakowuje treść w trakcie czytania.
fn decoded<'a>(headers: &Headers, body: impl Read + 'a) -> io::Result<Box<dyn Read + 'a>> {
    let encodings = find(headers, "content-encoding").unwrap_or_default().to_ascii_lowercase();
    let mut body: Box<dyn Read> = Box::new(body);
    // Kodowania są wymienione w kolejności nakładania.
    for e in encodings.rsplit(',').map(str::trim).filter(|e| matches!(*e, "gzip" | "x-gzip" | "deflate" | "br")) {
        let mut head = Vec::new();
        body.by_ref().take(2).read_to_end(&mut head)?;
        // Pod nazwą `deflate` serwery wysyłają dwa różne formaty.
        let zlib = matches!(head[..], [a, b] if a & 15 == 8 && (a as u32 * 256 + b as u32).is_multiple_of(31));
        let empty = head.is_empty();
        let whole = io::Cursor::new(head).chain(body);
        body = match e {
            _ if empty => Box::new(whole),
            "deflate" if zlib => Box::new(flate2::read::ZlibDecoder::new(whole)),
            "deflate" => Box::new(flate2::read::DeflateDecoder::new(whole)),
            "br" => Box::new(brotli_decompressor::Decompressor::new(whole, 4096)),
            _ => Box::new(flate2::read::MultiGzDecoder::new(whole)),
        };
    }
    Ok(body)
}

/// Czyta do końca, doliczając każdą porcję do wspólnego limitu. `whole` to zapowiedziany rozmiar.
fn read_all(mut r: impl Read, out: &mut Vec<u8>, whole: Option<usize>, share: &mut Share) -> io::Result<()> {
    loop {
        let n = r.by_ref().take(64 << 10).read_to_end(out)?;
        if !share.grow(n, whole) {
            return Err(full());
        }
        if n < 64 << 10 {
            return Ok(());
        }
    }
}

fn read_line(c: &mut impl BufRead) -> io::Result<String> {
    let mut line = Vec::new();
    c.by_ref().take(MAX_HEADERS).read_until(b'\n', &mut line)?;
    if line.pop() != Some(b'\n') {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(String::from_utf8_lossy(&line).into_owned())
}

pub(crate) type Head = (u16, Vec<(String, String)>, bool);

pub(crate) fn read_head(c: &mut impl BufRead) -> io::Result<Head> {
    let first = read_line(c)?;
    let status = first.split(' ').nth(1).and_then(|s| s.parse().ok()).filter(|_| first.starts_with("HTTP/1.")).ok_or_else(|| bad("a wrong answer of the server"))?;
    let mut headers = Vec::new();
    let mut size = 0;
    loop {
        let line = read_line(c)?;
        if line.is_empty() {
            return Ok((status, headers, first.starts_with("HTTP/1.0")));
        }
        size += line.len() as u64;
        if size > MAX_HEADERS {
            return Err(bad("the headers are too long"));
        }
        if let Some((n, v)) = line.split_once(':') {
            headers.push((n.trim().to_owned(), v.trim().to_owned()));
        }
    }
}

trait PathBytes {
    fn to_str(&self) -> io::Result<&str>;
}

impl PathBytes for [u8] {
    fn to_str(&self) -> io::Result<&str> {
        std::str::from_utf8(self).map_err(|_| bad("a wrong path"))
    }
}

/// Zamienia `%xx` na bajty.
pub fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (hex(i + 1), hex(i + 2))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

fn data(url: &Url) -> io::Result<Response> {
    let (meta, body) = url.path.split_once(',').ok_or_else(|| bad("a wrong data: address"))?;
    let bytes = percent_decode(body);
    let (kind, base64) = meta.strip_suffix(";base64").map_or((meta, false), |m| (m, true));
    let body = if base64 { decode64(&bytes) } else { bytes };
    Ok(Response { url: url.clone(), status: 200, headers: vec![("content-type".into(), kind.to_owned())], body: body.into() })
}

pub fn encode64(b: &[u8]) -> String {
    let digits = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = c.iter().fold(0, |n, &b| n << 8 | b as u32) << (8 * (3 - c.len()));
        out.extend((0..4).map(|i| if i > c.len() { '=' } else { digits[(n >> (18 - 6 * i) & 63) as usize] as char }));
    }
    out
}

fn decode64(s: &[u8]) -> Vec<u8> {
    let (mut acc, mut bits, mut out) = (0u32, 0, Vec::with_capacity(s.len() * 3 / 4));
    for c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Part;
    use std::net::TcpListener;

    #[test]
    fn dane_w_adresie() {
        let get = |s: &str| Client::default().get(&Url::parse(s).unwrap()).unwrap().body.to_vec();
        assert_eq!(get("data:text/plain;base64,WmHFvMOzxYLEhw=="), "Zażółć".as_bytes());
        assert_eq!(get("data:,a%20b"), b"a b");
    }

    /// Serwer, który przyjmuje jedno połączenie, odpowiada po kolei i zwraca otrzymane żądania.
    pub(crate) fn serve(answers: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let run = std::thread::spawn(move || {
            let mut r: Option<BufReader<TcpStream>> = None;
            let mut seen = Vec::new();
            for answer in answers {
                let mut text = String::new();
                while !text.ends_with("\r\n\r\n") {
                    let c = r.get_or_insert_with(|| BufReader::new(l.accept().unwrap().0));
                    if c.read_line(&mut text).unwrap_or(0) == 0 {
                        // Klient zamknął połączenie, więc otworzy następne.
                        r = None;
                    }
                }
                let c = r.as_mut().unwrap();
                let length = text.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map_or(0, |n| n.parse().unwrap());
                let mut body = vec![0; length];
                c.read_exact(&mut body).unwrap();
                text += &String::from_utf8(body).unwrap();
                seen.push(text);
                c.get_mut().write_all(answer.as_bytes()).unwrap();
            }
            seen
        });
        (port, run)
    }

    pub(crate) fn answer(status: &str, headers: &str, body: &str) -> String {
        format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len())
    }

    fn url(port: u16, path: &str) -> Url {
        Url::parse(&format!("http://127.0.0.1:{port}{path}")).unwrap()
    }

    #[test]
    fn porcje_przekierowanie_i_ponowne_uzycie() {
        let (port, server) = serve(vec![answer("302 x", "Location: /b\r\n", ""), "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x=1\r\nde\r\n0\r\n\r\n".into()]);
        let r = Client::default().get(&url(port, "/a#f")).unwrap();
        assert_eq!((r.body.to_vec(), r.url.path, r.url.fragment), (b"abcde".to_vec(), "/b".to_owned(), Some("f".to_owned())));
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("GET /a HTTP/1.1\r\n") && seen[1].starts_with("GET /b "));
        assert!(!seen[0].contains("Referer") && !seen[0].contains("Content-Length"));
    }

    #[test]
    fn formularz_i_metody_po_przekierowaniu() {
        for (status, method, want) in [(301, "POST", "GET"), (302, "POST", "GET"), (303, "POST", "GET"), (303, "PUT", "GET"), (302, "PUT", "PUT"), (307, "POST", "POST"), (308, "POST", "POST"), (303, "HEAD", "HEAD")] {
            let last = if want == "HEAD" { "HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\n".into() } else { answer("200 OK", "", "ok") };
            let (port, server) = serve(vec![answer(&format!("{status} x"), "Location: /b\r\nConnection: close\r\n", ""), last]);
            let page = url(port, "/formularz?tajne=1");
            let req = Request { method: method.into(), from: Some(page), ..Request::post(url(port, "/a"), "application/x-www-form-urlencoded", b"a=1&b=2".to_vec()) };
            Client::default().send(req, &Cancel::default()).unwrap();
            let seen = server.join().unwrap();
            assert!(seen[1].starts_with(&format!("{want} /b ")), "{status} {method}: {}", seen[1]);
            let keeps = want != "GET";
            assert_eq!(seen[1].ends_with("a=1&b=2"), keeps, "{status} {method}");
            assert_eq!(seen[1].contains("Content-Type: application/x-www-form-urlencoded"), keeps);
            assert_eq!(seen[1].contains("Origin: "), want != "GET" && want != "HEAD");
            assert!(seen[0].contains("/formularz?tajne=1\r\n"));
        }
        for bad in [Request { method: "GET /x HTTP/1.1\r\nA:".into(), ..url(1, "/").into() }, Request { headers: vec![("A".into(), "b\r\nC: d".into())], ..url(1, "/").into() }] {
            assert_eq!(Client::default().send(bad, &Cancel::default()).err().unwrap().kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn ciasteczka_w_ruchu() {
        let ok = || answer("200 OK", "", "");
        let (port, server) = serve(vec![answer("302 x", "Location: /b\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2; HttpOnly\r\n", ""), ok(), ok(), answer("200 OK", "Set-Cookie: obce=1\r\n", ""), ok()]);
        let client = Client::default();
        client.get(&url(port, "/a")).unwrap();
        assert_eq!(client.cookies(&url(port, "/")), "a=1");
        client.set_cookie(&url(port, "/"), "c=3");
        client.send(Request::part(url(port, "/obraz"), &url(port, "/")), &Cancel::default()).unwrap();
        // Ten sam serwer jako część obcej strony nie dostaje ciasteczek ani ich nie ustawia.
        let foreign = Url::parse("http://inna-strona.pl/tajne?x").unwrap();
        client.send(Request::part(url(port, "/reklama"), &foreign), &Cancel::default()).unwrap();
        client.send(Request { from: Some(foreign), ..url(port, "/odnosnik").into() }, &Cancel::default()).unwrap();
        let seen = server.join().unwrap();
        assert!(!seen[0].contains("Cookie"));
        assert!(seen[1].contains("Cookie: a=1; b=2\r\n"));
        assert!(seen[2].contains("Cookie: a=1; b=2; c=3\r\n"));
        assert!(!seen[3].contains("Cookie") && seen[3].contains("Referer: http://inna-strona.pl/\r\n"));
        assert!(seen[4].contains("Cookie: a=1; b=2; c=3\r\n"), "zwykły odnośnik działa jak Lax");
    }

    #[test]
    fn a_secure_page_takes_nothing_over_an_open_line() {
        // The computer itself in a form that isn't known to be it.
        let first = |page: &str, within: &[&str], navigation: bool| {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let to = Url::parse(&format!("http://[::ffff:127.0.0.1]:{}/x.js", l.local_addr().unwrap().port())).unwrap();
            let seen = std::thread::spawn(move || {
                let mut b = Vec::new();
                _ = l.accept().unwrap().0.take(3).read_to_end(&mut b);
                b
            });
            let within = within.iter().map(|u| Url::parse(u).unwrap()).collect();
            _ = Client::default().send(Request { within, navigation, ..Request::part(to, &Url::parse(page).unwrap()) }, &Cancel::default());
            seen.join().unwrap() == b"GET"
        };
        assert!(first("http://a.pl/", &[], false));
        assert!(first("https://a.pl/", &[], true), "a link may lead anywhere");
        assert!(!first("https://a.pl/", &[], false));
        assert!(!first("http://a.pl/", &["https://b.pl/"], false));
        assert!(!first("https://a.pl/", &["https://a.pl/"], true), "a frame is a part of the page");
        // This computer is as good as a secure line.
        let mut r = Request::part(url(1, "/"), &Url::parse("https://a.pl/").unwrap());
        r.stay_secure();
        assert_eq!(r.url.scheme, "http");
    }

    #[test]
    fn a_server_that_wants_only_secure_connections() {
        let client = Client::default();
        let at = |u: &str| Url::parse(u).unwrap();
        let goes = |r: Request| {
            let mut r = r;
            client.secure(&mut r);
            r.url.scheme
        };
        let rule = vec![("Strict-Transport-Security".to_owned(), "max-age=1000".to_owned())];
        client.keep(&Request::part(at("https://a.example/x"), &at("https://a.example/")), &rule);
        client.keep(&Request { within: [at("https://b.example/")].into(), ..at("https://a.example/").into() }, &rule);
        assert_eq!(goes(at("http://a.example/").into()), "http", "only a page that the reader opened may ask for it");
        client.keep(&at("https://a.example/").into(), &rule);
        assert_eq!(goes(at("http://a.example/").into()), "https");
        assert_eq!(goes(Request { from: Some(at("http://b.example/")), ..at("http://a.example/").into() }), "https", "a link");
        assert_eq!(goes(Request::part(at("http://a.example/1.gif"), &at("http://b.example/"))), "http", "a third party");
    }

    #[test]
    fn what_may_run_and_what_may_style() {
        let own = Url::parse("https://a.example/").unwrap();
        for (url, kind, strict, runs, styles) in [
            ("https://a.example/x", "text/javascript; charset=utf-8", true, true, false),
            ("https://a.example/x", "text/css", true, false, true),
            ("https://a.example/x", "text/plain", false, true, true),
            ("https://a.example/x", "text/plain", true, false, false),
            ("https://a.example/x", "", true, false, false),
            ("https://a.example/x", "image/png", false, false, true),
            ("https://a.example/x", "Text/CSV", false, false, true),
            ("https://b.example/x", "text/html", false, true, false),
            ("https://b.example/x", "", false, true, true),
            ("https://b.example/x", "text/css;charset=x", true, false, true),
        ] {
            let headers = [("Content-Type", kind), ("X-Content-Type-Options", if strict { " NoSniff , x" } else { "" })].iter().filter(|h| !h.1.is_empty()).map(|h| (h.0.into(), h.1.into())).collect();
            let r = Response { url: Url::parse(url).unwrap(), status: 200, headers, body: Arc::default() };
            assert_eq!((r.may_run(), r.may_style(&own)), (runs, styles), "{url} {kind} {strict}");
        }
    }

    #[test]
    fn an_answer_too_many_is_nobodys() {
        let (extra, two) = ("HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\naHTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nforged", "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n0\r\n\r\n");
        for bad in [extra, two] {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            // Every connection gets one answer, and the good one comes only over the second.
            std::thread::spawn(move || {
                let held: Vec<_> = [bad.to_owned(), answer("200 OK", "", "good")].into_iter().map(|a| {
                    let mut s = l.accept().unwrap().0;
                    _ = s.read(&mut [0; 4096]);
                    s.write_all(a.as_bytes()).unwrap();
                    s
                }).collect();
                std::thread::sleep(Duration::from_secs(9));
                drop(held);
            });
            let client = Client::default();
            let get = |p: &str| client.send(Request { awaited: true, ..url(port, p).into() }, &Cancel::default()).unwrap().body.to_vec();
            assert_eq!((get("/1"), get("/2")), (b"a".to_vec(), b"good".to_vec()));
        }
        for (lengths, want) in [(&["5"][..], Ok(Some(5))), (&["5", "5"], Ok(Some(5))), (&["5, 5"], Ok(Some(5))), (&["5", "6"], Err(())), (&["5,6"], Err(())), (&["+5"], Ok(None)), (&["x"], Ok(None)), (&[], Ok(None))] {
            let headers = lengths.iter().map(|l| ("Content-Length".into(), l.to_string())).collect();
            assert_eq!(length(&headers).map_err(drop), want, "{lengths:?}");
        }
    }

    #[test]
    fn a_frame_of_another_site_acts_without_cookies() {
        let ok = || answer("200 OK", "Set-Cookie: session=forged\r\n", "");
        let (port, server) = serve(vec![ok(), ok(), ok()]);
        let (client, own, evil) = (Client::default(), url(port, "/"), Url::parse("https://evil.example/").unwrap());
        client.set_cookie(&own, "session=1; SameSite=Lax");
        let from = |f: &Url, within: &[Url]| Request { from: Some(f.clone()), within: within.into(), ..url(port, "/pay").into() };
        for r in [from(&evil, std::slice::from_ref(&own)), from(&own, std::slice::from_ref(&own)), from(&evil, &[])] {
            client.send(r, &Cancel::default()).unwrap();
        }
        let seen = server.join().unwrap();
        assert!(!seen[0].contains("Cookie"), "{}", seen[0]);
        assert!(seen[1].contains("Cookie: session=1\r\n") && seen[2].contains("Cookie: session=forged\r\n"));
    }

    #[test]
    fn pamiec_podreczna() {
        let (port, server) = serve(vec![
            answer("200 OK", "Cache-Control: max-age=60\r\n", "a"),
            answer("200 OK", "Cache-Control: no-cache\r\nETag: \"1\"\r\nContent-Type: text/css\r\n", "b"),
            answer("304 x", "ETag: \"1\"\r\n", ""),
            answer("200 OK", "ETag: \"2\"\r\nConnection: close\r\n", "c"),
            answer("200 OK", "", "d"),
            answer("200 OK", "Cache-Control: max-age=60\r\n", "e"),
        ]);
        let client = Client::default();
        let body = |r: io::Result<Response>| String::from_utf8(r.unwrap().body.to_vec()).unwrap();
        let get = |p: &str| body(client.get(&url(port, p)));
        assert_eq!([get("/a"), get("/a#x"), get("/b")], ["a", "a", "b"]);
        let r = client.get(&url(port, "/b")).unwrap();
        assert_eq!((r.status, r.header("content-type"), &r.body[..]), (200, Some("text/css"), &b"b"[..]));
        assert_eq!(get("/b"), "c");
        // Wysłanie formularza unieważnia zapisaną stronę.
        client.send(Request::post(url(port, "/a"), "text/plain", Body::default()), &Cancel::default()).unwrap();
        assert_eq!(get("/a"), "e");
        let seen = server.join().unwrap();
        assert!(seen[2].contains("If-None-Match: \"1\"\r\n") && seen[3].contains("If-None-Match: \"1\"\r\n") && seen[4].starts_with("POST"));
    }

    #[test]
    fn zgoda_obcego_serwera() {
        let page = Url::parse("https://strona.pl/x").unwrap();
        for (allow, ok) in [("", false), ("Access-Control-Allow-Origin: *\r\n", true), ("Access-Control-Allow-Origin: https://strona.pl\r\n", true), ("Access-Control-Allow-Origin: https://inna.pl\r\n", false)] {
            let (port, server) = serve(vec![answer("200 OK", allow, "font")]);
            let r = Client::default().send(Request { cors: true, credentials: Credentials::Same, ..Request::part(url(port, "/f"), &page) }, &Cancel::default());
            assert_eq!(r.is_ok(), ok, "{allow}");
            assert!(server.join().unwrap()[0].contains("Origin: https://strona.pl\r\n"));
        }
    }

    #[test]
    fn a_server_that_clears_its_data() {
        let clear = |what: &str| answer("200 OK", &format!("Clear-Site-Data: {what}\r\n"), "");
        let keep = || answer("200 OK", "Cache-Control: max-age=600\r\nSet-Cookie: a=1; Max-Age=600\r\n", "old");
        let (port, server) = serve(vec![
            keep(),
            clear("\"cookies\", \"storage\""),
            clear("\"storage\""),
            clear("\"storage\""),
            clear("storage, \"executionContexts\""),
            clear("\"storage\""),
            clear("\"cache\""),
            answer("200 OK", "", "new"),
            clear("\"*\""),
        ]);
        let (c, seen) = (Client::default(), Arc::<Mutex<Vec<String>>>::default());
        let log = seen.clone();
        c.on_clear(move |kind, origin, top| log.lock().unwrap().push(format!("{kind} {origin} {top:?}")));
        let (own, far) = (url(port, "/"), Url::parse("https://b.pl/").unwrap());
        let send = |r: Request| c.send(r, &Cancel::default()).unwrap().body.to_vec();
        let part = |path| Request::part(url(port, path), &own);
        assert_eq!(send(part("/kept")), b"old");
        let told = |r: Request| {
            seen.lock().unwrap().clear();
            send(r);
            seen.lock().unwrap().join(", ")
        };
        let at = own.origin();
        assert_eq!(told(part("/1")), format!("storage {at} None"));
        assert_eq!(c.cookies_for(&part("/")), None);
        // Within a page of another site a server clears only what it keeps there.
        assert_eq!(told(Request { credentials: Credentials::Include, ..Request::part(url(port, "/2"), &far) }), format!("storage {at} Some(\"b.pl\")"));
        // A link from there opens the site itself.
        assert_eq!(told(Request { from: Some(far.clone()), ..url(port, "/3").into() }), format!("storage {at} None"));
        assert_eq!(told(part("/4")), "");
        // Nobody asked in the reader's name.
        assert_eq!(told(Request { credentials: Credentials::Omit, ..part("/5") }), "");
        assert_eq!(send(part("/kept")), b"old");
        assert_eq!(told(part("/6")), format!("cache {at} None"));
        assert_eq!(send(part("/kept")), b"new");
        assert_eq!(told(part("/7")), format!("storage {at} None, cache {at} None"));
        assert_eq!(server.join().unwrap().len(), 9);
    }

    #[test]
    fn a_request_that_stays_on_its_server() {
        let (far, other) = serve(vec![answer("200 OK", "", "far")]);
        let (port, server) = serve(vec![
            answer("302 x", "Location: /b\r\n", ""),
            answer("200 OK", "", "near"),
            answer("302 x", &format!("Location: http://127.0.0.1:{far}/\r\n"), ""),
            answer("302 x", "Location: data:text/javascript,1\r\n", ""),
        ]);
        let get = |path| Client::default().send(Request { own: true, ..Request::part(url(port, path), &url(port, "/")) }, &Cancel::default());
        assert_eq!(&*get("/a").unwrap().body, b"near");
        assert!(get("/far").is_err() && get("/data").is_err());
        server.join().unwrap();
        // The other server is asked only now.
        assert!(Client::default().get(&url(far, "/own")).is_ok());
        let asked = other.join().unwrap();
        assert!(asked.len() == 1 && asked[0].starts_with("GET /own "));
    }

    #[test]
    fn a_page_read_on_arrival_and_things_fetched_ahead() {
        let page = Url::parse("https://strona.pl/x").unwrap();
        let (port, server) = serve(vec![answer("200 OK", "Cache-Control: max-age=60\r\n", "page"), answer("200 OK", "Cache-Control: no-store\r\n", "css"), answer("200 OK", "", "again")]);
        let client = Client::default();
        let read = std::sync::mpsc::channel();
        struct Pass(std::sync::mpsc::Sender<Vec<u8>>);
        impl Write for Pass {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.send(b.to_vec()).unwrap();
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        // The second time the page comes from the cache.
        for _ in 0..2 {
            let r = client.save(url(port, "/").into(), &Cancel::default(), &mut |_, _, _| Some(Sink::Page(Box::new(Pass(read.0.clone()))))).unwrap();
            assert!(r.body.is_empty());
            assert_eq!(read.1.try_iter().flatten().collect::<Vec<u8>>(), b"page");
        }
        let part = Request::part(url(port, "/a.css"), &page);
        std::thread::scope(|t| {
            client.ahead.lock().unwrap().insert(spot(&part), None);
            let waits = t.spawn(|| client.send(part.clone(), &Cancel::default()).unwrap().body);
            client.prefetch(part.clone(), &Cancel::default());
            assert_eq!(waits.join().unwrap()[..], *b"css");
        });
        assert_eq!(client.send(part, &Cancel::default()).unwrap().body[..], *b"again");
        server.join().unwrap();
    }

    /// A silent server holds up the page only once and only for a short while.
    #[test]
    fn a_silent_server_and_a_waiting_page() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let far = url(l.local_addr().unwrap().port(), "/a.js");
        let part = Request { awaited: true, ..Request::part(far.clone(), &far) };
        let client = Client::default();
        let start = Instant::now();
        client.prefetch(part.clone(), &Cancel::default());
        assert!(client.send(part, &Cancel::default()).is_err());
        assert!(start.elapsed() >= BRIEF && start.elapsed() < BRIEF * 2, "{:?}", start.elapsed());
        assert!(client.send(Request::part(far.clone(), &far), &Cancel::default()).is_err());
        assert!(start.elapsed() >= BRIEF + HEAD, "others may take their time");
    }

    #[test]
    fn saving_and_sending_a_file() {
        let chunked = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n";
        let short = "HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nabc";
        let (port, server) = serve(vec![answer("302 x", "Location: /b\r\n", "nie to"), chunked.into(), answer("200 OK", "Cache-Control: max-age=60\r\nConnection: close\r\n", "zapas"), answer("200 OK", "Connection: close\r\n", "ok"), short.into()]);
        let client = Client::default();
        let dir = std::env::temp_dir().join(format!("rf-net-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("plik");
        let save = |path: &str| {
            let mut asked = 0;
            let done = client.save(url(port, path).into(), &Cancel::default(), &mut |_, status, _| {
                asked += 1;
                assert_eq!(status, 200);
                Some(Sink::File(Box::new(std::fs::File::create(&file).unwrap())))
            });
            assert_eq!(asked, 1);
            done.map(|r| (r.body.len(), std::fs::read_to_string(&file).unwrap()))
        };
        assert_eq!(save("/a").unwrap(), (0, "abcde".into()));
        client.get(&url(port, "/c")).unwrap();
        assert_eq!(save("/c").unwrap(), (0, "zapas".into()), "z pamięci podręcznej");
        let parts = vec![Part::Bytes((*b"<").into()), Part::File(file.clone(), 5), Part::Bytes((*b">").into())];
        client.send(Request::post(url(port, "/d"), "text/plain", parts), &Cancel::default()).unwrap();
        let cut = vec![Part::File(file.clone(), 6)];
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let sent = client.send(Request::post(url(silent.local_addr().unwrap().port(), "/x"), "text/plain", cut), &Cancel::default());
        assert_eq!(sent.err().unwrap().kind(), io::ErrorKind::UnexpectedEof, "plik krótszy niż przy wyborze");
        assert_eq!(client.save(Url::parse(&format!("file://{}", file.display())).unwrap().into(), &Cancel::default(), &mut |_, _, _| None).unwrap().body[..], *b"zapas");
        assert!(client.get(&Url::parse(&format!("file://{}", dir.display())).unwrap()).is_err(), "katalog to nie plik");
        assert!(save("/e").is_err(), "ucięta odpowiedź");
        std::fs::remove_dir_all(dir).unwrap();
        assert!(server.join().unwrap()[3].ends_with("\r\n\r\n<zapas>"));
    }

    #[test]
    fn kompresja() {
        // „Zażółć gęślą jaźń ” powtórzone 20 razy, spakowane programem brotli.
        let br = b"\x1b\x1b\x02\xf8\x05\xbe\xf7\x96\xea\xd5\xac\xfd\x64\x33\x25\x19\x13\xb2\x29\x51\x33\xcd\xbd\xe0\x30\x54\xc8\x6e\x0a\xde\x3f\x34\x4f\x65\x2f\x76\xf5\x50\x09\x2e\x5d".to_vec();
        let raw = |e: &str, body: Vec<u8>| Raw { status: 200, headers: vec![("Content-Encoding".into(), e.into())], body: body.into() };
        let u = Url::parse("https://a.pl/").unwrap();
        let unpacked = |u: &Url, raw: Raw| {
            let mut out = Out { url: u.clone(), sender: None, credentials: Credentials::Same, choose: &mut |_, _, _| None, asked: false, sink: None, packed: None };
            Arc::new(Budget::default()).run(true, &Cancel::default(), |s| finished(raw.clone(), s, &mut out))
        };
        assert_eq!(unpacked(&u, raw("br", br.clone())).unwrap().body[..], *"Zażółć gęślą jaźń ".repeat(20).as_bytes());
        assert!(unpacked(&u, raw("br", br[..10].to_vec())).is_err());
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&br).unwrap();
        assert_eq!(unpacked(&u, raw("br, gzip", gz.finish().unwrap())).unwrap().body.len(), 540);
    }
}
