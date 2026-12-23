//! Klient HTTP/1.1. Połączenia są używane ponownie.

use crate::Url;
use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{Arc, Mutex},
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY: u64 = 64 << 20;
const MAX_HEADERS: u64 = 256 << 10;
const MAX_REDIRECTS: usize = 10;
/// Bez nazwy programu: strony dostają tylko to, czego potrzebują.
const AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko)";

pub struct Response {
    /// Adres po przekierowaniach.
    pub url: Url,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        find(&self.headers, name)
    }
}

fn find<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|h| h.0.eq_ignore_ascii_case(name)).map(|h| &*h.1)
}

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}
type Conn = BufReader<Box<dyn Stream>>;

pub struct Client {
    tls: Arc<rustls::ClientConfig>,
    idle: Mutex<HashMap<(String, u16, bool), Vec<Conn>>>,
}

impl Default for Client {
    fn default() -> Self {
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("wersje TLS")
            .with_root_certificates(roots)
            .with_no_client_auth();
        Client { tls: Arc::new(tls), idle: Mutex::default() }
    }
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

impl Client {
    pub fn get(&self, url: &Url) -> io::Result<Response> {
        let mut url = url.clone();
        for _ in 0..MAX_REDIRECTS {
            let r = match url.scheme.as_str() {
                "http" | "https" => self.request(&url)?,
                "file" => Response { body: std::fs::read(percent_decode(&url.path).as_slice().to_str()?)?, url: url.clone(), status: 200, headers: vec![] },
                "data" => data(&url)?,
                _ => return Err(bad("nieobsługiwany rodzaj adresu")),
            };
            let target = r.header("location").filter(|_| matches!(r.status, 301 | 302 | 303 | 307 | 308)).and_then(|l| url.join(l));
            match target {
                // Strona z sieci nie może przekierować do pliku na dysku.
                Some(t) if t.is_http() => {
                    let fragment = t.fragment.clone().or(url.fragment.take());
                    url = Url { fragment, ..t };
                }
                Some(_) => return Err(bad("niedozwolone przekierowanie")),
                None => return Ok(r),
            }
        }
        Err(bad("za dużo przekierowań"))
    }

    fn request(&self, url: &Url) -> io::Result<Response> {
        let key = (url.host.clone(), url.port_or_default(), url.scheme == "https");
        let reused = self.idle.lock().unwrap().get_mut(&key).and_then(Vec::pop);
        if let Some(c) = reused
            // Serwer mógł w międzyczasie zamknąć połączenie. Wtedy próbujemy na nowym.
            && let Ok(r) = self.exchange(c, url, &key)
        {
            return Ok(r);
        }
        let conn = self.connect(&key)?;
        self.exchange(conn, url, &key)
    }

    fn connect(&self, (host, port, tls): &(String, u16, bool)) -> io::Result<Conn> {
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let mut last = bad("nie znaleziono serwera");
        for addr in (bare, *port).to_socket_addrs()? {
            let s = match TcpStream::connect_timeout(&addr, TIMEOUT / 4) {
                Ok(s) => s,
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            s.set_read_timeout(Some(TIMEOUT))?;
            s.set_write_timeout(Some(TIMEOUT))?;
            s.set_nodelay(true)?;
            let stream: Box<dyn Stream> = if *tls {
                let name = rustls::pki_types::ServerName::try_from(bare.to_owned()).map_err(|_| bad("zła nazwa serwera"))?;
                let session = rustls::ClientConnection::new(self.tls.clone(), name).map_err(io::Error::other)?;
                Box::new(rustls::StreamOwned::new(session, s))
            } else {
                Box::new(s)
            };
            return Ok(BufReader::with_capacity(16 << 10, stream));
        }
        Err(last)
    }

    fn exchange(&self, mut c: Conn, url: &Url, key: &(String, u16, bool)) -> io::Result<Response> {
        let head = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {AGENT}\r\nAccept: text/html,image/png,image/webp,image/jpeg,*/*;q=0.8\r\nAccept-Language: pl,en;q=0.8\r\nAccept-Encoding: gzip, deflate\r\nConnection: keep-alive\r\n\r\n",
            url.path,
            url.authority()
        );
        c.get_mut().write_all(head.as_bytes())?;
        c.get_mut().flush()?;
        let (status, headers, http10) = loop {
            let h = read_head(&mut c)?;
            // Odpowiedzi 1xx tylko zapowiadają właściwą.
            if h.0 >= 200 {
                break h;
            }
        };
        let get = |n: &str| find(&headers, n);
        let mut raw = Vec::new();
        let mut keep = !http10 && !get("connection").is_some_and(|v| v.eq_ignore_ascii_case("close"));
        if get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
            loop {
                let line = read_line(&mut c)?;
                let size = u64::from_str_radix(line.split(';').next().unwrap_or_default().trim(), 16).map_err(|_| bad("zły rozmiar porcji"))?;
                if size == 0 {
                    while !read_line(&mut c)?.is_empty() {}
                    break;
                }
                if size.saturating_add(raw.len() as u64) > MAX_BODY {
                    return Err(bad("odpowiedź jest za duża"));
                }
                read_exactly(&mut c, size, &mut raw)?;
                read_line(&mut c)?;
            }
        } else if matches!(status, 204 | 304) {
        } else if let Some(n) = get("content-length").and_then(|v| v.trim().parse::<u64>().ok()) {
            if n > MAX_BODY {
                return Err(bad("odpowiedź jest za duża"));
            }
            read_exactly(&mut c, n, &mut raw)?;
        } else {
            keep = false;
            match c.by_ref().take(MAX_BODY).read_to_end(&mut raw) {
                // Wiele serwerów zrywa TLS bez pożegnania. Bez podanej długości to normalny koniec.
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && !raw.is_empty() => {}
                r => drop(r?),
            }
        }
        let body = match get("content-encoding").map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("gzip" | "x-gzip") => unpack(flate2::read::MultiGzDecoder::new(&raw[..]))?,
            Some("deflate") => unpack(flate2::read::ZlibDecoder::new(&raw[..])).or_else(|_| unpack(flate2::read::DeflateDecoder::new(&raw[..])))?,
            _ => raw,
        };
        if keep {
            let mut idle = self.idle.lock().unwrap();
            let list = idle.entry(key.clone()).or_default();
            if list.len() < 6 {
                list.push(c);
            }
        }
        Ok(Response { url: url.clone(), status, headers, body })
    }
}

fn unpack(r: impl Read) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    // Limit chroni przed małym plikiem, który rozpakowuje się do gigabajtów.
    r.take(MAX_BODY * 2).read_to_end(&mut out)?;
    Ok(out)
}

fn read_exactly(c: &mut Conn, n: u64, out: &mut Vec<u8>) -> io::Result<()> {
    if c.by_ref().take(n).read_to_end(out)? as u64 == n { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
}

fn read_line(c: &mut Conn) -> io::Result<String> {
    let mut line = Vec::new();
    c.by_ref().take(MAX_HEADERS).read_until(b'\n', &mut line)?;
    if line.pop() != Some(b'\n') {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(String::from_utf8_lossy(&line).into_owned())
}

type Head = (u16, Vec<(String, String)>, bool);

fn read_head(c: &mut Conn) -> io::Result<Head> {
    let first = read_line(c)?;
    let status = first.split(' ').nth(1).and_then(|s| s.parse().ok()).filter(|_| first.starts_with("HTTP/1.")).ok_or_else(|| bad("zła odpowiedź serwera"))?;
    let mut headers = Vec::new();
    let mut size = 0;
    loop {
        let line = read_line(c)?;
        if line.is_empty() {
            return Ok((status, headers, first.starts_with("HTTP/1.0")));
        }
        size += line.len() as u64;
        if size > MAX_HEADERS {
            return Err(bad("za długie nagłówki"));
        }
        if let Some((n, v)) = line.split_once(':') {
            headers.push((n.trim().to_owned(), v.trim().to_owned()));
        }
    }
}

trait PathBytes {
    fn to_str(&self) -> io::Result<&str>;
}

impl PathBytes for [u8] {
    fn to_str(&self) -> io::Result<&str> {
        std::str::from_utf8(self).map_err(|_| bad("zła ścieżka"))
    }
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (hex(i + 1), hex(i + 2))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

fn data(url: &Url) -> io::Result<Response> {
    let (meta, body) = url.path.split_once(',').ok_or_else(|| bad("zły adres data:"))?;
    let bytes = percent_decode(body);
    let (kind, base64) = meta.strip_suffix(";base64").map_or((meta, false), |m| (m, true));
    let body = if base64 { decode64(&bytes) } else { bytes };
    Ok(Response { url: url.clone(), status: 200, headers: vec![("content-type".into(), kind.to_owned())], body })
}

fn decode64(s: &[u8]) -> Vec<u8> {
    let (mut acc, mut bits, mut out) = (0u32, 0, Vec::with_capacity(s.len() * 3 / 4));
    for c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn dane_w_adresie() {
        let get = |s: &str| Client::default().get(&Url::parse(s).unwrap()).unwrap().body;
        assert_eq!(get("data:text/plain;base64,WmHFvMOzxYLEhw=="), "Zażółć".as_bytes());
        assert_eq!(get("data:,a%20b"), b"a b");
    }

    #[test]
    fn porcje_przekierowanie_i_ponowne_uzycie() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        // Serwer przyjmuje tylko jedno połączenie, więc drugie zapytanie musi pójść tym samym.
        let server = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s);
            let mut paths = Vec::new();
            for answer in ["HTTP/1.1 302 x\r\nLocation: /b\r\nContent-Length: 0\r\n\r\n", "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x=1\r\nde\r\n0\r\n\r\n"] {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                paths.push(line.split(' ').nth(1).unwrap().to_owned());
                while line != "\r\n" {
                    line.clear();
                    r.read_line(&mut line).unwrap();
                }
                r.get_mut().write_all(answer.as_bytes()).unwrap();
            }
            paths
        });
        let r = Client::default().get(&Url::parse(&format!("http://127.0.0.1:{port}/a#f")).unwrap()).unwrap();
        assert_eq!((r.body, r.url.path, r.url.fragment), (b"abcde".to_vec(), "/b".to_owned(), Some("f".to_owned())));
        assert_eq!(server.join().unwrap(), ["/a", "/b"]);
    }
}
