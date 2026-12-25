//! Sound through PulseAudio, or through PipeWire, which speaks the same language. We talk to the server's socket ourselves:
//! a few messages are enough, and no library has to be loaded.

use super::{Supply, Voice};
use std::{
    env,
    io::{self, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

/// The oldest version of the protocol that has everything we use. Servers go down to it, so we don't have to follow theirs.
const VERSION: u32 = 13;
const ERROR: u32 = 0;
const REPLY: u32 = 2;
const CREATE: u32 = 3;
const AUTH: u32 = 8;
const NAME: u32 = 9;
const LATENCY: u32 = 14;
const CORK: u32 = 41;
const FLUSH: u32 = 42;
const REQUEST: u32 = 61;
const KILLED: u32 = 64;
const NONE: u32 = u32::MAX;
/// How much sound waits in the server. Less makes the sound break under load, more makes it late.
const WAITING: Duration = Duration::from_millis(100);
/// A pair of samples in bytes.
const PAIR: usize = 8;

/// A message being written. Every value has a letter for its type before it.
struct Words(Vec<u8>);

impl Words {
    fn new(command: u32, tag: u32) -> Words {
        Words(vec![]).u32(command).u32(tag)
    }

    fn u32(mut self, v: u32) -> Words {
        self.0.push(b'L');
        self.0.extend(v.to_be_bytes());
        self
    }

    fn text(mut self, s: Option<&str>) -> Words {
        match s {
            None => self.0.push(b'N'),
            Some(s) => {
                self.0.push(b't');
                self.0.extend(s.bytes());
                self.0.push(0);
            }
        }
        self
    }

    fn yes(mut self, on: bool) -> Words {
        self.0.push(if on { b'1' } else { b'0' });
        self
    }

    fn raw(mut self, b: &[u8]) -> Words {
        self.0.extend(b);
        self
    }

    /// Names and values that describe the stream to the user.
    fn list(mut self, items: &[(&str, &str)]) -> Words {
        self.0.push(b'P');
        for (k, v) in items {
            let n = v.len() as u32 + 1;
            self = self.text(Some(k)).u32(n);
            self.0.push(b'x');
            self.0.extend(n.to_be_bytes());
            self.0.extend(v.bytes());
            self.0.push(0);
        }
        self.0.push(b'N');
        self
    }
}

/// A message being read. A wrong type gives `None`.
struct Reading<'a>(&'a [u8]);

impl Reading<'_> {
    fn take<const N: usize>(&mut self, kind: u8) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_at_checked(N + 1)?;
        self.0 = rest;
        (head[0] == kind).then(|| head[1..].try_into().unwrap())
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(b'L').map(u32::from_be_bytes)
    }

    fn i64(&mut self) -> Option<i64> {
        self.take(b'r').map(i64::from_be_bytes)
    }

    fn time(&mut self) -> Option<u64> {
        self.take(b'U').map(u64::from_be_bytes)
    }
}

/// The head of every piece: its length and channel. The other fields are for things we don't use.
fn head(len: usize, channel: u32) -> [u8; 20] {
    let mut h = [0; 20];
    h[..4].copy_from_slice(&(len as u32).to_be_bytes());
    h[4..8].copy_from_slice(&channel.to_be_bytes());
    h
}

struct Writer {
    socket: UnixStream,
    tag: u32,
    /// How many pairs the server still wants.
    wanted: usize,
    paused: bool,
}

impl Writer {
    fn say(&mut self, w: Words) -> io::Result<()> {
        let mut out = head(w.0.len(), NONE).to_vec();
        out.extend(w.0);
        self.socket.write_all(&out)
    }

    fn command(&mut self, command: u32) -> Words {
        self.tag += 1;
        Words::new(command, self.tag)
    }
}

pub struct Stream {
    writer: Mutex<Writer>,
    index: u32,
    supply: Arc<dyn Supply>,
    rate: u32,
}

fn socket() -> Option<PathBuf> {
    if let Some(s) = env::var_os("PULSE_SERVER") {
        // The user's word goes first, also when it names something we can't reach.
        return s.to_str()?.split_whitespace().find_map(|s| s.rsplit_once("unix:").map(|s| s.1).or(s.starts_with('/').then_some(s))).map(PathBuf::from);
    }
    Some(PathBuf::from(env::var_os("PULSE_RUNTIME_PATH").map(PathBuf::from).or_else(|| Some(PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?).join("pulse")))?.join("native")))
}

/// What proves that we are the same user, for servers that ask.
fn cookie() -> [u8; 256] {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let places = [env::var_os("PULSE_COOKIE").map(PathBuf::from).unwrap_or_default(), home.join(".config/pulse/cookie"), home.join(".pulse-cookie")];
    let mut out = [0; 256];
    if let Some(b) = places.iter().filter_map(|p| std::fs::read(p).ok()).find(|b| b.len() == 256) {
        out.copy_from_slice(&b);
    }
    out
}

fn message(from: &mut impl Read) -> io::Result<(u32, Vec<u8>)> {
    let mut h = [0; 20];
    from.read_exact(&mut h)?;
    let word = |i: usize| u32::from_be_bytes(h[i..i + 4].try_into().unwrap());
    if word(0) > 1 << 20 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut b = vec![0; word(0) as usize];
    from.read_exact(&mut b)?;
    Ok((word(4), b))
}

/// Waits for the answer to the message `tag`.
fn reply(from: &mut impl Read, tag: u32) -> io::Result<Vec<u8>> {
    loop {
        let (channel, b) = message(from)?;
        let mut r = Reading(&b);
        if channel != NONE {
            continue;
        }
        match (r.u32(), r.u32()) {
            (Some(REPLY), Some(t)) if t == tag => return Ok(r.0.to_vec()),
            (Some(ERROR), Some(t)) if t == tag => return Err(io::Error::other("the sound server said no")),
            _ => {}
        }
    }
}

impl Stream {
    pub fn open(rate: u32, supply: Arc<dyn Supply>) -> io::Result<Arc<dyn Voice>> {
        let socket = UnixStream::connect(socket().ok_or(io::ErrorKind::NotFound)?)?;
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut from = BufReader::with_capacity(4096, socket.try_clone()?);
        let mut w = Writer { socket, tag: 0, wanted: 0, paused: true };
        let mut hello = w.command(AUTH).u32(VERSION);
        hello.0.push(b'x');
        let hello = hello.raw(&256u32.to_be_bytes()).raw(&cookie());
        w.say(hello)?;
        reply(&mut from, w.tag)?;
        let id = std::process::id().to_string();
        let name = w.command(NAME).list(&[("application.name", "Rustafari"), ("application.process.id", &id), ("application.icon_name", "rustafari")]);
        w.say(name)?;
        reply(&mut from, w.tag)?;
        let waiting = (WAITING.as_secs_f32() * rate as f32) as u32 * PAIR as u32;
        let rate_bytes = rate.to_be_bytes();
        let make = w
            .command(CREATE)
            // Samples of 32-bit floats in the computer's order, two channels: left and right.
            .raw(&[b'a', if cfg!(target_endian = "little") { 5 } else { 6 }, 2, rate_bytes[0], rate_bytes[1], rate_bytes[2], rate_bytes[3]])
            .raw(&[b'm', 2, 1, 2])
            // Any device, by number and by name.
            .u32(NONE)
            .text(None)
            // The longest queue, whether it starts paused, how much should wait, how much has to be there to start, and the smallest request.
            .u32(NONE)
            .yes(true)
            .u32(waiting)
            .u32(waiting / 4)
            .u32(waiting / 4)
            .u32(0)
            // Full volume: ours is already in the samples, and the user's stays as it was.
            .raw(&[b'v', 2, 0, 1, 0, 0, 0, 1, 0, 0]);
        // Remixing, fixed formats, moving between devices, a variable rate, silence.
        let make = [false; 8].iter().fold(make, |m, on| m.yes(*on)).yes(true).list(&[("media.name", "Rustafari"), ("media.role", "video")]);
        w.say(make)?;
        let answer = reply(&mut from, w.tag)?;
        let mut r = Reading(&answer);
        let (Some(index), Some(_), Some(wanted)) = (r.u32(), r.u32(), r.u32()) else { return Err(io::ErrorKind::InvalidData.into()) };
        w.wanted = wanted as usize / PAIR;
        w.socket.set_read_timeout(None)?;
        let stream = Arc::new(Stream { writer: Mutex::new(w), index, supply, rate });
        let weak = Arc::downgrade(&stream);
        std::thread::Builder::new().name("media-sound".into()).stack_size(256 << 10).spawn(move || listen(from, &weak))?;
        Ok(stream)
    }

    /// Asks how late the sound is.
    fn ask(&self, w: &mut Writer) -> io::Result<()> {
        self.supply.asked();
        let m = w.command(LATENCY).u32(self.index).raw(&[b'T', 0, 0, 0, 0, 0, 0, 0, 0]);
        w.say(m)
    }

    fn fill(&self, w: &mut Writer) -> io::Result<()> {
        if w.paused || w.wanted == 0 {
            return Ok(());
        }
        let mut sound = Vec::with_capacity(w.wanted * 2);
        self.supply.take(w.wanted, &mut sound);
        if sound.is_empty() {
            return Ok(());
        }
        w.wanted = w.wanted.saturating_sub(sound.len() / 2);
        for part in sound.chunks(8 << 10) {
            let mut out = Vec::with_capacity(20 + part.len() * 4);
            out.extend(head(part.len() * 4, self.index));
            out.extend(part.iter().flat_map(|v| v.to_ne_bytes()));
            w.socket.write_all(&out)?;
        }
        self.ask(w)
    }

    fn act(&self, f: impl FnOnce(&mut Writer) -> io::Result<()>) {
        let done = f(&mut self.writer.lock().unwrap());
        if done.is_err() {
            self.supply.lost();
        }
    }
}

/// Follows what the server says, until the stream is closed.
fn listen(mut from: BufReader<UnixStream>, stream: &Weak<Stream>) {
    loop {
        let next = message(&mut from);
        let Some(s) = stream.upgrade() else { return };
        let Ok((_, b)) = next else { return s.supply.lost() };
        let mut r = Reading(&b);
        match (r.u32(), r.u32()) {
            (Some(REQUEST), _) => {
                let bytes = r.u32().and_then(|_| r.u32()).unwrap_or(0) as usize;
                s.act(|w| {
                    w.wanted += (bytes / PAIR).min(s.rate as usize);
                    s.fill(w)
                });
            }
            (Some(KILLED), _) => return s.supply.lost(),
            // Only questions about the delay have answers with something in them.
            (Some(REPLY), _) if !r.0.is_empty() => {
                let mut read = || {
                    let (device, _) = (r.time()?, r.time()?);
                    r.0 = r.0.get(1 + 9 + 9..)?;
                    let (written, read) = (r.i64()?, r.i64()?);
                    let queue = written.saturating_sub(read).max(0) as u64 / PAIR as u64 * 1_000_000 / s.rate as u64;
                    Some(Duration::from_micros(device.min(5_000_000) + queue.min(5_000_000)))
                };
                if let Some(delay) = read() {
                    s.supply.heard(delay);
                }
            }
            _ => {}
        }
    }
}

impl Voice for Stream {
    fn pump(&self) {
        self.act(|w| self.fill(w));
    }

    fn pause(&self, on: bool) {
        self.act(|w| {
            if w.paused == on {
                return Ok(());
            }
            w.paused = on;
            let m = w.command(CORK).u32(self.index).yes(on);
            w.say(m)?;
            self.fill(w)
        });
    }

    fn flush(&self) {
        self.act(|w| {
            let m = w.command(FLUSH).u32(self.index);
            w.say(m)
        });
    }

    fn close(&self) {
        _ = self.writer.lock().unwrap().socket.shutdown(std::net::Shutdown::Both);
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.close();
    }
}
