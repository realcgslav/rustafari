//! WebSocket according to RFC 6455, over HTTP/1.1 like everywhere else in practice.
//!
//! The thread that calls [`Client::converse`] reads, and a thread of its own writes, so a slow server never stops a script
//! that sends. A silent connection stays open as long as both sides want it: `alive` notices when the other one is gone.
//!
//! No extensions: without `permessage-deflate` the messages are larger on the wire, and there is no window of 32 KB to keep
//! for every open connection.

use crate::{
    cancel::Cancel,
    crypto,
    http::{Client, HEAD, Request, bad, encode64, find, key, read_head, sender},
};
use std::{
    collections::VecDeque,
    io::{self, BufReader, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

/// The longest message, and the most that may wait for a server that doesn't take it.
const LONGEST: usize = 128 << 20;
/// How long the other side may take to say goodbye.
const FAREWELL: Duration = Duration::from_secs(10);

const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

/// What comes from the other side. `Closed` is always the last, also when the connection was never made.
#[derive(Debug, PartialEq)]
pub enum News {
    Open { protocol: String },
    Text(String),
    Binary(Vec<u8>),
    Closed { code: u16, reason: String, clean: bool },
}

#[derive(Default)]
struct Waiting {
    /// Frames ready to go, each with the number of bytes that the script counts.
    frames: VecDeque<(Vec<u8>, usize)>,
    /// How many bytes of messages have not gone out.
    size: usize,
    /// Our goodbye is among the frames or has gone out.
    closing: bool,
    /// TLS has something of its own to send.
    nudge: bool,
    over: bool,
}

/// Where a script leaves what it wants to send.
#[derive(Default)]
pub struct Outbox {
    waiting: Mutex<Waiting>,
    bell: Condvar,
}

impl Outbox {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns `false` when too much waits already.
    fn put(&self, kind: u8, data: &[u8], counts: usize) -> bool {
        let mut w = self.lock();
        if w.closing || w.over {
            return true;
        }
        if w.size + counts > LONGEST {
            return false;
        }
        // Only the last ping needs an answer. A server that sends them without reading gets no more memory than that.
        if kind == PONG {
            w.frames.retain(|f| f.0[0] != 0x80 | PONG);
        }
        w.closing = kind == CLOSE;
        w.size += counts;
        w.frames.push_back((frame(kind, data), counts));
        drop(w);
        self.bell.notify_all();
        true
    }

    /// Returns `false` when the server doesn't take what waits already.
    pub fn text(&self, s: &str) -> bool {
        self.put(TEXT, s.as_bytes(), s.len())
    }

    pub fn binary(&self, data: &[u8]) -> bool {
        self.put(BINARY, data, data.len())
    }

    /// Says goodbye after everything that waits.
    pub fn close(&self, code: Option<u16>, reason: &str) {
        let data = code.map(|c| [&c.to_be_bytes()[..], reason.as_bytes()].concat()).unwrap_or_default();
        self.put(CLOSE, &data, 0);
    }

    /// How many bytes of messages have not gone out yet.
    pub fn size(&self) -> usize {
        self.lock().size
    }

    fn change(&self, f: impl FnOnce(&mut Waiting)) {
        f(&mut self.lock());
        self.bell.notify_all();
    }
}

/// A frame of a client, which has to be masked.
fn frame(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 14);
    out.push(0x80 | kind);
    match data.len() {
        n @ 0..126 => out.push(0x80 | n as u8),
        n @ 126..0x1_0000 => {
            out.push(0x80 | 126);
            out.extend((n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend((n as u64).to_be_bytes());
        }
    }
    let mut mask = [0; 4];
    crate::random(&mut mask);
    out.extend(mask);
    let from = out.len();
    out.extend_from_slice(data);
    for four in out[from..].chunks_mut(4) {
        four.iter_mut().zip(mask).for_each(|(b, m)| *b ^= m);
    }
    out
}

/// The reason to end a connection with a server that breaks the rules, and the code for it.
type Fault = (u16, &'static str);

/// Puts messages together from frames, and frames from whatever pieces come.
#[derive(Default)]
struct Reader {
    data: Vec<u8>,
    /// Where the first frame that nobody took starts in `data`.
    at: usize,
    /// The beginning of a message sent in parts, and its kind.
    part: Option<(u8, Vec<u8>)>,
}

impl Reader {
    /// The next whole message or control frame.
    fn next(&mut self) -> Result<Option<(u8, Vec<u8>)>, Fault> {
        loop {
            let Some((fin, kind, size)) = self.head()? else { return Ok(None) };
            let (from, size) = size;
            let have = self.data.len() - self.at - from;
            if have < size {
                self.data.drain(..self.at);
                self.at = 0;
                // One long message should not grow the buffer step by step.
                self.data.reserve(size - have);
                return Ok(None);
            }
            let (from, end) = (self.at + from, self.at + from + size);
            // Whatever is shorter gets copied, the message or what follows it, so thousands of tiny frames cost no more
            // than their length. A message alone in the buffer, which is what mostly comes, just moves out.
            let body = if have - size > size {
                self.at = end;
                self.data[from..end].to_vec()
            } else {
                let rest = self.data.split_off(end);
                let mut body = std::mem::replace(&mut self.data, rest);
                self.at = 0;
                body.drain(..from);
                body
            };
            if kind >= CLOSE {
                return Ok(Some((kind, body)));
            }
            let (kind, body) = match (kind, self.part.take()) {
                (0, Some((kind, mut whole))) => {
                    whole.extend(body);
                    (kind, whole)
                }
                (1 | 2, None) => (kind, body),
                (0, None) => return Err((1002, "a continuation of nothing")),
                _ => return Err((1002, "a new message inside another")),
            };
            if fin {
                return Ok(Some((kind, body)));
            }
            self.part = Some((kind, body));
        }
    }

    /// Whether the first frame is the last of its message, its kind, and where its content is.
    #[allow(clippy::type_complexity)]
    fn head(&self) -> Result<Option<(bool, u8, (usize, usize))>, Fault> {
        let d = &self.data[self.at..];
        let [a, b, ..] = d[..] else { return Ok(None) };
        let (fin, kind, short) = (a & 0x80 != 0, a & 15, b as usize & 0x7F);
        if a & 0x70 != 0 || !matches!(kind, 0..=2 | 8..=10) || b & 0x80 != 0 {
            return Err((1002, "a wrong frame"));
        }
        if kind >= CLOSE && (!fin || short > 125) {
            return Err((1002, "a wrong control frame"));
        }
        let more = match short {
            126 => 2,
            127 => 8,
            _ => 0,
        };
        let Some(length) = d.get(2..2 + more) else { return Ok(None) };
        let size = if more == 0 { short as u64 } else { length.iter().fold(0, |n, b| n << 8 | *b as u64) };
        if size > (LONGEST - self.part.as_ref().map_or(0, |p| p.1.len())) as u64 {
            return Err((1009, "a message is too long"));
        }
        Ok(Some((fin, kind, (2 + more, size as usize))))
    }
}

/// Why the other side closes.
fn farewell(data: &[u8]) -> Result<(u16, String), Fault> {
    let Some((code, reason)) = data.split_at_checked(2) else {
        return if data.is_empty() { Ok((1005, String::new())) } else { Err((1002, "a wrong goodbye")) };
    };
    let code = u16::from_be_bytes([code[0], code[1]]);
    if !matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999) {
        return Err((1002, "a wrong code of goodbye"));
    }
    Ok((code, String::from_utf8(reason.to_vec()).map_err(|_| (1007, "a goodbye is not UTF-8"))?))
}

/// What the server has to answer to prove that it knows WebSocket.
fn proof(key: &str) -> String {
    let text = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    encode64(&crypto::sha("SHA-1", text.as_bytes()).unwrap())
}

/// A connection after the greeting, and what the server managed to send together with it.
struct Line {
    sock: TcpStream,
    tls: Option<Mutex<rustls::ClientConnection>>,
}

impl Line {
    fn tls(&self) -> Option<MutexGuard<'_, rustls::ClientConnection>> {
        self.tls.as_ref().map(|t| t.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Only the writing thread calls this, so what TLS seals goes out in the right order. `gone` hears how much is just
    /// about to go, because the answer may be faster than the news that it went.
    fn send(&self, data: &[u8], gone: impl Fn(usize)) -> io::Result<()> {
        let mut sealed = Vec::new();
        // A long message is sealed in parts, so that it doesn't take the memory twice.
        let mut parts = data.chunks(256 << 10);
        loop {
            let part = parts.next();
            gone(part.map_or(0, <[u8]>::len));
            let Some(mut tls) = self.tls() else {
                match part {
                    Some(p) => (&self.sock).write_all(p)?,
                    None => return Ok(()),
                }
                continue;
            };
            tls.writer().write_all(part.unwrap_or_default())?;
            sealed.clear();
            while tls.wants_write() {
                tls.write_tls(&mut sealed)?;
            }
            drop(tls);
            (&self.sock).write_all(&sealed)?;
            if part.is_none() {
                return Ok(());
            }
        }
    }

    /// Adds what came to `out`. Returns `false` at the end of the connection.
    fn receive(&self, buf: &mut [u8], out: &mut Vec<u8>, outbox: &Outbox) -> io::Result<bool> {
        let n = loop {
            match (&self.sock).read(buf) {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                r => break r?,
            }
        };
        let Some(mut tls) = self.tls() else {
            out.extend_from_slice(&buf[..n]);
            return Ok(n > 0);
        };
        let mut input = &buf[..n];
        let mut open = n > 0;
        while open && !input.is_empty() {
            tls.read_tls(&mut input)?;
            tls.process_new_packets().map_err(io::Error::other)?;
            open = matches!(tls.reader().read_to_end(out), Err(e) if e.kind() == ErrorKind::WouldBlock);
        }
        if tls.wants_write() {
            outbox.change(|w| w.nudge = true);
        }
        Ok(open)
    }
}

impl Client {
    /// Talks with the server at `req.url`, where `http` stands for `ws` and `https` for `wss`, until either side has
    /// enough, and tells `hear` what comes. The page that asks is `req.from`. When `hear` returns `false`, nobody listens any more.
    pub fn converse(&self, req: Request, protocols: &[String], outbox: &Outbox, cancel: &Cancel, hear: &mut dyn FnMut(News) -> bool) {
        let (code, reason, clean) = self.talk(req, protocols, outbox, cancel, hear).unwrap_or((1006, String::new(), false));
        outbox.change(|w| w.over = true);
        hear(News::Closed { code, reason, clean });
    }

    fn talk(&self, req: Request, protocols: &[String], outbox: &Outbox, cancel: &Cancel, hear: &mut dyn FnMut(News) -> bool) -> io::Result<(u16, String, bool)> {
        let (line, early, protocol) = self.greet(&req, protocols, cancel)?;
        let sock = line.sock.try_clone()?;
        let _watch = cancel.watch(move || drop(sock.shutdown(Shutdown::Both)))?;
        if !hear(News::Open { protocol }) {
            return Err(io::Error::other("nobody listens"));
        }
        std::thread::scope(|scope| {
            std::thread::Builder::new().name("websocket out".into()).stack_size(128 << 10).spawn_scoped(scope, || write(&line, outbox))?;
            let end = read(&line, early, outbox, hear);
            outbox.change(|w| w.over = true);
            end
        })
    }

    /// Connects and asks the server to change from HTTP to WebSocket.
    fn greet(&self, req: &Request, protocols: &[String], cancel: &Cancel) -> io::Result<(Line, Vec<u8>, String)> {
        cancel.check()?;
        // A connection of its own, without HTTP/2.
        let (sock, mut tls) = self.connect(&key(&req.url), &self.plain)?;
        sock.set_read_timeout(Some(HEAD))?;
        let same = sock.try_clone()?;
        let _watch = cancel.watch(move || drop(same.shutdown(Shutdown::Both)))?;
        let mut key = [0; 16];
        crate::random(&mut key);
        let key = encode64(&key);
        let origin = req.from.as_ref().map(sender).unwrap_or_default();
        let mut head = format!("GET {} HTTP/1.1\r\nHost: {}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nOrigin: {origin}\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n", req.url.path, req.url.authority());
        if !protocols.is_empty() {
            head += &format!("Sec-WebSocket-Protocol: {}\r\n", protocols.join(", "));
        }
        for (n, v) in self.headers(req).iter().filter(|h| ["User-Agent", "Accept-Language", "Cookie", "Authorization"].contains(&&*h.0) || h.0.starts_with("Sec-Fetch-")) {
            let v = if n == "Sec-Fetch-Mode" { "websocket" } else { v };
            head += &format!("{n}: {v}\r\n");
        }
        head += "\r\n";
        let mut bare = &sock;
        let mut both: Box<dyn Duplex> = match &mut tls {
            Some(tls) => Box::new(rustls::Stream::new(tls, &mut bare)),
            None => Box::new(bare),
        };
        both.write_all(head.as_bytes())?;
        both.flush()?;
        let mut from = BufReader::new(both);
        let (status, headers, _) = read_head(&mut from)?;
        let early = from.buffer().to_vec();
        drop(from);
        self.keep(req, &headers);
        let says = |name: &str, what: &str| find(&headers, name).is_some_and(|v| v.split(',').any(|p| p.trim().eq_ignore_ascii_case(what)));
        if status != 101 || !says("upgrade", "websocket") || !says("connection", "upgrade") || find(&headers, "sec-websocket-accept") != Some(&proof(&key)) {
            return Err(bad("the server doesn't speak WebSocket here"));
        }
        let protocol = find(&headers, "sec-websocket-protocol").unwrap_or_default().to_owned();
        let wanted = protocols.contains(&protocol) || protocol.is_empty() && protocols.is_empty();
        if !wanted || find(&headers, "sec-websocket-extensions").is_some_and(|e| !e.trim().is_empty()) {
            return Err(bad("the server chose something we did not offer"));
        }
        sock.set_read_timeout(None)?;
        Ok((Line { sock, tls: tls.map(Mutex::new) }, early, protocol))
    }
}

trait Duplex: Read + Write {}
impl<T: Read + Write> Duplex for T {}

/// Sends what the script and the reader leave, until the goodbye.
fn write(line: &Line, outbox: &Outbox) {
    let idle = |w: &mut Waiting| w.frames.is_empty() && !w.over && !w.nudge;
    loop {
        let mut w = outbox.bell.wait_while(outbox.lock(), idle).unwrap_or_else(PoisonError::into_inner);
        w.nudge = false;
        let frames = std::mem::take(&mut w.frames);
        let (over, last) = (w.over, w.closing);
        drop(w);
        for (data, counts) in &frames {
            // The head of a frame doesn't count.
            let left = std::cell::Cell::new(*counts);
            let gone = |n: usize| {
                let n = n.min(left.get());
                left.set(left.get() - n);
                outbox.change(|w| w.size -= n);
            };
            if line.send(data, gone).is_err() {
                // The reader notices, and what waits is lost.
                _ = line.sock.shutdown(Shutdown::Both);
                return;
            }
        }
        if frames.is_empty() {
            _ = line.send(&[], |_| {});
        }
        if last || over {
            break;
        }
    }
    // The other side should say goodbye too and close the connection, but it can't keep us waiting for that.
    let w = outbox.bell.wait_timeout_while(outbox.lock(), FAREWELL, |w| !w.over);
    drop(w);
    if let Some(mut tls) = line.tls() {
        tls.send_close_notify();
    }
    _ = line.send(&[], |_| {});
    _ = line.sock.shutdown(Shutdown::Both);
}

fn read(line: &Line, early: Vec<u8>, outbox: &Outbox, hear: &mut dyn FnMut(News) -> bool) -> io::Result<(u16, String, bool)> {
    let mut reader = Reader { data: early, ..Reader::default() };
    let mut buf = vec![0; 32 << 10];
    let mut end = None;
    // A server that breaks the rules hears why, and the page gets the code of a lost connection.
    let fail = |(code, reason): Fault| {
        outbox.close(Some(code), reason);
        Err(bad(reason))
    };
    loop {
        // After the goodbye nothing counts any more.
        while end.is_none() {
            let (kind, body) = match reader.next() {
                Ok(Some(m)) => m,
                Ok(None) => break,
                Err(f) => return fail(f),
            };
            let news = match kind {
                TEXT => match String::from_utf8(body) {
                    Ok(s) => News::Text(s),
                    Err(_) => return fail((1007, "a message is not UTF-8")),
                },
                BINARY => News::Binary(body),
                PING => {
                    outbox.put(PONG, &body, 0);
                    continue;
                }
                CLOSE => match farewell(&body) {
                    Ok((code, reason)) => {
                        outbox.close(Some(code).filter(|c| *c != 1005), "");
                        end = Some((code, reason, true));
                        // The server closes the connection, unless it forgets.
                        line.sock.set_read_timeout(Some(FAREWELL / 5))?;
                        continue;
                    }
                    Err(f) => return fail(f),
                },
                _ => continue,
            };
            if !hear(news) {
                outbox.close(Some(1001), "");
                return Err(io::Error::other("nobody listens"));
            }
        }
        match (line.receive(&mut buf, &mut reader.data, outbox), &mut end) {
            (Ok(true), None) => {}
            (Ok(true), Some(_)) => reader = Reader::default(),
            (_, Some(end)) => return Ok(std::mem::take(end)),
            (Ok(false), None) => return Err(ErrorKind::UnexpectedEof.into()),
            (Err(e), None) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests;
