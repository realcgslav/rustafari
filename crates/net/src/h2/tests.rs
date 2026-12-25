//! Serwery z tych testów rozmawiają prawdziwym TLS na 127.0.0.1. Klucz z `data/test` służy tylko do tego.

use super::*;
use crate::{
    Client, Rank, Response, Sink, Url,
    budget::{Budget, FREE, LIMIT},
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::{
    net::TcpListener,
    sync::mpsc::{Receiver, channel},
    thread::spawn,
};

const CERT: &[u8] = include_bytes!("../../data/test/cert.der");
const KEY: &[u8] = include_bytes!("../../data/test/key.der");

fn client() -> Client {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(CERT)).unwrap();
    Client::trusting(roots)
}

struct Server {
    io: rustls::StreamOwned<rustls::ServerConnection, TcpStream>,
    encoder: Encoder,
    decoder: Decoder,
}

type Frame = (u8, u8, u32, Vec<u8>);

impl Server {
    /// Następna ramka. `None`, gdy klient się rozłączył.
    fn next(&mut self) -> Option<Frame> {
        let mut h = [0; 9];
        self.io.read_exact(&mut h).ok()?;
        let mut data = vec![0; number(&h[..3]) as usize];
        self.io.read_exact(&mut data).ok()?;
        Some((h[3], h[4], number(&h[5..]), data))
    }

    /// Następna ramka tego rodzaju, z pominięciem innych.
    fn wait(&mut self, kind: u8) -> Option<Frame> {
        loop {
            let f = self.next()?;
            if f.0 == kind {
                return Some(f);
            }
        }
    }

    /// Następne żądanie: numer strumienia, nagłówki i treść.
    fn request(&mut self) -> Option<(u32, Headers, Vec<u8>)> {
        let (_, mut flags, id, block) = self.wait(kind::HEADERS)?;
        assert!(flags & END_HEADERS != 0);
        let fields = self.decoder.decode(&block, 1 << 20).unwrap();
        let mut body = Vec::new();
        while flags & END_STREAM == 0 {
            let f = self.wait(kind::DATA)?;
            assert_eq!(f.2, id);
            flags = f.1;
            body.extend(f.3);
        }
        Some((id, fields, body))
    }

    fn send(&mut self, kind: u8, flags: u8, id: u32, data: &[u8]) {
        let mut out = Vec::new();
        frame(&mut out, kind, flags, id, data);
        // Klient mógł się już rozłączyć.
        let _ = self.io.write_all(&out).and_then(|_| self.io.flush());
    }

    fn head(&mut self, id: u32, flags: u8, fields: &[(&str, &str)]) {
        let block = self.encoder.encode(fields.iter().copied());
        self.send(kind::HEADERS, END_HEADERS | flags, id, &block);
    }

    fn answer(&mut self, id: u32, fields: &[(&str, &str)], body: &str) {
        self.head(id, 0, &[&[(":status", "200")], fields].concat());
        self.send(kind::DATA, END_STREAM, id, body.as_bytes());
    }
}

/// Uruchamia serwer. `run` dostaje kolejne połączenia razem z numerem, każde w swoim wątku.
fn serve_as(alpn: &[&[u8]], run: impl Fn(usize, Server) + Send + Sync + 'static) -> u16 {
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(CERT)], PrivateKeyDer::try_from(KEY).unwrap())
        .unwrap();
    config.alpn_protocols = alpn.iter().map(|a| a.to_vec()).collect();
    let (config, run) = (Arc::new(config), Arc::new(run));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    spawn(move || {
        for (i, sock) in l.incoming().enumerate() {
            let (config, run) = (config.clone(), run.clone());
            spawn(move || {
                let tls = rustls::ServerConnection::new(config).unwrap();
                run(i, Server { io: rustls::StreamOwned::new(tls, sock.unwrap()), encoder: Encoder::default(), decoder: Decoder::default() });
            });
        }
    });
    port
}

/// Serwer HTTP/2, który już przywitał się z klientem.
fn serve(run: impl Fn(usize, &mut Server) + Send + Sync + 'static) -> u16 {
    serve_with(&[], run)
}

fn serve_with(settings: &'static [u8], run: impl Fn(usize, &mut Server) + Send + Sync + 'static) -> u16 {
    serve_as(&[b"h2"], move |i, mut s| {
        let mut preface = [0; PREFACE.len()];
        s.io.read_exact(&mut preface).unwrap();
        assert_eq!(preface, PREFACE);
        s.send(kind::SETTINGS, 0, 0, settings);
        run(i, &mut s);
        // Zamknięcie z nieodczytanymi danymi zerwałoby połączenie, zanim klient przeczyta odpowiedź.
        while s.next().is_some() {}
    })
}

fn url(port: u16, path: &str) -> Url {
    Url::parse(&format!("https://127.0.0.1:{port}{path}")).unwrap()
}

fn text(r: io::Result<Response>) -> String {
    String::from_utf8(r.unwrap().body.to_vec()).unwrap()
}

fn post(port: u16, body: &str) -> Request {
    Request::post(url(port, "/p"), "text/plain", body.as_bytes().to_vec())
}

/// Serwer, który zapisuje ścieżki żądań w kanale.
fn logged(run: impl Fn(usize, &mut Server, u32, &str) -> bool + Send + Sync + 'static) -> (u16, Receiver<String>) {
    let (tx, rx) = channel();
    let port = serve(move |i, s| {
        while let Some((id, fields, _)) = s.request() {
            let path = find(&fields, ":path").unwrap().to_owned();
            tx.send(format!("{i}{} {path}", find(&fields, ":method").unwrap())).unwrap();
            if !run(i, s, id, &path) {
                let _ = s.io.sock.shutdown(Shutdown::Both);
                return;
            }
        }
    });
    (port, rx)
}

#[test]
fn wiele_zadan_na_jednym_polaczeniu() {
    // Serwer odpowiada dopiero po zebraniu wszystkich żądań, od końca i na przemian.
    let port = serve(|i, s| {
        assert_eq!(i, 0, "ma być jedno połączenie");
        let mut all: Vec<_> = (0..20).map(|_| s.request().unwrap()).collect();
        all.reverse();
        for (id, ..) in &all {
            s.head(*id, 0, &[(":status", "200")]);
        }
        for part in 0..3 {
            for (id, fields, _) in &all {
                let text = format!("{}{part}", find(fields, ":path").unwrap());
                s.send(kind::DATA, if part == 2 { END_STREAM } else { 0 }, *id, text.as_bytes());
            }
        }
    });
    let client = client();
    std::thread::scope(|t| {
        for i in 0..20 {
            let client = &client;
            t.spawn(move || assert_eq!(text(client.get(&url(port, &format!("/{i}")))), format!("/{i}0/{i}1/{i}2")));
        }
    });
}

#[test]
fn naglowki_ciasteczka_i_przekierowanie() {
    let (tx, rx) = channel();
    let port = serve(move |_, s| {
        while let Some((id, fields, body)) = s.request() {
            tx.send((fields.clone(), body)).unwrap();
            match find(&fields, ":path").unwrap() {
                "/a" => s.head(id, END_STREAM, &[(":status", "302"), ("location", "/b"), ("set-cookie", "x=1"), ("set-cookie", "y=2")]),
                "/b" => {
                    // Zapowiedź, nagłówki w dwóch ramkach, wypełnienie, treść i nagłówki końcowe.
                    s.head(id, 0, &[(":status", "103"), ("link", "x")]);
                    let block = s.encoder.encode([(":status", "200"), ("cache-control", "max-age=60"), ("content-length", "3")]);
                    s.send(kind::HEADERS, PADDED | WITH_PRIORITY, id, &[&[2, 0, 0, 0, 0, 9], &block[..3], &[0, 0]].concat());
                    s.send(kind::CONTINUATION, END_HEADERS, id, &block[3..]);
                    s.send(kind::DATA, PADDED, id, b"\x04abc\0\0\0\0");
                    s.send(0xEE, 0xFF, id, b"nieznana ramka");
                    s.head(id, END_STREAM, &[("x-suma", "1")]);
                }
                _ => s.answer(id, &[], "ok"),
            }
        }
    });
    let client = client();
    let r = client.get(&url(port, "/a")).unwrap();
    assert_eq!((&r.body[..], &*r.url.path, r.status), (&b"abc"[..], "/b", 200));
    // Druga odpowiedź pochodzi z pamięci podręcznej.
    assert_eq!(text(client.get(&url(port, "/b"))), "abc");
    client.send(Request { from: Some(url(port, "/b")), headers: vec![("Connection".into(), "close".into()), ("X-A".into(), "b".into())], ..post(port, "treść") }, &Cancel::default()).unwrap();
    client.send(Request { rank: Rank::Late, ..Request::part(url(port, "/obraz"), &url(port, "/b")) }, &Cancel::default()).unwrap();
    client.send(Request { method: "HEAD".into(), ..Request::part(url(port, "/styl"), &url(port, "/b")) }, &Cancel::default()).unwrap();
    drop(client);
    let seen: Vec<_> = rx.try_iter().collect();
    let get = |i: usize, name: &str| find(&seen[i].0, name).unwrap_or("-").to_owned();
    assert_eq!(seen.len(), 5);
    let first: Vec<_> = seen[0].0.iter().take(4).map(|h| &*h.0).collect();
    assert_eq!(first, [":method", ":authority", ":scheme", ":path"]);
    assert_eq!([get(0, ":authority"), get(0, ":scheme"), get(0, "cookie"), get(0, "accept-encoding")], [&format!("127.0.0.1:{port}"), "https", "-", "gzip, deflate, br"]);
    assert_eq!(get(1, "cookie"), "x=1; y=2");
    assert_eq!([get(2, ":method"), get(2, "content-length"), get(2, "origin"), get(2, "x-a"), get(2, "connection")], ["POST", "7", &url(port, "/").origin(), "b", "-"]);
    assert_eq!(seen[2].1, "treść".as_bytes());
    assert_eq!([get(0, "priority"), get(3, "priority"), get(4, "priority")], ["u=0, i", "u=5, i", "u=1"]);
    assert!(seen.iter().flat_map(|s| &s.0).all(|h| h.0 != "host" && h.0 == h.0.to_ascii_lowercase()));
}

#[test]
fn kontrola_przeplywu() {
    // Okno strumienia ma na początku 10 bajtów, a okno połączenia 65 535.
    let port = serve_with(&[0, 4, 0, 0, 0, 10], |_, s| {
        // Po pierwszej odpowiedzi klient na pewno zna już ustawienia.
        let (id, ..) = s.request().unwrap();
        s.answer(id, &[], "ok");
        let (_, _, id, _) = s.wait(kind::HEADERS).unwrap();
        let upload = |s: &mut Server, want: usize| {
            let mut got = 0;
            while got < want {
                let f = s.wait(kind::DATA).unwrap();
                assert!(f.2 == id && f.3.len() <= MAX_FRAME);
                assert_eq!(f.1 & END_STREAM != 0, want == 134_465 && got + f.3.len() == want);
                got += f.3.len();
            }
            assert_eq!(got, want);
        };
        // Najpierw zatrzymuje okno strumienia, a potem okno połączenia.
        upload(s, 10);
        s.send(kind::WINDOW, 0, id, &300_000u32.to_be_bytes());
        upload(s, 65_525);
        s.send(kind::WINDOW, 0, 0, &300_000u32.to_be_bytes());
        upload(s, 134_465);
        // Teraz w drugą stronę: 40 MB, ale nigdy więcej, niż pozwala klient.
        s.head(id, 0, &[(":status", "200")]);
        let (mut stream, mut whole) = (STREAM_WINDOW, WINDOW);
        let mut left = 40 << 20;
        while left > 0 {
            while stream < MAX_FRAME || whole < MAX_FRAME {
                let f = s.wait(kind::WINDOW).unwrap();
                *(if f.2 == 0 { &mut whole } else { &mut stream }) += number(&f.3) as usize;
            }
            left -= MAX_FRAME;
            (stream, whole) = (stream - MAX_FRAME, whole - MAX_FRAME);
            s.send(kind::DATA, if left == 0 { END_STREAM } else { 0 }, id, &[7; MAX_FRAME]);
        }
    });
    let client = client();
    assert_eq!(text(client.get(&url(port, "/"))), "ok");
    let r = client.send(post(port, &"x".repeat(200_000)), &Cancel::default()).unwrap();
    assert!(r.body.len() == 40 << 20 && r.body.iter().all(|b| *b == 7));
}

#[test]
fn zapis_prosto_do_celu() {
    let (port, _seen) = logged(|_, s, id, path| {
        s.head(id, 0, &[(":status", "200"), ("content-length", if path == "/zle" { "5" } else { "41943040" })]);
        if path == "/zle" {
            s.send(kind::DATA, END_STREAM, id, b"abc");
            return true;
        }
        let (mut left, mut window) = (40 << 20, STREAM_WINDOW);
        while left > 0 {
            while window < MAX_FRAME {
                let f = s.wait(kind::WINDOW).unwrap();
                window += if f.2 == id { number(&f.3) as usize } else { 0 };
            }
            left -= MAX_FRAME;
            window -= MAX_FRAME;
            s.send(kind::DATA, if left == 0 { END_STREAM } else { 0 }, id, &[7; MAX_FRAME]);
        }
        true
    });
    let c = client();
    let (tx, rx) = channel();
    struct Count(std::sync::mpsc::Sender<usize>);
    impl Write for Count {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            assert!(b.iter().all(|b| *b == 7 || b.is_ascii_lowercase()));
            self.0.send(b.len()).unwrap();
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let save = |path: &str| c.save(url(port, path).into(), &Cancel::default(), &mut |_, _, _| Some(Sink::File(Box::new(Count(tx.clone())))));
    assert!(save("/duze").unwrap().body.is_empty());
    assert_eq!(rx.try_iter().sum::<usize>(), 40 << 20);
    assert!(save("/zle").is_err());
    // Połączenie działa dalej, a wybór pamięci daje zwykłą odpowiedź.
    assert_eq!(c.get(&url(port, "/duze")).unwrap().body.len(), 40 << 20);
}

/// A film may take minutes to come. Its first bytes are wanted at once, not when all of it is here.
#[test]
fn content_goes_out_as_it_comes() {
    let (got, first) = channel();
    let first = Mutex::new(first);
    let port = serve(move |_, s| {
        let (id, ..) = s.request().unwrap();
        s.head(id, 0, &[(":status", "200"), ("content-length", "6")]);
        s.send(kind::DATA, 0, id, b"abc");
        // The rest only after the first part has arrived.
        first.lock().unwrap().recv_timeout(Duration::from_secs(5)).expect("nothing came before the end");
        s.send(kind::DATA, END_STREAM, id, b"def");
    });
    struct Tell(std::sync::mpsc::Sender<()>);
    impl Write for Tell {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            _ = self.0.send(());
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let r = client().save(url(port, "/").into(), &Cancel::default(), &mut |_, _, _| Some(Sink::File(Box::new(Tell(got.clone())))));
    assert!(r.unwrap().body.is_empty());
}

#[test]
fn ponawianie() {
    // Serwer odmawia pierwszego żądania, a potem kończy połączenie przed drugim. Oba są bezpieczne do ponowienia.
    let (port, log) = logged(|i, s, id, path| {
        match (path, i) {
            ("/p", 0) if id == 1 => s.send(kind::RESET, 0, id, &code::REFUSED.to_be_bytes()),
            ("/p", 0) => s.send(kind::GOAWAY, 0, 0, &[0, 0, 0, 1, 0, 0, 0, 0]),
            _ => s.answer(id, &[], "ok"),
        }
        true
    });
    assert_eq!(text(client().send(post(port, "a"), &Cancel::default())), "ok");
    assert_eq!(log.try_iter().collect::<Vec<_>>(), ["0POST /p", "0POST /p", "1POST /p"]);

    // Zerwane połączenie: odczyt idzie jeszcze raz, POST nigdy.
    let (port, log) = logged(|i, s, id, path| {
        if path == "/start" || i > 0 {
            s.answer(id, &[], "ok");
        }
        path == "/start" || i > 0
    });
    let c = client();
    assert_eq!(text(c.get(&url(port, "/start"))), "ok");
    assert_eq!(text(c.get(&url(port, "/b"))), "ok");
    assert_eq!(log.try_iter().collect::<Vec<_>>(), ["0GET /start", "0GET /b", "1GET /b"]);
    let (port, log) = logged(|_, s, id, path| {
        if path == "/start" {
            s.answer(id, &[], "ok");
        }
        path == "/start"
    });
    let c = client();
    assert_eq!(text(c.get(&url(port, "/start"))), "ok");
    assert!(c.send(post(port, "a"), &Cancel::default()).is_err());
    assert_eq!(log.try_iter().collect::<Vec<_>>(), ["0GET /start", "0POST /p"]);

    // Inne przerwanie strumienia nie mówi, czy POST zadziałał. Odmowa bez końca też musi się skończyć.
    for (code, tries) in [(code::CANCEL, 1), (code::USE_HTTP1, 1), (code::REFUSED, 3)] {
        let (port, log) = logged(move |_, s, id, _| {
            s.send(kind::RESET, 0, id, &code.to_be_bytes());
            true
        });
        assert!(client().send(post(port, "a"), &Cancel::default()).is_err());
        assert_eq!(log.try_iter().count(), tries);
    }
}

#[test]
fn powrot_do_http1() {
    let answer = |s: &mut Server, body: &str| {
        let mut r = io::BufReader::new(&mut s.io);
        let mut text = String::new();
        while !text.ends_with("\r\n\r\n") {
            if io::BufRead::read_line(&mut r, &mut text).unwrap_or(0) == 0 {
                return false;
            }
        }
        assert!(text.starts_with("GET / HTTP/1.1\r\n") && !text.to_ascii_lowercase().contains("priority"));
        s.io.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
        true
    };
    // Serwer bez HTTP/2 obsługuje oba żądania na jednym połączeniu.
    for alpn in [&[][..], &[&b"http/1.1"[..]]] {
        let port = serve_as(alpn, move |i, mut s| while answer(&mut s, &i.to_string()) {});
        let c = client();
        assert_eq!([text(c.get(&url(port, "/"))), text(c.get(&url(port, "/")))], ["0", "0"]);
    }
    // Serwer HTTP/2, który dla tej strony żąda HTTP/1.1.
    let port = serve_as(&[b"h2", b"http/1.1"], move |i, mut s| {
        let mut start = [0; 3];
        if i > 0 {
            while answer(&mut s, "stare") {}
            return;
        }
        s.io.read_exact(&mut start).unwrap();
        assert_eq!(&start, b"PRI");
        s.io.read_exact(&mut [0; PREFACE.len() - 3]).unwrap();
        s.send(kind::SETTINGS, 0, 0, &[]);
        let (id, ..) = s.request().unwrap();
        s.send(kind::RESET, 0, id, &code::USE_HTTP1.to_be_bytes());
        while s.next().is_some() {}
    });
    let c = client();
    assert_eq!([text(c.get(&url(port, "/"))), text(c.get(&url(port, "/")))], ["stare", "stare"]);
}

#[test]
fn pilne_przed_obrazami() {
    // Serwer przyjmuje jedno żądanie naraz. Gdy zwolni się miejsce, styl wyprzedza czekające wcześniej obrazy.
    let (go, gate) = channel::<()>();
    let gate = Mutex::new(gate);
    let (tx, log) = channel();
    let port = serve_with(&[0, 3, 0, 0, 0, 1], move |_, s| {
        while let Some((id, fields, _)) = s.request() {
            let path = find(&fields, ":path").unwrap().to_owned();
            tx.send(path.clone()).unwrap();
            if path == "/pierwszy" {
                gate.lock().unwrap().recv().unwrap();
            }
            s.answer(id, &[], "ok");
        }
    });
    let c = client();
    assert_eq!(text(c.get(&url(port, "/start"))), "ok");
    std::thread::scope(|t| {
        let get = |path: &'static str, rank: Rank| {
            let c = &c;
            t.spawn(move || c.send(Request { rank, ..Request::part(url(port, path), &url(port, "/")) }, &Cancel::default()).unwrap());
            std::thread::sleep(Duration::from_millis(100));
        };
        get("/pierwszy", Rank::Late);
        get("/obraz", Rank::Late);
        get("/obraz", Rank::Late);
        get("/styl", Rank::Now);
        go.send(()).unwrap();
    });
    assert_eq!(log.try_iter().collect::<Vec<_>>(), ["/start", "/pierwszy", "/styl", "/obraz", "/obraz"]);
}

/// Każda z tych odpowiedzi ma dać błąd, a nie panikę ani zawieszenie. Drugi element to kod, z którym klient
/// zamyka połączenie, albo brak, gdy psuje się tylko jeden strumień.
#[test]
fn zle_ramki() {
    const HEAD: &[u8] = &[0x88];
    let frames = |list: &[(u8, u8, u32, &[u8])]| {
        let mut out = Vec::new();
        list.iter().for_each(|f| frame(&mut out, f.0, f.1, f.2, f.3));
        out
    };
    let head = (kind::HEADERS, END_HEADERS, 1, HEAD);
    let field = |name: &str, value: &str| Encoder::default().encode([(":status", "200"), (name, value)]);
    let (upper, colon, line) = (field("Xa", "b"), field(":x", "b"), field("a", "b\nc"));
    let length = field("content-length", "5");
    let mut huge = frames(&[head]);
    huge.extend([1, 0, 0, 0, 0, 0, 0, 0, 1]);
    let big = vec![0; MAX_FRAME];
    let mut cases: Vec<(Vec<u8>, Option<u32>)> = vec![
        (huge, Some(code::SIZE)),
        (frames(&[(kind::HEADERS, END_HEADERS, 0, HEAD)]), Some(code::PROTOCOL)),
        (frames(&[(kind::HEADERS, END_HEADERS, 2, HEAD)]), Some(code::PROTOCOL)),
        (frames(&[(kind::HEADERS, END_HEADERS, 3, HEAD)]), Some(code::PROTOCOL)),
        (frames(&[(kind::HEADERS, END_HEADERS | WITH_PRIORITY, 1, HEAD)]), Some(code::SIZE)),
        (frames(&[(kind::HEADERS, 0, 1, HEAD), (kind::PING, 0, 0, &[0; 8])]), Some(code::PROTOCOL)),
        (frames(&[(kind::HEADERS, 0, 1, HEAD), (kind::CONTINUATION, 0, 3, HEAD)]), Some(code::PROTOCOL)),
        (frames(&[(kind::CONTINUATION, END_HEADERS, 1, HEAD)]), Some(code::PROTOCOL)),
        (frames(&[(kind::HEADERS, END_HEADERS, 1, &[0xFF; 9])]), Some(code::COMPRESSION)),
        (frames(&[head, (kind::DATA, PADDED, 1, &[9, 0, 0])]), Some(code::PROTOCOL)),
        (frames(&[head, (kind::DATA, PADDED, 1, &[])]), Some(code::SIZE)),
        (frames(&[head, (kind::DATA, 0, 0, b"a")]), Some(code::PROTOCOL)),
        (frames(&[(kind::PUSH, END_HEADERS, 1, &[0, 0, 0, 2, 0x82])]), Some(code::PROTOCOL)),
        (frames(&[(kind::SETTINGS, 0, 0, &[0; 5])]), Some(code::SIZE)),
        (frames(&[(kind::SETTINGS, ACK, 0, &[0; 6])]), Some(code::SIZE)),
        (frames(&[(kind::SETTINGS, 0, 1, &[])]), Some(code::PROTOCOL)),
        (frames(&[(kind::SETTINGS, 0, 0, &[0, 2, 0, 0, 0, 1])]), Some(code::PROTOCOL)),
        (frames(&[(kind::SETTINGS, 0, 0, &[0, 4, 0x80, 0, 0, 0])]), Some(code::FLOW)),
        (frames(&[(kind::SETTINGS, 0, 0, &[0, 5, 0, 0, 0, 1])]), Some(code::PROTOCOL)),
        (frames(&[(kind::PING, 0, 0, &[0; 7])]), Some(code::SIZE)),
        (frames(&[(kind::GOAWAY, 0, 0, &[0; 7])]), Some(code::SIZE)),
        (frames(&[(kind::RESET, 0, 1, &[0; 3])]), Some(code::SIZE)),
        (frames(&[(kind::RESET, 0, 9, &[0; 4])]), Some(code::PROTOCOL)),
        (frames(&[(kind::WINDOW, 0, 0, &[0; 4])]), Some(code::FLOW)),
        (frames(&[(kind::WINDOW, 0, 0, &[0x7F, 0xFF, 0xFF, 0xFF])]), Some(code::FLOW)),
        // Zalew: puste kawałki nagłówków, a potem nagłówki bez końca. Limit przekracza dopiero ostatnia ramka,
        // bo po zamknięciu z nieodczytanymi danymi system wysyła RST, które kasuje GOAWAY.
        (frames(&[&[(kind::HEADERS, 0, 1, HEAD)][..], &vec![(kind::CONTINUATION, 0, 1, &[][..]); MAX_FLOOD]].concat()), Some(code::FLOOD)),
        (frames(&[&[(kind::HEADERS, 0, 1, HEAD)][..], &[(kind::CONTINUATION, 0, 1, &big[..]); 16]].concat()), Some(code::FLOOD)),
        // Błędy jednego strumienia.
        (frames(&[(kind::WINDOW, 0, 1, &[0; 4])]), None),
        (frames(&[(kind::DATA, END_STREAM, 1, b"a")]), None),
        (frames(&[(kind::HEADERS, END_HEADERS | END_STREAM, 1, &upper)]), None),
        (frames(&[(kind::HEADERS, END_HEADERS | END_STREAM, 1, &colon)]), None),
        (frames(&[(kind::HEADERS, END_HEADERS | END_STREAM, 1, &line)]), None),
        (frames(&[(kind::HEADERS, END_HEADERS | END_STREAM, 1, &[0x82])]), None),
        (frames(&[(kind::HEADERS, END_HEADERS | END_STREAM, 1, &[])]), None),
        (frames(&[(kind::HEADERS, END_HEADERS, 1, &length), (kind::DATA, END_STREAM, 1, b"abc")]), None),
        (frames(&[head, head]), None),
    ];
    // Zerwanie w środku treści.
    cases.push((frames(&[head, (kind::GOAWAY, 0, 0, &[0, 0, 0, 1, 0, 0, 0, 0]), (kind::RESET, 0, 1, &[0; 4])]), None));
    let count = cases.len();
    let (tx, rx) = channel();
    let port = serve(move |_, s| {
        let (id, fields, _) = s.request().unwrap();
        assert_eq!(id, 1);
        let case: usize = find(&fields, ":path").unwrap()[1..].parse().unwrap();
        s.io.write_all(&cases[case].0).unwrap();
        s.io.flush().unwrap();
        let mut found = None;
        while let Some(f) = s.next() {
            if f.0 == kind::GOAWAY {
                found = Some(number(&f.3[4..])).filter(|c| *c != code::NONE);
            }
        }
        tx.send((case, found, cases[case].1)).unwrap();
    });
    std::thread::scope(|t| {
        for i in 0..count {
            t.spawn(move || {
                let start = Instant::now();
                assert!(client().get(&url(port, &format!("/{i}"))).is_err(), "przypadek {i}");
                assert!(start.elapsed() < Duration::from_secs(10), "przypadek {i}");
            });
        }
    });
    for (case, found, want) in rx.iter().take(count) {
        assert_eq!(found, want, "przypadek {case}");
    }
}

/// Połączenie, które umarło bez śladu, ma szybko ustąpić nowemu, a wolny serwer ma dostać czas.
#[test]
fn polaczenie_po_przerwie() {
    let (tx, rx) = channel();
    let port = serve(move |i, s| {
        while let Some((id, fields, _)) = s.request() {
            let path = find(&fields, ":path").unwrap();
            tx.send(format!("{i}{path}")).unwrap();
            if path == "/a" {
                s.send(kind::PING, 0, 0, b"abcdefgh");
                let pong = s.wait(kind::PING).unwrap();
                assert!(pong.1 == ACK && pong.3 == b"abcdefgh");
            }
            if path == "/wolna" {
                // Odpowiada na ping, a na żądanie dopiero po dłuższej chwili.
                let ping = s.wait(kind::PING).unwrap();
                s.send(kind::PING, ACK, 0, &ping.3);
                std::thread::sleep(ALIVE * 2);
            }
            if path != "/martwa" || i > 0 {
                s.answer(id, &[], "ok");
            }
        }
    });
    let c = client();
    let age = || {
        let line = c.shared(&url(port, "/")).unwrap();
        line.lock().heard = Moment::ago(DOUBT);
        line
    };
    assert_eq!(text(c.get(&url(port, "/a"))), "ok");
    let old = age();
    assert!(old.accepts(true) && !old.accepts(false));
    assert_eq!(text(c.get(&url(port, "/wolna"))), "ok");
    age();
    let start = Instant::now();
    assert_eq!(text(c.get(&url(port, "/martwa"))), "ok");
    assert!(start.elapsed() < ALIVE * 10);
    assert!(old.lock().dead.is_some());
    // POST po przerwie od razu dostaje nowe połączenie.
    age();
    assert_eq!(text(c.send(post(port, "a"), &Cancel::default())), "ok");
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["0/a", "0/wolna", "0/martwa", "1/martwa", "2/p"]);
}

/// Przerywa po odebraniu przez serwer `seen` i zwraca, ile minęło do końca wszystkich żądań.
fn cancelling(cancel: &Cancel, seen: &Receiver<String>, count: usize, send: &(dyn Fn(usize) -> io::Result<Response> + Sync), n: usize) -> Duration {
    std::thread::scope(|t| {
        let all: Vec<_> = (0..n).map(|i| t.spawn(move || assert!(send(i).is_err()))).collect();
        (0..count).for_each(|_| drop(seen.recv().unwrap()));
        std::thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        cancel.cancel();
        all.into_iter().for_each(|t| t.join().unwrap());
        start.elapsed()
    })
}

#[test]
fn przerwanie_konczy_tylko_wlasne_strumienie() {
    let (tx, resets) = channel();
    let (go, seen) = channel();
    // Miejsce jest na trzy żądania, więc czwarte czeka. Serwer zaczyna odpowiedzi i milknie.
    let port = serve_with(&[0, 3, 0, 0, 0, 3], move |i, s| {
        let (first, ..) = s.request().unwrap();
        s.answer(first, &[], "ok");
        let mut open = Vec::new();
        for _ in 0..3 {
            // Bez czekania na treść, bo przed nią mogą przyjść nagłówki innego żądania.
            let (_, _, id, block) = s.wait(kind::HEADERS).unwrap();
            let fields = s.decoder.decode(&block, 1 << 20).unwrap();
            s.head(id, 0, &[(":status", "200")]);
            s.send(kind::DATA, 0, id, b"poczatek");
            let path = find(&fields, ":path").unwrap().to_owned();
            open.push((id, path.clone()));
            go.send(path).unwrap();
        }
        for _ in 0..2 {
            let f = s.wait(kind::RESET).unwrap();
            tx.send((f.2, f.3)).unwrap();
        }
        // Dane, które były już w drodze, nikomu nie szkodzą.
        open.iter().for_each(|(id, _)| s.send(kind::DATA, END_STREAM, *id, b" i koniec"));
        while let Some((id, fields, _)) = s.request() {
            assert_eq!(find(&fields, ":path"), Some("/potem"), "przerwanego żądania nie wolno ponowić");
            s.answer(id, &[], &format!("{i}"));
        }
    });
    let (client, cancel) = (client(), Cancel::default());
    assert_eq!(text(client.get(&url(port, "/"))), "ok");
    std::thread::scope(|t| {
        let other = t.spawn(|| text(client.get(&url(port, "/inna-karta"))));
        while client.shared(&url(port, "/")).unwrap().lock().streams.is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let send = |i: usize| client.send(if i == 0 { post(port, "a") } else { url(port, "/obraz").into() }, &cancel);
        assert!(cancelling(&cancel, &seen, 3, &send, 3) < Duration::from_secs(2));
        assert!(send(0).is_err(), "po przerwaniu nic już nie wychodzi");
        assert_eq!(other.join().unwrap(), "poczatek i koniec");
    });
    for _ in 0..2 {
        assert_eq!(resets.recv().unwrap().1, code::CANCEL.to_be_bytes());
    }
    assert_eq!(text(client.get(&url(port, "/potem"))), "0", "połączenie działa dalej");
}

#[test]
fn przerwanie_http1() {
    let (tx, seen) = channel();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let all = log.clone();
    spawn(move || {
        for sock in l.incoming().flatten() {
            let (tx, all) = (tx.clone(), all.clone());
            spawn(move || {
                let mut r = io::BufReader::new(sock);
                loop {
                    let mut head = String::new();
                    while !head.ends_with("\r\n\r\n") {
                        if io::BufRead::read_line(&mut r, &mut head).unwrap_or(0) == 0 {
                            return;
                        }
                    }
                    let path = head.split(' ').nth(1).unwrap().to_owned();
                    all.lock().unwrap().push(path.clone());
                    // Bez podanej długości zamknięcie gniazda wygląda jak koniec treści.
                    let answer: &[u8] = if path == "/ok" { b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok" } else { b"HTTP/1.1 200 OK\r\nCache-Control: max-age=60\r\n\r\nurwane" };
                    let _ = r.get_mut().write_all(answer);
                    let _ = tx.send(path);
                }
            });
        }
    });
    let to = |path: &str| Url::parse(&format!("http://127.0.0.1:{port}{path}")).unwrap();
    let (client, cancel) = (Client::default(), Cancel::default());
    // Zwolnione połączenie, na którym przerwanego odczytu też nie wolno powtórzyć.
    assert_eq!(text(client.get(&to("/ok"))), "ok");
    seen.recv().unwrap();
    // Osiem żądań: sześć trwa, a dwa czekają na wolne połączenie.
    let send = |i: usize| client.send(if i == 0 { Request::post(to("/post"), "text/plain", b"a".to_vec()) } else { to("/obraz").into() }, &cancel);
    assert!(cancelling(&cancel, &seen, 6, &send, 8) < Duration::from_secs(2));
    assert_eq!(text(client.get(&to("/ok"))), "ok");
    let log = log.lock().unwrap();
    assert_eq!(log.len(), 8, "{log:?}");
    assert!(log.iter().filter(|p| *p == "/post").count() <= 1);
}

fn state() -> State {
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
    State::new(rustls::ClientConnection::new(Arc::new(config), "a.pl".try_into().unwrap()).unwrap())
}

fn open(s: &mut State, id: u32, budget: &Arc<Budget>) {
    let stream = Stream { share: budget.share(false), ready: Arc::default(), head: None, body: vec![], got: 0, taken: false, end: None, send: 0, unread: 0, head_only: false, progress: Instant::now() };
    s.streams.insert(id, stream);
    s.next = id + 2;
}

#[test]
fn limity_pamieci() {
    let settings = |s: &mut State| s.frame(kind::SETTINGS, 0, 0, &[]).unwrap();
    // Zbyt długa treść przerywa tylko swój strumień, a wspólny limit działa dla wielu naraz.
    let budget = Arc::default();
    let mut s = state();
    settings(&mut s);
    for id in [1, 3, 5] {
        open(&mut s, id, &budget);
        s.frame(kind::HEADERS, END_HEADERS, id, &[0x88]).unwrap();
    }
    let part = vec![0; MAX_FRAME];
    let full = MAX_BODY as usize / MAX_FRAME;
    for id in [1, 3, 5] {
        for _ in 0..full {
            s.frame(kind::DATA, 0, id, &part).unwrap();
            s.out.clear();
        }
    }
    let end = |s: &State, id: u32| s.streams[&id].end.is_some();
    let size = |s: &State| s.streams.values().map(|s| s.body.len()).sum::<usize>();
    assert_eq!((end(&s, 1), end(&s, 3), end(&s, 5)), (false, false, true));
    assert!(size(&s) <= LIMIT + 3 * FREE);
    s.frame(kind::DATA, 0, 1, &part).unwrap();
    assert!(end(&s, 1) && s.streams[&1].body.len() == MAX_BODY as usize);
    // Potwierdzenia pingów nie mogą rosnąć bez końca, gdy serwer ich nie odbiera.
    let flood = (0..MAX_FLOOD * 2).map(|_| s.frame(kind::PING, 0, 0, &[0; 8])).find_map(Result::err);
    assert_eq!(flood.unwrap().0, code::FLOOD);
}

#[test]
fn losowe_ramki() {
    let mut seed = 88172645463325252u64;
    let mut random = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let budget = Arc::default();
    for _ in 0..3000 {
        let mut s = state();
        let mut data = Vec::new();
        frame(&mut data, kind::SETTINGS, 0, 0, &[]);
        open(&mut s, 1, &budget);
        open(&mut s, 3, &budget);
        for _ in 0..random(30) {
            let payload: Vec<u8> = match random(3) {
                0 => vec![0x88],
                1 => (0..random(6) * 2).map(|_| 0).collect(),
                _ => (0..random(40)).map(|_| random(256) as u8).collect(),
            };
            frame(&mut data, random(11) as u8, random(256) as u8, random(5) as u32, &payload);
        }
        if random(4) == 0 {
            let at = random(data.len() as u64) as usize;
            data[at] = random(256) as u8;
        }
        // Dane przychodzą w kawałkach o dowolnej długości.
        let mut pending = Vec::new();
        for part in data.chunks(1 + random(60) as usize) {
            pending.extend(part);
            if s.receive(&mut pending).is_err() {
                break;
            }
        }
    }
}

/// Takes a response part by part, and tells when each came.
struct Tell(std::sync::mpsc::Sender<Vec<u8>>);

impl Write for Tell {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        _ = self.0.send(b.to_vec());
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn stream(client: &Client, url: Url) -> (std::sync::mpsc::Receiver<Vec<u8>>, impl FnOnce() -> io::Result<Response>) {
    let (tx, rx) = channel();
    (rx, move || client.save(url.into(), &Cancel::default(), &mut |_, _, _| Some(Sink::Page(Box::new(Tell(tx.clone()))))))
}

#[test]
fn silence_after_the_head() {
    let port = serve(|_, s| {
        while let Some((id, fields, _)) = s.request() {
            if find(&fields, ":path") == Some("/never") {
                continue;
            }
            s.head(id, 0, &[(":status", "200")]);
            s.send(kind::DATA, 0, id, b"one");
            std::thread::sleep(HEAD + Duration::from_millis(1500));
            s.send(kind::DATA, END_STREAM, id, b"two");
        }
    });
    let client = client();
    let (parts, run) = stream(&client, url(port, "/"));
    run().unwrap();
    assert_eq!(parts.try_iter().collect::<Vec<_>>().concat(), b"onetwo");
    // The head itself has a limit.
    assert_eq!(client.get(&url(port, "/never")).map(drop).unwrap_err().kind(), ErrorKind::TimedOut);
}

/// Run it alone where the network may be cut: `unshare -rn sh -c 'ip link set lo up; BINARY --ignored a_network_that_is_gone'`.
#[test]
#[ignore]
fn a_network_that_is_gone() {
    let port = serve(|_, s| {
        while let Some((id, ..)) = s.request() {
            s.head(id, 0, &[(":status", "200")]);
            s.send(kind::DATA, 0, id, b"one");
        }
    });
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let old = Url::parse(&format!("http://{}/", l.local_addr().unwrap())).unwrap();
    spawn(move || {
        let mut s = l.accept().unwrap().0;
        _ = s.read(&mut [0; 4096]);
        s.write_all(b"HTTP/1.1 200 OK\r\n\r\none").unwrap();
        std::thread::sleep(Duration::from_secs(1000));
    });
    let client = client();
    std::thread::scope(|t| {
        let all = [("HTTP/2", url(port, "/")), ("HTTP/1.1", old)].map(|(name, url)| {
            let (parts, run) = stream(&client, url);
            let run = t.spawn(run);
            assert_eq!(parts.recv().unwrap(), b"one");
            (name, run)
        });
        assert!(std::process::Command::new("ip").args(["link", "set", "lo", "down"]).status().unwrap().success());
        let start = Instant::now();
        for (name, run) in all {
            // An answer without a length ends with its connection, so here only the time counts.
            _ = run.join().unwrap();
            println!("{name}: noticed after {:?}", start.elapsed());
            assert!(start.elapsed() < Duration::from_secs(90), "{name}");
        }
    });
}
