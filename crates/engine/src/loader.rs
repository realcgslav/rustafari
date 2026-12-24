//! Pobieranie i dekodowanie w tle.

use rf_net::{Client, Request, Response, Url};
use rf_render::Pixels;
use std::{
    collections::VecDeque,
    rc::Rc,
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

/// Wynik pracy w tle. `page` to numer nawigacji, dla której powstał.
pub struct Event {
    pub page: u64,
    pub done: Done,
}

pub enum Done {
    Document(Result<Response, String>),
    /// Arkusz dla miejsca `slot`. Błąd daje pusty arkusz.
    Sheet { slot: u32, url: Url, css: String, ok: bool },
    /// `source` to plik obrazu, z którego karta w tle odtworzy piksele bez ponownego pobierania.
    Image { url: String, image: Option<Raw>, source: Arc<[u8]> },
    /// Font rozpakowany przez `decode_font`.
    Font { url: String, data: Option<Vec<u8>> },
    /// Odpowiedź na żądanie skryptu.
    Fetch { id: u64, reply: Result<Response, String> },
    /// Minął czas, przez który tekst mógł czekać na font niewidoczny.
    FontsLate,
}

/// Obraz tuż po pobraniu. Scena z SVG powstaje na głównym wątku, bo potrzebuje fontów.
pub enum Raw {
    Pixels(Arc<Pixels>),
    Svg(String),
}

/// Obraz zapisany w samym adresie `data:`.
pub fn embedded(url: &str) -> Option<Raw> {
    let url = Url::parse(url).filter(|u| u.scheme == "data")?;
    raw(&Client::default().get(&url).ok()?)
}

fn raw(r: &Response) -> Option<Raw> {
    if rf_svg::detect(&r.body) { Some(Raw::Svg(decode(r, false))) } else { pixels(&r.body).map(|p| Raw::Pixels(Arc::new(p))) }
}

pub enum Job {
    Document(Request),
    Sheet { slot: u32, url: Url },
    Image(Url),
    /// Adres i jego zapis z arkusza.
    Font(Url, String),
    /// Żądanie skryptu, jego numer i to, czy czeka na nie parser.
    Fetch { id: u64, request: Request, urgent: bool },
    Decode { url: String, source: Arc<[u8]> },
}

impl Job {
    fn late(&self) -> bool {
        matches!(self, Job::Image(_) | Job::Decode { .. })
    }
}

#[derive(Default)]
struct Queue {
    /// Numer nawigacji, adres strony i zadanie.
    jobs: VecDeque<(u64, Url, Job)>,
    idle: usize,
    threads: usize,
    /// Ile wątków zajmują teraz obrazy.
    late: usize,
}

impl Queue {
    /// Następna praca. Pilne stoją na początku, więc gdy pierwszy jest obraz, pilnych nie ma.
    fn next(&mut self) -> Option<(u64, Url, Job)> {
        let late = self.jobs.front()?.2.late();
        if late && self.late >= LATE {
            return None;
        }
        self.late += late as usize;
        self.jobs.pop_front()
    }
}

struct Shared {
    client: Client,
    queue: Mutex<Queue>,
    ready: Condvar,
    /// Wolne miejsca na dekodowanie obrazów.
    decoders: Mutex<usize>,
    decoded: Condvar,
    wake: Box<dyn Fn() + Send + Sync>,
}

/// Kopie dzielą wątki, ciasteczka i kolejkę wyników.
#[derive(Clone)]
pub struct Loader {
    shared: Arc<Shared>,
    tx: Sender<Event>,
    pub events: Rc<Receiver<Event>>,
}

/// Wątki głównie czekają na sieć, a HTTP/2 przyjmuje wiele żądań naraz. Osiem zostaje zawsze dla stylów i fontów.
const THREADS: usize = LATE + 8;
const LATE: usize = 56;
/// Dekodowanie zajmuje procesor i pamięć na piksele, więc naraz idzie najwyżej tyle.
const DECODERS: usize = 8;
/// Po takim czasie bez pracy wątek się kończy i oddaje pamięć.
const REST: Duration = Duration::from_secs(10);

impl Loader {
    /// `wake` budzi pętlę okna, gdy coś jest gotowe.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (tx, events) = channel();
        Loader { shared: Arc::new(Shared { client: Client::default(), queue: Mutex::default(), ready: Condvar::new(), decoders: Mutex::new(DECODERS), decoded: Condvar::new(), wake: Box::new(wake) }), tx, events: Rc::new(events) }
    }

    pub fn open(&self, page: u64, request: Request) {
        self.push(page, &request.url.clone(), Job::Document(request));
    }

    /// Porzuca czekające prace strony, żeby nie opóźniały innych.
    pub fn cancel(&self, page: u64) {
        self.shared.queue.lock().unwrap().jobs.retain(|j| j.0 != page);
    }

    /// Porzuca żądanie skryptu, o ile jeszcze nie wyszło.
    pub(crate) fn abort(&self, page: u64, fetch: u64) {
        self.shared.queue.lock().unwrap().jobs.retain(|j| j.0 != page || !matches!(j.2, Job::Fetch { id, .. } if id == fetch));
    }

    /// Klient HTTP z ciasteczkami wspólnymi dla wszystkich kart.
    pub(crate) fn client(&self) -> &Client {
        &self.shared.client
    }

    /// `from` to adres strony, która zamawia.
    pub(crate) fn push(&self, page: u64, from: &Url, job: Job) {
        let mut q = self.shared.queue.lock().unwrap();
        // Style decydują o pierwszej klatce, więc wyprzedzają obrazy.
        let late = job.late();
        let first = !late && !matches!(job, Job::Fetch { urgent: false, .. });
        let item = (page, from.clone(), job);
        if first {
            q.jobs.push_front(item);
        } else if late {
            q.jobs.push_back(item);
        } else {
            // Zwykłe żądania skryptów idą po kolei, za stylami, a przed obrazami.
            let at = q.jobs.iter().position(|j| j.2.late()).unwrap_or(q.jobs.len());
            q.jobs.insert(at, item);
        }
        if q.idle < q.jobs.len() && q.threads < if late { LATE } else { THREADS } {
            q.threads += 1;
            let (shared, tx) = (self.shared.clone(), self.tx.clone());
            std::thread::spawn(move || work(&shared, &tx));
        }
        self.shared.ready.notify_one();
    }

    /// Wysyła zdarzenie po czasie `delay`.
    pub(crate) fn later(&self, page: u64, delay: Duration, done: Done) {
        let (shared, tx) = (self.shared.clone(), self.tx.clone());
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            if tx.send(Event { page, done }).is_ok() {
                (shared.wake)();
            }
        });
    }
}

fn work(s: &Shared, tx: &Sender<Event>) {
    loop {
        let (page, from, job) = {
            let mut q = s.queue.lock().unwrap();
            loop {
                if let Some(j) = q.next() {
                    break j;
                }
                q.idle += 1;
                let (guard, rest) = s.ready.wait_timeout(q, REST).unwrap();
                q = guard;
                q.idle -= 1;
                if rest.timed_out() && q.jobs.is_empty() {
                    q.threads -= 1;
                    return;
                }
            }
        };
        let late = job.late();
        let send = |r: Request| s.client.send(r).ok().filter(|r| r.status < 400);
        let ok = |url: &Url| send(Request::part(url.clone(), &from));
        let done = match job {
            Job::Document(request) => Done::Document(s.client.send(request).map_err(|e| e.to_string())),
            Job::Sheet { slot, url } => {
                let r = ok(&url);
                let css = r.as_ref().map(|r| decode(r, false)).unwrap_or_default();
                Done::Sheet { slot, ok: r.is_some(), url: r.map_or(url, |r| r.url), css }
            }
            Job::Fetch { id, request, .. } => Done::Fetch { id, reply: s.client.send(request).map_err(|e| e.to_string()) },
            Job::Font(url, key) => Done::Font { data: send(Request { cors: true, ..Request::part(url, &from) }).and_then(|r| safely(|| rf_text::decode_font(&r.body))), url: key },
            Job::Image(url) => {
                let r = send(Request { late: true, ..Request::part(url.clone(), &from) });
                let image = r.as_ref().and_then(|r| s.decode(|| raw(r)));
                // Rysunek SVG zostaje w pamięci jako scena, więc jego pliku nie trzeba trzymać.
                let source = r.filter(|_| matches!(image, Some(Raw::Pixels(_)))).map(|r| r.body).unwrap_or_default();
                Done::Image { image, url: url.to_string(), source }
            }
            Job::Decode { url, source } => Done::Image { image: s.decode(|| pixels(&source)).map(|p| Raw::Pixels(Arc::new(p))), url, source },
        };
        s.queue.lock().unwrap().late -= late as usize;
        if tx.send(Event { page, done }).is_err() {
            return;
        }
        (s.wake)();
    }
}

impl Shared {
    /// Dekoduje, gdy zwolni się miejsce.
    fn decode<T>(&self, f: impl FnOnce() -> Option<T>) -> Option<T> {
        let mut free = self.decoders.lock().unwrap();
        while *free == 0 {
            free = self.decoded.wait(free).unwrap();
        }
        *free -= 1;
        drop(free);
        let out = safely(f);
        *self.decoders.lock().unwrap() += 1;
        self.decoded.notify_one();
        out
    }
}

/// Wrogi plik może wywołać panikę w dekoderze. Wątek ma wtedy działać dalej, a strona dostać wiadomość o błędzie.
fn safely<T>(f: impl FnOnce() -> Option<T>) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok().flatten()
}

fn pixels(data: &[u8]) -> Option<Pixels> {
    let img = image::load_from_memory(data).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    let data = img
        .pixels()
        .map(|p| {
            let [r, g, b, a] = p.0.map(u32::from);
            let m = |c: u32| (c * a + 127) / 255;
            a << 24 | m(r) << 16 | m(g) << 8 | m(b)
        })
        .collect();
    (w > 0 && h > 0).then_some(Pixels { w, h, data })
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
    let found = r.header("content-type").and_then(label).or_else(|| html.then(|| label(&head)).flatten());
    let guess = || if std::str::from_utf8(&r.body).is_ok() { encoding_rs::UTF_8 } else { encoding_rs::WINDOWS_1252 };
    found.unwrap_or_else(guess).decode(&r.body).0.into_owned()
}
