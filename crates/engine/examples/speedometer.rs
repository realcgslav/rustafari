//! Zestawy Speedometera 3.1 z lokalnej kopii: `speedometer KATALOG_SPEEDOMETERA [POWTÓRZENIA] [CZĘŚĆ_NAZWY]`.
//!
//! Oryginał wczytuje zestawy do ramki `iframe`, której jeszcze nie mamy. Tu każdy zestaw jest osobną stroną, a kroki,
//! sposób mierzenia i wzór na wynik pochodzą z niezmienionego `benchmark-runner.mjs`. To nie jest oficjalny wynik
//! Speedometera, tylko liczba do porównań między naszymi wersjami.

#[path = "wpt/server.rs"]
mod server;

use rf_engine::{Loader, Page};
use rf_net::Url;
use rf_text::Fonts;
use std::{
    path::Path,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(120);

const RUN: &str = r#"
(async () => {
  const [{ BenchmarkRunner }, { Suites }] = await Promise.all([import('/resources/benchmark-runner.mjs'), import('/resources/tests.mjs')]);
  class Runner extends BenchmarkRunner {
    _appendFrame() {
      this._frame = { contentWindow: window, contentDocument: document, set src(_) { setTimeout(() => this.onload()); } };
    }
    _removeFrame() {}
  }
  const suite = Suites.find((s) => s.name === 'NAZWA');
  suite.disabled = false;
  await new Runner([suite], {
    didRunSuites: (v) => { window.__wynik = Object.entries(v.tests['NAZWA'].tests).map(([k, t]) => `${k} ${t.tests.Sync.toFixed(1)}+${t.tests.Async.toFixed(1)}`).join(', ') + '|' + v.tests['NAZWA'].total; },
    handleError: (e) => { window.__wynik = `błąd: ${e?.stack ?? e}`; }
  }).runMultipleIterations(1);
})().catch((e) => { window.__wynik = `błąd: ${e?.stack ?? e}`; });
"#;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = Path::new(&args[0]).canonicalize().expect("katalog Speedometera");
    let repeats: usize = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(3);
    let only = args.get(2).map(String::as_str).unwrap_or_default();
    let list = std::fs::read_to_string(root.join("resources/tests.mjs")).expect("resources/tests.mjs");
    // Pary nazwa i adres w kolejności z pliku.
    let field = |l: &str, k: &str| l.trim().strip_prefix(k).and_then(|r| r.trim().strip_prefix('"')).and_then(|r| r.split('"').next()).map(str::to_owned);
    let names = list.lines().filter_map(|l| field(l, "name:"));
    let suites: Vec<(String, String)> = names.zip(list.lines().filter_map(|l| field(l, "url:"))).filter(|s| s.0.contains(only)).collect();
    let port = server::serve(root, "");
    let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
    let mut logs = Vec::new();
    for (i, (name, url)) in suites.iter().enumerate() {
        let mut times = Vec::new();
        let mut detail = String::new();
        for turn in 0..repeats {
            match run(port, name, url, &fonts, &loader, (i * repeats + turn + 1) as u64) {
                Ok((steps, total)) => {
                    times.push(total);
                    detail = steps;
                }
                Err(e) => {
                    detail = e;
                    break;
                }
            }
        }
        if times.is_empty() {
            println!("{name:44} NIE DZIAŁA  {detail}");
            continue;
        }
        let mean = times.iter().sum::<f64>() / times.len() as f64;
        println!("{name:44} {mean:9.1} ms  {detail}");
        logs.push(mean.ln());
    }
    let geomean = (logs.iter().sum::<f64>() / logs.len().max(1) as f64).exp();
    println!("działa {} z {}, średnia geometryczna {geomean:.1} ms, odpowiednik wyniku {:.2}", logs.len(), suites.len(), 1000.0 / geomean);
}

fn run(port: u16, name: &str, url: &str, fonts: &Fonts, loader: &Loader, turn: u64) -> Result<(String, f64), String> {
    let start = Instant::now();
    let url = Url::parse(&format!("http://{}:{port}/resources/{url}", server::HOST)).unwrap();
    let size = (800.0, 600.0);
    let mut page = Page::load(turn, &url, size, fonts, loader).ok_or("strona się nie wczytała")?;
    page.eval(&RUN.replace("NAZWA", name)).map_err(|e| format!("{e:?}"))?;
    let out = loop {
        page.run(size, fonts, loader);
        match page.eval("window.__wynik ?? ''") {
            Ok(s) if !s.is_empty() => break s,
            Err(e) => break format!("{e:?}"),
            _ if start.elapsed() > LIMIT => break "przekroczony czas".into(),
            _ => {}
        }
    };
    loader.cancel(turn);
    let parsed = out.rsplit_once('|').and_then(|(s, t)| Some((s.to_owned(), t.parse().ok()?)));
    parsed.ok_or_else(|| {
        let console: String = page.console().iter().take(4).map(|l| format!("\n    {}", l.chars().take(300).collect::<String>())).collect();
        format!("{}{console}", out.lines().take(3).collect::<Vec<_>>().join(" / "))
    })
}
