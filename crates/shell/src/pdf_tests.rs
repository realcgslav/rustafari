//! A PDF file in a tab: from the network, through the closed process, to what the reader finds, copies and follows.

use crate::{drive::Driver, system::Dirs};
use std::{
    fmt::Write as _,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// The other side: this program started once more by the test below.
#[test]
fn reader_process() {
    if std::env::var_os("RUSTAFARI_READER").is_some() {
        rf_pdf::serve::serve();
    }
}

/// Forty pages with their numbers, a rare word on the 35th, and a link from the first page to the third.
/// `ballast` makes every page longer by so many bytes, and the font lies behind all of them.
fn file(ballast: usize) -> Vec<u8> {
    let n = 40;
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        format!("<</Type/Pages/Count {n}/Kids[{}]>>", (0..n).map(|i| format!("{} 0 R ", 4 + 2 * i)).collect::<String>()),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
    ];
    for i in 0..n {
        let rare = if i == 34 { " walrus" } else { "" };
        let text = "%".to_string() + &"-".repeat(ballast) + "\n" + &format!("BT /F 20 Tf 20 700 Td (Page number {}{rare}) Tj ET", i + 1);
        let link = if i == 0 { "/Annots[<</Subtype/Link/Rect[20 690 200 720]/Dest[8 0 R/XYZ 0 792 0]>>]" } else { "" };
        objects.push(format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Resources<</Font<</F 3 0 R>>>>/Contents {} 0 R{link}>>", 5 + 2 * i));
        objects.push(format!("<</Length {}>>stream\n{text}\nendstream", text.len()));
    }
    let (mut out, mut table) = (String::from("%PDF-1.7\n"), String::new());
    // The font comes last.
    let mut starts = vec![0; objects.len()];
    for i in (0..objects.len()).filter(|&i| i != 2).chain([2]) {
        starts[i] = out.len();
        _ = writeln!(out, "{} 0 obj\n{}\nendobj", i + 1, objects[i]);
    }
    starts.iter().for_each(|s| _ = writeln!(table, "{s:010} 00000 n "));
    let (at, n) = (out.len(), objects.len() + 1);
    _ = write!(out, "xref\n0 {n}\n0000000000 65535 f \n{table}trailer\n<</Size {n}/Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n");
    out.into_bytes()
}

fn server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/pages.pdf", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let mut r = BufReader::new(s);
            let mut line = String::new();
            while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let data = file(0);
            let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", data.len());
            _ = r.get_mut().write_all(&[head.as_bytes(), &data].concat());
        }
    });
    url
}

/// Gives out parts at once, and the whole file only up to its first tenth until `gate` says so.
/// With `breaks` the connection ends there.
fn slow_server(data: Vec<u8>, gate: Arc<AtomicBool>, breaks: bool) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/long.pdf", listener.local_addr().unwrap());
    let data = Arc::new(data);
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let (data, gate) = (data.clone(), gate.clone());
            std::thread::spawn(move || {
                let mut r = BufReader::new(s);
                let (mut line, mut range) = (String::new(), None);
                while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = v.trim().split_once('-').map(|(a, b)| a.parse::<usize>().unwrap()..b.parse::<usize>().unwrap() + 1);
                    }
                    line.clear();
                }
                let n = data.len();
                let (status, more, part) = match range {
                    Some(r) => ("206 Partial Content", format!("Content-Range: bytes {}-{}/{n}\r\n", r.start, r.end - 1), r),
                    None => ("200 OK", String::new(), 0..n),
                };
                let head = format!("HTTP/1.1 {status}\r\nContent-Type: application/pdf\r\nAccept-Ranges: bytes\r\nETag: \"1\"\r\n{more}Connection: close\r\nContent-Length: {}\r\n\r\n", part.len());
                _ = r.get_mut().write_all(head.as_bytes());
                if part.len() < n {
                    _ = r.get_mut().write_all(&data[part]);
                    return;
                }
                _ = r.get_mut().write_all(&data[..n / 10]);
                while !gate.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                if !breaks {
                    _ = r.get_mut().write_all(&data[n / 10..]);
                }
            });
        }
    });
    url
}

fn run(d: &mut Driver, line: &str) -> String {
    d.run(line).unwrap_or_else(|e| panic!("{line}: {e}"))
}

/// Lets the page live until its state says this.
fn until(d: &mut Driver, wanted: &str) {
    let start = Instant::now();
    loop {
        let state = run(d, "state");
        if state.contains(wanted) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "never {wanted}: {state}");
        run(d, "watch 0.03");
    }
}

fn reader() {
    rf_pdf::PROGRAM.get_or_init(|| {
        // Only the child may see the variable, so another program sets it.
        let me = std::env::current_exe().unwrap().to_str().unwrap().to_string();
        ("/usr/bin/env".into(), ["RUSTAFARI_READER=1", &me, "--exact", "pdf_tests::reader_process", "--nocapture"].map(String::from).to_vec())
    });
}

/// How far the page is scrolled, in whole pixels.
fn place(d: &mut Driver) -> u32 {
    let state = run(d, "state");
    state.split("scroll ").nth(1).and_then(|s| s.split([' ', '.']).next()).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("{state}"))
}

#[test]
fn a_file_in_a_tab() {
    reader();
    let mut d = Driver::new((900.0, 700.0), 1.0, Dirs::default());
    run(&mut d, &format!("open {}", server()));
    // A word on a page that is far away, with only its plain text here.
    run(&mut d, "key Ctrl+f");
    run(&mut d, "type walrus");
    until(&mut d, "found (1, 1)");
    until(&mut d, "scroll 36");
    // Every page has the other one. Counted from the page in the window, and in a circle.
    for _ in 0..6 {
        run(&mut d, "key Backspace");
    }
    run(&mut d, "type number");
    until(&mut d, "found (35, 40)");
    for _ in 0..6 {
        run(&mut d, "key Enter");
    }
    until(&mut d, "found (1, 40)");
    run(&mut d, "key Escape");
    // Whoever comes back or reloads is where they were.
    run(&mut d, "key End");
    let end = place(&mut d);
    assert!(end > 40000, "{end}");
    run(&mut d, "visit about:blank");
    run(&mut d, "key Alt+Left");
    until(&mut d, &format!("scroll {end}"));
    run(&mut d, "key F5");
    run(&mut d, "watch 1");
    assert_eq!(place(&mut d), end);
    // Everything selected is everything copied, also from pages that nobody has seen.
    let start = Instant::now();
    loop {
        run(&mut d, "key Ctrl+a");
        run(&mut d, "watch 0.1");
        run(&mut d, "key Ctrl+c");
        let text = run(&mut d, "clipboard");
        if text.lines().filter(|l| l.starts_with("Page number")).count() == 40 {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "copied: {text}");
    }
}

#[test]
fn the_first_page_comes_first() {
    reader();
    let gate = Arc::new(AtomicBool::new(false));
    let mut d = Driver::new((900.0, 700.0), 1.0, Dirs::default());
    run(&mut d, &format!("open {}", slow_server(file(30_000), gate.clone(), false)));
    // Only a tenth of the file is here, and its font is at the end.
    run(&mut d, "key Ctrl+f");
    run(&mut d, "type number");
    until(&mut d, "found (1, 1)");
    assert!(!gate.swap(true, Ordering::Relaxed));
    until(&mut d, "found (1, 40)");
    run(&mut d, "key Escape");
    // The link of the first page leads to a page that wasn't there when it was first read.
    run(&mut d, "watch 0.2");
    run(&mut d, "click 150 172");
    run(&mut d, "watch 0.2");
    assert!(place(&mut d) > 2000, "{}", run(&mut d, "state"));
}

#[test]
fn the_rest_never_comes() {
    reader();
    let gate = Arc::new(AtomicBool::new(false));
    let mut d = Driver::new((900.0, 700.0), 1.0, Dirs::default());
    run(&mut d, &format!("open {}", slow_server(file(30_000), gate.clone(), true)));
    run(&mut d, "key Ctrl+f");
    run(&mut d, "type number");
    until(&mut d, "found (1, 1)");
    gate.store(true, Ordering::Relaxed);
    run(&mut d, "watch 0.5");
    // What is here stays.
    until(&mut d, "found (1, 1)");
}
