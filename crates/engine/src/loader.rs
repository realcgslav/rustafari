//! Pobieranie i dekodowanie w tle.

use crate::page::nobody;
use crate::{
    download::{Download, is_attachment, is_html, is_shown},
    early::{self, Coming, Inflow},
    lookahead::{Ahead, Lookahead},
    page::paper::{self, Opened},
};
use image::{ImageDecoder, metadata::Orientation};
use rf_dom::NodeId;
use rf_media::stream::{self, Part};
use rf_net::{Cancel, Client, Credentials, News, Rank, Refer, Request, Response, Sink, Url};
use rf_render::{Photo, Pixels, shrink};
use rf_script::{Fetch, Flow, Net, Reply, Socket};
use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    io::Cursor,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel},
    },
    time::{Duration, Instant},
};

/// Wynik pracy w tle. `page` to numer nawigacji, dla której powstał.
pub struct Event {
    pub page: u64,
    pub done: Done,
    /// When it came.
    pub at: Instant,
}

impl Event {
    fn new(page: u64, done: Done) -> Self {
        Event { page, done, at: Instant::now() }
    }
}

/// The queue of results, which can also tell since when its first one waits.
pub struct Inbox {
    queue: Receiver<Event>,
    first: Cell<Option<Event>>,
}

impl Inbox {
    pub fn try_recv(&self) -> Result<Event, TryRecvError> {
        self.first.take().map_or_else(|| self.queue.try_recv(), Ok)
    }
    pub fn recv_timeout(&self, time: Duration) -> Result<Event, RecvTimeoutError> {
        self.first.take().map_or_else(|| self.queue.recv_timeout(time), Ok)
    }
    pub fn oldest(&self) -> Option<Instant> {
        let e = self.try_recv().ok()?;
        let at = e.at;
        self.first.set(Some(e));
        Some(at)
    }
}

pub enum Done {
    /// The second part is there when it is a PDF file.
    Document(Result<Response, String>, Option<Opened>),
    /// Arkusz dla miejsca `slot`. Błąd daje pusty arkusz.
    /// `foreign`: from another server, which hasn't let scripts read it.
    Sheet { slot: u32, url: Url, css: String, ok: bool, foreign: bool },
    /// `foreign`: obraz z obcego serwera, który nie pozwolił skryptom go czytać.
    Image { url: String, image: Option<Raw>, foreign: bool },
    /// Obraz ma już piksele w zamówionym rozmiarze.
    Decoded(Arc<Photo>),
    /// Font rozpakowany przez `decode_font`.
    Font { url: String, data: Option<Vec<u8>> },
    /// The page's icon, small and ready to use as an address.
    Icon(Option<String>),
    /// Odpowiedź na żądanie skryptu.
    Fetch { id: u64, reply: Result<Response, String> },
    /// Zamiast strony zaczęło się pobieranie pliku.
    Download(Arc<Download>),
    /// Minął czas, przez który tekst mógł czekać na font niewidoczny.
    FontsLate,
    /// Something is new about a film or a sound: a picture, its length, its end.
    Media(NodeId),
    /// Pictures or text of a PDF file.
    Paper,
    /// A worker left mail for some page of the tab, so its scripts have something to do.
    Mail,
}

/// Obraz tuż po pobraniu, jeszcze bez pikseli. Scena z SVG powstaje na głównym wątku, bo potrzebuje fontów.
pub enum Raw {
    Photo(Arc<Photo>),
    Svg(String),
}

/// Obraz zapisany w samym adresie `data:`.
pub fn embedded(url: &str) -> Option<Raw> {
    let url = Url::parse(url).filter(|u| u.scheme == "data")?;
    raw(&Client::default().get(&url).ok()?)
}

fn raw(r: &Response) -> Option<Raw> {
    if rf_svg::detect(&r.body) {
        return Some(Raw::Svg(decode(r, false)));
    }
    photo(r.body.clone()).map(Raw::Photo)
}

/// Obraz z pliku, na razie bez pikseli.
pub fn photo(data: Arc<[u8]>) -> Option<Arc<Photo>> {
    let size = safely(|| {
        let (decoder, turn) = decoder(&data)?;
        let (w, h) = decoder.dimensions();
        use Orientation::*;
        Some(if matches!(turn, Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH) { (h, w) } else { (w, h) })
    })?;
    (size.0 > 0 && size.1 > 0).then(|| Arc::new(Photo::new(size, data, |data, level| safely(|| pixels(data, level)))))
}

pub enum Job {
    /// A page, and whether a file may be saved instead. `alone`: it will be in a sandbox, so its parts are asked for in nobody's name.
    Document { request: Request, saves: bool, alone: bool },
    /// Plik z odnośnika `<a download>`.
    Save(Request, Arc<Download>),
    /// To samo z treścią, którą strona ma u siebie, i jej typem.
    Store(Arc<Download>, String, Vec<u8>),
    Sheet { slot: u32, url: Url, consent: (bool, Credentials) },
    /// An image and what its attribute `crossorigin` means.
    Image(Url, (bool, Credentials)),
    /// A drawing that `<use>` takes a part of. Only the server of the page may give it.
    Sprite(Url, (bool, Credentials)),
    /// The page's icon, for the browser's tab.
    Icon(Url),
    /// Adres i jego zapis z arkusza.
    Font(Url, String),
    /// Żądanie skryptu, jego numer i to, czy czeka na nie parser.
    Fetch { id: u64, request: Request, urgent: bool, flow: Option<Arc<Flow>> },
    /// The same for a worker, which takes the answer by itself.
    Direct { id: u64, request: Request, flow: Option<Arc<Flow>>, done: Box<dyn FnOnce(Reply) + Send> },
    /// Something the page will need in a moment.
    Ahead(Ahead),
    /// Obraz i zmniejszenie, jak w `Photo::level`.
    Decode(Arc<Photo>, u32),
    /// Any of these with the answer that a script of the page has given instead of the network.
    Given(Box<Job>, Option<Response>),
}

impl Job {
    /// The address of an image, which waits for its turn behind sheets and fonts.
    fn image(&self) -> Option<&Url> {
        match self {
            Job::Image(url, _) | Job::Sprite(url, _) => Some(url),
            Job::Ahead(Ahead::Fetch(r)) if r.rank == Rank::Late => Some(&r.url),
            _ => None,
        }
    }
}

/// Praca razem z numerem nawigacji i adresem strony, która ją zamówiła.
struct Task {
    page: u64,
    from: Url,
    /// Strony, w których ta jest osadzona.
    within: Arc<[Url]>,
    refer: Refer,
    job: Job,
    cancel: Arc<Cancel>,
}

/// Obrazy z jednego serwera.
struct Host {
    origin: String,
    active: usize,
    jobs: VecDeque<Task>,
}

#[derive(Default)]
struct Queue {
    /// Dokumenty, style i fonty. Decydują o pierwszej klatce, więc wyprzedzają obrazy.
    urgent: VecDeque<Task>,
    /// Najnowsze zamówienie dotyczy tego, co widać teraz, więc jest pierwsze.
    decode: VecDeque<Task>,
    /// Ile obrazów właśnie się dekoduje, a ile pobiera.
    decoding: usize,
    fetching: usize,
    hosts: VecDeque<Host>,
    /// Wspólny wyłącznik prac każdej strony.
    pages: HashMap<u64, Arc<Cancel>>,
    /// What scripts have asked for and is on its way: their page and number, and what stops each of them.
    asked: HashMap<(u64, u64), Arc<Cancel>>,
    /// Open WebSockets in the same way. Each has threads of its own.
    sockets: HashMap<(u64, u64), Arc<Cancel>>,
    idle: usize,
    threads: usize,
    /// Jakiś wątek został już wezwany, ale jeszcze nie wziął pracy.
    called: bool,
}

/// Skąd wziąć następną pracę.
enum Pick {
    Urgent,
    Decode,
    Host(usize),
}

impl Queue {
    /// `many` mówi, czy serwer przyjmuje wiele żądań naraz.
    fn pick(&self, many: impl Fn(&Url) -> bool) -> Option<Pick> {
        if !self.urgent.is_empty() {
            return Some(Pick::Urgent);
        }
        if !self.decode.is_empty() && self.decoding < DECODERS {
            return Some(Pick::Decode);
        }
        if self.fetching >= IMAGES {
            return None;
        }
        // Wolne miejsce dostaje serwer, który ma ich najmniej. Dzięki temu powolny nie zajmie wszystkich.
        let mut best: Option<(usize, usize)> = None;
        for (i, h) in self.hosts.iter().enumerate() {
            let Some(url) = h.jobs.front().and_then(|t| t.job.image()) else { continue };
            let free = h.active < PER_HOST || h.active < PER_MANY && many(url);
            if free && best.is_none_or(|b| h.active < b.0) {
                best = Some((h.active, i));
                if h.active == 0 {
                    break;
                }
            }
        }
        best.map(|b| Pick::Host(b.1))
    }

    fn take(&mut self, pick: Pick) -> Option<Task> {
        match pick {
            Pick::Urgent => {
                let task = self.urgent.pop_front();
                if let Some(Task { page, job: Job::Fetch { id, .. } | Job::Direct { id, .. }, .. }) = &task {
                    self.asked.insert((*page, *id), Arc::default());
                }
                task
            }
            Pick::Decode => {
                self.decoding += 1;
                self.decode.pop_front()
            }
            Pick::Host(i) => {
                self.fetching += 1;
                self.hosts[i].active += 1;
                self.hosts[i].jobs.pop_front()
            }
        }
    }

    fn put(&mut self, task: Task) {
        if let Some(url) = task.job.image() {
            let origin = url.origin();
            // The server used last is usually at the end.
            return match self.hosts.iter_mut().rfind(|h| h.origin == origin) {
                Some(h) => h.jobs.push_back(task),
                None => self.hosts.push_back(Host { origin, active: 0, jobs: [task].into() }),
            };
        }
        match &task.job {
            Job::Decode(..) => self.decode.push_front(task),
            // Na ten skrypt czeka parser strony.
            Job::Fetch { urgent: true, .. } => self.urgent.push_front(task),
            _ => self.urgent.push_back(task),
        }
    }

    /// Zwalnia miejsce po skończonym obrazie z tego serwera.
    fn fetched(&mut self, origin: &str) {
        self.fetching -= 1;
        if let Some(i) = self.hosts.iter().position(|h| h.origin == origin) {
            self.hosts[i].active -= 1;
            if self.hosts[i].active == 0 && self.hosts[i].jobs.is_empty() {
                self.hosts.remove(i);
            }
        }
    }

    fn forget(&mut self, page: u64) {
        self.urgent.retain(|t| t.page != page);
        self.decode.retain(|t| t.page != page);
        self.hosts.iter_mut().for_each(|h| h.jobs.retain(|t| t.page != page));
        self.hosts.retain(|h| h.active > 0 || !h.jobs.is_empty());
    }
}

struct Shared {
    client: Client,
    queue: Mutex<Queue>,
    ready: Condvar,
    tx: Sender<Event>,
    wake: Box<dyn Fn() + Send + Sync>,
    /// Katalog pobrań. Bez niego niczego nie zapisujemy.
    saves: Mutex<Option<PathBuf>>,
}

/// Kopie dzielą wątki, ciasteczka i kolejkę wyników.
#[derive(Clone)]
pub struct Loader {
    shared: Arc<Shared>,
    pub events: Rc<Inbox>,
}

/// Wątki głównie czekają na sieć, a HTTP/2 przyjmuje wiele żądań naraz. Osiem zostaje zawsze dla stylów i fontów.
const THREADS: usize = IMAGES + DECODERS + 8;
const IMAGES: usize = 56;
/// An answer to a script can take hours, so scripts have this many threads of their own.
const ASKED: usize = 256;
/// A page with more WebSockets than that made a mistake. The limit of Chrome.
const SOCKETS: usize = 255;
/// An answer of this size comes to a script in one piece.
const SMALL: usize = 64 << 10;
/// Tyle obrazów naraz pobieramy z jednego serwera: przez HTTP/1.1, który ma tyle połączeń, i przez HTTP/2.
const PER_HOST: usize = 6;
const PER_MANY: usize = IMAGES - 8;
/// Dekodowanie zajmuje procesor i pamięć na piksele, więc naraz idzie najwyżej tyle.
const DECODERS: usize = 8;
/// The longest page, unpacked.
const MAX_PAGE: usize = 128 << 20;
/// Po takim czasie bez pracy wątek się kończy i oddaje pamięć.
const REST: Duration = Duration::from_secs(10);

impl Loader {
    /// `wake` budzi pętlę okna, gdy coś jest gotowe.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (tx, events) = channel();
        let shared = Arc::new(Shared { client: Client::default(), queue: Mutex::default(), ready: Condvar::new(), tx, wake: Box::new(wake), saves: Mutex::default() });
        // Serwer z HTTP/2 od razu dostaje więcej miejsc.
        let weak = Arc::downgrade(&shared);
        shared.client.on_open(move || weak.upgrade().iter().for_each(|s| s.staff(&mut s.queue.lock().unwrap())));
        shared.client.on_clear(rf_script::site_clearer());
        Loader { shared, events: Rc::new(Inbox { queue: events, first: Cell::new(None) }) }
    }

    pub fn open(&self, page: u64, request: Request) {
        rf_net::trace(None, || format!("open {}", request.url));
        self.push(page, &request.url.clone(), &Arc::default(), Refer::default(), Job::Document { request, saves: true, alone: false });
    }

    /// Fetches the icon of page `page`. It comes as `Done::Icon`.
    pub fn icon(&self, page: u64, from: &Url, url: Url) {
        self.push(page, from, &Arc::default(), Refer::default(), Job::Icon(url));
    }

    /// Chooses the folder where downloaded files go.
    pub fn save_in(&self, dir: PathBuf) {
        *self.shared.saves.lock().unwrap() = Some(dir);
    }

    /// Pobiera plik z odnośnika. `data` to treść, którą strona ma już u siebie, i jej typ.
    pub fn save(&self, request: Request, name: &str, data: Option<(String, Vec<u8>)>) -> Option<Arc<Download>> {
        let cancel = Arc::<Cancel>::default();
        let d = Download::new(request.url.clone(), Some(name), &self.shared.saves.lock().unwrap().clone()?, cancel.clone());
        let from = request.url.clone();
        let job = match data {
            Some((kind, data)) => Job::Store(d.clone(), kind, data),
            None => Job::Save(request, d.clone()),
        };
        let mut q = self.shared.queue.lock().unwrap();
        // Pobranie nie należy do żadnej strony, więc jej zamknięcie go nie przerywa.
        q.put(Task { page: u64::MAX, from, within: Arc::default(), refer: Refer::default(), job, cancel });
        self.shared.staff(&mut q);
        Some(d)
    }

    pub fn cancel(&self, page: u64) {
        self.shared.cancel(page);
    }
    pub(crate) fn abort(&self, page: u64, fetch: u64) {
        self.shared.abort(page, fetch);
    }
    /// Whether the page has an open WebSocket.
    pub(crate) fn talks(&self, page: u64) -> bool {
        self.shared.queue.lock().unwrap().sockets.keys().any(|k| k.0 == page)
    }
    pub(crate) fn converse(&self, page: u64, request: Request, s: Socket) {
        self.shared.converse(page, request, s);
    }

    /// Klient HTTP z ciasteczkami wspólnymi dla wszystkich kart.
    pub fn client(&self) -> &Client {
        &self.shared.client
    }

    pub(crate) fn push(&self, page: u64, from: &Url, within: &Arc<[Url]>, refer: Refer, job: Job) {
        self.shared.push(page, from, within, refer, job);
    }

    /// What a worker calls when it has something for the pages of the tab.
    pub(crate) fn waker(&self, page: u64) -> Arc<dyn Fn() + Send + Sync> {
        let shared = self.shared.clone();
        Arc::new(move || {
            if shared.tx.send(Event::new(page, Done::Mail)).is_ok() {
                (shared.wake)();
            }
        })
    }

    /// The network for a worker started by the page at `from`.
    pub(crate) fn net(&self, from: &Url, within: &Arc<[Url]>, refer: Refer, worker: &Url) -> Arc<dyn Net> {
        Arc::new(Line::new(self.shared.clone(), from, within, refer, worker))
    }

    /// Sends an event at once, from any thread.
    pub(crate) fn teller(&self, page: u64, done: impl Fn() -> Done + Send + Sync + 'static) -> impl Fn() + Send + Sync + 'static {
        let (tx, shared) = (self.shared.tx.clone(), Arc::downgrade(&self.shared));
        move || {
            if tx.send(Event::new(page, done())).is_ok()
                && let Some(s) = shared.upgrade()
            {
                (s.wake)();
            }
        }
    }

    /// Fetches a film piece by piece. Whoever reads slowly also receives slowly, because writing to the sink waits.
    pub(crate) fn stream(&self, request: Request) -> stream::Fetch {
        let shared = Arc::downgrade(&self.shared);
        Arc::new(move |from, cancel, sink| {
            let gone = || std::io::Error::other("the browser is closing");
            let shared = shared.upgrade().ok_or_else(gone)?;
            let client = &shared.client;
            if request.url.scheme == "file" {
                let file = std::fs::File::open(String::from_utf8_lossy(&rf_net::percent_decode(&request.url.path)).as_ref())?;
                return pour(file, from, cancel, sink);
            }
            let mut request = request.clone();
            // Without the start of the range some servers never tell that they know ranges.
            request.headers = vec![("Range".into(), format!("bytes={from}-")), ("Accept-Encoding".into(), "identity".into()), ("Accept".into(), "*/*".into())];
            // The sink has to be owned by the request, so the pieces come through a cell.
            let (tx, rx) = std::sync::mpsc::sync_channel::<Piece>(2);
            std::thread::scope(|scope| {
                let answer = std::thread::Builder::new().stack_size(512 << 10).spawn_scoped(scope, || {
                    let tx = tx;
                    let r = client.save(request, cancel, &mut |_, status, headers| {
                        if status >= 400 {
                            return None;
                        }
                        _ = tx.send(Piece::Head(head(status, headers, from)));
                        Some(Sink::File(Box::new(Pipe(tx.clone()))))
                    })?;
                    if r.status < 400 { Ok(()) } else { Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("the server answered with status {}", r.status))) }
                })?;
                for piece in &rx {
                    let go = match &piece {
                        Piece::Head((from, size)) => sink(Part::Head { from: *from, size: *size }),
                        Piece::Data(d) => sink(Part::Data(d)),
                    };
                    if !go {
                        cancel.cancel();
                        break;
                    }
                }
                drop(rx);
                answer.join().unwrap_or_else(|_| Err(std::io::Error::other("the request broke off")))
            })
        })
    }

    /// Wysyła zdarzenie po czasie `delay`.
    pub(crate) fn later(&self, page: u64, delay: Duration, done: Done) {
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            if shared.tx.send(Event::new(page, done)).is_ok() {
                (shared.wake)();
            }
        });
    }
}

/// The network of one worker. Its requests have a page number of their own, so they end with it and not with the page.
struct Line {
    shared: Arc<Shared>,
    page: u64,
    from: Url,
    within: Arc<[Url]>,
    refer: Refer,
}

impl Line {
    fn new(shared: Arc<Shared>, from: &Url, within: &Arc<[Url]>, refer: Refer, worker: &Url) -> Line {
        // A script from `blob:` speaks for the page that made it.
        let from = if worker.is_http() { worker } else { from };
        Line { shared, page: crate::page::number(), from: from.clone(), within: within.clone(), refer }
    }
}

impl Net for Line {
    fn fetch(&self, f: Fetch, done: Box<dyn FnOnce(Reply) + Send>) {
        if !(f.url.is_http() || f.url.scheme == "data" || f.url.scheme == "file" && self.from.scheme == "file") {
            return done(Err("Failed to fetch".into()));
        }
        let (id, flow) = (f.id, f.flow.clone());
        self.shared.push(self.page, &self.from, &self.within, self.refer, Job::Direct { id, request: f.request(&self.from, self.within.clone(), self.refer), flow, done });
    }
    fn abort(&self, id: u64) {
        self.shared.abort(self.page, id);
    }
    fn socket(&self, s: Socket) {
        self.shared.converse(self.page, Request { within: self.within.clone(), ..Request::part(s.url.clone(), &self.from) }, s);
    }
    fn fork(&self, worker: &Url) -> Arc<dyn Net> {
        Arc::new(Line::new(self.shared.clone(), &self.from, &self.within, self.refer, worker))
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        self.shared.cancel(self.page);
    }
}

impl Shared {
    /// Drops the work of a page: what waits disappears and running downloads are interrupted. Their results won't come.
    fn cancel(&self, page: u64) {
        let mut q = self.queue.lock().unwrap();
        q.forget(page);
        let cancel = q.pages.remove(&page);
        drop(q);
        cancel.iter().for_each(|c| c.cancel());
    }

    /// Gives up a request or a WebSocket of a script.
    fn abort(&self, page: u64, fetch: u64) {
        let mut q = self.queue.lock().unwrap();
        q.urgent.retain(|t| t.page != page || !matches!(t.job, Job::Fetch { id, .. } | Job::Direct { id, .. } if id == fetch));
        let own = q.asked.get(&(page, fetch)).or(q.sockets.get(&(page, fetch))).cloned();
        drop(q);
        own.iter().for_each(|c| c.cancel());
    }

    /// Opens a WebSocket in a thread of its own.
    fn converse(self: &Arc<Self>, page: u64, request: Request, Socket { id, protocols, wire, .. }: Socket) {
        let mut q = self.queue.lock().unwrap();
        let all = q.pages.entry(page).or_default().clone();
        let own = Arc::<Cancel>::default();
        let full = q.sockets.keys().filter(|k| k.0 == page).count() >= SOCKETS;
        if !full {
            q.sockets.insert((page, id), own.clone());
        }
        drop(q);
        let (shared, line) = (self.clone(), wire.clone());
        let talk = move || {
            let stop = own.clone();
            if let Ok(_watch) = all.watch(move || stop.cancel()) {
                shared.client.converse(request, &protocols, &line.outbox, &own, &mut |n| line.hear(n, || own.cancelled()));
            }
            shared.queue.lock().unwrap().sockets.remove(&(page, id));
        };
        if full || std::thread::Builder::new().name("websocket".into()).stack_size(256 << 10).spawn(talk).is_err() {
            self.queue.lock().unwrap().sockets.remove(&(page, id));
            wire.hear(News::Closed { code: 1006, reason: String::new(), clean: false }, || true);
        }
    }

    /// `from` is the address of the page that asks, and `within` those of the pages it is embedded in.
    fn push(self: &Arc<Self>, page: u64, from: &Url, within: &Arc<[Url]>, refer: Refer, job: Job) {
        let mut q = self.queue.lock().unwrap();
        let cancel = q.pages.entry(page).or_default().clone();
        q.put(Task { page, from: from.clone(), within: within.clone(), refer, job, cancel });
        self.staff(&mut q);
    }

    fn pick(&self, q: &Queue) -> Option<Pick> {
        q.pick(|url| self.client.many(url))
    }

    /// Budzi albo tworzy wątek, jeśli jest praca do zaczęcia. Każdy, kto zaczyna, woła to dla następnej.
    fn staff(self: &Arc<Self>, q: &mut Queue) {
        if q.called || self.pick(q).is_none() {
            return;
        }
        if q.idle > 0 {
            q.called = true;
            self.ready.notify_one();
        } else if q.threads < THREADS + q.asked.len().min(ASKED) {
            q.called = true;
            q.threads += 1;
            let shared = self.clone();
            std::thread::spawn(move || shared.work());
        }
    }

    fn work(self: Arc<Self>) {
        let mut q = self.queue.lock().unwrap();
        q.called = false;
        loop {
            let Some(task) = self.pick(&q).and_then(|p| q.take(p)) else {
                q.idle += 1;
                let (guard, rest) = self.ready.wait_timeout(q, REST).unwrap();
                q = guard;
                q.idle -= 1;
                q.called = false;
                if rest.timed_out() && self.pick(&q).is_none() {
                    q.threads -= 1;
                    return;
                }
                continue;
            };
            self.staff(&mut q);
            drop(q);
            let (page, cancel) = (task.page, task.cancel.clone());
            let image = task.job.image().map(Url::origin);
            let decode = matches!(task.job, Job::Decode(..));
            let done = self.run(task);
            let closed = done.is_some_and(|done| !cancel.cancelled() && self.tx.send(Event::new(page, done)).is_err());
            (self.wake)();
            q = self.queue.lock().unwrap();
            q.decoding -= decode as usize;
            if let Some(origin) = image {
                q.fetched(&origin);
            }
            if closed {
                q.threads -= 1;
                return;
            }
        }
    }

    /// Zaczyna zapis odpowiedzi do pliku i mówi o tym oknu.
    fn divert(&self, page: u64, url: &Url, headers: &[(String, String)], dir: &Path, cancel: &Arc<Cancel>, nested: bool) -> (Arc<Download>, Sink) {
        // Od teraz wyłącznik należy do pobrania, a nie do karty, która zaraz wróci do swojej strony.
        self.queue.lock().unwrap().pages.remove(&page);
        let d = Download::new(url.clone(), None, dir, cancel.clone());
        let sink = d.begin(url, headers);
        let _ = self.tx.send(Event::new(page, Done::Download(d.clone())));
        if nested {
            // Ramka dowiaduje się, że nie ma nic do pokazania.
            let r = Response { url: url.clone(), status: 204, headers: vec![], body: Arc::default() };
            let _ = self.tx.send(Event::new(page, Done::Document(Ok(r), None)));
        }
        (self.wake)();
        (d, Sink::File(sink))
    }

    /// Asks for something for a script. What is long or of unknown length goes into `flow` as it comes.
    fn ask(&self, key: (u64, u64), request: Request, flow: Option<Arc<Flow>>, all: &Cancel) -> Reply {
        let head = request.method == "HEAD";
        let cancel = self.queue.lock().unwrap().asked[&key].clone();
        let own = cancel.clone();
        let watch = all.watch(move || own.cancel());
        if watch.is_err() {
            cancel.cancel();
        }
        let r = self.client.save(request, &cancel, &mut |url, status, headers| {
            let flow = flow.as_ref().filter(|_| url.is_http() && !head && !matches!(status, 204 | 205))?;
            let size = headers.iter().find(|h| h.0.eq_ignore_ascii_case("content-length")).and_then(|h| h.1.trim().parse::<usize>().ok());
            if size.is_some_and(|n| n <= SMALL) {
                return None;
            }
            flow.begin(Response { url: url.clone(), status, headers: headers.to_vec(), body: Arc::default() });
            Some(Sink::Page(Box::new(Pour(flow.clone(), cancel.clone()))))
        });
        drop(watch);
        self.queue.lock().unwrap().asked.remove(&key);
        r.map_err(|e| e.to_string())
    }

    /// Wynik pracy albo nic, jeśli okno wie już wszystko.
    fn run(self: &Arc<Self>, Task { page, from, within, refer, job, cancel }: Task) -> Option<Done> {
        let part = |url: Url| Request { within: within.clone(), refer, ..Request::part(url, &from) };
        let (job, given) = match job {
            Job::Given(job, r) => (*job, Some(r)),
            job => (job, None),
        };
        let send = |r: Request| given.clone().unwrap_or_else(|| self.client.send(r, &cancel).ok()).filter(|r| r.status < 400);
        // From another server, which hasn't been asked to let scripts read it. Nobody can be asked about a file, so a page saved
        // on the disk can show all of them and read none.
        let foreign = |cors: bool, r: Option<&Response>| r.is_some_and(|r| r.url.scheme == "file" || !cors && !matches!(&*r.url.scheme, "data" | "blob") && r.url.origin() != from.origin());
        Some(match job {
            Job::Document { request, saves, alone } => {
                let nested = !within.is_empty();
                let mut made = None;
                let mut coming = None;
                let text = Arc::<Mutex<Vec<u8>>>::default();
                let again = Some(request.clone()).filter(|r| r.method == "GET");
                let mut r = self.client.save(request, &cancel, &mut |url, status, headers| {
                    // Ramki pobierają tylko to, co serwer wprost każe zapisać.
                    let file = is_attachment(headers) || !nested && !is_shown(headers);
                    if let Some(dir) = self.saves.lock().unwrap().clone().filter(|_| saves && file && status < 400) {
                        let (d, sink) = self.divert(page, url, headers, &dir, &cancel, nested);
                        made = Some(d);
                        return Some(sink);
                    }
                    if let Some((len, version)) = again.as_ref().and_then(|_| early::begins(url, status, headers)) {
                        let c = Coming::new(len);
                        coming = Some(c.clone());
                        let r = Response { url: url.clone(), status, headers: headers.to_vec(), body: Arc::default() };
                        let (shared, request) = (self.clone(), Request { url: url.clone(), ..again.clone().unwrap() });
                        let flow = Inflow(c.clone());
                        _ = std::thread::Builder::new().name("pdf first".into()).spawn(move || {
                            c.open(&shared.client, &request, &version, |opened| {
                                _ = shared.tx.send(Event::new(page, Done::Document(Ok(r), Some(opened))));
                                (shared.wake)();
                            });
                        });
                        return Some(Sink::Page(Box::new(flow)));
                    }
                    (url.is_http() && is_html(headers)).then(|| {
                        let mut look = Lookahead::new(url.clone(), if alone { nobody() } else { url.clone() }, within.clone());
                        look.refer = policy(headers);
                        Sink::Page(Box::new(Arrival { shared: self.clone(), page, cancel: cancel.clone(), look, text: text.clone() }))
                    })
                });
                let text = std::mem::take(&mut *text.lock().unwrap());
                match &mut r {
                    Ok(r) if !text.is_empty() => r.body = text.into(),
                    // The connection broke halfway through, so the page starts over, this time without looking ahead.
                    Err(_) if !text.is_empty() && !cancel.cancelled() && let Some(request) = again => r = self.client.send(request, &cancel),
                    _ => {}
                }
                let mut r = r.map_err(|e| e.to_string());
                if let Some(c) = coming {
                    // The first page is on the screen by now, or the file goes the usual way.
                    r = c.finish(r)?;
                }
                if let Some(d) = made {
                    d.finish(r.map(drop));
                    return None;
                }
                let paper = paper::open(&r);
                Done::Document(r, paper)
            }
            Job::Save(request, d) => {
                let r = self.client.save(request, &cancel, &mut |url, status, headers| (status < 400).then(|| Sink::File(d.begin(url, headers))));
                d.finish(r.map_err(|e| e.to_string()).and_then(|r| if r.status < 400 { Ok(()) } else { Err(format!("the server answered with status {}", r.status)) }));
                return None;
            }
            Job::Store(d, kind, data) => {
                d.store(&kind, &data);
                return None;
            }
            Job::Sheet { slot, url, consent: (cors, credentials) } => {
                let r = send(Request { awaited: true, dest: "style", cors, credentials, ..part(url.clone()) }).filter(|r| r.may_style(&from));
                let css = r.as_ref().map(|r| decode(r, false)).unwrap_or_default();
                Done::Sheet { slot, ok: r.is_some(), foreign: foreign(cors, r.as_ref()), url: r.map_or(url, |r| r.url), css }
            }
            Job::Fetch { id, request, flow, .. } => Done::Fetch { id, reply: self.ask((page, id), request, flow, &cancel) },
            Job::Direct { id, request, flow, done } => {
                let reply = self.ask((page, id), request, flow, &cancel);
                if !cancel.cancelled() {
                    done(reply);
                }
                return None;
            }
            Job::Font(url, key) => Done::Font { data: send(Request { dest: "font", cors: true, credentials: Credentials::Same, ..part(url) }).and_then(|r| safely(|| rf_text::decode_font(&r.body))), url: key },
            Job::Image(..) | Job::Sprite(..) => {
                let own = matches!(job, Job::Sprite(..));
                let (Job::Image(url, (cors, credentials)) | Job::Sprite(url, (cors, credentials))) = job else { return None };
                let request = Request { rank: Rank::Late, dest: "image", own, cors, credentials, ..part(url.clone()) };
                let strayed = request.foreign.clone();
                let r = send(request);
                // Shapes for `<use>` only appear on the screen.
                let foreign = !own && (foreign(cors, r.as_ref()) || !cors && strayed.is_on());
                Done::Image { image: r.as_ref().and_then(raw), url: url.to_string(), foreign }
            }
            Job::Ahead(ahead) => {
                match ahead {
                    Ahead::Fetch(r) => self.client.prefetch(r, &cancel),
                    Ahead::Connect(url) => self.client.preconnect(&url),
                }
                return None;
            }
            Job::Icon(url) => Done::Icon(send(Request { rank: Rank::Late, dest: "image", ..part(url) }).filter(|r| r.status < 400).and_then(|r| safely(|| icon(&r)))),
            Job::Decode(photo, level) => {
                photo.get(level);
                Done::Decoded(photo)
            }
            Job::Given(..) => return None,
        })
    }
}

/// What the headers of a page say about `Referer`.
pub(crate) fn policy(headers: &[(String, String)]) -> Refer {
    headers.iter().rev().filter(|h| h.0.eq_ignore_ascii_case("referrer-policy")).find_map(|h| Refer::read(&h.1)).unwrap_or_default()
}

/// Passes on content that a script reads as it comes.
struct Pour(Arc<Flow>, Arc<Cancel>);

impl std::io::Write for Pour {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.write(bytes, || self.1.cancelled()).map(|_| bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A part of a film on its way from the thread that receives it.
enum Piece {
    Head((u64, Option<u64>)),
    Data(Vec<u8>),
}

struct Pipe(std::sync::mpsc::SyncSender<Piece>);

impl std::io::Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.send(Piece::Data(bytes.to_vec())).map_err(|_| std::io::ErrorKind::BrokenPipe)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Where the answer starts and how long the whole file is. A server that knows no ranges sends everything from the start.
fn head(status: u16, headers: &[(String, String)], wanted: u64) -> (u64, Option<u64>) {
    let get = |name: &str| headers.iter().find(|h| h.0.eq_ignore_ascii_case(name)).map(|h| h.1.trim());
    if status != 206 {
        return (0, get("content-length").and_then(|l| l.parse().ok()));
    }
    let range = get("content-range").and_then(|r| r.strip_prefix("bytes")?.trim().split_once('/'));
    let from = range.and_then(|r| r.0.split('-').next()?.trim().parse().ok()).unwrap_or(wanted);
    (from, range.and_then(|r| r.1.trim().parse().ok()))
}

/// A film from the disk.
fn pour(mut file: std::fs::File, from: u64, cancel: &Cancel, sink: &mut dyn FnMut(Part) -> bool) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    file.seek(SeekFrom::Start(from))?;
    let mut block = vec![0; 64 << 10];
    let mut go = sink(Part::Head { from, size: Some(meta.len()) });
    while go && !cancel.cancelled() {
        match file.read(&mut block)? {
            0 => break,
            n => go = sink(Part::Data(&block[..n])),
        }
    }
    Ok(())
}

/// Film whose bytes are already here, such as one made by a script.
pub(crate) fn kept(data: Arc<[u8]>) -> stream::Fetch {
    Arc::new(move |from, cancel, sink| {
        let mut go = sink(Part::Head { from, size: Some(data.len() as u64) });
        for part in data.get(from as usize..).unwrap_or_default().chunks(64 << 10) {
            if !go || cancel.cancelled() {
                break;
            }
            go = sink(Part::Data(part));
        }
        Ok(())
    })
}

/// Collects a page that is just arriving and orders the files it mentions.
struct Arrival {
    shared: Arc<Shared>,
    page: u64,
    cancel: Arc<Cancel>,
    look: Lookahead,
    text: Arc<Mutex<Vec<u8>>>,
}

impl std::io::Write for Arrival {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut text = self.text.lock().unwrap();
        if text.len() + bytes.len() > MAX_PAGE {
            return Err(std::io::Error::other("the page is too large"));
        }
        text.extend_from_slice(bytes);
        let found = self.look.read(bytes);
        if !found.is_empty() {
            let mut q = self.shared.queue.lock().unwrap();
            for ahead in found {
                q.put(Task { page: self.page, from: self.look.page.clone(), within: Arc::default(), refer: self.look.refer, job: Job::Ahead(ahead), cancel: self.cancel.clone() });
            }
            self.shared.staff(&mut q);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Wrogi plik może wywołać panikę w dekoderze. Wątek ma wtedy działać dalej, a strona dostać wiadomość o błędzie.
fn safely<T>(f: impl FnOnce() -> Option<T>) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok().flatten()
}

/// Dekoder pliku i obrót, który każe wykonać zapis EXIF z aparatu.
fn decoder(data: &[u8]) -> Option<(impl ImageDecoder, Orientation)> {
    let mut d = image::ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?.into_decoder().ok()?;
    let turn = d.orientation().unwrap_or(Orientation::NoTransforms);
    Some((d, turn))
}

/// An icon as a `data:` address. Pictures are cut down to twice the size of a tab's icon, so a careless site costs no memory.
fn icon(r: &Response) -> Option<String> {
    let percent = |b: &[u8]| b.iter().map(|b| format!("%{b:02X}")).collect::<String>();
    if rf_svg::detect(&r.body) {
        return (r.body.len() < 32 << 10).then(|| format!("data:image/svg+xml,{}", percent(&r.body)));
    }
    let img = image::DynamicImage::from_decoder(decoder(&r.body)?.0).ok()?;
    let img = if img.width().max(img.height()) > 32 { img.resize(32, 32, image::imageops::FilterType::Triangle) } else { img };
    let (_, png) = encode("image/png", None, (img.width(), img.height()), img.into_rgba8().into_raw())?;
    Some(format!("data:image/png,{}", percent(&png)))
}

/// Piksele pliku zmniejszone `level` razy o połowę.
fn pixels(data: &[u8], level: u32) -> Option<Pixels> {
    let (decoder, turn) = decoder(data)?;
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(turn);
    let (w, h) = (img.width(), img.height());
    // Zdjęcia nie mają przezroczystości, więc nie potrzebują czwartego bajtu.
    let (size, raw) = if let image::DynamicImage::ImageRgb8(i) = img { (3, i.into_raw()) } else { (4, img.into_rgba8().into_raw()) };
    let rows = |y: u32, line: &mut [u32]| {
        let from = y as usize * w as usize * size;
        for (px, p) in line.iter_mut().zip(raw[from..].chunks_exact(size)) {
            let a = p.get(3).map_or(255, |&a| a as u32);
            let m = |c: u8| (c as u32 * a + 127) / 255;
            *px = a << 24 | m(p[0]) << 16 | m(p[1]) << 8 | m(p[2]);
        }
    };
    (w >> level > 0 && h >> level > 0).then(|| shrink(w, h, level, rows))
}

/// Plik z pikseli RGBA. Typ, którego nie umiemy zapisać, zastępuje PNG.
pub fn encode(kind: &str, quality: Option<f32>, (w, h): (u32, u32), rgba: Vec<u8>) -> Option<(&'static str, Vec<u8>)> {
    use image::{ExtendedColorType::{Rgb8, Rgba8}, ImageEncoder, codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder}};
    let mut out = Vec::new();
    let (kind, done) = match kind {
        "image/jpeg" => {
            // JPEG nie ma przezroczystości, więc pod spodem jest czerń.
            let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]].map(|c| ((c as u32 * p[3] as u32 + 127) / 255) as u8)).collect();
            let quality = (quality.unwrap_or(0.92) * 100.0).round().clamp(1.0, 100.0) as u8;
            ("image/jpeg", JpegEncoder::new_with_quality(&mut out, quality).write_image(&rgb, w, h, Rgb8))
        }
        "image/webp" => ("image/webp", WebPEncoder::new_lossless(&mut out).write_image(&rgba, w, h, Rgba8)),
        _ => ("image/png", PngEncoder::new(&mut out).write_image(&rgba, w, h, Rgba8)),
    };
    done.ok().map(|_| (kind, out))
}

/// Tekst odpowiedzi w kodowaniu z nagłówka, z `<meta>` albo odgadniętym.
pub fn decode(r: &Response, html: bool) -> String {
    let label = |s: &str| {
        let i = s.to_ascii_lowercase().find("charset=")? + 8;
        let v = s[i..].trim_start_matches(['"', '\'']);
        let end = v.find(|c: char| !(c.is_ascii_alphanumeric() || "-_:.".contains(c))).unwrap_or(v.len());
        encoding_rs::Encoding::for_label(&v.as_bytes()[..end])
    };
    let head = String::from_utf8_lossy(&r.body[..r.body.len().min(1024)]).into_owned();
    let found = r.header("content-type").and_then(label).or_else(|| if html { label(&head) } else { head.strip_prefix("@charset \"").and_then(|h| label(&format!("charset={}", h.split('"').next()?))) });
    let guess = || if std::str::from_utf8(&r.body).is_ok() { encoding_rs::UTF_8 } else { encoding_rs::WINDOWS_1252 };
    found.unwrap_or_else(guess).decode(&r.body).0.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        time::Instant,
    };

    fn task(page: u64, url: &str) -> Task {
        let url = Url::parse(url).unwrap();
        Task { page, from: url.clone(), within: Arc::default(), refer: Refer::default(), job: Job::Image(url, Credentials::of(None)), cancel: Arc::default() }
    }

    #[test]
    fn miejsca_na_obrazy_dziela_sie_miedzy_serwery() {
        let mut q = Queue::default();
        for i in 0..100 {
            q.put(task(1, &format!("https://stary.pl/{i}")));
            q.put(task(1, &format!("https://nowy.pl/{i}")));
        }
        (0..5).for_each(|i| q.put(task(2, &format!("https://trzeci.pl/{i}"))));
        let many = |u: &Url| u.host == "nowy.pl";
        let mut order = Vec::new();
        while let Some(t) = q.pick(many).and_then(|p| q.take(p)) {
            order.push(t.from.host.clone());
        }
        let count = |h: &str| order.iter().filter(|o| *o == h).count();
        assert_eq!(order[..4], ["stary.pl", "nowy.pl", "trzeci.pl", "stary.pl"]);
        assert_eq!((count("stary.pl"), count("trzeci.pl"), count("nowy.pl")), (PER_HOST, 5, IMAGES - PER_HOST - 5));
        // Zwolnione miejsce dostaje ten, kto ma ich najmniej.
        q.fetched("https://nowy.pl");
        q.put(task(2, "https://trzeci.pl/x"));
        assert_eq!(q.pick(many).and_then(|p| q.take(p)).unwrap().from.host, "trzeci.pl");
        // Style nie czekają na obrazy, a po zamknięciu strony nic po niej nie zostaje.
        let url = Url::parse("https://stary.pl/a.css").unwrap();
        q.put(Task { page: 1, from: url.clone(), within: Arc::default(), refer: Refer::default(), job: Job::Sheet { slot: 0, url, consent: Credentials::of(None) }, cancel: Arc::default() });
        assert!(matches!(q.pick(many), Some(Pick::Urgent)));
        q.forget(1);
        assert!(q.pick(many).is_none() && q.urgent.is_empty() && q.hosts.iter().all(|h| h.jobs.is_empty()));
    }

    /// Serwer HTTP/1.1, który odpowiada dopiero po czasie `delay`.
    fn serve(delay: Duration) -> Url {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for sock in l.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut r = BufReader::new(sock);
                    let mut line = String::new();
                    while r.read_line(&mut line).is_ok_and(|n| n > 0) {
                        if line == "\r\n" {
                            std::thread::sleep(delay);
                            let svg = "<svg xmlns='http://www.w3.org/2000/svg'/>";
                            let _ = write!(r.get_mut(), "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{svg}", svg.len());
                        }
                        line.clear();
                    }
                });
            }
        });
        Url::parse(&url).unwrap()
    }

    #[test]
    fn powolny_serwer_nie_zatrzymuje_innych() {
        let (slow, fast) = (serve(Duration::from_secs(60)), serve(Duration::from_millis(5)));
        let loader = Loader::new(|| {});
        let start = Instant::now();
        (0..100).for_each(|i| loader.push(1, &slow, &Arc::default(), Refer::default(), Job::Image(slow.join(&format!("/{i}")).unwrap(), Credentials::of(None))));
        (0..60).for_each(|i| loader.push(2, &fast, &Arc::default(), Refer::default(), Job::Image(fast.join(&format!("/{i}")).unwrap(), Credentials::of(None))));
        for _ in 0..60 {
            let e = loader.events.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(e.page == 2 && matches!(e.done, Done::Image { image: Some(_), .. }));
        }
        loader.cancel(1);
        // Przerwana strona oddaje miejsca od razu i nie przysyła już wyników.
        while loader.shared.queue.lock().unwrap().fetching > 0 {
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(loader.events.try_recv().is_err());
        assert!(loader.shared.queue.lock().unwrap().threads < 20, "wątki powstają tylko dla prac, które mogą ruszyć");
    }
}
