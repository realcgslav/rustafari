//! Plays one file: reads it, has it decoded, keeps picture and sound together and says what is going on.
//!
//! The page sees only [`Player`]: wishes go in, a [`Status`] comes out, pictures go to a [`Screen`]. Inside, one thread reads the
//! file, one listens to the decoder and one watches the clock. When there is sound, the device's clock is the one that
//! counts, because ears notice a gap that eyes forgive.

use crate::{
    decoder::{Answer, Ask, Decoder, SLOT, supported},
    demux::{self, Codec, Micros, Pcm, Track},
    sound::{self, Stretch, Supply, Voice},
    stream::{AHEAD, Fetch, Progress, Stream},
};
use std::{
    collections::VecDeque,
    fs::File,
    io,
    ops::Range,
    os::unix::{fs::FileExt, net::UnixStream},
    sync::{Arc, Condvar, Mutex, MutexGuard, Weak},
    time::{Duration, Instant},
};

/// How far ahead of the clock packets are decoded or wait in the decoder.
const DEPTH: Micros = 1_200_000;
/// The most packets and bytes that wait in the decoder.
const PACKETS: usize = 240;
const WAITING_BYTES: usize = 24 << 20;
/// How much sound has to be there before it starts.
const CUSHION: Micros = 120_000;
/// How early the sound has to be written to be heard in time.
const LEAD: Micros = 100_000;
/// After this long without playing, the decoder ends and gives its memory back.
const REST: Duration = Duration::from_secs(8);
/// What is fetched before anybody presses play.
const TASTE: u64 = 384 << 10;

/// Where pictures go. It gives back the memory of the previous one, to use again.
pub trait Screen: Send + Sync {
    fn show(&self, size: (u32, u32), pixels: Vec<u32>) -> Vec<u32>;
}

/// Why a file doesn't play.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// The file couldn't be fetched.
    Network(String),
    /// It was fine until some place.
    Decode(String),
    /// We can't play this kind of file, or the system has no decoder.
    Unsupported(String),
}

/// What a file has inside.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Content {
    /// The size of the picture on the page.
    pub size: (u32, u32),
    pub video: bool,
    pub audio: bool,
    /// `None` when there is no known end.
    pub duration: Option<Micros>,
}

/// How much is ready, as in `HTMLMediaElement.readyState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub enum Ready {
    #[default]
    Nothing,
    Content,
    Now,
    Next,
    Enough,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub content: Option<Content>,
    pub position: Micros,
    pub ready: Ready,
    pub seeking: bool,
    pub ended: bool,
    pub failure: Option<Failure>,
    pub buffered: Vec<Range<Micros>>,
    /// Whether data is coming in, and how much has come so far.
    pub loading: bool,
    pub total: u64,
    pub shown: u64,
    pub dropped: u64,
}

struct Shot {
    time: Micros,
    slot: u32,
    size: (u32, u32),
}

struct Clip {
    time: Micros,
    /// Pairs of samples.
    data: Vec<f32>,
}

/// What is known about one of the two kinds of tracks.
#[derive(Default)]
struct Lane {
    on: bool,
    /// The time up to which packets have been sent to the decoder, how many wait there and how large they are.
    sent: Micros,
    inside: usize,
    /// The file has no more packets, and everything has come out of the decoder.
    ended: bool,
    done: bool,
}

struct State {
    playing: bool,
    speed: f64,
    volume: f32,
    seek: Option<Micros>,
    closed: bool,
    eager: bool,

    content: Option<Content>,
    failure: Option<Failure>,
    progress: Option<Progress>,
    buffered: Vec<Range<Micros>>,

    /// Pictures and sound.
    lanes: [Lane; 2],
    asks: Option<UnixStream>,
    file: Option<Arc<File>>,
    /// Whether the decoder has been sent away until it is needed.
    asleep: bool,
    turn: u32,
    size: (u32, u32),
    shots: VecDeque<Shot>,
    clips: VecDeque<Clip>,
    rate: u32,

    /// The time at `since`, or at any moment when the clock stands.
    at: Micros,
    since: Option<Instant>,
    /// Whether there is enough to play on.
    primed: bool,
    seeking: bool,
    ended: bool,
    idle: Instant,

    voice: Option<Arc<dyn Voice>>,
    /// The device can't be had, so the clock is the computer's.
    mute: bool,
    /// The time of the next sample for the device, and those times at the moments when the device was asked for its delay.
    written: Micros,
    marks: VecDeque<(u32, Micros)>,
    synced: bool,
    stretch: Option<Stretch>,

    shown: u64,
    dropped: u64,
}

struct Core {
    state: Mutex<State>,
    moved: Condvar,
    screen: Arc<dyn Screen>,
    news: Box<dyn Fn() + Send + Sync>,
}

pub struct Player(Arc<Core>);

impl State {
    fn position(&self) -> Micros {
        let run = self.since.map_or(0, |s| (s.elapsed().as_micros() as f64 * self.speed) as Micros);
        let end = self.content.as_ref().and_then(|c| c.duration).unwrap_or(Micros::MAX);
        (self.at + run).clamp(0, end.max(0))
    }

    fn stop(&mut self) {
        self.at = self.position();
        self.since = None;
    }

    /// The end of the decoded sound.
    fn heard_until(&self) -> Micros {
        self.clips.back().map_or(self.written, |c| c.time + self.length(&c.data))
    }

    fn length(&self, data: &[f32]) -> Micros {
        (data.len() / 2) as i64 * 1_000_000 / self.rate.max(1) as i64
    }

    fn finished(&self) -> bool {
        self.lanes.iter().all(|l| !l.on || l.done) && self.shots.is_empty() && self.clips.is_empty()
    }

    /// Whether the first picture and some sound are there.
    fn can_start(&self) -> bool {
        let [v, a] = &self.lanes;
        let picture = !v.on || v.done || !self.shots.is_empty();
        let cushion = (CUSHION as f64 * self.speed.max(1.0)) as Micros;
        picture && (!a.on || a.done || self.clips.front().is_some_and(|c| self.heard_until() - c.time >= cushion))
    }

    fn ready(&self) -> Ready {
        if self.content.is_none() {
            return Ready::Nothing;
        }
        if self.seeking || self.shown == 0 && self.lanes[0].on && !self.primed {
            return Ready::Content;
        }
        if !self.primed {
            return Ready::Now;
        }
        let now = self.position();
        let end = self.content.as_ref().and_then(|c| c.duration);
        let far = self.buffered.iter().find(|r| r.start <= now + 100_000 && r.end > now).map_or(0, |r| r.end);
        let whole = self.progress.as_ref().is_none_or(|p| p.loaded().plenty) || end.is_some_and(|e| far >= e - 100_000);
        if whole || far - now > 5_000_000 || self.ended { Ready::Enough } else { Ready::Next }
    }

    fn say(&mut self, a: Ask) {
        // A decoder that has gone is noticed by the thread that listens to it.
        if let Some(to) = &mut self.asks {
            _ = a.send(to);
        }
    }

    fn free(&mut self, slot: u32) {
        let now = self.position();
        self.say(Ask::Free(slot, now));
    }

    /// Forgets everything decoded so far and starts anew from `from`.
    fn restart(&mut self, from: Micros) {
        self.turn += 1;
        for s in std::mem::take(&mut self.shots) {
            self.free(s.slot);
        }
        self.clips.clear();
        self.marks.clear();
        self.stretch = None;
        for l in &mut self.lanes {
            *l = Lane { on: l.on, sent: from, ..Lane::default() };
        }
        (self.primed, self.synced, self.written, self.ended) = (false, false, from, false);
        self.say(Ask::Flush { turn: self.turn, from });
    }
}

/// Sound that needs no decoder.
fn plain(kind: Pcm, channels: u16, data: &[u8]) -> Vec<f32> {
    let law = |v: u8, mu: bool| {
        // ITU-T G.711: a sign, a power of two and four bits.
        let v = if mu { !v } else { v ^ 0x55 };
        let (power, low) = ((v >> 4 & 7) as i32, (v & 15) as i32);
        let size = if mu { ((low * 8 + 132) << power) - 132 } else if power == 0 { low * 16 + 8 } else { (low * 16 + 264) << (power - 1) };
        (if (v & 128 != 0) == mu { -size } else { size }) as f32 / 32768.0
    };
    let width = match kind {
        Pcm::U8 | Pcm::ALaw | Pcm::MuLaw => 1,
        Pcm::S16 => 2,
        Pcm::S24 => 3,
        Pcm::S32 | Pcm::F32 => 4,
    };
    let one = |b: &[u8]| match kind {
        Pcm::U8 => (b[0] as f32 - 128.0) / 128.0,
        Pcm::S16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
        Pcm::S24 => i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2_147_483_648.0,
        Pcm::S32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        Pcm::F32 => Some(f32::from_le_bytes([b[0], b[1], b[2], b[3]])).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-8.0, 8.0),
        Pcm::ALaw => law(b[0], false),
        Pcm::MuLaw => law(b[0], true),
    };
    let step = width * channels.max(1) as usize;
    data.chunks_exact(step).flat_map(|f| [one(f), one(&f[if channels > 1 { width } else { 0 }..])]).collect()
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn fail(&self, f: Failure) {
        let mut s = self.lock();
        if s.closed || s.failure.is_some() {
            return;
        }
        s.stop();
        s.failure = Some(f);
        let voice = s.voice.take();
        drop(s);
        voice.iter().for_each(|v| v.close());
        self.moved.notify_all();
        (self.news)();
    }

    // --- Reading the file ---

    fn read(self: Arc<Self>, fetch: Fetch) {
        let weak = Arc::downgrade(&self);
        let mut stream = Stream::new(fetch, move || {
            if let Some(c) = weak.upgrade() {
                c.moved.notify_all();
            }
        });
        let progress = stream.progress();
        {
            let mut s = self.lock();
            if s.closed {
                return;
            }
            progress.ahead(if s.playing || s.eager { AHEAD } else { TASTE });
            s.progress = Some(progress.clone());
        }
        // Loading the decoder and the start of the file take about as long, so they go side by side.
        let decoder = std::thread::Builder::new().stack_size(128 << 10).spawn(Decoder::start);
        let mut demux = loop {
            match demux::open(&mut stream) {
                Ok(d) => break d,
                // A jump that came before the file was open is made later.
                Err(e) if e.kind() == io::ErrorKind::Interrupted && !self.lock().closed => {}
                Err(e) if matches!(e.kind(), io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof) => return self.fail(Failure::Unsupported(e.to_string())),
                Err(e) => return self.fail(Failure::Network(e.to_string())),
            }
        };
        // Its first words say what it can do.
        let mut decoder = decoder.ok().and_then(|t| t.join().ok()).and_then(Result::ok);
        let pick = |video: bool| demux.tracks().iter().position(|t| t.codec.is_video() == video && supported(t.codec));
        let chosen = [pick(true), pick(false)];
        if chosen == [None, None] {
            let names: Vec<String> = demux.tracks().iter().map(|t| format!("{:?}", t.codec)).collect();
            return self.fail(Failure::Unsupported(format!("no decoder for {}", names.join(" and "))));
        }
        let on: Vec<usize> = chosen.iter().flatten().copied().collect();
        demux.select(&on);
        let tracks = chosen.map(|i| i.map(|i| demux.tracks()[i].clone()));
        {
            let mut s = self.lock();
            let video = tracks[0].as_ref();
            s.content = Some(Content { size: video.map_or((0, 0), Track::shown), video: video.is_some(), audio: tracks[1].is_some(), duration: demux.duration() });
            s.lanes = [0, 1].map(|i| Lane { on: chosen[i].is_some(), ..Lane::default() });
            s.rate = tracks[1].as_ref().map_or(0, |t| t.rate);
            s.buffered = demux.times(&progress.loaded().parts, progress.loaded().size);
        }
        (self.news)();
        let mut published = Instant::now();
        let mut stopped = false;
        loop {
            // What to do next.
            let mut s = self.lock();
            if s.closed {
                return;
            }
            if s.asleep && s.seek.is_none() && decoder.is_some() {
                s.asks = None;
                drop(s);
                decoder = None;
                progress.rest();
                continue;
            }
            let jump = s.seek.take();
            if let Some(to) = jump {
                // The very end shows the last picture.
                let end = s.content.as_ref().and_then(|c| c.duration).unwrap_or(Micros::MAX);
                (s.at, s.since, s.asleep) = (to, None, false);
                let from = if s.lanes[0].on { to.min(end.saturating_sub(100_000)).max(0) } else { to };
                s.restart(from);
                drop(s);
                stopped = false;
                match demux.seek(&mut stream, from) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return self.fail(Failure::Network(e.to_string())),
                }
                s = self.lock();
            }
            let needs = tracks.iter().flatten().any(|t| !matches!(t.codec, Codec::Pcm(_)));
            if needs && !s.asleep && s.asks.is_none() {
                drop(s);
                let d = match decoder.take().map_or_else(Decoder::start, Ok) {
                    Ok(d) => d,
                    Err(e) => return self.fail(Failure::Decode(e.to_string())),
                };
                if let Err(e) = self.employ(&d, &tracks) {
                    return self.fail(Failure::Decode(e.to_string()));
                }
                decoder = Some(d);
                continue;
            }
            if published.elapsed() > Duration::from_millis(200) {
                let l = progress.loaded();
                s.buffered = demux.times(&l.parts, l.size);
                published = Instant::now();
            }
            let now = s.position();
            let deep = (DEPTH as f64 * s.speed.max(1.0)) as Micros;
            // One track may be further than the other, but both have to stay ahead of the clock.
            let hungry = s.lanes.iter().any(|l| l.on && !l.ended && l.sent < now + deep);
            let room = s.lanes.iter().all(|l| l.inside < PACKETS);
            if stopped || s.asleep || !hungry || !room {
                drop(self.moved.wait_timeout(s, Duration::from_millis(if stopped || !progress.loaded().loading { 60_000 } else { 250 })).unwrap());
                continue;
            }
            let turn = s.turn;
            drop(s);
            let packet = match demux.next(&mut stream) {
                Ok(p) => p,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                // A film that breaks off plays up to that place.
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => None,
                Err(e) if e.kind() == io::ErrorKind::InvalidData => return self.fail(Failure::Decode(e.to_string())),
                Err(e) => return self.fail(Failure::Network(e.to_string())),
            };
            let mut s = self.lock();
            if s.turn != turn || s.seek.is_some() {
                continue;
            }
            let Some(p) = packet else {
                stopped = true;
                for i in 0..2 {
                    s.lanes[i].ended = true;
                    s.lanes[i].done |= i == 1 && matches!(tracks[1], Some(Track { codec: Codec::Pcm(_), .. }));
                    if s.lanes[i].on && !s.lanes[i].done {
                        s.say(Ask::End { sound: i == 1 });
                    }
                }
                drop(s);
                self.moved.notify_all();
                continue;
            };
            let sound = chosen[1] == Some(p.track);
            let lane = &mut s.lanes[sound as usize];
            lane.sent = lane.sent.max(p.time + p.length);
            if let Some(Track { codec: Codec::Pcm(kind), channels, .. }) = tracks[sound as usize] {
                s.clips.push_back(Clip { time: p.time, data: plain(kind, channels, &p.data) });
                let voice = s.voice.clone();
                drop(s);
                self.moved.notify_all();
                voice.iter().for_each(|v| v.pump());
                continue;
            }
            lane.inside += 1 + p.data.len() / (WAITING_BYTES / PACKETS);
            let to = s.asks.as_ref().and_then(|a| a.try_clone().ok());
            drop(s);
            // Outside the lock: a busy decoder may be slow to read.
            if let Some(mut to) = to {
                _ = Ask::Packet { sound, time: p.time, length: p.length, data: p.data }.send(&mut to);
            }
        }
    }

    /// Introduces a new decoder to the tracks and starts listening to it.
    fn employ(self: &Arc<Self>, d: &Decoder, tracks: &[Option<Track>; 2]) -> io::Result<()> {
        let mut to = d.asks.try_clone()?;
        for t in tracks.iter().flatten().filter(|t| !matches!(t.codec, Codec::Pcm(_))) {
            Ask::Open { codec: t.codec, setup: t.setup.clone(), size: t.size }.send(&mut to)?;
        }
        let pictures = Arc::new(d.pictures.try_clone()?);
        let mut s = self.lock();
        let (w, h) = s.size;
        Ask::Size(w, h).send(&mut to)?;
        Ask::Flush { turn: s.turn, from: s.written }.send(&mut to)?;
        (s.asks, s.file) = (Some(to), Some(pictures));
        drop(s);
        let (from, core) = (d.asks.try_clone()?, Arc::downgrade(self));
        std::thread::Builder::new().name("media-answers".into()).stack_size(256 << 10).spawn(move || listen(from, &core))?;
        Ok(())
    }

    /// Takes an answer of the decoder.
    fn take(&self, a: Answer) {
        let mut s = self.lock();
        let current = s.turn;
        let mut voice = None;
        match a {
            Answer::Picture { turn, time, slot, size, .. } => {
                if turn == current {
                    let at = s.shots.partition_point(|x| x.time <= time);
                    s.shots.insert(at, Shot { time, slot, size });
                } else {
                    s.free(slot);
                }
            }
            Answer::Sound { turn, time, rate, data } if turn == current => {
                // A device takes one rate. Files change it only where two of them were glued together.
                if s.rate != rate {
                    s.rate = rate;
                    s.voice.take().iter().for_each(|v| v.close());
                }
                s.clips.push_back(Clip { time, data });
                voice = s.voice.clone();
            }
            Answer::Taken { turn, sound } if turn == current => {
                let l = &mut s.lanes[sound as usize];
                l.inside = l.inside.saturating_sub(1);
            }
            Answer::Late { turn } if turn == current => s.dropped += 1,
            Answer::Done { turn, sound } if turn == current => s.lanes[sound as usize].done = true,
            Answer::Failed { sound, why } => {
                // Sound without a picture is still worth something, and the other way round.
                s.lanes[sound as usize].on = false;
                if s.lanes.iter().all(|l| !l.on) {
                    drop(s);
                    return self.fail(Failure::Decode(why));
                }
            }
            _ => {}
        }
        drop(s);
        self.moved.notify_all();
        voice.iter().for_each(|v| v.pump());
    }

    // --- The clock ---

    fn watch(self: Arc<Self>) {
        let mut spare = Vec::new();
        let mut s = self.lock();
        loop {
            if s.closed {
                return;
            }
            let mut news = false;
            if s.content.is_none() || s.seek.is_some() || s.failure.is_some() {
                s = self.moved.wait(s).unwrap();
                continue;
            }
            if !s.primed && !s.asleep && s.can_start() {
                s.primed = true;
                s.seeking = false;
                s.idle = Instant::now();
                news = true;
            }
            let run = s.playing && s.primed && !s.ended;
            if run && s.since.is_none() {
                s = self.start(s);
                drop(s);
                (self.news)();
                s = self.lock();
                continue;
            }
            if !run && s.since.is_some() {
                s.stop();
                s.idle = Instant::now();
                let voice = s.voice.clone();
                if s.volume == 0.0 {
                    s.voice = None;
                }
                drop(s);
                voice.iter().for_each(|v| v.pause(true));
                s = self.lock();
                continue;
            }
            let now = s.position();
            // The newest picture that is due. The first one after a jump is shown at once.
            let first = s.shown == 0 || news;
            let due = s.shots.iter().take_while(|x| x.time <= now).count().max((first && s.primed) as usize).min(s.shots.len());
            if due > 0 && s.primed {
                for _ in 1..due {
                    let late = s.shots.pop_front().unwrap();
                    s.dropped += s.since.is_some() as u64;
                    s.free(late.slot);
                }
                let shot = s.shots.pop_front().unwrap();
                let (file, turn) = (s.file.clone(), s.turn);
                drop(s);
                if let Some(pixels) = file.filter(|_| shot.size.0 > 0).and_then(|f| fetch_pixels(&f, &shot, std::mem::take(&mut spare))) {
                    spare = self.screen.show(shot.size, pixels);
                }
                s = self.lock();
                if s.turn == turn {
                    s.shown += 1;
                }
                s.free(shot.slot);
                // The slot belongs to nobody now, so the decoder can go on.
                self.moved.notify_all();
                drop(s);
                (self.news)();
                s = self.lock();
                continue;
            }
            if s.since.is_some() {
                if s.voice.is_none() {
                    // Nobody hears it, so it only passes.
                    while s.clips.front().is_some_and(|c| c.time + s.length(&c.data) < now) {
                        let c = s.clips.pop_front().unwrap();
                        s.written = c.time + s.length(&c.data);
                        self.moved.notify_all();
                    }
                    if s.volume > 0.0 && !s.mute && s.lanes[1].on && sound::allowed() && !s.clips.is_empty() {
                        s = self.give_voice(s);
                        continue;
                    }
                }
                let end = s.content.as_ref().and_then(|c| c.duration);
                let last = if s.lanes[1].on { s.written } else { 0 }.max(if s.lanes[0].on { s.lanes[0].sent } else { 0 });
                if s.finished() && (now >= last || end.is_some_and(|e| now >= e)) {
                    s.stop();
                    // Now the length is known for sure. Files are often a little wrong about it, which nobody should notice.
                    let end = end.filter(|e| (e - last).abs() < 1_000_000).unwrap_or(last);
                    s.at = end;
                    s.content.iter_mut().for_each(|c| c.duration = Some(end));
                    (s.ended, s.idle) = (true, Instant::now());
                    let voice = s.voice.take();
                    drop(s);
                    voice.iter().for_each(|v| v.close());
                    (self.news)();
                    s = self.lock();
                    continue;
                }
                // Nothing left to play, but the file isn't over: wait for more.
                let [v, a] = &s.lanes;
                let silent = a.on && !a.done && s.clips.is_empty() && now >= s.written;
                let blind = v.on && !v.done && s.shots.is_empty() && !a.on && v.sent <= now;
                if silent || blind {
                    s.stop();
                    s.primed = false;
                    s.synced = false;
                    let voice = s.voice.clone();
                    drop(s);
                    voice.iter().for_each(|v| v.pause(true));
                    (self.news)();
                    s = self.lock();
                    continue;
                }
            } else if !s.asleep && s.primed && s.idle.elapsed() > REST {
                s.asleep = true;
                for x in std::mem::take(&mut s.shots) {
                    s.free(x.slot);
                }
                s.clips = VecDeque::new();
                let voice = s.voice.take();
                drop(s);
                voice.iter().for_each(|v| v.close());
                spare = Vec::new();
                self.moved.notify_all();
                s = self.lock();
                continue;
            }
            if news {
                drop(s);
                (self.news)();
                s = self.lock();
            }
            // Until the next picture, or until something changes.
            let next = s.shots.front().filter(|_| s.since.is_some()).map(|x| Duration::from_micros(((x.time - now) as f64 / s.speed).max(0.0) as u64 + 100));
            let wait = match next {
                Some(d) => d.min(Duration::from_millis(250)),
                None if s.since.is_some() => Duration::from_millis(50),
                None if !s.asleep && s.primed => REST.saturating_sub(s.idle.elapsed()) + Duration::from_millis(10),
                None => Duration::from_secs(3600),
            };
            s = self.moved.wait_timeout(s, wait).unwrap().0;
        }
    }

    /// Starts the clock, with the sound if anybody is to hear it.
    fn start<'a>(self: &'a Arc<Self>, mut s: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        let audible = s.volume > 0.0 && s.lanes[1].on && !s.mute && sound::allowed();
        s.since = Some(Instant::now());
        if let Some(v) = s.voice.clone() {
            s.synced = false;
            drop(s);
            v.pause(false);
            return self.lock();
        }
        if audible {
            // The first sample needs a moment to reach the ears, and the picture waits for it.
            s.at -= LEAD / 2;
            s = self.give_voice(s);
        }
        s
    }

    /// Opens the device in the middle of the film or at its start.
    fn give_voice<'a>(self: &'a Arc<Self>, mut s: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        let rate = s.rate;
        drop(s);
        let supply = Arc::new(Feeder(Arc::downgrade(self)));
        let made = sound::open(rate, supply);
        s = self.lock();
        match made {
            Ok(v) if s.rate == rate && !s.closed => {
                // What would be too late by the time it is heard is left out.
                let now = s.at + s.since.map_or(0, |t| (t.elapsed().as_micros() as f64 * s.speed) as Micros);
                if s.clips.front().is_some_and(|c| c.time < now) {
                    s.written = now + LEAD;
                } else if let Some(c) = s.clips.front() {
                    s.written = c.time;
                }
                (s.synced, s.stretch) = (false, None);
                s.marks.clear();
                s.voice = Some(v.clone());
                drop(s);
                v.pause(false);
                self.lock()
            }
            Ok(v) => {
                v.close();
                s
            }
            Err(_) => {
                s.mute = true;
                s
            }
        }
    }
}

fn fetch_pixels(file: &File, shot: &Shot, mut out: Vec<u32>) -> Option<Vec<u32>> {
    let n = shot.size.0 as usize * shot.size.1 as usize;
    out.clear();
    out.reserve_exact(n);
    let mut block = [0u8; 64 << 10];
    let mut at = shot.slot as u64 * SLOT;
    while out.len() < n {
        let len = ((n - out.len()) * 4).min(block.len());
        file.read_exact_at(&mut block[..len], at).ok()?;
        out.extend(block[..len].chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])));
        at += len as u64;
    }
    Some(out)
}

fn listen(from: UnixStream, core: &Weak<Core>) {
    let mut from = io::BufReader::with_capacity(32 << 10, from);
    loop {
        let a = Answer::read(&mut from);
        let Some(core) = core.upgrade() else { return };
        match a {
            Ok(a) => core.take(a),
            Err(_) => {
                // Sent away on purpose, or crashed.
                let s = core.lock();
                let expected = s.closed || s.asleep || s.asks.is_none();
                drop(s);
                if !expected {
                    core.fail(Failure::Decode("the decoder stopped".into()));
                }
                return;
            }
        }
    }
}

/// Gives the device its samples.
struct Feeder(Weak<Core>);

impl Supply for Feeder {
    fn take(&self, most: usize, out: &mut Vec<f32>) {
        let Some(core) = self.0.upgrade() else { return };
        let mut s = core.lock();
        let s = &mut *s;
        if s.speed != 1.0 && s.stretch.is_none() {
            s.stretch = Some(Stretch::new(s.speed));
        }
        while out.len() < most * 2 {
            let Some(c) = s.clips.front() else { break };
            let (time, length) = (c.time, s.length(&c.data));
            // Small differences come from rounding. A real gap is filled with silence, and an overlap is cut.
            let gap = time - s.written;
            if gap > 40_000 && gap < 10_000_000 {
                let n = (gap as i128 * s.rate as i128 / 1_000_000).min((most - out.len() / 2) as i128) as usize;
                if n == 0 {
                    break;
                }
                out.extend(std::iter::repeat_n(0.0, n * 2));
                s.written += n as i64 * 1_000_000 / s.rate as i64;
                continue;
            }
            let mut c = s.clips.pop_front().unwrap();
            if gap < -40_000 {
                if time + length <= s.written {
                    continue;
                }
                let n = (-gap as i128 * s.rate as i128 / 1_000_000) as usize * 2;
                c.data.drain(..n.min(c.data.len()));
            }
            s.written = time + length;
            let volume = s.volume;
            if volume != 1.0 {
                c.data.iter_mut().for_each(|v| *v *= volume);
            }
            match &mut s.stretch {
                Some(t) => t.feed(&c.data, out),
                None => out.extend(c.data),
            }
        }
        // The reader may go on.
        core.moved.notify_all();
    }

    fn asked(&self) {
        let Some(core) = self.0.upgrade() else { return };
        let mut s = core.lock();
        let mark = (s.turn, s.written);
        s.marks.push_back(mark);
    }

    fn heard(&self, delay: Duration) {
        let Some(core) = self.0.upgrade() else { return };
        let mut s = core.lock();
        let Some((turn, written)) = s.marks.pop_front() else { return };
        if turn != s.turn || s.since.is_none() {
            return;
        }
        let real = written - (delay.as_micros() as f64 * s.speed) as Micros;
        let shown = s.at + s.since.map_or(0, |t| (t.elapsed().as_micros() as f64 * s.speed) as Micros);
        let wrong = real - shown;
        // The first answer sets the clock. Later ones only pull at it, so the picture doesn't tremble with the measurement.
        let step = if !std::mem::replace(&mut s.synced, true) || wrong.abs() > 80_000 { wrong } else { wrong / 8 };
        (s.at, s.since) = (shown + step, Some(Instant::now()));
        drop(s);
        core.moved.notify_all();
    }

    fn lost(&self) {
        let Some(core) = self.0.upgrade() else { return };
        // The film goes on without the device.
        if let Ok(mut s) = core.state.try_lock() {
            (s.voice, s.mute) = (None, true);
        }
    }
}

impl Player {
    /// Starts loading a file. `eager` means as much as possible, otherwise only the content and the first picture.
    /// `news` is called from other threads whenever [`Player::status`] may have changed.
    pub fn new(fetch: Fetch, eager: bool, screen: Arc<dyn Screen>, news: impl Fn() + Send + Sync + 'static) -> Player {
        let state = State {
            playing: false,
            speed: 1.0,
            volume: 1.0,
            seek: None,
            closed: false,
            eager,
            content: None,
            failure: None,
            progress: None,
            buffered: vec![],
            lanes: Default::default(),
            asks: None,
            file: None,
            asleep: false,
            turn: 0,
            size: (0, 0),
            shots: VecDeque::new(),
            clips: VecDeque::new(),
            rate: 0,
            at: 0,
            since: None,
            primed: false,
            seeking: false,
            ended: false,
            idle: Instant::now(),
            voice: None,
            mute: false,
            written: 0,
            marks: VecDeque::new(),
            synced: false,
            stretch: None,
            shown: 0,
            dropped: 0,
        };
        let core = Arc::new(Core { state: Mutex::new(state), moved: Condvar::new(), screen, news: Box::new(news) });
        let threads: [(&str, Box<dyn FnOnce(Arc<Core>) + Send>); 2] = [("media-read", Box::new(|c| c.read(fetch))), ("media-clock", Box::new(Core::watch))];
        for (name, run) in threads {
            let own = core.clone();
            if std::thread::Builder::new().name(name.into()).stack_size(512 << 10).spawn(move || run(own)).is_err() {
                core.fail(Failure::Decode("the system has no more threads".into()));
            }
        }
        Player(core)
    }

    fn change(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.0.lock());
        self.0.moved.notify_all();
    }

    pub fn play(&self) {
        self.change(|s| {
            s.playing = true;
            s.progress.iter().for_each(|p| p.ahead(AHEAD));
            if s.asleep && s.seek.is_none() {
                // The decoder has to find its place again.
                s.seek = Some(s.at);
            }
        });
    }

    pub fn pause(&self) {
        self.change(|s| s.playing = false);
    }

    /// Fetches as much as possible, although nobody plays it yet.
    pub fn load_more(&self) {
        self.change(|s| {
            s.eager = true;
            s.progress.iter().for_each(|p| p.ahead(AHEAD));
        });
    }

    pub fn seek(&self, to: Micros) {
        let mut s = self.0.lock();
        let end = s.content.as_ref().and_then(|c| c.duration).unwrap_or(Micros::MAX);
        let to = to.clamp(0, end);
        (s.at, s.since, s.seek, s.seeking, s.ended) = (to, None, Some(to), true, false);
        let (voice, progress) = (s.voice.clone(), s.progress.clone());
        drop(s);
        voice.iter().for_each(|v| {
            v.pause(true);
            v.flush();
        });
        progress.iter().for_each(|p| p.hurry());
        self.0.moved.notify_all();
    }

    pub fn set_speed(&self, speed: f64) {
        self.change(|s| {
            if s.speed != speed {
                let now = s.position();
                (s.at, s.since) = (now, s.since.map(|_| Instant::now()));
                (s.speed, s.stretch, s.synced) = (speed, None, false);
            }
        });
    }

    /// Zero is silence.
    pub fn set_volume(&self, volume: f32) {
        self.change(|s| s.volume = volume.clamp(0.0, 1.0));
    }

    /// The size of the picture on the screen, in its pixels. Zero when nobody can see it.
    pub fn set_size(&self, size: (u32, u32)) {
        let mut s = self.0.lock();
        if s.size == size {
            return;
        }
        let grown = size.0 > s.size.0 || size.1 > s.size.1;
        s.size = size;
        s.say(Ask::Size(size.0, size.1));
        // A still picture is made again when it would be too small.
        if grown && s.since.is_none() && s.seek.is_none() && s.content.as_ref().is_some_and(|c| c.video) {
            s.seek = Some(s.at);
        }
        drop(s);
        self.0.moved.notify_all();
    }

    pub fn status(&self) -> Status {
        let s = self.0.lock();
        let l = s.progress.as_ref().map(|p| p.loaded()).unwrap_or_default();
        Status {
            content: s.content.clone(),
            position: s.position(),
            ready: s.ready(),
            seeking: s.seeking,
            ended: s.ended,
            failure: s.failure.clone(),
            buffered: s.buffered.clone(),
            loading: l.loading,
            total: l.total,
            shown: s.shown,
            dropped: s.dropped,
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let mut s = self.0.lock();
        s.closed = true;
        let (voice, progress) = (s.voice.take(), s.progress.take());
        drop(s);
        voice.iter().for_each(|v| v.close());
        progress.iter().for_each(|p| p.close());
        self.0.moved.notify_all();
    }
}
