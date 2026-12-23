//! Pobieranie i dekodowanie w tle.

use rf_net::{Client, Response, Url};
use rf_render::Pixels;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
};

/// Wynik pracy w tle. `page` to numer nawigacji, dla której powstał.
pub struct Event {
    pub page: u64,
    pub done: Done,
}

pub enum Done {
    Document(Result<Response, String>),
    /// Arkusz dla miejsca `slot`. Błąd daje pusty arkusz.
    Sheet { slot: u32, url: Url, css: String },
    Image { url: String, image: Option<Raw> },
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
    Document(Url),
    Sheet { slot: u32, url: Url },
    Image(Url),
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<(u64, Job)>,
    idle: usize,
    threads: usize,
}

struct Shared {
    client: Client,
    queue: Mutex<Queue>,
    ready: Condvar,
    wake: Box<dyn Fn() + Send + Sync>,
}

pub struct Loader {
    shared: Arc<Shared>,
    tx: Sender<Event>,
    pub events: Receiver<Event>,
}

const THREADS: usize = 8;

impl Loader {
    /// `wake` budzi pętlę okna, gdy coś jest gotowe.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (tx, events) = channel();
        Loader { shared: Arc::new(Shared { client: Client::default(), queue: Mutex::default(), ready: Condvar::new(), wake: Box::new(wake) }), tx, events }
    }

    pub fn open(&self, page: u64, url: Url) {
        // Porzucona strona nie może opóźniać nowej.
        self.shared.queue.lock().unwrap().jobs.clear();
        self.push(page, Job::Document(url));
    }

    pub(crate) fn push(&self, page: u64, job: Job) {
        let mut q = self.shared.queue.lock().unwrap();
        // Style decydują o pierwszej klatce, więc wyprzedzają obrazy.
        if matches!(job, Job::Image(_)) { q.jobs.push_back((page, job)) } else { q.jobs.push_front((page, job)) }
        if q.idle < q.jobs.len() && q.threads < THREADS {
            q.threads += 1;
            let (shared, tx) = (self.shared.clone(), self.tx.clone());
            std::thread::spawn(move || work(&shared, &tx));
        }
        self.shared.ready.notify_one();
    }
}

fn work(s: &Shared, tx: &Sender<Event>) {
    loop {
        let (page, job) = {
            let mut q = s.queue.lock().unwrap();
            loop {
                if let Some(j) = q.jobs.pop_front() {
                    break j;
                }
                q.idle += 1;
                q = s.ready.wait(q).unwrap();
                q.idle -= 1;
            }
        };
        let ok = |url: &Url| s.client.get(url).ok().filter(|r| r.status < 400);
        let done = match job {
            Job::Document(url) => Done::Document(s.client.get(&url).map_err(|e| e.to_string())),
            Job::Sheet { slot, url } => {
                let r = ok(&url);
                let css = r.as_ref().map(|r| decode(r, false)).unwrap_or_default();
                Done::Sheet { slot, url: r.map_or(url, |r| r.url), css }
            }
            Job::Image(url) => Done::Image { image: ok(&url).and_then(|r| raw(&r)), url: url.to_string() },
        };
        if tx.send(Event { page, done }).is_err() {
            return;
        }
        (s.wake)();
    }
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
