//! Skrypty na stronie bez układu i sieci. Każdy plik `strony/*.html` to strona, która sama sprawdza wyniki przez `check`.

use rf_css::State;
use rf_dom::{Document, NodeId};
use rf_net::{Response, Url};
use rf_script::{Change, Fetch, Host, Metrics, Note, Runtime, Travel};
use std::{any::Any, collections::HashMap, time::Duration};

/// Strona w pamięci: dokument, fokus i odpowiedzi serwera.
struct Page {
    doc: Document,
    url: Url,
    focus: Option<NodeId>,
    notes: Vec<Note>,
    fetches: Vec<Fetch>,
    travels: Vec<Travel>,
    changes: Vec<String>,
    cookies: Vec<String>,
    motion: rf_css::motion::Handle,
}

impl Page {
    fn new() -> Page {
        Page { doc: Document::new(), url: Url::parse("https://example.com/dir/page.html?q=1").unwrap(), focus: None, notes: vec![], fetches: vec![], travels: vec![], changes: vec![], cookies: vec![], motion: Default::default() }
    }
}

struct Stub(Page);

impl Host for Stub {
    fn swap(&mut self, page: &mut dyn Any) {
        std::mem::swap(&mut self.0, page.downcast_mut().unwrap());
    }
    fn doc(&self) -> &Document {
        &self.0.doc
    }
    fn doc_mut(&mut self) -> &mut Document {
        &mut self.0.doc
    }
    fn changed(&mut self, c: Change) {
        self.0.changes.push(format!("{c:?}"));
    }
    fn url(&self) -> &Url {
        &self.0.url
    }
    fn base(&self) -> &Url {
        &self.0.url
    }
    fn referrer(&self) -> String {
        String::new()
    }
    fn viewport(&self) -> (f32, f32) {
        (1000.0, 600.0)
    }
    fn ratio(&self) -> f32 {
        1.0
    }
    fn media(&self, q: &str) -> bool {
        q == "(min-width: 500px)"
    }
    fn scroll(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
    fn scroll_to(&mut self, target: Option<NodeId>, _: (f32, f32)) {
        self.0.notes.push(Note::Scroll(target));
    }
    fn reveal(&mut self, _: NodeId) {}
    fn extent(&mut self) -> (f32, f32) {
        (1000.0, 2000.0)
    }
    fn metrics(&mut self, _: NodeId) -> Option<Metrics> {
        Some(Metrics { rect: [10.0, 20.0, 100.0, 50.0], border: [1.0; 4], padding: [2.0; 4], content: (98.0, 48.0), ..Metrics::default() })
    }
    fn rects(&mut self, _: NodeId) -> Vec<[f32; 4]> {
        vec![[10.0, 20.0, 100.0, 50.0]]
    }
    fn node_at(&mut self, _: (f32, f32)) -> Option<NodeId> {
        None
    }
    fn css(&mut self, _: NodeId, _: &str, name: &str) -> Option<String> {
        (name == "display").then(|| "block".into())
    }
    fn has_box(&mut self, _: NodeId) -> bool {
        true
    }
    fn motion(&self) -> rf_css::motion::Handle {
        self.0.motion.clone()
    }
    fn flush(&mut self) {}
    fn image(&self, _: NodeId) -> Option<(f32, f32)> {
        None
    }
    fn set_sheet(&mut self, _: NodeId, css: String) {
        self.0.changes.push(css);
    }
    fn sheet(&self, owner: NodeId) -> Option<String> {
        Some(self.0.doc.text_content(owner))
    }
    fn adopt(&mut self, _: NodeId, css: String) {
        self.0.changes.push(css);
    }
    fn state(&self) -> State {
        State { focus: self.0.focus, ..State::default() }
    }
    fn focus(&self) -> Option<NodeId> {
        self.0.focus
    }
    fn set_focus(&mut self, to: Option<NodeId>) {
        let from = std::mem::replace(&mut self.0.focus, to);
        if from != to {
            self.0.notes.push(Note::Focus { from, to });
        }
    }
    fn set_value(&mut self, n: NodeId, v: &str) {
        self.0.doc.set_value(n, v.into());
    }
    fn set_checked(&mut self, n: NodeId, on: bool) {
        self.0.doc.set_checked(n, on);
    }
    fn selection(&self, _: NodeId) -> (usize, usize) {
        (0, 0)
    }
    fn set_selection(&mut self, _: NodeId, _: usize, _: usize) {}
    fn notes(&mut self) -> Vec<Note> {
        std::mem::take(&mut self.0.notes)
    }
    fn want_image(&mut self, _: NodeId) {}
    fn follow(&mut self, _: NodeId) -> Option<Url> {
        None
    }
    fn reset(&mut self, _: NodeId) {}
    fn fetch(&mut self, f: Fetch) {
        self.0.fetches.push(f);
    }
    fn abort(&mut self, id: u64) {
        self.0.fetches.retain(|f| f.id != id);
    }
    fn travel(&mut self, t: Travel) {
        if let Travel::State { url, .. } = &t {
            self.0.url = url.clone();
        }
        self.0.travels.push(t);
    }
    fn cookies(&self) -> String {
        self.0.cookies.join("; ")
    }
    fn set_cookie(&mut self, s: &str) {
        self.0.cookies.push(s.split(';').next().unwrap().to_owned());
    }
    fn tab(&self) -> u64 {
        1
    }
    fn modified(&self) -> Option<String> {
        None
    }
    fn history_len(&self) -> u32 {
        1
    }
    fn styled(&mut self) -> bool {
        true
    }
    fn settled(&mut self) -> bool {
        true
    }
}

/// Wczytuje stronę do końca. Serwer zna pliki z `files`; reszta to 404.
fn load(html: &str, files: &HashMap<&str, String>) -> (Runtime, Page) {
    let mut page = Page::new();
    let mut run = Runtime::new(Box::new(Stub(Page::new())), false);
    run.open(&mut page, html, false);
    for _ in 0..2000 {
        let wait = run.work(&mut page, Duration::from_millis(50));
        if run.wants_frame() {
            let now = run.clock();
            run.frame(&mut page, now);
        }
        let steps: Vec<i32> = page.travels.iter().filter_map(|t| if let Travel::Step(n) = t { Some(*n) } else { None }).collect();
        page.travels.retain(|t| !matches!(t, Travel::Step(_)));
        steps.iter().for_each(|&n| {
            run.step(&mut page, n);
        });
        let all = std::mem::take(&mut page.fetches);
        let quiet = all.is_empty() && steps.is_empty();
        // Odpowiedzi przychodzą w odwrotnej kolejności, żeby wykryć błędy szeregowania.
        for f in all.into_iter().rev() {
            let reply = match files.get(&*f.url.path) {
                _ if f.url.host == "down.example" => Err("brak połączenia".into()),
                // Zgodę obcego serwera sprawdza klient HTTP.
                _ if f.url.host == "closed.example" && f.cors => Err("brak zgody serwera".into()),
                Some(body) => {
                    let mut headers = vec![("Content-Type".to_owned(), if f.url.path.ends_with("js") { "text/javascript" } else { "text/plain" }.to_owned())];
                    headers.push(("Access-Control-Allow-Origin".into(), "*".into()));
                    Ok(Response { url: f.url, status: 200, headers, body: body.replace("$BODY", &format!("{} {}", f.method, String::from_utf8_lossy(&f.body))).into_bytes().into() })
                }
                None => Ok(Response { url: f.url, status: 404, headers: vec![], body: Vec::new().into() }),
            };
            run.deliver(&mut page, f.id, reply);
        }
        match wait {
            None if quiet && !run.wants_frame() => break,
            Some(t) => std::thread::sleep(t.min(Duration::from_millis(20))),
            None => {}
        }
    }
    (run, page)
}

/// Funkcje sprawdzające. Wyniki czyta test.
const CHECK: &str = "<script>
var results = [], done = 0;
function show(v) { return typeof v === 'string' ? JSON.stringify(v) : Array.isArray(v) ? '[' + v.map(show).join(', ') + ']' : String(v); }
function check(name, got, want) { done++; if (show(got) !== show(want)) results.push(name + ': jest ' + show(got) + ', ma być ' + show(want)); }
function throws(name, f, kind) { done++; try { f(); } catch (e) { if (e.name !== kind) results.push(name + ': wyjątek ' + e + ' zamiast ' + kind); return; } results.push(name + ': bez wyjątku ' + kind); }
</script>";

#[test]
fn strony() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/strony");
    let mut bad = String::new();
    let mut all: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    all.sort();
    for path in all {
        let src = std::fs::read_to_string(&path).unwrap();
        // Po głównej stronie idą pliki serwera: `=== /ścieżka`.
        let mut parts = src.split("\n=== ");
        let html = parts.next().unwrap().replacen("<!doctype html>", &format!("<!doctype html>{CHECK}"), 1);
        let files = parts.filter_map(|p| p.split_once('\n')).map(|(k, v)| (k, v.trim_end().to_owned())).collect();
        let (mut run, mut page) = load(&html, &files);
        let name = path.file_name().unwrap().to_string_lossy();
        let log: Vec<_> = run.take_log().into_iter().filter(|l| !(l.contains("celowy") || l.contains("brak"))).collect();
        if !log.is_empty() {
            bad += &format!("{name}: konsola\n  {}\n", log.join("\n  "));
        }
        let out = run.eval(&mut page, "done ? results.join('\\n  ') : 'nic nie sprawdzono'").unwrap_or_else(|e| e);
        if !out.is_empty() {
            bad += &format!("{name}:\n  {out}\n");
        }
    }
    assert!(bad.is_empty(), "\n{bad}");
}

#[test]
fn petla_bez_konca_nie_zawiesza_karty() {
    let (mut run, mut page) = load("<p>a<script>for(;;);</script><p>b", &HashMap::new());
    assert!(run.take_log()[0].contains("przerwano"));
    assert_eq!(run.eval(&mut page, "document.querySelectorAll('p').length"), Ok("2".into()));
}

#[test]
fn usuniete_wezly_oddaja_pamiec() {
    let (mut run, mut page) = load("<div id=a></div><script>var a = document.getElementById('a'), keep = document.createElement('b'); keep.append('x');</script>", &HashMap::new());
    let mut most = 0;
    for _ in 0..40 {
        run.eval(&mut page, "for (let i = 0; i < 1000; i++) { a.innerHTML = '<p><b>tekst</b></p>'; a.firstChild.firstChild; } 1").unwrap();
        run.tidy(&mut page);
        most = most.max(page.doc.slots_used());
    }
    assert!(most < 30_000, "dokument urósł do {most} węzłów");
    assert_eq!(run.eval(&mut page, "keep.outerHTML + a.innerHTML"), Ok("<b>x</b><p><b>tekst</b></p>".into()));
}

/// Zadania bez pętli i wywołań nie mijają punktu bezpiecznego w interpreterze, więc śmieci sprząta się między nimi.
#[test]
fn krotkie_zadania_oddaja_pamiec() {
    let (mut run, mut page) = load("<script>var a</script>", &HashMap::new());
    for _ in 0..30_000 {
        run.eval(&mut page, "a = [1, 2, 3, 4, { b: [5, 6, 7, 8] }]; 1").unwrap();
    }
    assert!(run.heap_bytes() < 40 << 20, "sterta urosła do {} MB", run.heap_bytes() >> 20);
}
