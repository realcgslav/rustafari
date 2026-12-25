//! HTTP/2 według RFC 9113: jedno połączenie, wiele żądań naraz.
//!
//! Każde żądanie czeka w wątku, który je wysłał. Odczytem zajmuje się osobny wątek połączenia, dzięki czemu
//! od razu wiadomo, że serwer je zamknął. Wysyła ten, kto akurat ma co wysłać.

use crate::{
    budget::Share,
    cache::{Headers, Raw},
    cancel::Cancel,
    hpack::{Decoder, Encoder},
    http::{MAX_BODY, MAX_HEADERS, Out, Rank, Request, TIMEOUT, find},
};
use std::{
    collections::HashMap,
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// Ile danych serwer może wysłać bez czekania na potwierdzenie: w jednej odpowiedzi i razem.
const STREAM_WINDOW: usize = 4 << 20;
const WINDOW: usize = 16 << 20;
/// Największa ramka, jaką przyjmujemy i wysyłamy. Każdy serwer musi ją obsłużyć.
const MAX_FRAME: usize = 16 << 10;
/// Tyle ramek może mieć jeden blok nagłówków i tyle potwierdzeń może czekać na wysłanie. Chroni przed zalewaniem pustymi ramkami.
const MAX_FLOOD: usize = 1000;
/// Bezczynne połączenie zamykamy, żeby nie zajmowało pamięci.
const IDLE: Duration = Duration::from_secs(60);
/// Po tak długiej ciszy połączenie mogło umrzeć bez śladu, na przykład po uśpieniu laptopa.
const DOUBT: Duration = Duration::from_secs(10);
/// Tyle czekamy wtedy na jakikolwiek znak życia.
const ALIVE: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 5000 });

const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

mod kind {
    pub const DATA: u8 = 0;
    pub const HEADERS: u8 = 1;
    pub const PRIORITY: u8 = 2;
    pub const RESET: u8 = 3;
    pub const SETTINGS: u8 = 4;
    pub const PUSH: u8 = 5;
    pub const PING: u8 = 6;
    pub const GOAWAY: u8 = 7;
    pub const WINDOW: u8 = 8;
    pub const CONTINUATION: u8 = 9;
}

const ACK: u8 = 1;
const END_STREAM: u8 = 1;
const END_HEADERS: u8 = 4;
const PADDED: u8 = 8;
const WITH_PRIORITY: u8 = 32;

/// Kody błędów z RFC 9113, rozdział 7.
mod code {
    pub const NONE: u32 = 0;
    pub const PROTOCOL: u32 = 1;
    pub const FLOW: u32 = 3;
    pub const SIZE: u32 = 6;
    pub const REFUSED: u32 = 7;
    pub const CANCEL: u32 = 8;
    pub const COMPRESSION: u32 = 9;
    pub const FLOOD: u32 = 11;
    pub const USE_HTTP1: u32 = 13;
}

/// Czy żądanie wolno wysłać jeszcze raz.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Again {
    /// Serwer na pewno nie zaczął go wykonywać, więc wolno ponowić nawet POST.
    Safe,
    /// Nie wiadomo, czy je wykonał. Wolno ponowić tylko odczyt.
    IfReading,
    /// Jak wyżej, ale serwer żąda HTTP/1.1.
    Http1,
    /// Ponowienie nic nie da.
    Never,
}

#[derive(Clone, Copy, Debug)]
pub struct Fail {
    pub again: Again,
    kind: ErrorKind,
    text: &'static str,
}

impl Fail {
    fn new(again: Again, kind: ErrorKind, text: &'static str) -> Self {
        Fail { again, kind, text }
    }

    fn bad(text: &'static str) -> Self {
        Fail::new(Again::Never, ErrorKind::InvalidData, text)
    }

    fn cancelled() -> Self {
        Fail::new(Again::Never, ErrorKind::Other, "przerwane")
    }

    fn lost(text: &'static str) -> Self {
        Fail::new(Again::IfReading, ErrorKind::ConnectionAborted, text)
    }
}

impl From<Fail> for io::Error {
    fn from(f: Fail) -> Self {
        io::Error::new(f.kind, f.text)
    }
}

/// Błąd serwera, po którym nie da się dalej rozmawiać.
type Broken = (u32, &'static str);

struct Stream {
    /// Udział we wspólnym limicie. Na czas żądania należy do strumienia.
    share: Share,
    /// Budzi wątek czekający na tę odpowiedź.
    ready: Arc<Condvar>,
    head: Option<(u16, Headers)>,
    body: Vec<u8>,
    /// Ile treści przyszło razem.
    got: u64,
    /// Treść zabiera na bieżąco wątek żądania i to on potwierdza jej odbiór. Dzięki temu nie zbiera się w pamięci.
    taken: bool,
    end: Option<Result<(), Fail>>,
    /// Ile jeszcze możemy wysłać. Serwer może tę liczbę zmniejszyć poniżej zera.
    send: i64,
    /// Ile przyszło od ostatniego potwierdzenia.
    unread: usize,
    /// Odpowiedź na HEAD podaje długość treści, której nie wysyła.
    head_only: bool,
    progress: Instant,
}

impl Stream {
    fn finish(&mut self, end: Result<(), Fail>) {
        // Liczy się pierwszy wynik: zerwanie po pełnej odpowiedzi już jej nie psuje.
        self.end.get_or_insert(end);
        self.ready.notify_all();
    }

    /// Koniec odpowiedzi według serwera.
    fn complete(&mut self) -> Result<(), &'static str> {
        let (status, headers) = self.head.as_ref().ok_or("an answer without headers")?;
        let length = find(headers, "content-length").filter(|_| !self.head_only && !matches!(status, 204 | 304));
        if length.is_some_and(|l| l.trim().parse() != Ok(self.got)) {
            return Err("the answer is not as long as announced");
        }
        self.finish(Ok(()));
        Ok(())
    }
}

/// Blok nagłówków, którego dalszy ciąg jest w następnych ramkach.
struct Block {
    id: u32,
    last: bool,
    data: Vec<u8>,
    frames: usize,
}

struct State {
    tls: rustls::ClientConnection,
    /// Ramki czekające na zaszyfrowanie i wysłanie.
    out: Vec<u8>,
    /// Ktoś właśnie wysyła i zabierze też to, co przybędzie w `out`.
    writing: bool,
    /// Odpowiedzi na ramki sterujące, które leżą w `out`.
    replies: usize,
    encoder: Encoder,
    decoder: Decoder,
    streams: HashMap<u32, Stream>,
    /// Numer następnego żądania. Klient używa nieparzystych.
    next: u32,
    /// Ograniczenia ogłoszone przez serwer.
    max_streams: usize,
    stream_window: i64,
    send: i64,
    unread: usize,
    /// Pilne żądania czekające na wolne miejsce.
    urgent: usize,
    block: Option<Block>,
    greeted: bool,
    /// Serwer nie przyjmie nowych żądań, ale kończy zaczęte.
    leaving: bool,
    dead: Option<Fail>,
    /// Kiedy ostatnio coś przyszło i kiedy ostatnio coś robiliśmy.
    heard: Instant,
    used: Instant,
}

fn number(b: &[u8]) -> u32 {
    b.iter().take(4).fold(0, |n, b| n << 8 | *b as u32)
}

fn frame(out: &mut Vec<u8>, kind: u8, flags: u8, id: u32, data: &[u8]) {
    out.extend(&(data.len() as u32).to_be_bytes()[1..]);
    out.extend([kind, flags]);
    out.extend(id.to_be_bytes());
    out.extend(data);
}

/// Treść ramki bez wypełnienia.
fn unpad(flags: u8, data: &[u8]) -> Result<&[u8], Broken> {
    if flags & PADDED == 0 {
        return Ok(data);
    }
    let (&pad, rest) = data.split_first().ok_or((code::SIZE, "an empty frame with padding"))?;
    rest.len().checked_sub(pad as usize).map(|n| &rest[..n]).ok_or((code::PROTOCOL, "too much padding"))
}

/// Status i nagłówki odpowiedzi. `None` oznacza odpowiedź niezgodną ze specyfikacją.
fn head(mut fields: Headers) -> Option<(u16, Headers)> {
    if fields.first()?.0 != ":status" {
        return None;
    }
    let status = fields.remove(0).1;
    valid(&fields).then_some(())?;
    Some((status.parse().ok().filter(|s| status.len() == 3 && (100..1000).contains(s) && *s != 101)?, fields))
}

fn valid(fields: &Headers) -> bool {
    let name = |n: &str| !n.is_empty() && !n.bytes().any(|b| b <= b' ' || b >= 0x7F || b == b':' || b.is_ascii_uppercase());
    fields.iter().all(|(n, v)| name(n) && !v.contains(['\r', '\n', '\0']))
}

impl State {
    fn new(tls: rustls::ClientConnection) -> Self {
        let mut out = PREFACE.to_vec();
        let mut settings = Vec::new();
        // Bez odpowiedzi wysyłanych z wyprzedzeniem, z większym oknem i limitem nagłówków.
        for (key, value) in [(2u16, 0), (4, STREAM_WINDOW as u32), (6, MAX_HEADERS as u32)] {
            settings.extend(key.to_be_bytes());
            settings.extend(value.to_be_bytes());
        }
        frame(&mut out, kind::SETTINGS, 0, 0, &settings);
        frame(&mut out, kind::WINDOW, 0, 0, &(WINDOW as u32 - 65_535).to_be_bytes());
        let now = Instant::now();
        State {
            tls,
            out,
            writing: false,
            replies: 0,
            encoder: Encoder::default(),
            decoder: Decoder::default(),
            streams: HashMap::new(),
            next: 1,
            max_streams: 100,
            stream_window: 65_535,
            send: 65_535,
            unread: 0,
            urgent: 0,
            block: None,
            greeted: false,
            leaving: false,
            dead: None,
            heard: now,
            used: now,
        }
    }

    /// Kończy żądanie po naszej stronie i mówi o tym serwerowi.
    fn reset(&mut self, id: u32, code: u32, fail: Fail) {
        if let Some(s) = self.streams.get_mut(&id)
            && s.end.is_none()
        {
            s.finish(Err(fail));
            frame(&mut self.out, kind::RESET, 0, id, &code.to_be_bytes());
        }
    }

    fn reply(&mut self, kind: u8, data: &[u8]) -> Result<(), Broken> {
        self.replies += 1;
        if self.replies > MAX_FLOOD {
            return Err((code::FLOOD, "the server floods the connection with frames"));
        }
        frame(&mut self.out, kind, ACK, 0, data);
        Ok(())
    }

    /// Przyjmuje odszyfrowane bajty i zostawia w `data` niepełną ramkę z końca.
    fn receive(&mut self, data: &mut Vec<u8>) -> Result<(), Broken> {
        let mut rest = &data[..];
        while let Some((h, tail)) = rest.split_at_checked(9) {
            let len = number(&h[..3]) as usize;
            if len > MAX_FRAME {
                return Err((code::SIZE, "a frame that is too long"));
            }
            let Some((payload, tail)) = tail.split_at_checked(len) else { break };
            if !self.greeted && (h[3] != kind::SETTINGS || h[4] & ACK != 0) {
                return Err((code::PROTOCOL, "the server didn't begin with settings"));
            }
            self.greeted = true;
            self.frame(h[3], h[4], number(&h[5..]) & 0x7FFF_FFFF, payload)?;
            rest = tail;
        }
        let used = data.len() - rest.len();
        data.drain(..used);
        Ok(())
    }

    fn frame(&mut self, kind: u8, flags: u8, id: u32, data: &[u8]) -> Result<(), Broken> {
        if self.block.as_ref().is_some_and(|b| kind != kind::CONTINUATION || id != b.id) {
            return Err((code::PROTOCOL, "a broken block of headers"));
        }
        let whole = matches!(kind, kind::SETTINGS | kind::PING | kind::GOAWAY);
        let stream = matches!(kind, kind::DATA | kind::HEADERS | kind::PRIORITY | kind::RESET | kind::CONTINUATION);
        // Strumieni parzystych nie ma, bo nie zgadzamy się na odpowiedzi bez pytania.
        let unknown = id != 0 && (id % 2 == 0 || id >= self.next) && kind != kind::PRIORITY;
        if whole && id != 0 || stream && id == 0 || unknown && (stream || kind == kind::WINDOW) {
            return Err((code::PROTOCOL, "a frame for a wrong stream"));
        }
        match kind {
            kind::DATA => self.data(flags, id, data)?,
            kind::HEADERS => {
                let data = unpad(flags, data)?;
                let skip = if flags & WITH_PRIORITY != 0 { 5 } else { 0 };
                let data = data.get(skip..).ok_or((code::SIZE, "a frame that is too short"))?.to_vec();
                self.block = Some(Block { id, last: flags & END_STREAM != 0, data, frames: 1 });
                self.headers(flags)?;
            }
            kind::CONTINUATION => {
                let b = self.block.as_mut().ok_or((code::PROTOCOL, "a continuation without a beginning"))?;
                b.data.extend(data);
                b.frames += 1;
                if b.data.len() > MAX_HEADERS as usize || b.frames > MAX_FLOOD {
                    return Err((code::FLOOD, "the headers are too long"));
                }
                self.headers(flags)?;
            }
            kind::RESET => {
                if data.len() != 4 {
                    return Err((code::SIZE, "a frame of a wrong length"));
                }
                if let Some(s) = self.streams.get_mut(&id) {
                    let (again, text) = match number(data) {
                        code::REFUSED => (Again::Safe, "the server refused the request"),
                        code::USE_HTTP1 => (Again::Http1, "the server wants HTTP/1.1"),
                        _ => (Again::Never, "the server broke off its answer"),
                    };
                    s.finish(Err(Fail::new(again, ErrorKind::ConnectionReset, text)));
                }
            }
            kind::SETTINGS => self.settings(flags, data)?,
            kind::PUSH => return Err((code::PROTOCOL, "an answer nobody asked for")),
            kind::PING => {
                if data.len() != 8 {
                    return Err((code::SIZE, "a frame of a wrong length"));
                }
                if flags & ACK == 0 {
                    self.reply(kind::PING, data)?;
                }
            }
            kind::GOAWAY => {
                if data.len() < 8 {
                    return Err((code::SIZE, "a frame of a wrong length"));
                }
                self.leaving = true;
                let last = number(data) & 0x7FFF_FFFF;
                for (_, s) in self.streams.iter_mut().filter(|s| *s.0 > last) {
                    s.finish(Err(Fail::new(Again::Safe, ErrorKind::ConnectionAborted, "the server is closing the connection")));
                }
            }
            kind::WINDOW => {
                if data.len() != 4 {
                    return Err((code::SIZE, "a frame of a wrong length"));
                }
                let more = (number(data) & 0x7FFF_FFFF) as i64;
                let full = |now: i64| more == 0 || now + more > i32::MAX as i64;
                if id == 0 {
                    if full(self.send) {
                        return Err((code::FLOW, "a wrong window of the connection"));
                    }
                    self.send += more;
                    self.streams.values().for_each(|s| s.ready.notify_all());
                } else if let Some(s) = self.streams.get_mut(&id) {
                    if full(s.send) {
                        self.reset(id, code::FLOW, Fail::bad("a wrong window of a stream"));
                    } else {
                        s.send += more;
                        s.ready.notify_all();
                    }
                }
            }
            // Nieznane ramki trzeba pomijać. Priorytety serwera nas nie dotyczą.
            _ => {}
        }
        Ok(())
    }

    fn data(&mut self, flags: u8, id: u32, data: &[u8]) -> Result<(), Broken> {
        // Do okna liczy się też wypełnienie i dane żądań, z których zrezygnowaliśmy.
        self.unread += data.len();
        if self.unread > WINDOW {
            return Err((code::FLOW, "the server overran the window of the connection"));
        }
        if self.unread >= WINDOW / 2 {
            frame(&mut self.out, kind::WINDOW, 0, 0, &(self.unread as u32).to_be_bytes());
            self.unread = 0;
        }
        let body = unpad(flags, data)?;
        let Some(s) = self.streams.get_mut(&id).filter(|s| s.end.is_none()) else { return Ok(()) };
        s.unread += data.len();
        let last = flags & END_STREAM != 0;
        let fault = if s.head.is_none() {
            Some((code::PROTOCOL, "content before headers"))
        } else if s.unread > STREAM_WINDOW {
            Some((code::FLOW, "the server overran the window of a stream"))
        } else if s.taken {
            None
        } else if s.body.len() + body.len() > MAX_BODY as usize {
            Some((code::CANCEL, "the answer is too large"))
        } else if !s.share.grow(body.len(), s.head.as_ref().and_then(|h| find(&h.1, "content-length")?.trim().parse().ok())) {
            Some((code::CANCEL, "too much data at once"))
        } else {
            None
        };
        if let Some((code, text)) = fault {
            self.reset(id, code, Fail::bad(text));
            return Ok(());
        }
        if !body.is_empty() {
            s.body.extend_from_slice(body);
            s.got += body.len() as u64;
            s.progress = Instant::now();
        }
        if last {
            if let Err(text) = s.complete() {
                self.reset(id, code::PROTOCOL, Fail::bad(text));
            }
        } else if s.taken {
            s.ready.notify_all();
        } else if s.unread >= STREAM_WINDOW / 2 {
            frame(&mut self.out, kind::WINDOW, 0, id, &(s.unread as u32).to_be_bytes());
            s.unread = 0;
        }
        Ok(())
    }

    /// Kończy blok nagłówków, jeśli to jego ostatnia ramka.
    fn headers(&mut self, flags: u8) -> Result<(), Broken> {
        if flags & END_HEADERS == 0 {
            return Ok(());
        }
        let Some(b) = self.block.take() else { return Ok(()) };
        // Także nagłówki porzuconej odpowiedzi zmieniają tablicę, więc trzeba je rozkodować.
        let fields = self.decoder.decode(&b.data, MAX_HEADERS as usize).ok_or((code::COMPRESSION, "wrong headers"))?;
        let Some(s) = self.streams.get_mut(&b.id).filter(|s| s.end.is_none()) else { return Ok(()) };
        s.progress = Instant::now();
        let fine = if s.head.is_some() {
            // Nagłówki po treści. Nic z nich nie potrzebujemy.
            b.last && valid(&fields)
        } else {
            match head(fields) {
                // Odpowiedzi 1xx tylko zapowiadają właściwą.
                Some((100..200, _)) => !b.last,
                h => {
                    s.head = h;
                    // Whoever wants the content as it comes can start taking it.
                    s.ready.notify_all();
                    s.head.is_some()
                }
            }
        };
        let end = if !fine { Err("invalid headers") } else if b.last { s.complete() } else { Ok(()) };
        if let Err(text) = end {
            self.reset(b.id, code::PROTOCOL, Fail::bad(text));
        }
        Ok(())
    }

    fn settings(&mut self, flags: u8, data: &[u8]) -> Result<(), Broken> {
        let ack = flags & ACK != 0;
        if !data.len().is_multiple_of(6) || ack && !data.is_empty() {
            return Err((code::SIZE, "settings of a wrong length"));
        }
        for s in data.chunks_exact(6) {
            let value = number(&s[2..]);
            match number(&s[..2]) {
                1 => self.encoder.limit(value as usize),
                2 if value != 0 => return Err((code::PROTOCOL, "wrong settings")),
                3 => self.max_streams = value as usize,
                4 => {
                    let new = value as i64;
                    let change = new - self.stream_window;
                    if new > i32::MAX as i64 || self.streams.values().any(|s| s.send + change > i32::MAX as i64) {
                        return Err((code::FLOW, "a window that is too large"));
                    }
                    self.stream_window = new;
                    for s in self.streams.values_mut() {
                        s.send += change;
                        s.ready.notify_all();
                    }
                }
                5 if !(1 << 14..1 << 24).contains(&value) => return Err((code::PROTOCOL, "wrong settings")),
                _ => {}
            }
        }
        if ack { Ok(()) } else { self.reply(kind::SETTINGS, &[]) }
    }
}

pub struct Connection {
    sock: TcpStream,
    state: Mutex<State>,
    /// Zwolniło się miejsce na nowe żądanie albo nie warto już na nie czekać.
    slots: Condvar,
}

impl Connection {
    /// Przejmuje połączenie po uzgodnieniu `h2` przez ALPN.
    pub fn start(sock: TcpStream, mut tls: rustls::ClientConnection) -> io::Result<Arc<Self>> {
        // Ilości danych do wysłania pilnujemy sami.
        tls.set_buffer_limit(None);
        let c = Arc::new(Connection { sock, state: Mutex::new(State::new(tls)), slots: Condvar::new() });
        let reader = c.clone();
        std::thread::Builder::new().name("http2".into()).stack_size(256 << 10).spawn(move || reader.read())?;
        Ok(c)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Czy można wysłać tu kolejne żądanie. Takie, którego nie wolno powtórzyć, wymaga połączenia
    /// potwierdzonego przed chwilą.
    pub fn accepts(&self, repeatable: bool) -> bool {
        let s = self.lock();
        s.dead.is_none() && !s.leaving && s.next < 1 << 31 && (repeatable || s.heard.elapsed() < DOUBT)
    }

    /// Następne żądania pójdą innym połączeniem. To zamknie się, gdy skończy zaczęte.
    pub fn retire(&self) {
        let mut s = self.lock();
        s.leaving = true;
        let idle = s.streams.is_empty();
        self.slots.notify_all();
        drop(s);
        if idle {
            self.close();
        }
    }

    pub fn close(&self) {
        self.part(self.lock(), code::NONE, Fail::lost("the connection is closed"));
    }

    /// Kończy połączenie i podaje serwerowi powód. Może właśnie pisać inny wątek:
    /// wtedy to on wyśle pożegnanie, a gniazdo zamyka ten, kto pisze ostatni.
    fn part(&self, mut s: MutexGuard<State>, code: u32, fail: Fail) {
        if s.dead.is_none() {
            let mut last = [0; 8];
            last[4..].copy_from_slice(&code.to_be_bytes());
            frame(&mut s.out, kind::GOAWAY, 0, 0, &last);
            self.end(&mut s, fail);
            drop(self.flush(s));
        }
    }

    /// Zrywa połączenie od razu.
    fn kill(&self, s: &mut State, fail: Fail) {
        if s.dead.is_none() {
            self.end(s, fail);
            // Budzi też wątek odczytu.
            let _ = self.sock.shutdown(Shutdown::Both);
        }
    }

    fn end(&self, s: &mut State, fail: Fail) {
        s.dead = Some(fail);
        s.streams.values_mut().for_each(|s| s.finish(Err(fail)));
        self.slots.notify_all();
    }

    /// Wysyła wszystko, co czeka. Samo wysyłanie nie trzyma blokady, bo wolny serwer zatrzymałby też odczyt.
    fn flush<'a>(&'a self, mut s: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        if s.writing {
            return s;
        }
        s.writing = true;
        while !s.out.is_empty() || s.tls.wants_write() {
            let mut sealed = Vec::new();
            let data = std::mem::take(&mut s.out);
            s.replies = 0;
            let mut seal = || -> io::Result<()> {
                s.tls.writer().write_all(&data)?;
                if s.dead.is_some() {
                    s.tls.send_close_notify();
                }
                while s.tls.wants_write() {
                    s.tls.write_tls(&mut sealed)?;
                }
                Ok(())
            };
            let ok = seal().is_ok();
            drop(s);
            let ok = ok && (&self.sock).write_all(&sealed).is_ok();
            s = self.lock();
            if !ok {
                self.kill(&mut s, Fail::lost("the data could not be sent"));
                break;
            }
        }
        s.writing = false;
        if s.dead.is_some() {
            let _ = self.sock.shutdown(Shutdown::Both);
        }
        s
    }

    /// Pętla wątku odczytu.
    fn read(&self) {
        let mut sealed = vec![0; 32 << 10];
        let mut plain = Vec::new();
        loop {
            let n = match (&self.sock).read(&mut sealed) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => 0,
                Err(_) => break,
            };
            let mut s = self.lock();
            if s.dead.is_some() {
                return;
            }
            if s.streams.is_empty() && s.used.elapsed() >= IDLE {
                s.leaving = true;
                drop(s);
                return self.close();
            }
            if n == 0 {
                continue;
            }
            s.heard = Instant::now();
            let mut input = &sealed[..n];
            let mut open = true;
            while open && !input.is_empty() {
                let ok = s.tls.read_tls(&mut input).is_ok_and(|n| n > 0) && s.tls.process_new_packets().is_ok();
                // Brak danych to tutaj błąd `WouldBlock`, a zwykły koniec oznacza pożegnanie serwera.
                open = ok && matches!(s.tls.reader().read_to_end(&mut plain), Err(e) if e.kind() == ErrorKind::WouldBlock);
                if let Err((code, text)) = s.receive(&mut plain) {
                    return self.part(s, code, Fail::bad(text));
                }
            }
            self.slots.notify_all();
            s = self.flush(s);
            if !open {
                return self.kill(&mut s, Fail::lost("the server dropped the connection"));
            }
        }
        self.kill(&mut self.lock(), Fail::lost("the server dropped the connection"));
    }

    /// Wysyła jedno żądanie i czeka na całą odpowiedź. Przerwane kończy tylko swój strumień.
    pub fn send(self: &Arc<Self>, req: &Request, headers: &Headers, cancel: &Cancel, share: &mut Share, out: &mut Out) -> Result<Raw, Fail> {
        let ready = Arc::new(Condvar::new());
        let (c, wake) = (self.clone(), ready.clone());
        // Blokada stanu gwarantuje, że wątek już czeka albo dopiero sprawdzi, czy go przerwano.
        // Strażnik ginie po niej, bo powstał wcześniej.
        let _watch = cancel.watch(move || {
            let _state = c.lock();
            wake.notify_all();
            c.slots.notify_all();
        }).map_err(|_| Fail::cancelled())?;
        let mut s = self.slot(req.rank == Rank::Late, cancel)?;
        let id = s.next;
        s.next += 2;
        let length = req.body.len().to_string();
        let names: Vec<String> = headers.iter().map(|h| h.0.to_ascii_lowercase()).collect();
        let authority = req.url.authority();
        // Pierwszeństwo według RFC 9218: dokument, potem style i fonty, na końcu obrazy.
        let priority = match req.rank {
            _ if req.navigation => "u=0, i",
            Rank::Now => "u=1",
            Rank::Soon => "u=3",
            Rank::Late => "u=5, i",
        };
        let mut fields = vec![(":method", &*req.method), (":authority", &authority), (":scheme", &req.url.scheme), (":path", &req.url.path)];
        // Nagłówki dotyczące samego połączenia w HTTP/2 nie istnieją.
        let own = |n: &str| !matches!(n, "host" | "connection" | "keep-alive" | "proxy-connection" | "transfer-encoding" | "upgrade" | "te" | "content-length");
        fields.extend(names.iter().zip(headers).filter(|(n, _)| own(n)).map(|(n, h)| (&**n, &*h.1)));
        if !names.iter().any(|n| n == "priority") {
            fields.push(("priority", priority));
        }
        if !req.reads() || !req.body.is_empty() {
            fields.push(("content-length", &length));
        }
        let block = s.encoder.encode(fields);
        let mut parts = block.chunks(MAX_FRAME).peekable();
        let mut kind = kind::HEADERS;
        while let Some(part) = parts.next() {
            let end = if parts.peek().is_none() { END_HEADERS } else { 0 };
            let last = if kind == kind::HEADERS && req.body.is_empty() { END_STREAM } else { 0 };
            frame(&mut s.out, kind, end | last, id, part);
            kind = kind::CONTINUATION;
        }
        let now = Instant::now();
        let stream = Stream { share: share.take(), ready: ready.clone(), head: None, body: Vec::new(), got: 0, taken: false, end: None, send: s.stream_window, unread: 0, head_only: req.method == "HEAD", progress: now };
        s.streams.insert(id, stream);
        let doubt = s.heard.elapsed() >= DOUBT;
        if doubt {
            frame(&mut s.out, kind::PING, 0, 0, &[0; 8]);
        }
        let mut s = self.flush(s);
        let (mut asked, mut saved) = (false, None);
        // Treść czyta się porcjami i bez blokady, bo może leżeć na dysku.
        let (mut body, mut left) = (req.body.read(), req.body.len());
        let mut chunk = Vec::new();
        loop {
            let (window, heard) = (s.send, s.heard);
            let Some(st) = s.streams.get_mut(&id) else { return Err(Fail::bad("a lost answer")) };
            if st.end.is_some() {
                break;
            }
            if cancel.cancelled() {
                s.reset(id, code::CANCEL, Fail::cancelled());
                break;
            }
            if left == 0
                && let Some((status, headers)) = st.head.clone()
                && !asked
            {
                asked = true;
                drop(s);
                let taken = out.takes(status, &headers);
                s = self.lock();
                if taken && let Some(st) = s.streams.get_mut(&id) {
                    st.taken = true;
                    drop(s);
                    saved = Some(out.copy(&headers, Incoming { c: self, id, ready: &ready, cancel, now: vec![], at: 0 }));
                    s = self.lock();
                    s.reset(id, code::CANCEL, Fail::bad("could not save the response"));
                    break;
                }
                continue;
            }
            if left > 0 && chunk.is_empty() {
                drop(s);
                chunk.resize(left.min(MAX_FRAME as u64) as usize, 0);
                let read = body.read_exact(&mut chunk);
                s = self.lock();
                if read.is_err() {
                    s.reset(id, code::CANCEL, Fail::bad("could not read the file being sent"));
                    break;
                }
                continue;
            }
            let part = chunk.len().min(st.send.min(window).max(0) as usize);
            if part > 0 {
                let now: Vec<u8> = chunk.drain(..part).collect();
                left -= part as u64;
                st.send -= part as i64;
                st.progress = Instant::now();
                s.send -= part as i64;
                frame(&mut s.out, kind::DATA, if left == 0 { END_STREAM } else { 0 }, id, &now);
                s = self.flush(s);
                continue;
            }
            let mut wait = TIMEOUT.saturating_sub(st.progress.elapsed());
            if wait.is_zero() {
                self.expire(&mut s, id);
                break;
            }
            if doubt && heard < now {
                let alive = ALIVE.saturating_sub(now.elapsed());
                if alive.is_zero() {
                    self.kill(&mut s, Fail::lost("the connection died during a break"));
                    break;
                }
                wait = wait.min(alive);
            }
            s = ready.wait_timeout(s, wait).unwrap().0;
        }
        let Some(st) = s.streams.remove(&id) else { return Err(Fail::bad("a lost answer")) };
        *share = st.share;
        s.used = Instant::now();
        if left > 0 && matches!(st.end, Some(Ok(()))) {
            // Serwer odpowiedział, nie czekając na resztę treści.
            frame(&mut s.out, kind::RESET, 0, id, &code::NONE.to_be_bytes());
        }
        self.slots.notify_all();
        let s = self.flush(s);
        let done = s.leaving && s.streams.is_empty();
        drop(s);
        if done {
            self.close();
        }
        if let Some(Err(e)) = saved {
            // Powód z sieci jest dokładniejszy niż błąd dekodera, który nie dostał reszty danych.
            return Err(match st.end {
                Some(Err(f)) if f.kind != ErrorKind::InvalidData => f,
                _ => Fail::new(Again::Never, e.kind(), "could not save the response"),
            });
        }
        match (st.end, st.head) {
            (Some(Ok(())), Some((status, headers))) => Ok(Raw { status, headers, body: st.body.into() }),
            (Some(Err(f)), _) => Err(f),
            _ => Err(Fail::bad("an answer without headers")),
        }
    }

    /// Odpowiedź utknęła. Gdy milczy całe połączenie, następne żądania mają dostać nowe.
    fn expire(&self, s: &mut State, id: u32) {
        s.reset(id, code::CANCEL, Fail::new(Again::Never, ErrorKind::TimedOut, "the server doesn't answer"));
        if s.heard.elapsed() >= TIMEOUT {
            self.kill(s, Fail::new(Again::Never, ErrorKind::TimedOut, "the server doesn't answer"));
        }
    }

    /// Czeka na miejsce wśród równoczesnych żądań. Obrazy przepuszczają przodem style i fonty.
    fn slot(&self, late: bool, cancel: &Cancel) -> Result<MutexGuard<'_, State>, Fail> {
        let start = Instant::now();
        let mut s = self.lock();
        s.used = start;
        let mut waits = false;
        let result = loop {
            if cancel.cancelled() {
                break Err(Fail::cancelled());
            }
            if s.dead.is_some() || s.leaving || s.next >= 1 << 31 {
                break Err(Fail::new(Again::Safe, ErrorKind::ConnectionAborted, "the connection is closed"));
            }
            if s.streams.len() < s.max_streams && !(late && s.urgent > 0) {
                break Ok(());
            }
            if start.elapsed().min(s.heard.elapsed()) >= TIMEOUT {
                break Err(Fail::new(Again::Never, ErrorKind::TimedOut, "the server takes no requests"));
            }
            if !late && !waits {
                waits = true;
                s.urgent += 1;
            }
            s = self.slots.wait_timeout(s, TIMEOUT / 4).unwrap().0;
        };
        if waits {
            s.urgent -= 1;
            self.slots.notify_all();
        }
        result.map(|_| s)
    }
}

/// Treść odpowiedzi czytana na bieżąco przez wątek żądania.
struct Incoming<'a> {
    c: &'a Connection,
    id: u32,
    ready: &'a Condvar,
    cancel: &'a Cancel,
    now: Vec<u8>,
    at: usize,
}

impl Read for Incoming<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at == self.now.len() {
            (self.at, self.now) = (0, Vec::new());
            let mut s = self.c.lock();
            loop {
                let Some(st) = s.streams.get_mut(&self.id) else { return Ok(0) };
                if !st.body.is_empty() {
                    self.now = std::mem::take(&mut st.body);
                    st.progress = Instant::now();
                    let read = std::mem::take(&mut st.unread) as u32;
                    if st.end.is_none() && read > 0 {
                        frame(&mut s.out, kind::WINDOW, 0, self.id, &read.to_be_bytes());
                        drop(self.c.flush(s));
                    }
                    break;
                }
                if let Some(end) = st.end {
                    return end.map(|_| 0).map_err(Into::into);
                }
                if self.cancel.cancelled() {
                    s.reset(self.id, code::CANCEL, Fail::cancelled());
                    continue;
                }
                let wait = TIMEOUT.saturating_sub(st.progress.elapsed());
                if wait.is_zero() {
                    self.c.expire(&mut s, self.id);
                    continue;
                }
                s = self.ready.wait_timeout(s, wait).unwrap().0;
            }
        }
        let n = buf.len().min(self.now.len() - self.at);
        buf[..n].copy_from_slice(&self.now[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests;
