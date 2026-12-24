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
                        Some("xht" | "xhtml") => {
                            body = html(&String::from_utf8_lossy(&body)).into_bytes();
                            "text/html; charset=utf-8"
                        }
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

/// Test zapisany jako sam skrypt (`a.window.js`, `a.any.js`) serwer WPT opakowuje w stronę `a.window.html`, `a.any.html`.
fn wrapper(file: &Path) -> Option<Vec<u8>> {
    let script = file.to_str()?.strip_suffix(".html").map(|s| format!("{s}.js")).filter(|s| s.ends_with(".window.js") || s.ends_with(".any.js"))?;
    let text = std::fs::read_to_string(&script).ok()?;
    let more: String = text.lines().filter_map(|l| l.strip_prefix("// META: script=")).map(|s| format!("<script src='{s}'></script>")).collect();
    let title: String = text.lines().filter_map(|l| l.strip_prefix("// META: title=")).collect();
    let name = Path::new(&script).file_name()?.to_str()?;
    Some(format!("<!doctype html><meta charset=utf-8><title>{title}</title><script>self.GLOBAL = {{ isWindow: () => true, isWorker: () => false, isShadowRealm: () => false }};</script><script src='/resources/testharness.js'></script><script src='/resources/testharnessreport.js'></script>{more}<div id=log></div><script src='{name}'></script>").into_bytes())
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
