//! Speedometer 3.1 z lokalnej kopii, bez zmian w jego kodzie:
//! `speedometer KATALOG_SPEEDOMETERA [POWTÓRZENIA] [ZESTAW,ZESTAW | osobno]`.
//!
//! Otwiera `index.html` tak jak okno przeglądarki: rysuje każdą klatkę 1280 na 800 na CPU. Wynik podaje sam Speedometer.
//! Jeden błąd przerywa mu cały przebieg, więc `osobno` uruchamia każdy zestaw na nowej stronie i pokazuje, które nie działają.

#[path = "wpt/server.rs"]
mod server;

use rf_engine::{Frame, Glyphs, Loader, Page};
use rf_net::Url;
use rf_text::Fonts;
use std::{
    path::Path,
    time::{Duration, Instant},
};

const SIZE: (f32, f32) = (1280.0, 800.0);
/// Najdłuższy czas jednego zestawu.
const LIMIT: Duration = Duration::from_secs(120);
const FRAME: Duration = Duration::from_millis(16);

/// Wynik i czasy zestawów, gdy test się skończył.
const DONE: &str = "benchmarkClient._hasResults ? [document.getElementById('result-number').textContent + ' ' + document.getElementById('confidence-number').textContent,
  ...Object.values(benchmarkClient.metrics).filter((m) => !m.parent && m.children.length).map((m) => `${m.name.padEnd(44)} ${m.mean.toFixed(1).padStart(9)} ms`)].join('\\n') : ''";

fn main() {
    rf_media::decoder::serve_if_asked();
    rf_pdf::serve_if_asked();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = Path::new(&args[0]).canonicalize().expect("katalog Speedometera");
    let repeats: usize = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(10);
    let list = std::fs::read_to_string(root.join("resources/tests.mjs")).expect("resources/tests.mjs");
    let names: Vec<&str> = list.lines().filter_map(|l| l.trim().strip_prefix("name: \"")?.split('"').next()).collect();
    let port = server::serve(root, "");
    let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
    let run = |turn: u64, suites: &str, n: usize| {
        let query = if suites.is_empty() { String::new() } else { format!("&suites={suites}") };
        let url = Url::parse(&format!("http://{}:{port}/index.html?startAutomatically&iterationCount={repeats}{query}", server::HOST)).unwrap();
        let out = test(turn, &url, LIMIT * (n * repeats) as u32, &fonts, &loader);
        loader.cancel(turn);
        out
    };
    if args.get(2).is_some_and(|a| a == "osobno") {
        let mut good = 0;
        for (i, name) in names.iter().enumerate() {
            match run(i as u64 + 1, name, 1) {
                Ok(s) => {
                    good += 1;
                    println!("{}", s.lines().nth(1).unwrap_or_default());
                }
                Err(e) => println!("{name:44} NIE DZIAŁA  {e}"),
            }
        }
        return println!("działa {good} z {}", names.len());
    }
    match run(1, args.get(2).map_or("", String::as_str), names.len()) {
        Ok(s) => println!("wynik {s}"),
        Err(e) => println!("NIE DZIAŁA  {e}"),
    }
}

fn test(turn: u64, url: &Url, limit: Duration, fonts: &Fonts, loader: &Loader) -> Result<String, String> {
    let start = Instant::now();
    let mut page = Page::load(turn, url, SIZE, fonts, loader).ok_or("strona się nie wczytała")?;
    let (mut glyphs, mut frame) = (Glyphs::default(), Frame::new(SIZE.0 as usize, SIZE.1 as usize));
    let (mut drawn, mut asked) = (start, start);
    let out = loop {
        while let Ok(e) = loader.events.try_recv() {
            page.accept(e, loader);
        }
        let mut wait = page.work(SIZE, fonts).unwrap_or(FRAME).min(FRAME);
        if drawn.elapsed() >= FRAME && page.ready() {
            drawn = Instant::now();
            let moved = page.wants_frame() && page.frame();
            if moved || page.outdated() {
                page.update(SIZE, fonts, Some(loader));
                page.paint(1.0, fonts, &mut glyphs, &mut frame, Some(loader));
            }
            wait = Duration::ZERO;
        }
        if asked.elapsed() > Duration::from_millis(500) {
            asked = Instant::now();
            match page.eval(DONE) {
                Ok(s) if !s.is_empty() => break s,
                Err(e) => break format!("błąd: {e}"),
                _ if start.elapsed() > limit => break "przekroczony czas".into(),
                _ => {}
            }
        }
        let wait = wait.min(FRAME.saturating_sub(drawn.elapsed()));
        if !wait.is_zero() && let Ok(e) = loader.events.recv_timeout(wait) {
            page.accept(e, loader);
        }
    };
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        return Ok(out);
    }
    let console: String = page.console().iter().take(6).map(|l| format!("\n    {}", l.chars().take(400).collect::<String>())).collect();
    Err(format!("{}{console}", out.lines().next().unwrap_or_default()))
}
