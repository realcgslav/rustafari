//! Serwer testów WPT na 127.0.0.1.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
};

/// Główny serwer testów. Obok niego działają `www.` z tej samej witryny i `not-` z obcej. Wszystkie to ten komputer.
pub const HOST: &str = "web-platform.localhost";

/// Serwer plików, bo testy używają adresów od korzenia, np. `/css/support/`.
/// `report` zastępuje `testharnessreport.js`, przez który test oddaje wyniki.
pub fn serve(root: PathBuf, report: &'static str) -> u16 {
    // Drugi port to inne pochodzenie w tej samej witrynie.
    let doors = [(); 2].map(|_| TcpListener::bind("127.0.0.1:0").expect("gniazdo"));
    let ports = [0, 1].map(|i: usize| doors[i].local_addr().unwrap().port());
    for l in doors {
        let root = root.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let root = root.clone();
                std::thread::spawn(move || talk(s, &root, report, ports));
            }
        });
    }
    ports[0]
}

fn talk(s: TcpStream, root: &Path, report: &str, ports: [u16; 2]) {
    let mut r = BufReader::new(s);
    let mut line = String::new();
    while r.read_line(&mut line).is_ok_and(|n| n > 0) {
        let asked = line.split(' ').nth(1).unwrap_or("/").to_owned();
        let (path, query) = asked.split_once('?').unwrap_or((&asked, ""));
        let path = path.trim_start_matches('/').replace("%20", " ");
        let (mut host, mut length) = (String::new(), 0);
        while line != "\r\n" && !line.is_empty() {
            line.clear();
            let _ = r.read_line(&mut line);
            let (name, value) = line.split_once(':').unwrap_or_default();
            match &*name.to_ascii_lowercase() {
                "host" => host = value.trim().to_owned(),
                "content-length" => length = value.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
        let _ = r.read_exact(&mut vec![0; length]);
        let mut file = root.join(&path);
        if file.is_dir() {
            file.push("index.html");
        }
        // Odnośnik symboliczny lub `..` nie może wyprowadzić poza katalog testów.
        let read = |f: &Path| f.canonicalize().ok().filter(|f| f.starts_with(root)).and_then(|f| std::fs::read(f).ok());
        let body = if path == "resources/testharnessreport.js" && !report.is_empty() { Some(report.into()) } else { read(&file).or_else(|| wrapper(&file)) };
        let mut status = if body.is_some() { "200 OK".to_owned() } else { "404 Not Found".into() };
        let mut body = body.unwrap_or_default();
        let fill = |text: &[u8]| fill(&String::from_utf8_lossy(text), &host, &format!("/{path}"), query, ports);
        if path.contains(".sub.") {
            body = fill(&body).into_bytes();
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
            Some("png") => "image/png",
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("gif") => "image/gif",
            Some("webp") => "image/webp",
            Some("txt") => "text/plain",
            _ => "application/octet-stream",
        };
        // Nagłówki testu leżą obok niego w pliku `.headers`.
        let near = |end: &str| read(&root.join(format!("{path}{end}")));
        let mut head = String::new();
        for l in near(".headers").map(|t| String::from_utf8_lossy(&t).into_owned()).or_else(|| near(".sub.headers").map(|t| fill(&t))).unwrap_or_default().lines() {
            match l.strip_prefix("HTTP/1.1 ") {
                Some(s) => status = s.to_owned(),
                None if l.contains(':') => head += &format!("{l}\r\n"),
                None => {}
            }
        }
        if !head.to_ascii_lowercase().contains("content-type:") {
            head += &format!("Content-Type: {kind}\r\n");
        }
        // Jeden zapis: dwa małe kosztowałyby 40 ms czekania na potwierdzenie TCP.
        let mut answer = format!("HTTP/1.1 {status}\r\n{head}Content-Length: {}\r\n\r\n", body.len()).into_bytes();
        answer.append(&mut body);
        if r.get_mut().write_all(&answer).is_err() {
            return;
        }
        line.clear();
    }
}

/// Podstawia adresy w plikach `.sub.`, np. `{{hosts[alt][www]}}`.
fn fill(text: &str, host: &str, path: &str, query: &str, ports: [u16; 2]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("{{") {
        let Some((what, after)) = after.split_once("}}") else { break };
        out += before;
        let name = |sub: &str, base: &str| if sub.is_empty() { base.to_owned() } else { format!("{sub}.{base}") };
        let parts: Vec<&str> = what.trim().split(['[', ']']).filter(|p| !p.is_empty()).collect();
        out += &match parts[..] {
            ["host"] | ["hosts"] | ["domains"] => HOST.to_owned(),
            ["hosts", "alt"] => format!("not-{HOST}"),
            ["hosts", "alt", sub] => name(sub, &format!("not-{HOST}")),
            ["hosts" | "domains", sub] => name(sub, HOST),
            ["ports", _, "1"] => ports[1].to_string(),
            ["ports", ..] => ports[0].to_string(),
            ["location", "host"] => host.to_owned(),
            ["location", "hostname"] => host.split(':').next().unwrap_or_default().to_owned(),
            ["location", "port"] => host.split(':').nth(1).unwrap_or_default().to_owned(),
            ["location", "scheme"] => "http".into(),
            ["location", "server"] => format!("http://{host}"),
            ["location", "path" | "pathname"] => path.to_owned(),
            ["GET", key] => query.split('&').find_map(|p| p.strip_prefix(key)?.strip_prefix('=')).unwrap_or_default().to_owned(),
            _ => format!("{{{{{what}}}}}"),
        };
        rest = after;
    }
    out + rest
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
