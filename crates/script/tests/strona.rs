//! Skrypty na stronie bez układu i sieci. Każdy plik `strony/*.html` to strona, która sama sprawdza wyniki przez `check`.

use rf_css::State;
use rf_dom::{Document, NodeId};
use rf_net::{News, Response, Url};
use rf_script::{Agent, Change, Fetch, Frame, Host, Metrics, Net, Note, Reply, Runtime, Shared, Socket, Travel};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

/// Files of the server by their paths. The rest is 404.
#[derive(Clone, Default)]
struct Files(Arc<HashMap<String, String>>);

impl Files {
    /// A file `-> address` sends elsewhere. Unlike the real client, this one doesn't stop at another server.
    fn answer(&self, mut f: Fetch) -> Reply {
        if let Some(to) = self.0.get(&f.url.path).and_then(|b| b.strip_prefix("-> ")) {
            f.url = Url::parse(to).unwrap();
        }
        let path = f.url.path.split('?').next().unwrap();
        match self.0.get(path) {
            _ if f.url.host == "down.example" => Err("no connection".into()),
            // The HTTP client asks another server for permission.
            _ if f.url.host == "closed.example" && f.cors => Err("no permission".into()),
            Some(body) => {
                let kind = if path.ends_with("js") { "text/javascript" } else { "text/plain" };
                let headers = vec![("Content-Type".into(), kind.into()), ("Access-Control-Allow-Origin".into(), "*".into())];
                let body = body.replace("$BODY", &format!("{} {}", f.method, String::from_utf8_lossy(&f.body)));
                Ok(Response { url: f.url, status: 200, headers, body: body.into_bytes().into() })
            }
            None => Ok(Response { url: f.url, status: 404, headers: vec![], body: Vec::new().into() }),
        }
    }
}

impl Net for Files {
    fn fetch(&self, f: Fetch, done: Box<dyn FnOnce(Reply) + Send>) {
        if f.url.path == "/bug.js" {
            // Like a panic, but it prints nothing.
            std::panic::resume_unwind(Box::new("on purpose"));
        }
        let me = self.clone();
        std::thread::spawn(move || done(me.answer(f)));
    }
    fn abort(&self, _: u64) {}
    fn socket(&self, _: Socket) {}
    fn fork(&self, _: &Url) -> Arc<dyn Net> {
        Arc::new(self.clone())
    }
}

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
    window: Weak<Window>,
    run: Option<Runtime>,
    /// Whether the user has just done something.
    user: bool,
    files: Files,
}

/// Okno karty bez ramek.
struct Window(Weak<RefCell<Page>>);

impl Frame for Window {
    fn id(&self) -> u64 {
        1
    }
    fn page(&self) -> Shared {
        self.0.upgrade().unwrap()
    }
    fn parent(&self) -> Option<Rc<dyn Frame>> {
        None
    }
    fn element(&self) -> Option<NodeId> {
        None
    }
    fn children(&self) -> Vec<Rc<dyn Frame>> {
        vec![]
    }
    fn name(&self) -> String {
        String::new()
    }
    fn rename(&self, _: &str) {}
    fn go(&self, _: Url, _: bool, _: &Shared) -> bool {
        true
    }
    fn write(&self, _: String, _: Option<Url>, _: &Shared) {}
    fn closed(&self) -> bool {
        false
    }
    fn focus(&self) {}
}

impl Page {
    fn new() -> Page {
        Page { doc: Document::new(), url: Url::parse("https://example.com/dir/page.html?q=1").unwrap(), focus: None, notes: vec![], fetches: vec![], travels: vec![], changes: vec![], cookies: vec![], motion: Default::default(), window: Weak::new(), run: None, user: true, files: Files::default() }
    }
}

impl Host for Page {
    fn frame(&self) -> Option<Rc<dyn Frame>> {
        Some(self.window.upgrade()?)
    }
    fn net(&self, _: &Url) -> Option<Arc<dyn Net>> {
        Some(Arc::new(self.files.clone()))
    }
    fn runtime(&self) -> Option<Runtime> {
        self.run.clone()
    }
    fn set_runtime(&mut self, r: Runtime) {
        self.run = Some(r);
    }
    fn doc(&self) -> &Document {
        &self.doc
    }
    fn doc_mut(&mut self) -> &mut Document {
        &mut self.doc
    }
    fn changed(&mut self, c: Change) {
        self.changes.push(format!("{c:?}"));
    }
    fn url(&self) -> &Url {
        &self.url
    }
    fn base(&self) -> &Url {
        &self.url
    }
    fn referrer(&self) -> String {
        String::new()
    }
    fn active(&self, _: bool) -> bool {
        self.user
    }
    fn may_copy(&self) -> bool {
        self.url.scheme == "https"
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
        self.notes.push(Note::Scroll(target));
    }
    fn reveal(&mut self, _: NodeId, _: [rf_script::Fit; 2]) {}
    fn extent(&mut self) -> (f32, f32) {
        (1000.0, 2000.0)
    }
    fn metrics(&mut self, _: NodeId) -> Option<Metrics> {
        Some(Metrics { rect: [10.0, 20.0, 100.0, 50.0], border: [1.0; 4], padding: [2.0; 4], content: (98.0, 48.0), ..Metrics::default() })
    }
    fn rects(&mut self, _: NodeId) -> Vec<[f32; 4]> {
        vec![[10.0, 20.0, 100.0, 50.0]]
    }
    fn cuts(&mut self, _: NodeId) -> bool {
        false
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
        self.motion.clone()
    }
    fn flush(&mut self) {}
    fn image(&self, _: NodeId) -> Option<(f32, f32)> {
        None
    }
    fn set_sheet(&mut self, _: NodeId, css: Option<String>) {
        self.changes.extend(css);
    }
    fn sheet(&self, owner: NodeId) -> Option<Option<String>> {
        Some(Some(self.doc.text_content(owner)))
    }
    fn adopt(&mut self, _: NodeId, css: String) {
        self.changes.push(css);
    }
    fn state(&self) -> State {
        State { focus: self.focus, ..State::default() }
    }
    fn focus(&self) -> Option<NodeId> {
        self.focus
    }
    fn set_focus(&mut self, to: Option<NodeId>) {
        let from = std::mem::replace(&mut self.focus, to);
        if from != to {
            self.notes.push(Note::Focus { from, to });
        }
    }
    fn set_value(&mut self, n: NodeId, v: &str) {
        self.doc.set_value(n, v.into());
    }
    fn set_checked(&mut self, n: NodeId, on: bool) {
        self.doc.set_checked(n, on);
    }
    fn selection(&self, _: NodeId) -> (usize, usize) {
        (0, 0)
    }
    fn set_selection(&mut self, _: NodeId, _: usize, _: usize) {}
    fn selected(&mut self) -> Option<Option<[(NodeId, usize); 2]>> {
        None
    }
    fn select(&mut self, _: Option<([(NodeId, usize); 2], bool)>) {}
    fn highlight(&mut self, _: Vec<(u64, [(NodeId, usize); 2])>) {}
    fn notes(&mut self) -> Vec<Note> {
        std::mem::take(&mut self.notes)
    }
    fn want_image(&mut self, _: NodeId) {}
    fn follow(&mut self, _: NodeId) -> Option<Url> {
        None
    }
    fn reset(&mut self, _: NodeId) {}
    fn fetch(&mut self, f: Fetch) {
        self.fetches.push(f);
    }
    fn abort(&mut self, id: u64) {
        self.fetches.retain(|f| f.id != id);
    }
    fn socket(&mut self, s: Socket) {
        // There is no network here.
        s.wire.hear(News::Closed { code: 1006, reason: String::new(), clean: false }, || true);
    }
    fn travel(&mut self, t: Travel) {
        if let Travel::State { url, .. } = &t {
            self.url = url.clone();
        }
        self.travels.push(t);
    }
    fn cookies(&self) -> String {
        self.cookies.join("; ")
    }
    fn set_cookie(&mut self, s: &str) {
        self.cookies.push(s.split(';').next().unwrap().to_owned());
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

/// Strona razem z tym, co ją trzyma przy życiu.
struct Tab {
    run: Runtime,
    page: Rc<RefCell<Page>>,
    agent: Rc<Agent>,
    _window: Rc<Window>,
}

/// Wczytuje stronę do końca. Serwer zna pliki z `files`; reszta to 404.
fn load(html: &str, files: &HashMap<&str, String>) -> Tab {
    load_into(Page::new(), html, files)
}

fn load_into(page: Page, html: &str, files: &HashMap<&str, String>) -> Tab {
    let page = Rc::new(RefCell::new(page));
    let window = Rc::new(Window(Rc::downgrade(&page)));
    page.borrow_mut().window = Rc::downgrade(&window);
    let files = Files(Arc::new(files.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()));
    page.borrow_mut().files = files.clone();
    let agent = Agent::new(false);
    agent.attach(page.clone());
    let run = page.borrow().run.clone().unwrap();
    run.open(html, false);
    // Workers may need more time than pages.
    let mut turns = 0;
    while turns < 40_000 {
        turns += if run.has_workers() { 1 } else { 20 };
        let wait = run.work(Duration::from_millis(50), || None);
        if run.wants_frame() {
            run.frame(run.clock());
        }
        let steps: Vec<i32> = page.borrow().travels.iter().filter_map(|t| if let Travel::Step(n) = t { Some(*n) } else { None }).collect();
        page.borrow_mut().travels.retain(|t| !matches!(t, Travel::Step(_)));
        steps.iter().for_each(|&n| _ = run.step(n));
        let all = std::mem::take(&mut page.borrow_mut().fetches);
        let quiet = all.is_empty() && steps.is_empty();
        // Odpowiedzi przychodzą w odwrotnej kolejności, żeby wykryć błędy szeregowania.
        for f in all.into_iter().rev() {
            let id = f.id;
            run.deliver(id, files.answer(f));
        }
        match wait {
            None if quiet && !run.wants_frame() && !run.has_workers() && run.wait().is_none() => break,
            None if quiet => std::thread::sleep(Duration::from_millis(1)),
            Some(t) => std::thread::sleep(t.min(Duration::from_millis(20))),
            None => {}
        }
    }
    Tab { run, page, agent, _window: window }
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
        let t = load(&html, &files);
        let name = path.file_name().unwrap().to_string_lossy();
        let log: Vec<_> = t.run.take_log().into_iter().filter(|l| !(l.contains("celowy") || l.contains("brak") || l.contains("no connection") || l.contains("no permission"))).collect();
        if !log.is_empty() {
            bad += &format!("{name}: konsola\n  {}\n", log.join("\n  "));
        }
        let out = t.run.eval("done ? results.join('\\n  ') : 'nic nie sprawdzono'").unwrap_or_else(|e| e);
        if !out.is_empty() {
            bad += &format!("{name}:\n  {out}\n");
        }
    }
    assert!(bad.is_empty(), "\n{bad}");
}

/// What a page gets when the user has done nothing on it, and when it came over an open connection.
#[test]
fn nothing_without_the_user_or_a_secure_connection() {
    let ask = "<script>
        var out = [];
        const fails = (p) => p.then(() => 'ok', (e) => e.name);
        const state = async (name) => (await navigator.permissions.query({ name })).state;
        (async () => {
            const c = navigator.clipboard;
            out.push(isSecureContext, open('https://example.com/a') === null, document.execCommand('copy'));
            if (c) out.push(await fails(c.writeText('a')), await fails(c.write([new ClipboardItem({ 'text/plain': 'a' })])), await fails(c.readText()), await fails(c.read()));
            out.push(await state('clipboard-write'), await state('clipboard-read'), await state('geolocation'), await state('notifications'), await state('camera'), await state('microphone'));
            out.push(await new Promise((ok) => navigator.geolocation.getCurrentPosition(() => ok('found'), (e) => ok(e.code))), Notification.permission, await Notification.requestPermission());
            out.push([typeof c, typeof ClipboardItem, typeof navigator.mediaDevices, typeof navigator.locks, typeof navigator.storage, typeof crypto.subtle, typeof crypto.randomUUID, typeof crypto.getRandomValues].join());
            out.push(typeof WorkerGlobalScope);
            const code = 'postMessage([isSecureContext, typeof navigator.locks, typeof navigator.storage, typeof navigator.userAgent].join())';
            const w = new Worker(URL.createObjectURL(new Blob([code])));
            out.push(await new Promise((ok) => { w.onmessage = (e) => ok(e.data); w.onerror = (e) => ok(e.message); }));
            w.terminate();
        })().catch((e) => out.push(e.stack));
    </script>";
    for (url, want) in [
        ("https://example.com/", "true,true,false,NotAllowedError,NotAllowedError,NotAllowedError,NotAllowedError,granted,denied,denied,denied,denied,denied,1,denied,denied,object,function,object,object,object,object,function,function,undefined,true,object,object,string"),
        ("http://example.com/", "false,true,false,denied,denied,denied,denied,denied,denied,1,denied,denied,undefined,undefined,undefined,undefined,undefined,undefined,undefined,function,undefined,false,undefined,undefined,string"),
    ] {
        let t = load_into(Page { url: Url::parse(url).unwrap(), user: false, ..Page::new() }, ask, &HashMap::new());
        assert_eq!(t.run.eval("out.join()").as_deref(), Ok(want), "{url}");
        let page = t.page.borrow();
        assert!(page.travels.is_empty() && page.fetches.is_empty(), "{url}: something left the page");
    }
}

/// What an observer finds is gathered in values that no script holds yet: only the journal of fresh values keeps them.
/// Sheets, the title and the base address are looked for in the whole document, so a script between paragraphs must not ask for that.
#[test]
fn the_parser_asks_for_sheets_only_when_there_may_be_new_ones() {
    let asked = |html: &str| {
        let t = load(html, &HashMap::new());
        let n = t.page.borrow().changes.iter().filter(|c| *c == "Sheets").count();
        n
    };
    let plain = "<p>a<script>1</script>".repeat(50);
    let few = asked(&format!("<!doctype html><title>t</title>{plain}"));
    assert!(few <= 2, "{few}");
    for late in ["<style>p { color: red }</style>", "<link rel=stylesheet href=a.css>", "<meta http-equiv=refresh content='9'>", "<base href=/x/>", "<title>late</title>"] {
        assert_eq!(asked(&format!("<!doctype html>{plain}{late}<script>1</script>{plain}")), asked(&format!("<!doctype html>{plain}")) + 1, "{late}");
    }
}

#[test]
fn answers_of_observers_survive_a_collection() {
    let t = load("<div id=box></div>", &HashMap::new());
    // Collections are the densest right after they are asked for, so whole ones fit into a single pass.
    t.agent.set_gc_stress(true);
    let observe = "
        seen = 0, bad = 0;
        for (let i = 0; i < 100; i++) box.append(document.createElement('p'));
        check = (list) => { for (const e of list) {
            const r = e.boundingClientRect, c = e.intersectionRect;
            seen++;
            if (e.target.parentNode !== box || !e.isIntersecting || e.intersectionRatio !== 1 || [r.x, r.y, r.width, r.height, c.x, c.width].join() !== '10,20,100,50,10,100') bad++;
        } };
        for (let i = 0; i < 20; i++) { const o = new IntersectionObserver(check); for (const p of box.children) o.observe(p); }";
    t.run.eval(observe).unwrap();
    t.run.frame(t.run.clock());
    t.agent.set_gc_stress(false);
    assert_eq!(t.run.eval("[seen, bad].join()"), Ok("2000,0".into()), "{:?}", t.run.take_log());
}

/// A page that goes away takes its workers with it, also one that never stops.
#[test]
fn workers_end_with_the_page() {
    let t = load("", &HashMap::new());
    let made = "w = new Worker(URL.createObjectURL(new Blob(['postMessage(1); for (;;);']))); w.onmessage = () => { w.came = true; }; ''";
    t.run.eval(made).unwrap();
    while t.run.eval("!!w.came").unwrap() == "false" {
        t.run.work(Duration::from_millis(5), || None);
        std::thread::sleep(Duration::from_millis(1));
    }
    // Every worker holds a copy of the network of its page.
    let files = t.page.borrow().files.0.clone();
    assert_eq!(Arc::strong_count(&files), 3);
    t.run.leave();
    let start = std::time::Instant::now();
    while Arc::strong_count(&files) > 2 {
        assert!(start.elapsed() < Duration::from_secs(5), "the worker still runs");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// More workers fall over than may live at once, and each of them says so and leaves its place free.
#[test]
fn workers_that_fall_over() {
    let code = "said = 0; left = 300; (function next() {
        if (left-- === 0) { const w = new Worker('/good.js'); w.onmessage = (e) => { said += ' ' + e.data; w.terminate(); }; return; }
        const w = new Worker('/bug.js');
        w.onerror = (e) => { e.preventDefault(); if (/browser/.test(e.message)) said++; next(); };
    })()";
    let t = load(&format!("<script>{code}</script>"), &HashMap::from([("/good.js", "postMessage('works')".into())]));
    assert_eq!(t.run.eval("said"), Ok("300 works".into()), "{:?}", t.run.take_log());
}

/// A page that starts workers without end gets as many as are allowed, and errors for the rest.
#[test]
fn a_crowd_of_workers() {
    let code = "good = bad = 0; all = []; for (let i = 0; i < 400; i++) { const w = new Worker('/echo.js'); w.onmessage = () => { good++; next(); }; w.onerror = () => { bad++; next(); }; all.push(w); }
        next = () => { if (good + bad < 400) return; all.forEach((w) => w.terminate()); again(); };
        again = () => { const w = new Worker('/echo.js'); w.onmessage = () => { good += ' and one more'; w.terminate(); }; w.onerror = () => setTimeout(again, 5); };";
    let t = load(&format!("<script>{code}</script>"), &HashMap::from([("/echo.js", "postMessage(1)".into())]));
    assert_eq!(t.run.eval("good + ', ' + bad"), Ok("256 and one more, 144".into()));
}

/// Memory without end, in the heap, in messages nobody takes or in many workers at once, costs only the workers that take it.
/// For messages there is an error that a script can catch.
#[test]
fn greedy_workers() {
    let files = HashMap::from([
        ("/objects.js", "let a; for (;;) a = { a, b: [1] };".into()),
        ("/buffers.js", "const a = []; for (;;) a.push(new Uint8Array(1 << 20));".into()),
        ("/messages.js", "onmessage = (e) => { for (;;) e.data.postMessage('x'.repeat(1e6)); };".into()),
        ("/deaf.js", "for (;;);".into()),
        // Each of them is within its own limit.
        ("/many.js", "const a = []; for (let i = 0; i < 300; i++) a.push(new Uint8Array(1 << 20)); postMessage('has 300 MB');".into()),
    ]);
    let code = "said = []; const c = new MessageChannel(), start = (f, n) => new Promise((ok) => {
            const w = new Worker(f), over = (x) => { said[n].push(x); ok(w); };
            (said[n] ??= []); w.onmessage = (e) => over(e.data); w.onerror = (e) => { e.preventDefault(); over(e.message.replace('The worker was stopped: ', '').replace(/.*DataCloneError.*/, 'no room')); };
            if (n === 2) w.postMessage(c.port1, [c.port1]);
        });
        (async () => {
            for (const [n, f] of ['/objects.js', '/buffers.js', '/messages.js'].entries()) (await start(f, n)).terminate();
            (await Promise.all(Array.from({ length: 6 }, () => start('/many.js', 3)))).forEach((w) => w.terminate());
            said[3] = said[3].sort().map((x) => x[0]).join(''); if (/^h{1,3}o{3,5}$/.test(said[3])) said[3] = 'some';
            last = new Worker('/many.js'); last.onmessage = (e) => { said.push(e.data); last.terminate(); }; last.onerror = () => { said.push('no place'); };
        })();";
    let t = load(&format!("<script>{code}</script>"), &files);
    assert_eq!(t.run.eval("said.join('; ')"), Ok("out of memory; out of memory; no room; some; has 300 MB".into()));
    // A page that floods a worker hears that there is no more room, long before it is stopped itself, and goes on after that.
    let flood = "w = new Worker('/deaf.js'); try { for (;;) w.postMessage('x'.repeat(1e6)); } catch (e) { e.name }";
    assert_eq!(t.run.eval(flood), Ok("DataCloneError".into()));
    assert_eq!(t.run.eval("w.terminate(); new Worker('/many.js').postMessage('x'); 'alive'"), Ok("alive".into()));
}

/// The stack of a worker is smaller than that of a page, and running out of it would end the whole program.
#[test]
fn deep_recursion_in_a_worker() {
    let code = r#"
        const nest = (n) => { let a = []; for (let i = 0; i < n; i++) a = [a]; return a; };
        const deep = 200000, tries = {
            call() { (function f() { f(); })(); },
            method() { const o = { toString() { return `${o}`; } }; `${o}`; },
            getter() { const o = { get a() { return this.a; } }; o.a; },
            proxy() { let p = {}; for (let i = 0; i < deep; i++) p = new Proxy(p, {}); p.a; },
            bound() { let f = () => 1; for (let i = 0; i < deep; i++) f = f.bind(); f(); },
            sort() { (function f() { [2, 1].sort(f); })(); },
            replace() { (function f() { 'a'.replace(/a/, f); })(); },
            construct() { class A { constructor() { new this.constructor(); } } new A(); },
            generator() { (function* f() { yield* f(); })().next(); },
            evals() { (function f() { eval('f()'); })(); },
            reflect() { (function f() { Reflect.apply(f, null, []); })(); },
            join() { nest(deep).join(); },
            flat() { nest(deep).flat(Infinity); },
            stringify() { JSON.stringify(nest(deep)); },
            parse() { JSON.parse('['.repeat(deep) + ']'.repeat(deep)); },
            revive() { JSON.parse('['.repeat(1500) + ']'.repeat(1500), function f(k, v) { return JSON.parse('[1]', f); }); },
            clone() { structuredClone(nest(deep)); },
            post() { postMessage(nest(deep)); },
            source() { (0, eval)('('.repeat(deep)); },
            operators() { (0, eval)('1' + '+1'.repeat(deep)); },
            arrows() { (0, eval)('a=>'.repeat(deep) + '1'); },
            regexp() { new RegExp('('.repeat(deep) + ')'.repeat(deep)); },
            match() { /^(?:(a)|b)*$/.test('ab'.repeat(deep)); },
            event() { const t = new EventTarget(); t.addEventListener('a', () => t.dispatchEvent(new Event('a'))); t.dispatchEvent(new Event('a')); },
            abort() { (function f() { const c = new AbortController(); c.signal.onabort = f; c.abort(); })(); },
        };
        const out = [];
        for (const k in tries) { try { tries[k](); out.push(k); } catch (e) { out.push(e.name === 'RangeError' || e.name === 'SyntaxError' ? 'ok' : `${k} ${e}`); } }
        postMessage([Object.keys(tries).length, ...out].join());"#;
    let t = load("<script>const w = new Worker('/deep.js'); w.onmessage = (e) => { said = e.data; w.terminate(); }; w.onerror = (e) => { said = e.message; }</script>", &HashMap::from([("/deep.js", code.into())]));
    // The last four need no deep stack, or their errors go to the console.
    assert_eq!(t.run.eval("said.replaceAll('ok,', '')"), Ok("25,operators,match,event,abort".into()));
}

#[test]
fn petla_bez_konca_nie_zawiesza_karty() {
    let t = load("<p>a<script>for(;;);</script><p>b", &HashMap::new());
    assert!(t.run.take_log()[0].contains("terminated after"));
    assert_eq!(t.run.eval("document.querySelectorAll('p').length"), Ok("2".into()));
}

#[test]
fn usuniete_wezly_oddaja_pamiec() {
    let t = load("<div id=a></div><script>var a = document.getElementById('a'), keep = document.createElement('b'); keep.append('x');</script>", &HashMap::new());
    let mut most = 0;
    for _ in 0..40 {
        t.run.eval("for (let i = 0; i < 1000; i++) { a.innerHTML = '<p><b>tekst</b></p>'; a.firstChild.firstChild; } 1").unwrap();
        t.run.tidy();
        most = most.max(t.page.borrow().doc.slots_used());
    }
    assert!(most < 30_000, "dokument urósł do {most} węzłów");
    assert_eq!(t.run.eval("keep.outerHTML + a.innerHTML"), Ok("<b>x</b><p><b>tekst</b></p>".into()));
}

/// Zadania bez pętli i wywołań nie mijają punktu bezpiecznego w interpreterze, więc śmieci sprząta się między nimi.
#[test]
fn krotkie_zadania_oddaja_pamiec() {
    let t = load("<script>var a</script>", &HashMap::new());
    for _ in 0..30_000 {
        t.run.eval("a = [1, 2, 3, 4, { b: [5, 6, 7, 8] }]; 1").unwrap();
    }
    assert!(t.agent.heap_bytes() < 40 << 20, "sterta urosła do {} MB", t.agent.heap_bytes() >> 20);
}

/// The host holds the name `handleEvent`. While no script had it, the collector took it away, and every listener
/// written as an object was dead from then on.
#[test]
fn listeners_as_objects_survive_a_collection() {
    let t = load("", &HashMap::new());
    t.agent.set_gc_stress(true);
    t.run.eval("for (let i = 0; i < 20000; i++) ({ i }); 0").unwrap();
    t.agent.set_gc_stress(false);
    let late = "class A { ['handle' + 'Event'](e) { this.seen = e.type } } const a = new A(); addEventListener('x', a); dispatchEvent(new Event('x')); a.seen";
    assert_eq!(t.run.eval(late), Ok("x".into()), "{:?}", t.run.take_log());
}

#[test]
fn the_old_interface_of_performance() {
    let t = load("", &HashMap::new());
    let ask = "[performance.navigation instanceof PerformanceNavigation, performance.navigation.type === PerformanceNavigation.TYPE_NAVIGATE, PerformanceNavigation.TYPE_BACK_FORWARD, performance.timing instanceof PerformanceTiming, performance.timing.navigationStart > 1e12, Object.keys(performance.timing.toJSON()).length].join()";
    assert_eq!(t.run.eval(ask), Ok("true,true,2,true,true,17".into()), "{:?}", t.run.take_log());
}

/// Pages of one site meet in one worker, also when they come before its script. It ends with the last of them.
#[test]
fn a_shared_worker_serves_all_pages() {
    let files = HashMap::from([
        ("/s.js", "let n = 0; const all = []; onconnect = (e) => { const p = e.ports[0]; all.push(p); n++; p.onmessage = (m) => { if (m.data === 'close') return close(); for (const q of all) q.postMessage(`${name}${n}${m.data}${e.source === p}${e.data === ''}`); }; };".into()),
        ("/m.mjs", "await 0; let n = 0; addEventListener('connect', (e) => { e.ports[0].postMessage([typeof postMessage, typeof onmessage, self instanceof SharedWorkerGlobalScope, typeof DedicatedWorkerGlobalScope, typeof importScripts, ++n].join()); });".into()),
        ("/bad.js", "let let".into()),
        ("/deep.mjs", "import '/bad.js'".into()),
        ("/throws.mjs", "onconnect = (e) => e.ports[0].postMessage('lives'); throw 1".into()),
    ]);
    let page = "<script>said = []; w = new SharedWorker('/s.js', 'a'); w.port.onmessage = (e) => said.push(e.data); w.onerror = () => said.push('error')</script>";
    let until = |t: &Tab, what: &str| {
        for _ in 0..4000 {
            t.run.work(Duration::from_millis(5), || None);
            if t.run.eval(what).unwrap() == "true" {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("{what}: {:?} {:?}", t.run.eval("said.join()"), t.run.take_log());
    };
    let (a, b) = (load(page, &files), load(page, &files));
    b.run.eval("w.port.postMessage('x')").unwrap();
    until(&a, "said.join() === 'a2xtruetrue'");
    until(&b, "said.join() === 'a2xtruetrue'");
    // Another name is another worker, a module is told apart, and what can't start says so.
    b.run.eval("said = []; for (const [u, o] of [['/s.js', 'b'], ['/m.mjs', { type: 'module' }], ['/m.mjs', { type: 'module' }], ['/m.mjs'], ['/bad.js'], ['/none.js'], ['/deep.mjs', { type: 'module' }], ['/throws.mjs', { type: 'module' }]]) { const v = new SharedWorker(u, o); v.port.onmessage = (e) => said.push(e.data); v.onerror = () => said.push('error'); if (o === 'b') v.port.postMessage('y'); }").unwrap();
    until(&b, "said.sort().join(' ') === 'b1ytruetrue error error error error lives undefined,undefined,true,undefined,function,1 undefined,undefined,true,undefined,function,2'");
    // The page that started the worker goes, and the other one doesn't notice.
    a.run.leave();
    b.run.eval("said = []; w.port.postMessage('z')").unwrap();
    until(&b, "said.join() === 'a2ztruetrue'");
    // One that closed itself is not joined any more.
    b.run.eval("said = []; w.port.postMessage('close')").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let again = "w = new SharedWorker('/s.js', 'a'); w.port.onmessage = (e) => said.push(e.data); w.port.postMessage('n')";
    b.run.eval(again).unwrap();
    until(&b, "said.join() === 'a1ntruetrue'");
    b.run.leave();
    let c = load(page, &files);
    c.run.eval("w.port.postMessage('c')").unwrap();
    until(&c, "said.join() === 'a1ctruetrue'");
    assert_eq!(c.run.eval("[typeof SharedWorkerGlobalScope, 'onconnect' in window, SharedWorker.length, w.port instanceof MessagePort].join()"), Ok("undefined,false,1,true".into()));
}

/// Pages ask `'x' in C.prototype` what a browser has, and put their own slow copy in place of what they don't find. So no object
/// of ours keeps its attributes for itself.
#[test]
fn attributes_are_on_the_prototype() {
    let html = "<!doctype html><style id=css>p { color: red }</style><p id=p>a<b>c</b></p><svg id=svg><g transform='rotate(30) scale(2)' id=g></g></svg><output id=out for='a b'></output><track id=track><form id=form><input name=a type=file></form>";
    let t = load(html, &HashMap::new());
    let make = "const seen = [], all = {
            mark: performance.mark('a', { detail: 1 }), measure: performance.measure('b', { start: 1, end: 3 }), navigation: performance.getEntries()[0], timing: performance.timing, performance,
            point: new DOMPoint(1, 2), fixed: new DOMPointReadOnly(), matrix: new DOMMatrix(), stiff: new DOMMatrixReadOnly(), rect: new DOMRect(), rects: p.getClientRects(),
            walker: document.createTreeWalker(p), iterator: document.createNodeIterator(p), range: new Range(), selection: getSelection(), still: new StaticRange({ startContainer: p, startOffset: 0, endContainer: p, endOffset: 0 }),
            notice: new Notification('a', { body: 'b' }), sheet: css.sheet, made: new CSSStyleSheet(), rule: css.sheet.cssRules[0], media: css.sheet.media, face: new FontFace('a', 'url(a)'), fonts: document.fonts,
            track: track.track, step: g.transform.baseVal.getItem(0), steps: g.transform.baseVal, length: svg.createSVGLength(), violation: new SecurityPolicyViolationEvent('a'), pointer: new PointerEvent('a'),
            screen, navigator, history, crypto, orientation: screen.orientation, viewport: visualViewport, query: matchMedia('print'), blob: new Blob(), file: new File([], 'a'), url: new URL('a:b'), params: new URLSearchParams(),
            headers: new Headers(), request: new Request('/'), response: new Response(), data: new FormData(form), xhr: new XMLHttpRequest(), abort: new AbortController(), signal: new AbortController().signal, error: new DOMException('a'),
            channel: new MessageChannel(), port: new MessageChannel().port1, clipboard: navigator.clipboard, transfer: new DataTransfer(), canvas: document.createElement('canvas').getContext('2d'), validity: form[0].validity,
            image: new ImageData(1, 1), animation: p.animate([], 1), effect: new KeyframeEffect(p, [], 1), timeline: document.timeline, reader: new FileReader(), encoder: new TextEncoder(), decoder: new TextDecoder(),
            stream: new ReadableStream(), writable: new WritableStream(), filled: new Response('a').body.getReader(), registry: customElements, inside: null, parser: new DOMParser(), xpath: new XPathEvaluator(), highlight: new Highlight(),
        };
        // `style` is not here: its names are its own in Chromium too.
        const own = (o) => Reflect.ownKeys(o).filter((k) => typeof k === 'string' && !/^[0-9]+$/.test(k) && Object.getOwnPropertyDescriptor(o, k).enumerable);
        const check = (name, o) => { if (o && own(o).length) seen.push(`${name}: ${own(o)}`); };
        for (const [name, o] of Object.entries(all)) check(name, o);
        new MutationObserver((l) => {
            const r = l[0];
            check('record', r);
            seen.push([r instanceof MutationRecord, r.type, r.target === p, r.attributeName, r.oldValue, r.attributeNamespace, r.addedNodes.length, r.nextSibling].join());
        }).observe(p, { attributes: true, attributeOldValue: true });
        p.title = 'a';";
    t.run.eval(make).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(t.run.eval("seen.join('\\n')").as_deref(), Ok("true,attributes,true,title,,,0,"), "{:?}", t.run.take_log());
    let has = "const want = {
            MutationRecord: 'type target addedNodes oldValue', PerformanceEntry: 'name startTime toJSON', PerformanceMark: 'detail', PerformanceResourceTiming: 'initiatorType responseEnd', PerformanceNavigationTiming: 'type domComplete',
            DOMPointReadOnly: 'x w', DOMMatrixReadOnly: 'a f m11 m44 is2D flipX skewY', DOMMatrix: 'invertSelf rotateAxisAngleSelf', NodeIterator: 'root filter', TreeWalker: 'whatToShow', Notification: 'body onclick',
            GeolocationCoordinates: 'latitude', StyleSheet: 'href disabled', SecurityPolicyViolationEvent: 'sample', TextTrack: 'mode', FontFace: 'family status', SVGTransform: 'SVG_TRANSFORM_SCALE setSkewX', SVGTransformList: 'removeItem',
            SVGSVGElement: 'suspendRedraw unsuspendRedraw', HTMLImageElement: 'x y', ShadowRoot: 'getHTML', Selection: 'baseNode', PointerEvent: 'altitudeAngle', HTMLLinkElement: 'sizes', HTMLOutputElement: 'htmlFor', DOMException: 'VALIDATION_ERR INUSE_ATTRIBUTE_ERR', FontFaceSet: 'keys' };
        Object.entries(want).flatMap(([c, l]) => l.split(' ').filter((k) => !Object.hasOwn(window[c].prototype, k)).map((k) => `${c}.${k}`)).join()";
    assert_eq!(t.run.eval(has).as_deref(), Ok(""));
    let used = "const m = new DOMMatrix('translate(10px, 5px) rotate(90deg)'), d = new DOMMatrix([1, 2, 3, 4, 5, 6]), bad = (f) => { try { f(); return 'ok' } catch (e) { return e.name } };
        const deep = new DOMMatrix('translate3d(1px, 2px, 3px)');
        d.e = 7; all.point.x = '4'; all.track.mode = 'none'; all.face.weight = 700;
        [m, m.transformPoint({ x: 1 }).y, m.inverse().multiply(m).isIdentity, d, d.m41, d.inverse(), deep.is2D, deep.m43, deep.inverse().m43, new DOMMatrix().skewXSelf(45).c.toFixed(3), new DOMMatrix().scale(2, 3).d, new DOMMatrix().rotate(0, 90).m13,
         bad(() => new DOMMatrix('translate(1em)')), bad(() => DOMPoint.prototype.x), bad(() => PerformanceEntry.prototype.name), DOMMatrix.fromMatrix({ a: 2 }).m11, all.point.x, Object.keys(m.toJSON()).length, JSON.stringify(all.measure),
         all.track.mode, all.face.weight, all.step.type, all.step.angle, all.steps.length, out.htmlFor.length, all.pointer.altitudeAngle.toFixed(2), all.notice.title, SVGPoint === DOMPoint].join('|')";
    let want = "matrix(0, 1, -1, 0, 10, 5)|6|true|matrix(1, 2, 3, 4, 7, 6)|7|matrix(-2, 1, 1.5, -0.5, 5, -4)|false|3|-3|1.000|3|-1|SyntaxError|TypeError|TypeError|2|4|24|\
                {\"detail\":null,\"name\":\"b\",\"entryType\":\"measure\",\"startTime\":1,\"duration\":2}|disabled|700|4|30|2|2|1.57|a|true";
    assert_eq!(t.run.eval(used).as_deref(), Ok(want));
}
