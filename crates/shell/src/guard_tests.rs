//! What a hostile page tries on other sites, on files and on the reader. Two sites are 127.0.0.1 and `localhost`.

use crate::{drive::Driver, system::Dirs};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    time::Duration,
};

/// A server that asks `f` for the headers and the content of every path, and writes the requests down whole.
fn serve(f: fn(&str) -> (&'static str, String)) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::<Mutex<Vec<String>>>::default();
    let seen = log.clone();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let seen = seen.clone();
            std::thread::spawn(move || {
                let head: Vec<String> = BufReader::new(&s).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
                let Some(path) = head.first().and_then(|l| l.split(' ').nth(1)) else { return };
                let (more, body) = f(path);
                seen.lock().unwrap().push(head.join("\n"));
                let kind = if more.contains("Content-Type") { "" } else { "Content-Type: text/html; charset=utf-8\r\n" };
                _ = write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\nCache-Control: no-store\r\n{kind}{more}Content-Length: {}\r\n\r\n{body}", body.len());
            });
        }
    });
    (base, log)
}

fn open(address: &str) -> Driver {
    let mut d = Driver::new((900.0, 700.0), 1.0, Dirs::default());
    run(&mut d, &format!("open {address}"));
    d
}

fn run(d: &mut Driver, lines: &str) -> String {
    lines.lines().map(|l| d.run(l).unwrap_or_else(|e| panic!("{l}: {e}"))).last().unwrap_or_default()
}

fn js(d: &mut Driver, code: &str) -> String {
    run(d, &format!("js {code}"))
}

/// Waits until the expression is true, and gives its value otherwise.
fn until(d: &mut Driver, code: &str) {
    for _ in 0..200 {
        if js(d, code) == "true" {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
        run(d, "wait");
    }
    panic!("never: {code}; {}", js(d, "typeof log === 'undefined' ? 'no log' : log.join(' | ')"));
}

fn at(d: &Driver) -> String {
    d.browser.page().unwrap().url.path.clone()
}

/// A page saved on the disk can show the files next to it, but it can't take them anywhere.
#[test]
fn a_page_from_the_disk_reads_no_files() {
    let dir = std::env::temp_dir().join(format!("rustafari-test-guard-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let picture = "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><path d='M0 0h9v9H0z'/></svg>";
    let page = "<!doctype html><link rel=stylesheet href=secret.css><script>
        const log = [], take = (name, f) => { try { log.push(name + ' read ' + f()); } catch (e) { log.push(name + ' ' + e.name); } };
        const draw = (name, i) => { const c = document.createElement('canvas').getContext('2d'); c.drawImage(i, 0, 0); take(name, () => c.getImageData(0, 0, 1, 1).data.join()); };
        const see = (name, cors) => { const i = new Image(); if (cors) i.crossOrigin = ''; i.onload = () => draw(name, i); i.onerror = () => log.push(name + ' nothing'); i.src = 'secret.svg'; };
        see('picture'); see('picture with cors', true);
        import('./secret.json', { with: { type: 'json' } }).then((m) => log.push('module read ' + m.default.a), (e) => log.push('module ' + e.name));
        fetch('secret.json').then(() => log.push('fetch read'), (e) => log.push('fetch ' + e.name));
        onload = () => { take('sheet', () => document.styleSheets[0].cssRules.length); log.push('shown ' + getComputedStyle(document.body).color); take('frame', () => f.contentDocument.body.textContent); };
        </script><body><iframe id=f src=secret.json></iframe>";
    for (name, content) in [("page.html", page), ("secret.svg", picture), ("secret.json", "{\"a\": 1}"), ("secret.css", "body { color: rgb(1, 2, 3) }")] {
        std::fs::write(dir.join(name), content).unwrap();
    }
    let mut d = open(&format!("file://{}", dir.join("page.html").display()));
    until(&mut d, "log.length === 7");
    let got = js(&mut d, "log.sort().join('; ')");
    _ = std::fs::remove_dir_all(&dir);
    assert_eq!(got, "fetch TypeError; frame TypeError; module TypeError; picture SecurityError; picture with cors SecurityError; sheet SecurityError; shown rgb(1, 2, 3)");
}

/// An advertisement in a frame carries nobody away, until it is clicked or the page around it allows it.
#[test]
fn a_foreign_frame_leads_nobody_away() {
    let (base, _) = serve(|path| {
        let lead = "<!doctype html><body style='margin:0;height:200px'><script>const go = () => { try { top.location = '/away' } catch (e) { parent.postMessage(e.name, '*') } }; onclick = go; go()</script>";
        let host = |more: &str| format!("<!doctype html><title>host</title><body style='margin:0'><script>const log = []; onmessage = (e) => log.push(e.data)</script><iframe id=f {more} style='border:0;width:300px;height:200px'></iframe>
            <script>f.src = location.search ? '/lead' : location.origin.replace('127.0.0.1', 'localhost') + '/lead'</script>");
        ("", match path {
            "/lead" => lead.into(),
            "/away" => "<!doctype html><title>away</title>".into(),
            "/allows" => host("sandbox='allow-scripts allow-top-navigation'"),
            "/on-click" => host("sandbox='allow-scripts allow-top-navigation-by-user-activation'"),
            _ => host(""),
        })
    });
    for path in ["/host", "/on-click"] {
        let mut d = open(&format!("{base}{path}"));
        until(&mut d, "log.length > 0");
        assert_eq!((js(&mut d, "log.join()"), at(&d)), ("SecurityError".into(), path.into()));
        run(&mut d, "click 50 50\nwait");
        assert_eq!(at(&d), "/away", "{path}: after a click it is the reader's own step");
    }
    for path in ["/host?own", "/allows"] {
        let mut d = open(&format!("{base}{path}"));
        run(&mut d, "wait\nwait");
        assert_eq!(at(&d), "/away", "{path}");
    }
}

/// A picture or a text that somebody sent to a server is not a script, and a page of another server is not a sheet.
#[test]
fn what_a_server_calls_something_else_does_not_run() {
    let (base, _) = serve(|path| match path {
        "/plain" => ("Content-Type: text/plain\r\n", "log.push('plain')".into()),
        "/strict" => ("Content-Type: text/plain\r\nX-Content-Type-Options: nosniff\r\n", "log.push('strict')".into()),
        "/picture" => ("Content-Type: image/gif\r\n", "log.push('picture')".into()),
        "/private" => ("", "<p>{} * { background: url('</p><p>a secret</p>') } body { color: rgb(1, 2, 3) }".into()),
        _ => ("", "<!doctype html><script>const log = []</script><script src=/plain></script><script src=/strict onerror=\"log.push('no strict')\"></script><script src=/picture onerror=\"log.push('no picture')\"></script>
            <body><script>const l = document.createElement('link'); l.rel = 'stylesheet'; l.onload = () => log.push('styled'); l.onerror = () => log.push('no sheet'); l.href = location.origin.replace('127.0.0.1', 'localhost') + '/private'; document.head.append(l)</script>".into()),
    });
    let mut d = open(&format!("{base}/"));
    until(&mut d, "log.length === 4");
    assert_eq!(js(&mut d, "log.join() + getComputedStyle(document.body).color"), "plain,no strict,no picture,no sheetrgb(0, 0, 0)");
}

/// A page that wants to stay unknown: by its server, by itself, or in one link.
#[test]
fn a_page_says_only_what_it_wants_about_itself() {
    let (base, log) = serve(|path| {
        let parts = "<script src=/script></script><img src=/picture><iframe src=/frame></iframe><script>fetch('/asked'); fetch('/hidden', { referrerPolicy: 'no-referrer' })</script><a id=a href=/next rel=noreferrer>a</a> <a id=b href=/next>b</a>";
        match path {
            "/header?secret" => ("Referrer-Policy: no-referrer\r\n", format!("<!doctype html>{parts}")),
            "/meta?secret" => ("", format!("<!doctype html><meta name=referrer content=origin>{parts}")),
            "/plain?secret" => ("", format!("<!doctype html>{parts}")),
            "/next" => ("", "<!doctype html><script>const from = document.referrer</script>".into()),
            _ => ("Content-Type: text/plain\r\n", String::new()),
        }
    });
    for (page, usual) in [("/header?secret", String::new()), ("/meta?secret", format!("{base}/")), ("/plain?secret", format!("{base}/plain?secret"))] {
        log.lock().unwrap().clear();
        let mut d = open(&format!("{base}{page}"));
        run(&mut d, "wait\nclick #b\nwait");
        assert_eq!(js(&mut d, "from"), usual, "{page}");
        run(&mut d, &format!("open {base}{page}\nwait\nclick #a\nwait"));
        assert_eq!(js(&mut d, "from"), "", "{page}");
        let log = log.lock().unwrap();
        for path in ["/script", "/picture", "/frame", "/asked", "/hidden"] {
            let asked = log.iter().find(|r| r.starts_with(&format!("GET {path} "))).unwrap_or_else(|| panic!("{page} {path}"));
            let told = asked.lines().find_map(|l| l.strip_prefix("Referer: ")).unwrap_or_default();
            assert_eq!(told, if path == "/hidden" { "" } else { &usual }, "{page} {path}");
        }
    }
}

/// Opens a page with this content, lets it work and be painted, and asks whether it still answers.
fn lives(what: &str, html: String) {
    use std::sync::OnceLock;
    static PAGES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    static BASE: OnceLock<String> = OnceLock::new();
    let pages = PAGES.get_or_init(Default::default);
    let n = {
        let mut p = pages.lock().unwrap();
        // The driver asks only pages with scripts.
        p.push(html + "<script>1</script>");
        p.len() - 1
    };
    let base: &str = BASE.get_or_init(|| serve(|path| ("", path[1..].parse::<usize>().ok().and_then(|n| PAGES.get()?.lock().unwrap().get(n).cloned()).unwrap_or_default())).0);
    // The window has a stack of 8 MB. Code that isn't optimised needs a few times more.
    let stack = if cfg!(debug_assertions) { 32 } else { 8 } << 20;
    let work = move || {
        let mut d = open(&format!("{base}/{n}"));
        run(&mut d, "wait\nmove 50 50\nclick 50 50\nwheel 100");
        js(&mut d, "1 + 1")
    };
    assert_eq!(std::thread::Builder::new().stack_size(stack).spawn(work).unwrap().join().unwrap(), "2", "{what}");
}

const DEEP: usize = if cfg!(debug_assertions) { 5_000 } else { 50_000 };

fn deep(open: &str, close: &str) -> String {
    open.repeat(DEEP) + &close.repeat(DEEP)
}

/// Elements in elements, put together by a script, which no parser stops.
fn tower(first: &str, make: &str, last: &str) -> String {
    format!("<!doctype html><body>{first}<script>const e = {make}; let top = e; for (let i = 0; i < {DEEP}; i++) {{ const n = {make}; n.append(top); top = n }} {last}</script>")
}

#[test]
fn deep_marks_in_the_source() {
    lives("divs", format!("<!doctype html>{}", deep("<div>", "</div>")));
    lives("fonts", format!("<!doctype html>{}", deep("<b><i>", "</b>")));
    lives("tables", format!("<!doctype html>{}", deep("<table><td>", "")));
    lives("svg", format!("<!doctype html><svg>{}<rect width=9 height=9 />", "<g>".repeat(DEEP)));
    lives("math", format!("<!doctype html><math>{}", "<mrow><mi>".repeat(DEEP)));
    lives("attributes", format!("<!doctype html><p {}>text", (0..2 * DEEP).map(|i| format!("a{i} ")).collect::<String>()));
    lives("templates", format!("<!doctype html>{}", "<template>".repeat(DEEP)));
}

#[test]
fn deep_boxes_from_a_script() {
    lives("divs", tower("", "document.createElement('div')", "e.append('x'); document.body.append(top); top.offsetHeight"));
}

#[test]
fn deep_boxes_of_all_kinds() {
    for css in ["display: flex; flex-direction: column; width: min-content", "display: inline-block", "display: table", "display: contents", "opacity: .9", "transform: rotate(1deg)", "filter: blur(1px)", "overflow: auto; height: 50px"] {
        eprintln!("{css}");
        lives(css, tower(&format!("<style>p {{ {css} }}</style>"), "document.createElement('p')", "e.append('x'); document.body.append(top); top.offsetHeight"));
    }
}

/// Every container tries out several heights of its columns, and lays out all the others inside it each time.
#[test]
fn columns_in_columns() {
    lives("columns", format!("<!doctype html><style>div {{ columns: 2 }}</style>{}text", "<div>".repeat(100)));
    // The same, put around what is already there.
    lives("around", "<!doctype html><style>.c { columns: 2 }</style><body>text<script>for (let i = 0; i < 40; i++) { const d = document.createElement('div'); d.append(...document.body.childNodes); document.body.append(d); d.offsetHeight } for (const d of [...document.querySelectorAll('div')].reverse()) { d.className = 'c'; d.offsetHeight }</script>".into());
}

#[test]
fn deep_spans_from_a_script() {
    lives("spans", tower("", "document.createElement('span')", "e.append('x'); document.body.append(top); top.offsetHeight"));
}

#[test]
fn deep_trees_without_boxes() {
    lives("text, copies and events", tower("", "document.createElement('div')", "e.append('x'); top.textContent; top.cloneNode(true); top.outerHTML; top.normalize(); top.isEqualNode(top.cloneNode(true)); e.dispatchEvent(new Event('x', { bubbles: true })); top.querySelectorAll('div div'); new XMLSerializer().serializeToString(top); document.importNode(top, true); top.remove()"));
}

#[test]
fn deep_drawings_from_a_script() {
    lives("svg", tower("<svg id=s></svg>", "document.createElementNS('http://www.w3.org/2000/svg', 'g')", "s.append(top); top.getBBox()"));
}

#[test]
fn deep_documents_of_xml() {
    lives("xml", format!("<!doctype html><script>const x = '<a>'.repeat({DEEP}) + '</a>'.repeat({DEEP}); const d = new DOMParser().parseFromString(x, 'text/xml'); d.documentElement.textContent; const i = new Image(); i.src = 'data:image/svg+xml,' + encodeURIComponent('<svg xmlns=\"http://www.w3.org/2000/svg\">' + '<g>'.repeat({DEEP}) + '</g>'.repeat({DEEP}) + '</svg>'); document.body.append(i)</script>"));
}

#[test]
fn deep_styles() {
    for (what, css) in [
        ("blocks", deep("a{", "}")),
        ("media", deep("@media all{", "}") + "p{}"),
        ("supports", format!("@supports {} {{ p {{ color: red }} }}", deep("(", ")"))),
        ("not", format!("@supports {} (color: red) {{ p {{ color: red }} }}", "not (".repeat(DEEP))),
        ("queries", format!("@media {} {{ p {{ color: red }} }}", deep("(", ")"))),
        ("selectors", format!("{} {{ color: red }}", deep(":is(", ")"))),
        ("negations", format!("{} {{ color: red }}", deep(":not(", ")"))),
        ("has", format!("{} {{ color: red }}", deep(":has(", ")"))),
        ("combinators", format!("{} p {{ color: red }}", "div>".repeat(DEEP))),
        ("numbers", format!("p {{ width: calc({}) }}", format!("{}1px{}", "(".repeat(DEEP), ")".repeat(DEEP)))),
        ("sums", format!("p {{ width: calc(1px{}) }}", " + 1px * (1".repeat(DEEP))),
        ("functions", format!("p {{ width: {}1px{} }}", "min(".repeat(DEEP), ")".repeat(DEEP))),
        ("variables", format!("p {{ color: {}red{} }}", "var(--a,".repeat(DEEP), ")".repeat(DEEP))),
        ("colours", format!("p {{ color: {}red{} }}", "color-mix(in srgb, red, ".repeat(DEEP), ")".repeat(DEEP))),
        ("pictures", format!("p {{ background: {}red{} }}", "image-set(".repeat(DEEP), ")".repeat(DEEP))),
        ("brackets", format!("p {{ grid-template: {} }}", deep("[", "]"))),
        ("layers", format!("@layer {}a {{ p {{ color: red }} }}", "a.".repeat(DEEP))),
        ("chain", (0..DEEP).map(|i| format!("p {{ --v{i}: var(--v{}) }}", i + 1)).collect::<String>() + "p { color: var(--v0) }"),
        ("doubling", (0..60).map(|i| format!("p {{ --v{i}: var(--v{0}) var(--v{0}) var(--v{0}) }}", i + 1)).collect::<String>() + "p { --v60: x; color: var(--v0) }"),
        ("second chances", (0..60).map(|i| format!("p {{ --v{i}: var(--v{0}, var(--v{0}, var(--v{0}))) }}", i + 1)).collect::<String>() + "p { color: var(--v0) }"),
        ("long together", format!("p {{ --a: {}; }}", "x".repeat(500_000)) + &(0..5000).map(|i| format!("p {{ --v{i}: var(--a) var(--a) }}")).collect::<String>()),
    ] {
        eprintln!("{what}");
        lives(what, format!("<!doctype html><style>{css}</style><p>text"));
    }
}

#[test]
fn deep_scripts() {
    for (what, code) in [
        ("parentheses", "eval('('.repeat(N) + 1 + ')'.repeat(N))"),
        ("lists", "eval('['.repeat(N) + ']'.repeat(N))"),
        ("blocks", "eval('{'.repeat(N) + '}'.repeat(N))"),
        ("signs", "eval('- '.repeat(N) + 1)"),
        ("nots", "eval('!'.repeat(N) + 1)"),
        ("sums", "eval('1' + '+1'.repeat(N))"),
        ("powers", "eval('1' + '**1'.repeat(N))"),
        ("members", "eval('a' + '.a'.repeat(N))"),
        ("choices", "eval('1?1:'.repeat(N) + 1)"),
        ("assignments", "eval('a='.repeat(N) + 1)"),
        ("arrows", "eval('a=>'.repeat(N) + 1)"),
        ("functions", "eval('function f(){'.repeat(N) + '}'.repeat(N))"),
        ("ifs", "eval('if(1);else '.repeat(N) + ';')"),
        ("labels", "eval(Array.from({ length: N }, (_, i) => 'l' + i + ':').join('') + ';')"),
        ("patterns", "eval('var ' + '['.repeat(N) + 'a' + ']'.repeat(N) + '=1')"),
        ("templates", "eval('`${'.repeat(N) + 1 + '}`'.repeat(N))"),
        ("news", "eval('new '.repeat(N) + 'a')"),
        ("awaits", "eval('async()=>{' + 'await '.repeat(N) + '1}')"),
        ("json", "JSON.parse('['.repeat(N) + ']'.repeat(N))"),
        ("json out", "let a = []; for (let i = 0; i < N; i++) a = [a]; JSON.stringify(a)"),
        ("list to text", "let a = []; for (let i = 0; i < N; i++) a = [a]; String(a)"),
        ("flat", "let a = []; for (let i = 0; i < N; i++) a = [a]; a.flat(Infinity)"),
        ("copies", "let a = []; for (let i = 0; i < N; i++) a = [a]; structuredClone(a); postMessage(a, '*')"),
        ("log", "let a = []; for (let i = 0; i < N; i++) a = [a]; console.log(a)"),
        ("groups", "new RegExp('('.repeat(N) + ')'.repeat(N)).test('a')"),
        ("looks", "new RegExp('(?='.repeat(N) + ')'.repeat(N)).test('a')"),
        ("classes", "new RegExp('['.repeat(N) + ']'.repeat(N), 'v').test('a')"),
        ("repeats", "new RegExp('(?:'.repeat(N) + 'a' + ')*'.repeat(N)).test('a')"),
        ("bound", "let f = () => 1; for (let i = 0; i < N; i++) f = f.bind(); f()"),
        ("proxies", "let p = {}; for (let i = 0; i < N; i++) p = new Proxy(p, {}); p.x; 'x' in p; Object.keys(p); Array.isArray(p)"),
        ("prototypes", "let p = {}; for (let i = 0; i < N; i++) p = Object.create(p); p.x"),
        ("ropes", "let s = ''; for (let i = 0; i < N; i++) s = 'a' + s + 'b'; s.charCodeAt(5)"),
        ("getters", "const o = { get x() { return this.x } }; o.x"),
        ("sort", "const f = () => [2, 1].sort(f); f()"),
        ("replace", "const f = () => 'a'.replace('a', f); f()"),
        ("text of itself", "const o = { toString() { return `${this}` } }; `${o}`"),
        ("causes", "let e = new Error; for (let i = 0; i < N; i++) e = new Error('', { cause: e }); throw e"),
        ("promises", "let p = Promise.resolve(); for (let i = 0; i < N; i++) { const q = p; p = new Promise((r) => r(q)) }"),
        ("events", "const f = () => dispatchEvent(new Event('x')); addEventListener('x', f); f()"),
        ("clicks", "document.body.onclick = () => document.body.click(); document.body.click()"),
        ("frames", "const f = () => { const i = document.createElement('iframe'); document.body.append(i); i.contentWindow.eval('1') }; for (let i = 0; i < 50; i++) f()"),
    ] {
        eprintln!("{what}");
        lives(what, format!("<!doctype html><body><script>const N = {DEEP}; {code}</script>"));
    }
}

/// Steps that a page makes by itself have an end, and the first ones make way.
#[test]
fn a_page_cant_fill_the_history_of_its_tab() {
    let (base, _) = serve(|_| ("", "<!doctype html><body>text<script>1</script>".into()));
    let mut d = open(&base);
    js(&mut d, "for (let i = 0; i < 1000; i++) history.pushState(i, '', '?' + i); 0");
    run(&mut d, "wait");
    let t = &d.browser.tabs[0];
    assert_eq!((t.history.len(), t.at), (50, 49));
    run(&mut d, "key Alt+Left\nwait");
    assert_eq!(js(&mut d, "history.state"), "998");
}

/// A page on the whole screen could draw a browser with any address, so it is named there and can't help it.
#[test]
fn a_page_on_the_whole_screen_is_named() {
    let (base, _) = serve(|_| ("", "<!doctype html><button onclick='document.documentElement.requestFullscreen()' style='position:fixed;inset:0'>x</button><script>addEventListener('keydown', () => {})</script>".into()));
    let mut d = open(&base);
    let sign = |d: &crate::drive::Driver| d.browser.sign.as_ref().map(|s| s.1.clone());
    let says = Some("127.0.0.1 fills the screen. Press Esc to leave.");
    run(&mut d, "click 200 200\nfill\nwatch 0.1");
    assert_eq!(sign(&d).as_deref(), says);
    // The reader had filled the screen before the page wanted it.
    run(&mut d, "js document.exitFullscreen(), 0\nfill off\nwatch 0.1");
    assert_eq!(sign(&d), None);
    run(&mut d, "fill\nwatch 0.1");
    assert_eq!(sign(&d), None, "nobody has to be told what they did themselves");
    run(&mut d, "click 200 200\nwatch 0.1");
    assert_eq!(sign(&d).as_deref(), says);
    run(&mut d, "key a\nclick 200 200\nmove 10 10\nwatch 0.1");
    assert!(sign(&d).is_some(), "it stays, whatever the page and the reader do");
    run(&mut d, "watch 4.2");
    assert_eq!(sign(&d), None);
}
