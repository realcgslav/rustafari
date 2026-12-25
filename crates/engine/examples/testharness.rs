//! Testy skryptów WPT oparte na `testharness.js`: liczy podtesty, które przeszły.
//!
//! `testharness KATALOG_WPT PLIK_Z_BŁĘDAMI dom html/dom domparsing css/selectors ...`
//!
//! Our own server knows only files. Tests that need scripts on the server or WebSocket want the one from WPT: with
//! `WPT_SERVER=HOST:PORT` the tests come from it. On a name outside `.localhost` the pages are no secure contexts, as the
//! tests expect, but then the computer has to know the name.

#[path = "wpt/server.rs"]
mod server;

use rf_engine::{Act, Loader, Page};
use rf_net::Url;
use rf_text::Fonts;
use std::{
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// Tyle na jeden plik. WPT daje 10 s, a długim testom 60 s.
const LIMIT: u64 = 12;

/// Zapisuje wyniki podtestów: znak stanu, nazwa i komunikat, po jednym w wierszu.
const REPORT: &str = "
setup({ output: false });
add_completion_callback((tests, status) => {
  const line = (s) => String(s ?? '').replace(/\\s+/g, ' ').slice(0, 300);
  window.__wynik = [`${status.status} ${line(status.message)}`, ...tests.map((t) => `${t.status === 0 ? '+' : '-'}${line(t.name)}\\t${line(t.message)}`)].join('\\n');
});
";

struct Outcome {
    path: String,
    passed: usize,
    total: usize,
    /// Dlaczego plik nie dobiegł do końca.
    broken: Option<&'static str>,
    log: String,
}

fn main() {
    rf_media::decoder::serve_if_asked();
    rf_pdf::serve_if_asked();
    // Other browsers run these tests like that too. There is no sound here anyway.
    rf_engine::ALL_MAY_START.store(true, Ordering::Relaxed);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [root, report, dirs @ ..] = &args[..] else { panic!("użycie: testharness KATALOG_WPT PLIK_Z_BŁĘDAMI KATALOGI...") };
    let root = PathBuf::from(root).canonicalize().expect("katalog WPT");
    let at = match std::env::var("WPT_SERVER") {
        Ok(at) => {
            std::fs::write(root.join("resources/testharnessreport.js"), REPORT).expect("the report script");
            at
        }
        Err(_) => format!("{}:{}", server::HOST, server::serve(root.clone(), REPORT)),
    };
    let mut tests = Vec::new();
    dirs.iter().for_each(|d| collect(&root.join(d), &root, &mut tests));
    tests.sort();
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::panic::set_hook(Box::new(|i| eprintln!("{i}")));
    std::thread::scope(|s| {
        for _ in 0..5 {
            s.spawn(|| {
                let fresh = || (Fonts::system(), Loader::new(|| {}));
                let mut tools = fresh();
                let mut turn = 0;
                while let Some(path) = tests.get(next.fetch_add(1, Ordering::Relaxed)) {
                    turn += 1;
                    let start = Instant::now();
                    let run = catch_unwind(AssertUnwindSafe(|| check(&at, path, &tools, turn)));
                    let out = run.unwrap_or_else(|_| {
                        tools = fresh();
                        Outcome { path: path.clone(), passed: 0, total: 0, broken: Some("PANIKA"), log: String::new() }
                    });
                    if start.elapsed() > Duration::from_secs(5) {
                        eprintln!("{} s: {path}", start.elapsed().as_secs());
                    }
                    results.lock().unwrap().push(out);
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by(|a, b| a.path.cmp(&b.path));
    // Katalog, a w nim: pliki, pliki dokończone, podtesty dobre i wszystkie.
    let mut table: BTreeMap<String, [usize; 5]> = BTreeMap::new();
    let mut bad = String::new();
    for r in &results {
        let given = dirs.iter().find(|d| r.path.starts_with(d.as_str())).unwrap();
        let sub = Path::new(&r.path[given.len()..]).components().nth(1).filter(|_| r.path[given.len()..].matches('/').count() > 1);
        let sub = sub.map_or(given.clone(), |c| format!("{given}/{}", c.as_os_str().to_string_lossy()));
        for key in [sub, format!("{given} razem"), "~ RAZEM".into()] {
            let row = table.entry(key).or_default();
            let whole = r.broken.is_none() && r.passed == r.total;
            for (cell, n) in row.iter_mut().zip([1, r.broken.is_none() as usize, whole as usize, r.passed, r.total]) {
                *cell += n;
            }
        }
        if r.broken.is_some() || r.passed < r.total {
            bad += &format!("{} {}/{} {}\n{}", r.path, r.passed, r.total, r.broken.unwrap_or_default(), r.log);
        }
    }
    println!("{:44} {:>6} {:>9} {:>6} {:>8} {:>8} {:>6}", "katalog", "pliki", "dokończ.", "całe", "podtesty", "dobre", "%");
    for (d, c) in table {
        println!("{d:44} {:6} {:9} {:6} {:8} {:8} {:6.1}", c[0], c[1], c[2], c[4], c[3], 100.0 * c[3] as f64 / c[4].max(1) as f64);
    }
    std::fs::write(report, bad).expect("zapis raportu");
}

fn collect(at: &Path, root: &Path, out: &mut Vec<String>) {
    if at.is_dir() {
        let skip = at.file_name().is_some_and(|n| ["support", "resources", "tools", "tentative"].contains(&&*n.to_string_lossy()));
        let entries = std::fs::read_dir(at).into_iter().flatten().flatten().map(|e| e.path());
        return if !skip { entries.for_each(|p| collect(&p, root, out)) };
    }
    let path = at.strip_prefix(root).unwrap().to_string_lossy().into_owned();
    if path.contains("-manual") || path.contains(".tentative.") || path.contains(".https.") {
        return;
    }
    if let Some(p) = path.strip_suffix(".js").filter(|p| p.ends_with(".window") || p.ends_with(".worker") || p.ends_with(".any")) {
        // A test for any place says in which ones it makes sense: by default in a page and in a worker.
        let text = std::fs::read_to_string(at).unwrap_or_default();
        let places = text.lines().find_map(|l| l.strip_prefix("// META: global=")).unwrap_or("window,dedicatedworker");
        let has = |names: &[&str]| !p.ends_with(".any") || places.split(',').any(|g| names.contains(&g.trim()));
        if has(&["window"]) {
            out.push(format!("{p}.html"));
        }
        if p.ends_with(".any") && has(&["worker", "dedicatedworker"]) {
            out.push(format!("{p}.worker.html"));
        }
        return;
    }
    let page = [".html", ".htm", ".xht", ".xhtml"].iter().any(|e| path.ends_with(e));
    if page && String::from_utf8_lossy(&std::fs::read(at).unwrap_or_default()).contains("/resources/testharness.js") {
        out.push(path);
    }
}

fn check(server: &str, path: &str, (fonts, loader): &(Fonts, Loader), turn: u64) -> Outcome {
    let start = Instant::now();
    let url = Url::parse(&format!("http://{server}/{path}")).unwrap();
    let size = (800.0, 600.0);
    let mut page = Page::load(turn, &url, size, fonts, loader).expect("serwer odpowiada");
    // Strona, która ucichła, już nic nie dopowie.
    let mut quiet = false;
    let limit = Duration::from_secs(std::env::var("LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(LIMIT));
    let result = loop {
        match page.eval("window.__wynik ?? ''") {
            Ok(s) if !s.is_empty() => break Some(s),
            Err(_) => break None,
            _ if quiet || start.elapsed() > limit => break None,
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(3));
        // Historią karty zajmuje się okno. Tu wystarczą kroki między wpisami jednej strony.
        for act in page.acts() {
            if let Act::Step(n) = act {
                page.step(n);
            }
        }
        quiet = page.run(size, fonts, loader);
    };
    let console: String = page.console().iter().take(6).map(|l| format!("  konsola: {}\n", l.lines().next().unwrap_or_default().chars().take(300).collect::<String>())).collect();
    loader.cancel(turn);
    let Some(result) = result else {
        return Outcome { path: path.into(), passed: 0, total: 0, broken: Some("BEZ WYNIKU"), log: console };
    };
    let mut lines = result.lines();
    let status = lines.next().unwrap_or_default().to_owned();
    let (good, bad): (Vec<&str>, Vec<&str>) = lines.partition(|l| l.starts_with('+'));
    let mut log: String = bad.iter().take(std::env::var("BLEDY").ok().and_then(|v| v.parse().ok()).unwrap_or(40)).map(|l| format!("  {l}\n")).collect();
    if !status.starts_with('0') {
        log += &format!("  stan {status}\n{console}");
    }
    Outcome { path: path.into(), passed: good.len(), total: good.len() + bad.len(), broken: (!status.starts_with('0')).then_some("PRZERWANY"), log }
}
