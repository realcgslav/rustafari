//! A file that arrives from the network while it plays. Only a window around the current place stays in memory.

use crate::demux::Source;
use rf_net::Cancel;
use std::{
    collections::VecDeque,
    io,
    ops::Range,
    sync::{Arc, Condvar, Mutex},
};

/// How much is fetched ahead and how much stays behind, for a short jump back.
pub const AHEAD: u64 = 12 << 20;
const BEHIND: u64 = 2 << 20;
/// A file up to this size stays whole, so a short film in a loop is fetched once.
const SMALL: u64 = 16 << 20;
/// It is quicker to wait for a place this close than to ask for it anew.
const NEAR: u64 = 512 << 10;
const BLOCK: usize = 64 << 10;
const ATTEMPTS: u32 = 4;

/// What comes from a server.
pub enum Part<'a> {
    /// Where the data really starts and how long the file is.
    Head { from: u64, size: Option<u64> },
    Data(&'a [u8]),
}

/// Asks for a file from the given place and passes on what comes, as long as it is told to go on.
pub type Fetch = Arc<dyn Fn(u64, &Cancel, &mut dyn FnMut(Part) -> bool) -> io::Result<()> + Send + Sync>;

#[derive(Default)]
struct Window {
    start: u64,
    /// How much may come ahead of the reader.
    most: u64,
    /// The reader should stop waiting, because its place no longer matters.
    hurry: bool,
    blocks: VecDeque<Vec<u8>>,
    len: u64,
    size: Option<u64>,
    /// Where the reader is.
    at: u64,
    /// Changes when the reader jumps, so an old answer knows that nobody wants it.
    turn: u64,
    /// The turn a request should be made for.
    asked: Option<u64>,
    loading: bool,
    failed: Option<(io::ErrorKind, String)>,
    closed: bool,
    cancel: Arc<Cancel>,
    running: bool,
    /// How many of the bytes that come next lie before the window.
    ahead: u64,
    /// Bytes that came in all, for the measure of progress.
    total: u64,
}

impl Window {
    fn end(&self) -> u64 {
        self.start + self.len
    }

    fn small(&self) -> bool {
        self.size.is_some_and(|s| s <= SMALL)
    }

    fn push(&mut self, mut data: &[u8]) {
        self.len += data.len() as u64;
        self.total += data.len() as u64;
        while !data.is_empty() {
            if self.blocks.back().is_none_or(|b| b.len() == BLOCK) {
                self.blocks.push_back(Vec::with_capacity(BLOCK));
            }
            let b = self.blocks.back_mut().unwrap();
            let n = data.len().min(BLOCK - b.len());
            b.extend_from_slice(&data[..n]);
            data = &data[n..];
        }
    }

    fn copy(&self, at: u64, buf: &mut [u8]) -> usize {
        let from = (at - self.start) as usize;
        let mut n = 0;
        // All blocks but the last are full.
        let mut place = (from / BLOCK, from % BLOCK);
        while n < buf.len() {
            let Some(part) = self.blocks.get(place.0).and_then(|b| b.get(place.1..)).filter(|p| !p.is_empty()) else { break };
            let k = part.len().min(buf.len() - n);
            buf[n..n + k].copy_from_slice(&part[..k]);
            n += k;
            place = (place.0 + 1, 0);
        }
        n
    }

    fn trim(&mut self) {
        while !self.small() && self.blocks.len() > 1 && self.at.saturating_sub(self.start) > BEHIND + BLOCK as u64 {
            let b = self.blocks.pop_front().unwrap();
            self.start += b.len() as u64;
            self.len -= b.len() as u64;
        }
    }

    fn full(&self) -> bool {
        self.end() > self.at + if self.small() && self.most >= AHEAD { SMALL } else { self.most }
    }

    fn whole(&self) -> bool {
        self.size == Some(self.end())
    }
}

struct Shared {
    window: Mutex<Window>,
    /// Something in the window has changed.
    moved: Condvar,
    fetch: Fetch,
    /// Called when more data has come.
    news: Box<dyn Fn() + Send + Sync>,
}

/// The end the demuxer reads from.
pub struct Stream(Arc<Shared>);

/// The end others ask about progress.
#[derive(Clone)]
pub struct Progress(Arc<Shared>);

/// How a file is coming in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    pub parts: Vec<Range<u64>>,
    pub size: Option<u64>,
    /// Whether data is still expected for the window.
    pub loading: bool,
    /// Whether as much is there as we want for now.
    pub plenty: bool,
    pub total: u64,
}

impl Stream {
    pub fn new(fetch: Fetch, news: impl Fn() + Send + Sync + 'static) -> Stream {
        Stream(Arc::new(Shared { window: Mutex::new(Window { most: AHEAD, ..Window::default() }), moved: Condvar::new(), fetch, news: Box::new(news) }))
    }

    pub fn progress(&self) -> Progress {
        Progress(self.0.clone())
    }
}

impl Progress {
    pub fn loaded(&self) -> Loaded {
        let w = self.0.window.lock().unwrap();
        let parts = if w.len > 0 { vec![w.start..w.end()] } else { vec![] };
        // Little is wanted before somebody plays the film, but that is all there will be for now.
        Loaded { parts, size: w.size, loading: w.loading && !w.full(), plenty: w.full() || w.whole(), total: w.total }
    }

    /// Changes how much may come ahead of the reader.
    pub fn ahead(&self, most: u64) {
        self.0.window.lock().unwrap().most = most;
        self.0.moved.notify_all();
    }

    /// Makes a reader that waits for data give up.
    pub fn hurry(&self) {
        self.0.window.lock().unwrap().hurry = true;
        self.0.moved.notify_all();
    }

    /// The reader has heard of the jump. What it waits for from now on matters.
    pub fn calm(&self) {
        self.0.window.lock().unwrap().hurry = false;
    }

    /// Hangs up, but keeps what has come. The next read goes on from there.
    pub fn rest(&self) {
        let mut w = self.0.window.lock().unwrap();
        if w.loading {
            w.turn += 1;
            (w.asked, w.loading) = (None, false);
            std::mem::take(&mut w.cancel).cancel();
            self.0.moved.notify_all();
        }
    }

    /// Nobody will read any more.
    pub fn close(&self) {
        let mut w = self.0.window.lock().unwrap();
        w.closed = true;
        w.blocks = VecDeque::new();
        let cancel = w.cancel.clone();
        drop(w);
        cancel.cancel();
        self.0.moved.notify_all();
    }
}

impl Shared {
    /// Starts fetching from the place `at`.
    fn jump(self: &Arc<Self>, w: &mut Window, at: u64) {
        w.turn += 1;
        if at != w.end() {
            (w.start, w.len) = (at, 0);
            w.blocks.clear();
        }
        (w.asked, w.loading) = (Some(w.turn), true);
        std::mem::take(&mut w.cancel).cancel();
        if !std::mem::replace(&mut w.running, true) {
            let shared = self.clone();
            std::thread::Builder::new().name("media-net".into()).stack_size(256 << 10).spawn(move || shared.work()).expect("a thread");
        }
        self.moved.notify_all();
    }

    /// Fetches what the reader asks for until there is nothing to do.
    fn work(self: Arc<Self>) {
        let mut failures = 0;
        let mut w = self.window.lock().unwrap();
        loop {
            let Some(turn) = w.asked.take() else {
                w.loading = false;
                w.running = false;
                self.moved.notify_all();
                return;
            };
            let (from, cancel, before) = (w.end(), w.cancel.clone(), w.total);
            drop(w);
            let done = (self.fetch)(from, &cancel, &mut |part| self.take(turn, part));
            w = self.window.lock().unwrap();
            if w.closed {
                w.running = false;
                return;
            }
            if w.turn != turn {
                failures = 0;
                continue;
            }
            failures = if w.total > before { 0 } else { failures + 1 };
            let short = w.size.is_some_and(|s| w.end() < s);
            match done {
                Ok(()) if !short => w.size = Some(w.end()),
                // A server tired of waiting, or a broken connection: the rest is fetched from where it stopped.
                _ if failures < ATTEMPTS && short => w.asked = Some(turn),
                Err(e) => w.failed = Some((e.kind(), e.to_string())),
                Ok(()) => w.failed = Some((io::ErrorKind::UnexpectedEof, "the file ends too early".into())),
            }
        }
    }

    /// Takes a part of an answer. Waits when there is enough. `false` means nobody wants the rest.
    fn take(&self, turn: u64, part: Part) -> bool {
        let mut w = self.window.lock().unwrap();
        if w.closed || w.turn != turn {
            return false;
        }
        match part {
            Part::Head { from, size } => {
                w.size = size.or(w.size);
                // A server that can't start in the middle starts from the beginning, and what comes first is passed over.
                w.ahead = w.end().saturating_sub(from);
            }
            Part::Data(data) => {
                let skip = w.skipped(data.len());
                w.push(&data[skip..]);
                self.moved.notify_all();
                drop(w);
                (self.news)();
                w = self.window.lock().unwrap();
                while w.turn == turn && !w.closed && w.full() {
                    w = self.moved.wait(w).unwrap();
                }
            }
        }
        !w.closed && w.turn == turn
    }
}

impl Window {
    /// How much of the next `n` bytes lies before the window.
    fn skipped(&mut self, n: usize) -> usize {
        let k = self.ahead.min(n as u64);
        self.ahead -= k;
        k as usize
    }
}

impl Source for Stream {
    fn read(&mut self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        let shared = &self.0;
        let mut w = shared.window.lock().unwrap();
        w.at = at;
        loop {
            if w.closed {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "closed"));
            }
            if buf.is_empty() || w.size.is_some_and(|s| at >= s) {
                return Ok(0);
            }
            if at >= w.start && at < w.end() {
                w.hurry = false;
                let n = w.copy(at, buf);
                w.at = at + n as u64;
                let was = w.start;
                w.trim();
                if w.start != was || w.loading {
                    shared.moved.notify_all();
                }
                return Ok(n);
            }
            if std::mem::take(&mut w.hurry) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "somebody jumped elsewhere"));
            }
            if let Some((kind, text)) = &w.failed {
                return Err(io::Error::new(*kind, text.clone()));
            }
            let coming = w.loading && at >= w.start && at <= w.end() + NEAR;
            if !coming {
                shared.jump(&mut w, at);
            }
            shared.moved.notify_all();
            w = shared.moved.wait(w).unwrap();
        }
    }

    fn size(&self) -> Option<u64> {
        self.0.window.lock().unwrap().size
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.progress().close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn file(n: usize) -> Arc<Vec<u8>> {
        Arc::new((0..n).map(|i| (i / 3 % 251) as u8).collect())
    }

    /// A server with this file. It breaks the connection after `limit` bytes.
    fn server(data: Arc<Vec<u8>>, ranges: bool, limit: usize, sent: Arc<AtomicU64>) -> Fetch {
        Arc::new(move |from, cancel, sink| {
            let from = if ranges { from as usize } else { 0 };
            if !sink(Part::Head { from: from as u64, size: Some(data.len() as u64) }) {
                return Ok(());
            }
            for c in data[from..].chunks(10_000).take(limit / 10_000) {
                sent.fetch_add(c.len() as u64, Ordering::Relaxed);
                if cancel.cancelled() || !sink(Part::Data(c)) {
                    return Ok(());
                }
            }
            if from + limit < data.len() { Err(io::ErrorKind::ConnectionReset.into()) } else { Ok(()) }
        })
    }

    fn check(s: &mut Stream, data: &[u8], at: usize, n: usize) {
        let (mut buf, mut have) = (vec![0; n], 0);
        while have < n {
            let k = s.read((at + have) as u64, &mut buf[have..]).unwrap();
            assert!(k > 0, "the end came too early at {}", at + have);
            have += k;
        }
        assert!(buf == data[at..at + n]);
    }

    #[test]
    fn jumps_and_stays_small() {
        let (data, sent) = (file(60 << 20), Arc::new(AtomicU64::new(0)));
        for ranges in [true, false] {
            let mut s = Stream::new(server(data.clone(), ranges, usize::MAX / 2, sent.clone()), || {});
            check(&mut s, &data, 0, 100);
            // The end first, as in a file with its tables behind the data, and back.
            check(&mut s, &data, (60 << 20) - 50, 50);
            check(&mut s, &data, 1000, 5 << 20);
            check(&mut s, &data, 100_000, 5000);
            assert_eq!(s.read(60 << 20, &mut [0; 9]).unwrap(), 0);
            check(&mut s, &data, 20 << 20, 30 << 20);
            let l = s.progress().loaded();
            assert!(l.parts[0].end - l.parts[0].start <= AHEAD + BEHIND + (1 << 20), "{l:?}");
        }
    }

    #[test]
    fn a_small_file_is_fetched_once_and_a_broken_connection_continues() {
        let (data, sent) = (file(3 << 20), Arc::new(AtomicU64::new(0)));
        let mut s = Stream::new(server(data.clone(), true, 500_000, sent.clone()), || {});
        for _ in 0..3 {
            check(&mut s, &data, 0, 3 << 20);
        }
        assert_eq!(sent.load(Ordering::Relaxed), 3 << 20);
        let mut s = Stream::new(Arc::new(|_, _, _| Err(io::ErrorKind::NotFound.into())), || {});
        assert_eq!(s.read(0, &mut [0; 9]).unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
