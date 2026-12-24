//! Serwer testów WPT na 127.0.0.1.

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
};

/// Serwer plików, bo testy używają adresów od korzenia, np. `/css/support/`.
/// `report` zastępuje `testharnessreport.js`, przez który test oddaje wyniki.
pub fn serve(root: PathBuf, report: &'static str) -> u16 {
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
                    let file = root.join(&path);
                    // Odnośnik symboliczny lub `..` nie może wyprowadzić poza katalog testów.
                    let read = |f: &Path| f.canonicalize().ok().filter(|f| f.starts_with(&root)).and_then(|f| std::fs::read(f).ok());
                    let body = if path == "resources/testharnessreport.js" && !report.is_empty() { Some(report.into()) } else { read(&file).or_else(|| wrapper(&file)) };
                    let status = if body.is_some() { "200 OK" } else { "404 Not Found" };
                    let mut body = body.unwrap_or_default();
                    if path.contains(".sub.") {
                        let text = String::from_utf8_lossy(&body);
                        body = text.replace("{{host}}", "127.0.0.1").replace("{{location[host]}}", &format!("127.0.0.1:{port}")).replace("{{ports[http][0]}}", &port.to_string()).into_bytes();
                    }
                    let kind = match file.extension().map(|e| e.to_string_lossy().into_owned()).as_deref() {
                        Some("xht" | "xhtml") => "application/xhtml+xml",
                        Some("html" | "htm") => "text/html",
                        Some("css") => "text/css",
                        Some("js" | "mjs") => "text/javascript",
                        Some("json") => "application/json",
                        Some("xml") => "text/xml",
                        Some("svg") => "image/svg+xml",
                        Some("txt") => "text/plain",
                        _ => "application/octet-stream",
                    };
                    // Jeden zapis: dwa małe kosztowałyby 40 ms czekania na potwierdzenie TCP.
                    // Serwer WPT dokłada nagłówki z pliku `nazwa.headers`.
                    let own = read(&PathBuf::from(format!("{}.headers", file.display()))).map(|h| String::from_utf8_lossy(&h).into_owned()).unwrap_or_default();
                    let has = |name: &str| own.lines().any(|l| l.split(':').next().is_some_and(|n| n.trim().eq_ignore_ascii_case(name)));
                    let mut head: String = own.lines().filter(|l| l.contains(':')).map(|l| format!("{}\r\n", l.trim())).collect();
                    if !has("content-type") {
                        head += &format!("Content-Type: {kind}\r\n");
                    }
                    let mut answer = format!("HTTP/1.1 {status}\r\n{head}Content-Length: {}\r\n\r\n", body.len()).into_bytes();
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

/// Test zapisany jako sam skrypt (`a.window.js`, `a.any.js`) serwer WPT opakowuje w stronę `a.window.html`, `a.any.html`.
fn wrapper(file: &Path) -> Option<Vec<u8>> {
    let script = file.to_str()?.strip_suffix(".html").map(|s| format!("{s}.js")).filter(|s| s.ends_with(".window.js") || s.ends_with(".any.js"))?;
    let text = std::fs::read_to_string(&script).ok()?;
    let more: String = text.lines().filter_map(|l| l.strip_prefix("// META: script=")).map(|s| format!("<script src='{s}'></script>")).collect();
    let title: String = text.lines().filter_map(|l| l.strip_prefix("// META: title=")).collect();
    let name = Path::new(&script).file_name()?.to_str()?;
    Some(format!("<!doctype html><meta charset=utf-8><title>{title}</title><script>self.GLOBAL = {{ isWindow: () => true, isWorker: () => false, isShadowRealm: () => false }};</script><script src='/resources/testharness.js'></script><script src='/resources/testharnessreport.js'></script>{more}<div id=log></div><script src='{name}'></script>").into_bytes())
}
