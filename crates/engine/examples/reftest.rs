//! Testy referencyjne WPT: rysuje test i jego wzorzec, a potem porównuje obrazy.
//!
//! `reftest KATALOG_WPT PLIK_Z_BŁĘDAMI css/CSS2/floats css/css-flexbox ...`
//!
//! Wynik każdego testu trafia do `PLIK_Z_BŁĘDAMI.tsv`, z którego korzysta `tools/wptfyi.py`.
//! Przy najwyżej 20 testach obok raportu powstają obrazy: test, wzorzec i różnica.

use rf_engine::{Frame, Glyphs, Loader, Page};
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
};

const SIZE: (usize, usize) = (800, 600);

/// Dopuszczalna największa różnica kanału i liczba różnych pikseli, obie jako zakres od–do.
type Fuzzy = [(usize, usize); 2];

struct Reference {
    href: String,
    /// Czy obraz ma być zgodny ze wzorcem, czy właśnie inny.
    same: bool,
    fuzzy: Fuzzy,
}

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
    tests.sort_by(|a, b| a.0.cmp(&b.0));
    let dump = (tests.len() <= 20).then(|| Path::new(report).parent().unwrap_or(Path::new(".")).to_path_buf());
    let ahem = std::fs::read(root.join("fonts/Ahem.ttf")).expect("fonts/Ahem.ttf");
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::panic::set_hook(Box::new(|_| {}));
    std::thread::spawn(guard);
    std::thread::scope(|s| {
        for _ in 0..5 {
            s.spawn(|| {
                let fresh = || {
                    let fonts = Fonts::system();
                    fonts.install(ahem.clone());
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
    let (mut bad, mut all) = (String::new(), String::new());
    for (path, o) in &results {
        let dir = Path::new(path).parent().unwrap().to_string_lossy().into_owned();
        for key in [dir, "RAZEM".into()] {
            dirs.entry(key).or_default()[*o as usize] += 1;
        }
        all += &format!("{}\t{path}\n", ["dobry", "pusty", "zły", "panika", "pominięty"][*o as usize]);
        if matches!(o, Outcome::Fail | Outcome::Panic) {
            bad += &format!("{}{path}\n", if *o == Outcome::Panic { "PANIKA " } else { "" });
        }
    }
    println!("{:46} {:>6} {:>6} {:>6} {:>6} {:>7}", "katalog", "dobre", "puste", "złe", "panika", "pominięte");
    for (d, c) in dirs {
        println!("{d:46} {:6} {:6} {:6} {:6} {:7}", c[0], c[1], c[2], c[3], c[4]);
    }
    std::fs::write(report, bad).expect("zapis raportu");
    std::fs::write(format!("{report}.tsv"), all).expect("zapis pełnych wyników");
}

/// Zapętlony układ potrafi zająć całą pamięć komputera, więc przerywamy przy 4 GB (strona pamięci ma 4 kB).
fn guard() {
    let pages = || std::fs::read_to_string("/proc/self/statm").ok()?.split(' ').nth(1)?.parse::<usize>().ok();
    while pages().is_some_and(|p| p < 1 << 20) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    if pages().is_some() {
        eprintln!("reftest: ponad 4 GB pamięci, przerywam");
        std::process::exit(3);
    }
}

fn is_page(p: &Path) -> bool {
    p.extension().is_some_and(|e| matches!(&*e.to_string_lossy(), "html" | "htm" | "xht" | "xhtml"))
}

/// Testy z odnośnikami do wzorców.
fn collect(at: &Path, root: &Path, out: &mut Vec<(String, Vec<Reference>)>) {
    if at.is_dir() {
        let entries = std::fs::read_dir(at).into_iter().flatten().flatten().map(|e| e.path());
        return entries.filter(|p| p.is_dir() || is_page(p)).for_each(|p| collect(&p, root, out));
    }
    let text = String::from_utf8_lossy(&std::fs::read(at).unwrap_or_default()).into_owned();
    let tags = |name: &str| text.split(name).skip(1).filter_map(|t| Some(&t[..t.find('>')?])).collect::<Vec<_>>();
    let metas: Vec<_> = tags("<meta").into_iter().filter(|t| attr(t, "name").as_deref() == Some("fuzzy")).filter_map(|t| attr(t, "content")).collect();
    let limits: Vec<_> = metas.iter().filter_map(|m| fuzzy(m)).collect();
    let refs: Vec<_> = tags("<link")
        .into_iter()
        .filter_map(|l| {
            let same = match &*attr(l, "rel")? {
                "match" => true,
                "mismatch" => false,
                _ => return None,
            };
            let href = attr(l, "href")?;
            let own = limits.iter().find(|f| f.0 == Some(&*href)).or(limits.iter().find(|f| f.0.is_none()));
            let fuzzy = own.map_or([(0, 0); 2], |f| f.1);
            Some(Reference { href, same, fuzzy })
        })
        .collect();
    if !refs.is_empty() {
        out.push((at.strip_prefix(root).unwrap().to_string_lossy().into_owned(), if text.contains("<script") { vec![] } else { refs }));
    }
}

fn check(port: u16, path: &str, refs: &[Reference], tools: &(Fonts, Loader), turn: &mut u64, dump: Option<&Path>) -> Outcome {
    if refs.is_empty() {
        return Outcome::Skipped;
    }
    let url = Url::parse(&format!("http://127.0.0.1:{port}/{path}")).unwrap();
    let test = draw(&url, tools, turn);
    // Zgodność z którymkolwiek wzorcem wystarcza, ale każda niezgodność wymagana musi zajść.
    let compare = |r: &Reference| {
        let wanted = draw(&url.join(&r.href)?, tools, turn);
        if let Some(dir) = dump {
            save(&dir.join(path.replace('/', "_")).with_extension("png"), &test, &wanted);
        }
        Some((alike(&test, &wanted, r.fuzzy), r.same))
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

/// Reguła z `wptrunner`: obrazy są zgodne co do piksela, chyba że test sam deklaruje tolerancję.
fn alike(a: &[u32], b: &[u32], [channel, pixels]: Fuzzy) -> bool {
    let gap = |a: u32, b: u32| [0, 8, 16].map(|s| (a >> s & 255).abs_diff(b >> s & 255)).into_iter().max().unwrap() as usize;
    let gaps = a.iter().zip(b).map(|(a, b)| gap(*a, *b)).filter(|g| *g > 0);
    let (most, count) = gaps.fold((0, 0), |(m, n), g| (m.max(g), n + 1));
    let within = |v: usize, r: (usize, usize)| r.0 <= v && v <= r.1;
    a.len() == b.len() && (count == 0 && (channel.0 == 0 || pixels.0 == 0) || within(most, channel) && within(count, pixels))
}

/// `<meta name=fuzzy content="[wzorzec:]maxDifference=0-1;totalPixels=0-10">`, nazwy można pominąć.
fn fuzzy(s: &str) -> Option<(Option<&str>, Fuzzy)> {
    let (name, s) = s.rsplit_once(':').map_or((None, s), |(n, s)| (Some(n.trim()), s));
    let mut out = [(0, 0); 2];
    for (i, part) in s.split(';').enumerate() {
        let (key, range) = part.split_once('=').map_or(("", part), |(k, r)| (k.trim(), r));
        let (from, to) = range.split_once('-').unwrap_or((range, range));
        let at = match key {
            "maxDifference" => 0,
            "totalPixels" => 1,
            _ => i,
        };
        *out.get_mut(at)? = (from.trim().parse().ok()?, to.trim().parse().ok()?);
    }
    Some((name, out))
}

/// Wartość atrybutu z wnętrza znacznika.
fn attr(tag: &str, name: &str) -> Option<String> {
    let v = tag[tag.find(&format!("{name}="))? + name.len() + 1..].trim_start();
    let quote = v.chars().next()?;
    Some(if matches!(quote, '"' | '\'') { v[1..].split(quote).next()? } else { v.split_whitespace().next()? }.to_owned())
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
    let mut frame = Frame { w: SIZE.0, h: SIZE.1, px: vec![] };
    if let Some(mut p) = Page::load(*turn, url, (SIZE.0 as f32, SIZE.1 as f32), fonts, loader) {
        p.paint(1.0, fonts, &mut Glyphs::default(), &mut frame, None);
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
