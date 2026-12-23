//! Testy referencyjne WPT: rysuje test i jego wzorzec, a potem porównuje obrazy.
//!
//! `reftest KATALOG_WPT PLIK_Z_BŁĘDAMI css/CSS2/floats css/css-flexbox ...`
//!
//! Przy najwyżej 20 testach obok raportu powstają obrazy: test, wzorzec i różnica.

use rf_engine::{Event, Frame, Glyphs, Loader, Page};
use rf_net::Url;
use rf_text::Fonts;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

const SIZE: (usize, usize) = (800, 600);
/// Różnica kanału, której nie widać, i liczba pikseli, którym wolno ją przekroczyć (wygładzanie krawędzi).
const TOLERANCE: (i32, usize) = (32, 40);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Outcome {
    Pass,
    /// Zgodne, ale oba obrazy są puste, więc niczego nie dowodzą.
    Blank,
    Fail,
    Panic,
    Skipped,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [root, report, dirs @ ..] = &args[..] else { panic!("użycie: reftest KATALOG_WPT PLIK_Z_BŁĘDAMI KATALOGI...") };
    let root = PathBuf::from(root).canonicalize().expect("katalog WPT");
    let port = serve(root.clone());
    let mut tests = Vec::new();
    dirs.iter().for_each(|d| collect(&root.join(d), &root, &mut tests));
    tests.sort();
    let dump = (tests.len() <= 20).then(|| Path::new(report).parent().unwrap_or(Path::new(".")).to_path_buf());
    let ahem = std::fs::read(root.join("fonts/Ahem.ttf")).expect("fonts/Ahem.ttf");
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::panic::set_hook(Box::new(|_| {}));
    std::thread::scope(|s| {
        for _ in 0..5 {
            s.spawn(|| {
                let fresh = || {
                    let fonts = Fonts::system();
                    fonts.add_web_font("Ahem", None, false, ahem.clone());
                    (fonts, Loader::new(|| {}))
                };
                let mut tools = fresh();
                let mut turn = 0;
                while let Some((path, refs)) = tests.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let run = catch_unwind(AssertUnwindSafe(|| check(port, path, refs, &tools, &mut turn, dump.as_deref())));
                    let outcome = run.unwrap_or_else(|_| {
                        tools = fresh();
                        Outcome::Panic
                    });
                    results.lock().unwrap().push((path.clone(), outcome));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort();
    let mut dirs: BTreeMap<String, [usize; 5]> = BTreeMap::new();
    let mut bad = String::new();
    for (path, o) in &results {
        let dir = Path::new(path).parent().unwrap().to_string_lossy().into_owned();
        for key in [dir, "RAZEM".into()] {
            dirs.entry(key).or_default()[*o as usize] += 1;
        }
        if matches!(o, Outcome::Fail | Outcome::Panic) {
            bad += &format!("{}{path}\n", if *o == Outcome::Panic { "PANIKA " } else { "" });
        }
    }
    println!("{:46} {:>6} {:>6} {:>6} {:>6} {:>7}", "katalog", "dobre", "puste", "złe", "panika", "pominięte");
    for (d, c) in dirs {
        println!("{d:46} {:6} {:6} {:6} {:6} {:7}", c[0], c[1], c[2], c[3], c[4]);
    }
    std::fs::write(report, bad).expect("zapis raportu");
}

fn is_page(p: &Path) -> bool {
    p.extension().is_some_and(|e| matches!(&*e.to_string_lossy(), "html" | "htm" | "xht" | "xhtml"))
}

/// Testy z odnośnikami do wzorców: adres i czy obraz ma być zgodny.
fn collect(at: &Path, root: &Path, out: &mut Vec<(String, Vec<(String, bool)>)>) {
    if at.is_dir() {
        let entries = std::fs::read_dir(at).into_iter().flatten().flatten().map(|e| e.path());
        return entries.filter(|p| p.is_dir() || is_page(p)).for_each(|p| collect(&p, root, out));
    }
    let text = String::from_utf8_lossy(&std::fs::read(at).unwrap_or_default()).into_owned();
    let refs: Vec<_> = text
        .split("<link")
        .skip(1)
        .filter_map(|l| {
            let l = &l[..l.find('>')?];
            let attr = |n: &str| {
                let v = &l[l.find(&format!("{n}="))? + n.len() + 1..];
                let quote = v.chars().next()?;
                Some(if matches!(quote, '"' | '\'') { v[1..].split(quote).next()? } else { v.split_whitespace().next()? }.to_owned())
            };
            let same = match &*attr("rel")? {
                "match" => true,
                "mismatch" => false,
                _ => return None,
            };
            Some((attr("href")?, same))
        })
        .collect();
    if !refs.is_empty() {
        out.push((at.strip_prefix(root).unwrap().to_string_lossy().into_owned(), if text.contains("<script") { vec![] } else { refs }));
    }
}

fn check(port: u16, path: &str, refs: &[(String, bool)], tools: &(Fonts, Loader), turn: &mut u64, dump: Option<&Path>) -> Outcome {
    if refs.is_empty() {
        return Outcome::Skipped;
    }
    let url = Url::parse(&format!("http://127.0.0.1:{port}/{path}")).unwrap();
    let test = draw(&url, tools, turn);
    let close = |a: &[u32], b: &[u32]| {
        let far = |a: u32, b: u32| [0, 8, 16].iter().any(|s| ((a >> s & 255) as i32 - (b >> s & 255) as i32).abs() > TOLERANCE.0);
        a.iter().zip(b).filter(|(a, b)| far(**a, **b)).count() <= TOLERANCE.1
    };
    // Zgodność z którymkolwiek wzorcem wystarcza, ale każda niezgodność wymagana musi zajść.
    let compare = |(r, same): &(String, bool)| {
        let wanted = draw(&url.join(r)?, tools, turn);
        if let Some(dir) = dump {
            save(&dir.join(path.replace('/', "_")).with_extension("png"), &test, &wanted);
        }
        Some((close(&test, &wanted), *same))
    };
    let results: Vec<_> = refs.iter().filter_map(compare).collect();
    let wanted: Vec<_> = results.iter().filter(|r| r.1).collect();
    let ok = (wanted.is_empty() || wanted.iter().any(|r| r.0)) && results.iter().all(|r| r.1 || !r.0);
    match ok {
        false => Outcome::Fail,
        true if test.iter().all(|p| *p == test[0]) => Outcome::Blank,
        true => Outcome::Pass,
    }
}

/// Trzy obrazy obok siebie: test, wzorzec i różnica na czarno.
fn save(to: &Path, test: &[u32], wanted: &[u32]) {
    let (w, h) = SIZE;
    if test.len() != w * h || wanted.len() != w * h {
        return;
    }
    let image = image::RgbImage::from_fn(w as u32 * 3, h as u32, |x, y| {
        let at = y as usize * w + x as usize % w;
        let p = match x as usize / w {
            0 => test[at],
            1 => wanted[at],
            _ if test[at] == wanted[at] => 0xffffff,
            _ => 0,
        };
        image::Rgb([(p >> 16) as u8, (p >> 8) as u8, p as u8])
    });
    image.save(to).expect("zapis obrazu");
}

fn draw(url: &Url, (fonts, loader): &(Fonts, Loader), turn: &mut u64) -> Vec<u32> {
    *turn += 1;
    loader.open(*turn, url.clone());
    let next = || -> Option<Event> { loader.events.recv_timeout(Duration::from_secs(5)).ok() };
    let mut frame = Frame { w: SIZE.0, h: SIZE.1, px: vec![] };
    let mut page = loop {
        match next() {
            Some(e) if e.page == *turn => break Page::from_event(e, url, loader),
            Some(_) => {}
            None => break None,
        }
    };
    if let Some(p) = &mut page {
        loop {
            if p.styled() {
                p.update((SIZE.0 as f32, SIZE.1 as f32), fonts, Some(loader));
            }
            if !p.loading() {
                break;
            }
            let Some(e) = next() else { break };
            p.accept(e, loader);
        }
        p.paint(0.0, 1.0, fonts, &mut Glyphs::default(), &mut frame);
    }
    frame.px
}

/// Serwer plików, bo testy używają adresów od korzenia, np. `/css/support/`.
fn serve(root: PathBuf) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").expect("gniazdo");
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let root = root.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(s);
                let mut line = String::new();
                while r.read_line(&mut line).is_ok_and(|n| n > 0) {
                    let path = line.split(' ').nth(1).unwrap_or("/").split('?').next().unwrap().trim_start_matches('/').replace("%20", " ");
                    while line != "\r\n" && !line.is_empty() {
                        line.clear();
                        let _ = r.read_line(&mut line);
                    }
                    let file = root.join(path);
                    // Odnośnik symboliczny lub `..` nie może wyprowadzić poza katalog testów.
                    let body = file.canonicalize().ok().filter(|f| f.starts_with(&root)).and_then(|f| std::fs::read(f).ok());
                    let status = if body.is_some() { "200 OK" } else { "404 Not Found" };
                    let mut body = body.unwrap_or_default();
                    let kind = match file.extension().map(|e| e.to_string_lossy().into_owned()).as_deref() {
                        Some("xht" | "xhtml") => {
                            body = html(&String::from_utf8_lossy(&body)).into_bytes();
                            "text/html; charset=utf-8"
                        }
                        Some("html" | "htm") => "text/html",
                        Some("css") => "text/css",
                        _ => "application/octet-stream",
                    };
                    // Jeden zapis: dwa małe kosztowałyby 40 ms czekania na potwierdzenie TCP.
                    let mut answer = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
                    answer.append(&mut body);
                    if r.get_mut().write_all(&answer).is_err() {
                        return;
                    }
                    line.clear();
                }
            });
        }
    });
    port
}

/// Zapisuje XHTML tak, żeby parser HTML zbudował to samo drzewo.
fn html(s: &str) -> String {
    const VOID: [&str; 10] = ["area", "base", "br", "col", "hr", "img", "input", "link", "meta", "param"];
    let s = s.replace("<![CDATA[", "").replace("]]>", "");
    let mut out = String::with_capacity(s.len());
    let mut rest = &s[..];
    while let Some(i) = rest.find("/>") {
        let (before, after) = rest.split_at(i);
        out += before;
        let open = before.rfind('<').map_or("", |j| &before[j + 1..]);
        let name = open.split(|c: char| c.is_whitespace()).next().unwrap_or_default();
        out += &if name.is_empty() || VOID.contains(&name) || !name.chars().all(|c| c.is_ascii_alphanumeric()) { "/>".into() } else { format!("></{name}>") };
        rest = &after[2..];
    }
    out + rest
}
