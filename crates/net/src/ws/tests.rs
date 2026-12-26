use super::*;
use crate::{Url, http::Sink};
use std::{
    net::TcpListener,
    sync::{Arc, mpsc::channel},
    thread::{sleep, spawn},
    time::Instant,
};

fn server_frame(first: u8, data: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    if data.len() < 126 {
        out.push(data.len() as u8);
    } else {
        out.push(126);
        out.extend((data.len() as u16).to_be_bytes());
    }
    out.extend(data);
    out
}

/// A frame of the client, unmasked.
fn client_frame(s: &mut impl Read) -> Option<(u8, Vec<u8>)> {
    let mut take = |n: usize| {
        let mut b = vec![0; n];
        s.read_exact(&mut b).ok().map(|_| b)
    };
    let h = take(2)?;
    assert!(h[1] & 0x80 != 0, "a client has to mask");
    let n = match h[1] & 127 {
        126 => take(2)?.iter().fold(0, |n, b| n << 8 | *b as usize),
        127 => take(8)?.iter().fold(0, |n, b| n << 8 | *b as usize),
        n => n as usize,
    };
    let mask = take(4)?;
    let data = take(n)?.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]).collect();
    Some((h[0], data))
}

/// A server for one connection. `run` gets it after the greeting, and the test gets the head of the request.
fn serve(more: &'static str, run: impl FnOnce(TcpStream) + Send + 'static) -> (Url, std::sync::mpsc::Receiver<String>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://127.0.0.1:{}/chat", l.local_addr().unwrap().port())).unwrap();
    let (tx, rx) = channel();
    spawn(move || {
        let mut s = l.accept().unwrap().0;
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            s.read_exact(&mut b).unwrap();
            head.push(b[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let key = head.lines().find_map(|l| l.strip_prefix("Sec-WebSocket-Key: ")).unwrap();
        // The first message comes together with the answer when `more` ends with it.
        let (more, first) = more.split_once("\r\n\r\n").unwrap_or((more, ""));
        let more = more.trim_end();
        let more = if more.is_empty() { String::new() } else { format!("{more}\r\n") };
        write!(s, "HTTP/1.1 101 Switching\r\nUpgrade: WebSocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Accept: {}\r\n{more}\r\n{first}", proof(key)).unwrap();
        tx.send(head).unwrap();
        run(s);
    });
    (url, rx)
}

/// Listens to the end and gives everything that came.
fn listen(client: &Client, url: Url, protocols: &[&str], outbox: &Outbox, mut hear: impl FnMut(&News)) -> Vec<News> {
    let page = Url::parse("http://127.0.0.1/page").unwrap();
    let protocols: Vec<String> = protocols.iter().map(|p| p.to_string()).collect();
    let mut all = Vec::new();
    client.converse(Request::part(url, &page), &protocols, outbox, &Cancel::default(), &mut |n| {
        hear(&n);
        all.push(n);
        true
    });
    all
}

fn lost() -> News {
    News::Closed { code: 1006, reason: String::new(), clean: false }
}

#[test]
fn numbers_from_the_specification() {
    assert_eq!(proof("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    assert_eq!([&b"a"[..], b"ab", b"abc"].map(encode64), ["YQ==", "YWI=", "YWJj"]);
}

#[test]
fn a_conversation() {
    let (url, head) = serve("Sec-WebSocket-Protocol: chat\r\nSet-Cookie: seen=1\r\n", |mut s| {
        // A message in parts, a question in the middle of it, and all of that in pieces of one byte.
        let all = [server_frame(1, "zaż".as_bytes()), server_frame(0x89, b"there?"), server_frame(0x80, "ółć".as_bytes()), server_frame(0x82, &[7; 300])].concat();
        for b in all {
            s.write_all(&[b]).unwrap();
        }
        assert_eq!(client_frame(&mut s).unwrap(), (0x8A, b"there?".to_vec()));
        assert_eq!(client_frame(&mut s).unwrap(), (0x81, b"hello".to_vec()));
        let (kind, data) = client_frame(&mut s).unwrap();
        assert!(kind == 0x82 && data.len() == 70_000 && data.iter().enumerate().all(|(i, b)| *b == i as u8));
        assert_eq!(client_frame(&mut s).unwrap(), (0x88, [&3000u16.to_be_bytes()[..], b"enough"].concat()));
        s.write_all(&server_frame(0x88, &[&3001u16.to_be_bytes()[..], b"bye"].concat())).unwrap();
        // The server closes first.
        drop(s);
    });
    let (client, outbox) = (Client::default(), Outbox::default());
    client.set_cookie(&url, "who=me");
    let news = listen(&client, url.clone(), &["other", "chat"], &outbox, |n| {
        if let News::Binary(_) = n {
            assert!(outbox.text("hello") && outbox.binary(&(0..70_000).map(|i| i as u8).collect::<Vec<_>>()));
            outbox.close(Some(3000), "enough");
            assert!(outbox.text("too late"));
        }
    });
    assert_eq!(news[..3], [News::Open { protocol: "chat".into() }, News::Text("zażółć".into()), News::Binary(vec![7; 300])]);
    assert_eq!(news[3..], [News::Closed { code: 3001, reason: "bye".into(), clean: true }]);
    assert_eq!(outbox.size(), 0);
    let head = head.recv().unwrap();
    assert!(head.contains("Origin: http://127.0.0.1\r\n") && head.contains("Cookie: who=me\r\n") && head.contains("Sec-WebSocket-Protocol: other, chat\r\n"), "{head}");
    assert!(client.cookies(&url).contains("seen=1"));
}

#[test]
fn a_message_together_with_the_greeting() {
    let (url, _head) = serve("X: y\r\n\r\n\u{1}\u{1}a", |mut s| s.write_all(&server_frame(0x80, b"b")).unwrap());
    assert_eq!(listen(&Client::default(), url, &[], &Outbox::default(), |_| {})[1], News::Text("ab".into()));
}

#[test]
fn servers_that_break_the_rules() {
    for (what, frame, code) in [
        ("masked", vec![0x81, 0x80, 0, 0, 0, 0], 1002),
        ("reserved bit", server_frame(0xC1, b"x"), 1002),
        ("unknown kind", server_frame(0x83, b"x"), 1002),
        ("question in parts", server_frame(0x09, b"x"), 1002),
        ("continuation of nothing", server_frame(0x80, b"x"), 1002),
        ("message in a message", [server_frame(1, b"x"), server_frame(0x81, b"y")].concat(), 1002),
        ("text that is not UTF-8", server_frame(0x81, &[0xFF]), 1007),
        ("code of goodbye", server_frame(0x88, &1005u16.to_be_bytes()), 1002),
        ("too long", vec![0x82, 127, 0, 0, 1, 0, 0, 0, 0, 0], 1009),
    ] {
        let (tx, rx) = channel();
        let (url, _head) = serve("", move |mut s| {
            s.write_all(&frame).unwrap();
            tx.send(client_frame(&mut s)).unwrap();
        });
        let news = listen(&Client::default(), url, &[], &Outbox::default(), |_| {});
        assert_eq!(news[1..], [lost()], "{what}");
        let (kind, data) = rx.recv().unwrap().unwrap();
        assert_eq!((kind, u16::from_be_bytes([data[0], data[1]])), (0x88, code), "{what}");
    }
    // A protocol that is not among those the page proposed.
    let (url, _head) = serve("Sec-WebSocket-Protocol: other\r\n", |_| {});
    assert_eq!(listen(&Client::default(), url, &["chat", "news"], &Outbox::default(), |_| {}), [lost()]);
    // Answers to the greeting that nobody asked for.
    for more in ["Sec-WebSocket-Protocol: chat\r\n", "Sec-WebSocket-Extensions: permessage-deflate\r\n"] {
        let (url, _head) = serve(more, |_| {});
        assert_eq!(listen(&Client::default(), url, &[], &Outbox::default(), |_| {}), [lost()], "{more}");
    }
    // Nobody is there, and a connection that ends without a goodbye.
    assert_eq!(listen(&Client::default(), Url::parse("http://127.0.0.1:1/").unwrap(), &[], &Outbox::default(), |_| {}), [lost()]);
    let (url, _head) = serve("", drop);
    assert_eq!(listen(&Client::default(), url, &[], &Outbox::default(), |_| {})[1..], [lost()]);
}

/// Longer than anything may take before the head.
const SILENCE: Duration = Duration::from_millis(4500);

#[test]
fn silence_breaks_nothing() {
    let socket = spawn(|| {
        let (url, _head) = serve("", |mut s| {
            sleep(SILENCE);
            s.write_all(&server_frame(0x81, b"still here")).unwrap();
        });
        assert_eq!(listen(&Client::default(), url, &[], &Outbox::default(), |_| {})[1], News::Text("still here".into()));
    });
    // An answer with a head, and one whose head never comes.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://127.0.0.1:{}/", l.local_addr().unwrap().port())).unwrap();
    spawn(move || {
        for (i, s) in l.incoming().enumerate() {
            let mut s = s.unwrap();
            spawn(move || {
                _ = s.read(&mut [0; 4096]);
                if i == 0 {
                    s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n").unwrap();
                    sleep(SILENCE);
                    s.write_all(b"2\r\ncd\r\n0\r\n\r\n").unwrap();
                }
                sleep(SILENCE * 3);
            });
        }
    });
    let client = Client::default();
    let text = Arc::<Mutex<Vec<u8>>>::default();
    struct To(Arc<Mutex<Vec<u8>>>);
    impl Write for To {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    client.save(url.clone().into(), &Cancel::default(), &mut |_, _, _| Some(Sink::Page(Box::new(To(text.clone()))))).unwrap();
    assert_eq!(*text.lock().unwrap(), b"abcd");
    let start = Instant::now();
    assert!(client.get(&Url { path: "/other".into(), ..url }).is_err());
    assert!(start.elapsed() >= HEAD && start.elapsed() < SILENCE * 3);
    socket.join().unwrap();
}

#[test]
fn a_page_that_leaves_ends_the_conversation() {
    let (url, _head) = serve("", |mut s| _ = s.read_to_end(&mut vec![]));
    let cancel = Arc::new(Cancel::default());
    let start = Instant::now();
    let page = url.clone();
    let mut last = None;
    let stop = cancel.clone();
    Client::default().converse(Request::part(url, &page), &[], &Outbox::default(), &cancel, &mut |n| {
        if let News::Open { .. } = n {
            let stop = stop.clone();
            spawn(move || {
                sleep(Duration::from_millis(100));
                stop.cancel();
            });
        }
        last = Some(n);
        true
    });
    assert_eq!(last, Some(lost()));
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
fn a_login_goes_with_sockets_of_its_own_pages_only() {
    for (own, page) in [(true, None), (false, Some("http://127.0.0.1/page")), (false, Some("https://strona.pl/"))] {
        let (url, head) = serve("", drop);
        let client = Client::default();
        client.sign_in(&url, "admin", "made up");
        let page = page.map_or_else(|| url.clone(), |p| Url::parse(p).unwrap());
        client.converse(Request::part(url, &page), &[], &Outbox::default(), &Cancel::default(), &mut |_| true);
        assert_eq!(head.recv().unwrap().contains("Authorization: Basic "), own, "{page:?}");
    }
}

/// The announced length and what came before it must not add up past the largest number.
#[test]
fn a_length_beyond_all_numbers() {
    let mut data = vec![0x02, 1, b'a', 0x80, 127];
    data.extend([0xFF; 8]);
    let mut r = Reader { data, ..Reader::default() };
    assert_eq!(r.next(), Err((1009, "a message is too long")));
}

/// Ten thousand pings that nobody can answer yet leave one answer waiting, to the last of them.
#[test]
fn a_flood_of_pings_waits_as_one() {
    let outbox = Outbox::default();
    outbox.text("before");
    (0..10_000u32).for_each(|n| _ = outbox.put(PONG, &n.to_be_bytes(), 0));
    let w = outbox.lock();
    assert_eq!((w.frames.len(), w.size), (2, 6));
    assert_eq!(client_frame(&mut &w.frames[1].0[..]), Some((0x80 | PONG, 9999u32.to_be_bytes().to_vec())));
}

/// However the bytes are cut, the same messages come out, and what is left in the buffer stays short.
#[test]
fn pieces_of_any_size() {
    let long = vec![7; 40_000];
    let mut wire = Vec::new();
    for n in 0..3000u32 {
        wire.extend(server_frame(0x82, &n.to_be_bytes()[..n as usize % 5]));
    }
    wire.extend([server_frame(0x02, &long), server_frame(0x89, b"?"), server_frame(0x80, &long), server_frame(0x81, b"end")].concat());
    let mut expected: Vec<(u8, Vec<u8>)> = (0..3000u32).map(|n| (BINARY, n.to_be_bytes()[..n as usize % 5].to_vec())).collect();
    expected.extend([(PING, b"?".to_vec()), (BINARY, vec![7; 80_000]), (TEXT, b"end".to_vec())]);
    for step in [1, 7, 4096, 32 << 10, wire.len()] {
        let (mut r, mut got) = (Reader::default(), Vec::new());
        for piece in wire.chunks(step) {
            r.data.extend(piece);
            while let Some(m) = r.next().unwrap() {
                got.push(m);
            }
            assert!(r.data.len() <= long.len() + 4 + step, "step {step}: {}", r.data.len());
        }
        assert!(got == expected, "step {step}");
    }
}
