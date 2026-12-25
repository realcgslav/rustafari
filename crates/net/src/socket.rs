//! WebSocket (RFC 6455): a line that stays open, on which a page and a server send each other messages.

use crate::{
    Cancel, Client, Request, crypto,
    http::{agent, encode64},
};
use std::{
    collections::VecDeque,
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{
        Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

/// What comes from the server.
#[derive(Debug, PartialEq)]
pub enum Heard {
    /// The line is open, with the protocol the server chose.
    Open(String),
    Text(String),
    Binary(Vec<u8>),
    /// The line is closed; the last thing that comes. `clean` means that both sides said goodbye.
    Closed { code: u16, reason: String, clean: bool },
}

/// The page's end of the line.
pub struct Socket(Sender<Out>);

/// What waits to be sent.
type Out = (u8, Vec<u8>);
/// The other end of `Socket`, for `Client::socket`.
pub struct Line(Sender<Out>, Receiver<Out>);

const MORE: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;
/// Not a frame: nothing more will be sent.
const END: u8 = 255;

/// The longest message we take.
const MAX: usize = 128 << 20;
/// How long the server may take to say goodbye.
const GOODBYE: Duration = Duration::from_secs(5);

impl Socket {
    pub fn new() -> (Socket, Line) {
        let (tx, rx) = channel();
        (Socket(tx.clone()), Line(tx, rx))
    }
    pub fn text(&self, s: String) {
        let _ = self.0.send((TEXT, s.into_bytes()));
    }
    pub fn binary(&self, data: Vec<u8>) {
        let _ = self.0.send((BINARY, data));
    }
    pub fn close(&self, code: Option<u16>, reason: &str) {
        let _ = self.0.send((CLOSE, goodbye(code, reason)));
    }
}

fn goodbye(code: Option<u16>, reason: &str) -> Vec<u8> {
    code.map_or(vec![], |c| [&c.to_be_bytes()[..], reason.as_bytes()].concat())
}

fn lost(text: &str) -> io::Error {
    io::Error::new(ErrorKind::ConnectionAborted, text)
}

/// A connection read by one thread and written by another.
struct Wire {
    sock: TcpStream,
    tls: Option<Mutex<rustls::ClientConnection>>,
}

impl Wire {
    fn put(&self, data: &[u8]) -> io::Result<()> {
        let Some(tls) = &self.tls else { return (&self.sock).write_all(data) };
        // The session keeps only so much unsent data, so a long message goes in parts.
        for part in data.chunks(16 << 10) {
            let mut sealed = Vec::new();
            let mut tls = tls.lock().unwrap();
            tls.writer().write_all(part)?;
            while tls.wants_write() {
                tls.write_tls(&mut sealed)?;
            }
            drop(tls);
            (&self.sock).write_all(&sealed)?;
        }
        Ok(())
    }

    /// Waits for data and adds it to `out`. The end of the connection is an error.
    fn take(&self, out: &mut Vec<u8>) -> io::Result<()> {
        let mut buf = [0; 16 << 10];
        let n = loop {
            match (&self.sock).read(&mut buf) {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                r => break r?,
            }
        };
        if n == 0 {
            return Err(lost("the server closed the connection"));
        }
        let Some(tls) = &self.tls else {
            out.extend(&buf[..n]);
            return Ok(());
        };
        let (mut tls, mut input) = (tls.lock().unwrap(), &buf[..n]);
        while !input.is_empty() {
            tls.read_tls(&mut input)?;
            tls.process_new_packets().map_err(io::Error::other)?;
            match tls.reader().read_to_end(out) {
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                r => return r.map(drop).and(Err(lost("the server closed the connection"))),
            }
        }
        Ok(())
    }

    /// Sends what the page and the reader order, until the end or until the server is late with its goodbye.
    fn write(&self, orders: Receiver<Out>) {
        let mut end = None::<Instant>;
        loop {
            let next = match end {
                None => orders.recv().ok(),
                Some(t) => orders.recv_timeout(t.saturating_duration_since(Instant::now())).ok(),
            };
            match next {
                None | Some((END, _)) => break,
                Some(_) if end.is_some() => {}
                Some((kind, data)) => {
                    if self.put(&frame(kind, &data)).is_err() {
                        break;
                    }
                    end = (kind == CLOSE).then(|| Instant::now() + GOODBYE);
                }
            }
        }
        let _ = self.sock.shutdown(Shutdown::Both);
    }
}

/// A whole message, covered with a mask as everything from a client.
fn frame(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut mask = [0; 4];
    crate::random(&mut mask);
    let mut out = vec![0x80 | kind];
    match data.len() {
        n @ 0..126 => out.push(0x80 | n as u8),
        n @ 126..=0xFFFF => {
            out.push(0x80 | 126);
            out.extend((n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend((n as u64).to_be_bytes());
        }
    }
    out.extend(mask);
    out.extend(data.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
    out
}

/// Why we hang up: a code for the server.
type Broken = u16;

/// Puts messages together from what has come.
#[derive(Default)]
struct Ear {
    input: Vec<u8>,
    message: Vec<u8>,
    /// The kind of the message being put together, 0 between messages.
    kind: u8,
}

impl Ear {
    /// The next whole message or control frame, if it is already here.
    fn next(&mut self) -> Result<Option<(u8, Vec<u8>)>, Broken> {
        loop {
            let Some((&[a, b], rest)) = self.input.split_first_chunk::<2>() else { return Ok(None) };
            let (last, kind, control) = (a & 0x80 != 0, a & 15, a & 8 != 0);
            // No extension was agreed on, and only clients cover their data.
            if a & 0x70 != 0 || b & 0x80 != 0 || control && (!last || b > 125) || !matches!(kind, MORE..=BINARY | CLOSE..=PONG) {
                return Err(1002);
            }
            if !control && (kind == MORE) == (self.kind == 0) {
                return Err(1002);
            }
            let (head, len) = match b {
                126 => (4, rest.first_chunk::<2>().map(|n| u16::from_be_bytes(*n) as u64)),
                127 => (10, rest.first_chunk::<8>().map(|n| u64::from_be_bytes(*n))),
                n => (2, Some(n as u64)),
            };
            let Some(len) = len else { return Ok(None) };
            if len.saturating_add(self.message.len() as u64) > MAX as u64 {
                return Err(1009);
            }
            let end = head + len as usize;
            let Some(data) = self.input.get(head..end) else { return Ok(None) };
            if control {
                let data = data.to_vec();
                self.input.drain(..end);
                return Ok(Some((kind, data)));
            }
            self.message.extend(data);
            self.input.drain(..end);
            if kind != MORE {
                self.kind = kind;
            }
            if last {
                return Ok(Some((std::mem::take(&mut self.kind), std::mem::take(&mut self.message))));
            }
        }
    }
}

impl Client {
    /// Opens a line and listens on it until it closes. `req` has an `http` or `https` address.
    /// `hear` gets everything that comes, and `Heard::Closed` at the end, also when nothing opened.
    pub fn socket(&self, req: &Request, protocols: &[String], cancel: &Cancel, Line(tx, orders): Line, hear: &mut dyn FnMut(Heard)) {
        let mut end = Heard::Closed { code: 1006, reason: String::new(), clean: false };
        if let Ok((wire, ear, protocol)) = self.shake(req, protocols, cancel)
            && let Ok(sock) = wire.sock.try_clone()
            && let Ok(_watch) = cancel.watch(move || _ = sock.shutdown(Shutdown::Both))
        {
            hear(Heard::Open(protocol));
            std::thread::scope(|s| {
                let wire = &wire;
                s.spawn(move || wire.write(orders));
                if let Some(e) = listen(wire, ear, &tx, hear) {
                    end = e;
                }
                let _ = tx.send((END, vec![]));
            });
        }
        hear(end);
    }

    /// Connects and asks the server to change from HTTP to messages.
    fn shake(&self, req: &Request, protocols: &[String], cancel: &Cancel) -> io::Result<(Wire, Ear, String)> {
        let (sock, tls) = self.dial(&req.url)?;
        let wire = Wire { sock, tls: tls.map(Mutex::new) };
        cancel.check()?;
        let mut key = [0; 16];
        crate::random(&mut key);
        let key = encode64(&key);
        let mut head = format!("GET {} HTTP/1.1\r\nHost: {}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n", req.url.path, req.url.authority());
        head += &format!("Origin: {}\r\nUser-Agent: {}\r\n", req.from.as_ref().map_or("null".into(), crate::http::sender), agent(&req.url.host));
        if let Some(c) = self.cookies_for(req) {
            head += &format!("Cookie: {c}\r\n");
        }
        if !protocols.is_empty() {
            head += &format!("Sec-WebSocket-Protocol: {}\r\n", protocols.join(", "));
        }
        wire.put((head + "\r\n").as_bytes())?;
        let mut input = Vec::new();
        let end = loop {
            wire.take(&mut input)?;
            if let Some(i) = input.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            if input.len() > 64 << 10 {
                return Err(lost("the answer is too long"));
            }
        };
        let (status, headers, _) = crate::http::read_head(&mut &input[..end])?;
        self.keep(req, &headers);
        let get = |n: &str| headers.iter().find(|h| h.0.eq_ignore_ascii_case(n)).map(|h| h.1.as_str());
        let accept = encode64(&crypto::sha("SHA-1", format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()).unwrap());
        let protocol = get("sec-websocket-protocol").unwrap_or_default().to_owned();
        let agreed = status == 101 && get("upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket")) && get("sec-websocket-accept") == Some(&accept);
        // The server may choose only from what we proposed.
        if !agreed || get("sec-websocket-extensions").is_some() || !protocol.is_empty() && !protocols.contains(&protocol) {
            return Err(lost("the server refused"));
        }
        // From now on the server may be silent for as long as it likes.
        wire.sock.set_read_timeout(None)?;
        input.drain(..end);
        Ok((wire, Ear { input, ..Ear::default() }, protocol))
    }
}

/// Passes messages on until the line closes. Without a goodbye from the server there is no answer.
fn listen(wire: &Wire, mut ear: Ear, tx: &Sender<Out>, hear: &mut dyn FnMut(Heard)) -> Option<Heard> {
    let mut ready = VecDeque::new();
    loop {
        let broken = loop {
            match ear.next() {
                Ok(Some(m)) => ready.push_back(m),
                Ok(None) => break None,
                Err(code) => break Some(code),
            }
        };
        for (kind, data) in ready.drain(..) {
            match kind {
                BINARY => hear(Heard::Binary(data)),
                PING => _ = tx.send((PONG, data)),
                CLOSE => {
                    let code = data.first_chunk::<2>().map(|c| u16::from_be_bytes(*c));
                    // The same frame goes back, unless the page has already said goodbye.
                    let reason = String::from_utf8(data.get(2..).unwrap_or_default().to_vec());
                    let _ = tx.send((CLOSE, goodbye(code, "")));
                    return Some(Heard::Closed { code: code.unwrap_or(1005), reason: reason.unwrap_or_default(), clean: true });
                }
                TEXT => match String::from_utf8(data) {
                    Ok(s) => hear(Heard::Text(s)),
                    Err(_) => {
                        let _ = tx.send((CLOSE, goodbye(Some(1007), "")));
                        return None;
                    }
                },
                _ => {}
            }
        }
        if broken.is_some() {
            let _ = tx.send((CLOSE, goodbye(broken, "")));
            return None;
        }
        wire.take(&mut ear.input).ok()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Url;
    use std::net::TcpListener;

    /// Takes one connection, agrees to it, sends `first` and gives back what the client sent until the end.
    fn serve(first: Vec<u8>, extra: &'static str) -> (Request, std::thread::JoinHandle<(String, Vec<u8>)>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://127.0.0.1:{}/line?a=1", l.local_addr().unwrap().port())).unwrap();
        let page = Url::parse("https://page.example/x").unwrap();
        let server = std::thread::spawn(move || {
            let mut s = l.accept().unwrap().0;
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                s.read_exact(&mut b).unwrap();
                head.push(b[0]);
            }
            let head = String::from_utf8(head).unwrap();
            let key = head.lines().find_map(|l| l.strip_prefix("Sec-WebSocket-Key: ")).unwrap();
            let accept = encode64(&crypto::sha("SHA-1", format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()).unwrap());
            // The first messages come together with the answer.
            let answer = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: WebSocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n{extra}\r\n");
            s.write_all(&[answer.as_bytes(), &first].concat()).unwrap();
            let mut rest = Vec::new();
            let _ = s.read_to_end(&mut rest);
            (head, rest)
        });
        (Request::part(url, &page), server)
    }

    /// Takes the mask off the frames of a client.
    fn open(mut b: &[u8]) -> Vec<(u8, Vec<u8>)> {
        let mut out = vec![];
        while let [a, n, rest @ ..] = b {
            assert!(n & 0x80 != 0 && a & 0x80 != 0);
            let (len, rest) = if n & 127 == 126 { (u16::from_be_bytes([rest[0], rest[1]]) as usize, &rest[2..]) } else { ((n & 127) as usize, rest) };
            out.push((a & 15, rest[4..4 + len].iter().zip(rest[..4].iter().cycle()).map(|(b, m)| b ^ m).collect()));
            b = &rest[4 + len..];
        }
        out
    }

    fn talk(first: &[&[u8]], extra: &'static str, say: impl Fn(&Socket, &Heard)) -> (Vec<Heard>, String, Vec<(u8, Vec<u8>)>) {
        let (req, server) = serve(first.concat(), extra);
        let (socket, line) = Socket::new();
        let mut all = vec![];
        Client::default().socket(&req, &["chat".into(), "news".into()], &Cancel::default(), line, &mut |h| {
            say(&socket, &h);
            all.push(h);
        });
        let (head, sent) = server.join().unwrap();
        (all, head, open(&sent))
    }

    #[test]
    fn a_conversation() {
        let long = [&[0x82, 126, 1, 44][..], &[7; 300]].concat();
        // A text in three parts with a ping in between, a long binary message, and a goodbye.
        let parts: [&[u8]; 6] = [b"\x01\x02Za", b"\x89\x02hi", b"\x00\x02\xC5\xBC", b"\x80\x01!", &long, b"\x88\x05\x03\xE8bye"];
        let (all, head, sent) = talk(&parts, "Sec-WebSocket-Protocol: news\r\n", |s, h| {
            if let Heard::Open(_) = h {
                s.text("ż".into());
                s.binary(vec![9; 200]);
            }
        });
        assert_eq!(all, [Heard::Open("news".into()), Heard::Text("Zaż!".into()), Heard::Binary(vec![7; 300]), Heard::Closed { code: 1000, reason: "bye".into(), clean: true }]);
        assert!(head.starts_with("GET /line?a=1 HTTP/1.1\r\n") && head.contains("\r\nOrigin: https://page.example\r\n") && head.contains("\r\nSec-WebSocket-Protocol: chat, news\r\n"), "{head}");
        assert_eq!(sent, [(TEXT, "ż".into()), (BINARY, vec![9; 200]), (PONG, b"hi".into()), (CLOSE, vec![3, 0xE8])]);
    }

    #[test]
    fn a_line_that_breaks() {
        let failed = || Heard::Closed { code: 1006, reason: String::new(), clean: false };
        // Text that isn't UTF-8, an unknown kind of frame, data covered with a mask, and a continuation of nothing.
        for (bad, code) in [(&b"\x81\x01\xFF"[..], 1007u16), (b"\x83\x00", 1002), (b"\x81\x81aaaaa", 1002), (b"\x80\x00", 1002), (b"\x82\x7F\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF", 1009)] {
            let (all, _, sent) = talk(&[bad], "", |_, _| {});
            assert_eq!((all, sent), (vec![Heard::Open(String::new()), failed()], vec![(CLOSE, code.to_be_bytes().to_vec())]));
        }
        // A protocol nobody asked for: the line doesn't open.
        assert_eq!(talk(&[], "Sec-WebSocket-Protocol: other\r\n", |_, _| {}).0, [failed()]);
    }

    /// Closing the page ends the line at once.
    #[test]
    fn a_page_that_goes_away() {
        let (req, server) = serve(vec![], "");
        let (_socket, line) = Socket::new();
        let cancel = std::sync::Arc::new(Cancel::default());
        let other = cancel.clone();
        let mut n = 0;
        Client::default().socket(&req, &[], &cancel, line, &mut |_| {
            n += 1;
            if n == 1 {
                let other = other.clone();
                std::thread::spawn(move || other.cancel());
            }
        });
        assert_eq!(n, 2);
        server.join().unwrap();
    }
}
