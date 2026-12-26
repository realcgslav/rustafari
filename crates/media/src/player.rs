//! Plays one file: reads it, has it decoded, keeps picture and sound together and says what is going on.
//!
//! The page sees only [`Player`]: wishes go in, a [`Status`] comes out, pictures go to a [`Screen`]. Inside, one thread reads the
//! file, one listens to the decoder and one watches the clock. When there is sound, the device's clock is the one that
//! counts, because ears notice a gap that eyes forgive.

use crate::{
    decoder::{Answer, Ask, Decoder, Mapped, Planar, SLOT, SLOTS, likely, supported},
    demux::{self, Codec, Demux, Micros, Pcm, Source, Track},
    mse::{Feed, NEAR, Reader, Trouble},
    picture::{Lent, Picture},
    sound::{self, Stretch, Supply, Voice},
    stream::{AHEAD, Fetch, Progress, Stream},
};
use std::{
    collections::VecDeque,
    fs::File,
    io,
    net::Shutdown,
    ops::Range,
    os::unix::net::UnixStream,
    sync::{Arc, Condvar, Mutex, MutexGuard, Weak},
    time::{Duration, Instant},
};

/// How far ahead of the clock packets are decoded or wait in the decoder.
const DEPTH: Micros = 1_200_000;
/// How many packets wait in the decoder before anybody presses play. It gets no more once the first picture is there.
const SIPS: usize = 2;
/// The most packets and bytes that wait in the decoder.
const PACKETS: usize = 240;
const WAITING_BYTES: usize = 24 << 20;
/// How much sound has to be there before it starts.
const CUSHION: Micros = 120_000;
/// How early the sound has to be written to be heard in time.
const LEAD: Micros = 100_000;
/// How early a picture goes to the screen, which shows it with its next frame. Without that a thread that wakes up a little late
/// would leave one frame with two pictures and the next one with none.
const EARLY: Micros = 8_000;
/// How long the picture waits for the device before it starts without it.
const PATIENCE: Duration = Duration::from_millis(400);
/// The most decoded sound and pieces of it that wait to be heard. An honest decoder stays far below.
const CLIPS: usize = 16 << 10;
const CLIP_BYTES: usize = 32 << 20;
/// How many times a decoder may speak for every packet it got, and how many times more.
const ANSWERS: (u64, u64) = (16, 1000);
/// After this long without playing, the decoder ends and gives its memory back.
const REST: Duration = Duration::from_secs(8);
/// After this long a film that plays without being seen or heard goes on without a decoder.
const HUSH: Duration = Duration::from_secs(1);
/// What is fetched before anybody presses play.
/// How long the size a script has drawn a film in counts, and how long it waits for the pixels of the first picture.
const LENT: Duration = Duration::from_secs(2);
const PIXELS: Duration = Duration::from_millis(300);
const TASTE: u64 = 384 << 10;

/// Where pictures go.
pub trait Screen: Send + Sync {
    /// Shows a picture from its time until the next one. The decoder waits for its memory.
    fn show(&self, picture: Picture);

    /// The decoder goes away, so the memory of the last picture should go too.
    fn keep(&self) {}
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
    /// The time of the picture shown last.
    pub drawn: Micros,
    /// The decoder has been sent away, so no picture comes until somebody needs one.
    pub rests: bool,
}

struct Shot {
    time: Micros,
    slot: u32,
    size: (u32, u32),
    planes: Option<Planar>,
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
    /// The time up to which packets have been sent to the decoder, and the sizes of those that wait there.
    sent: Micros,
    inside: VecDeque<usize>,
    /// The file has no more packets, and everything has come out of the decoder.
    ended: bool,
    done: bool,
}

/// Where the packets come from.
enum Origin {
    File(Fetch),
    /// A script puts the film together.
    Script(Arc<Feed>),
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
    feed: Option<Arc<Feed>>,
    /// A script has changed something about the film.
    stirred: bool,

    /// Pictures and sound.
    lanes: [Lane; 2],
    line: Option<Arc<Line>>,
    /// What the decoder should hear. Only the film's own threads write to it, and never with this state locked: a decoder that
    /// has stopped listening would stop the window too.
    outbox: Vec<Ask>,
    /// How many packets this decoder got, and the most pixels it was asked to put in a picture.
    given: u64,
    largest: u64,
    /// Whether the system can show planes by itself, and whether the decoder has been asked for them.
    direct: bool,
    planes: bool,
    file: Option<Arc<File>>,
    /// Whether the decoder has been sent away until it is needed.
    asleep: bool,
    turn: u32,
    /// The wanted size of the picture as the page shows it, and how many quarter turns make it so. It is the larger one of what is
    /// on the screen and what a script has drawn lately.
    size: (u32, u32),
    view: (u32, u32),
    lent: Option<((u32, u32), Instant)>,
    /// The size of the last picture shown. Zero when it was made for nobody.
    held: (u32, u32),
    quarters: u8,
    shots: VecDeque<Shot>,
    clips: VecDeque<Clip>,
    rate: u32,

    /// The time at `since`, or at any moment when the clock stands.
    at: Micros,
    since: Option<Instant>,
    /// Whether there is enough to play on.
    primed: bool,
    /// The decoder is on its way back to a place that has been ready already, which is nobody's business.
    again: bool,
    seeking: bool,
    ended: bool,
    idle: Instant,
    /// Since when it has been playing for nobody.
    alone: Option<Instant>,
    /// A script waits for the next picture, whether or not anybody sees it.
    watched: bool,

    voice: Option<Arc<dyn Voice>>,
    /// Since when the device is being opened. It may take a while, so another thread does it.
    opening: Option<Instant>,
    /// The device can't be had, so the clock is the computer's.
    mute: bool,
    /// The time of the next sample for the device, and those times at the moments when the device was asked for its delay.
    written: Micros,
    marks: VecDeque<(u32, Micros)>,
    synced: bool,
    stretch: Option<Stretch>,

    shown: u64,
    dropped: u64,
    /// The time of the last picture shown. In a film from a script older ones may still come after it.
    drawn: Micros,
    /// From when on the picture has another size.
    sizes: VecDeque<(Micros, (u32, u32))>,
}

/// The way to one decoder.
struct Line {
    /// Whoever writes holds the lock for a whole message: one message inside another would be the end of the decoder.
    to: Mutex<UnixStream>,
    plug: UnixStream,
}

impl Line {
    /// Ends every reading and writing at once, whoever is in the middle of it.
    fn cut(&self) {
        _ = self.plug.shutdown(Shutdown::Both);
    }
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

    /// Whether anybody sees or hears it. Until then the decoder isn't started, and the file alone says what is ready:
    /// pages have many films that nobody ever plays.
    fn wanted(&self) -> bool {
        self.playing || self.size != (0, 0)
    }

    /// Whether it plays, but nobody sees or hears it. Only its clock matters then.
    fn unnoticed(&self) -> bool {
        self.playing && !self.watched && self.size == (0, 0) && (self.volume == 0.0 || !self.lanes[1].on)
    }

    /// Whether the clock goes on while the decoder rests.
    fn dozes(&self) -> bool {
        self.asleep && self.primed && !self.ended && self.unnoticed()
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
        if !self.again && (self.seeking || self.shown == 0 && self.lanes[0].on && !self.primed) {
            return Ready::Content;
        }
        if !self.again && !self.primed {
            return Ready::Now;
        }
        let now = self.position();
        if let Some(f) = &self.feed {
            let (ranges, over) = f.ranges();
            let last = ranges.last().map(|r| r.end);
            if over && last.is_none_or(|l| now >= l) {
                return Ready::Enough;
            }
            return match ranges.iter().find(|r| r.start <= now + NEAR && now < r.end) {
                None => Ready::Content,
                Some(r) if r.end - now > 3_000_000 || over && Some(r.end) == last => Ready::Enough,
                Some(r) if r.end - now > 50_000 => Ready::Next,
                _ => Ready::Now,
            };
        }
        let end = self.content.as_ref().and_then(|c| c.duration);
        let far = self.buffered.iter().find(|r| r.start <= now + 100_000 && r.end > now).map_or(0, |r| r.end);
        let whole = self.progress.as_ref().is_none_or(|p| p.loaded().plenty) || end.is_some_and(|e| far >= e - 100_000);
        if whole || far - now > 5_000_000 || self.ended { Ready::Enough } else { Ready::Next }
    }

    fn wake(&mut self) {
        if self.asleep && self.seek.is_none() {
            // The decoder has to find its place again.
            self.seek = Some(self.at);
            self.again = self.primed;
        }
    }

    fn say(&mut self, a: Ask) {
        if self.line.is_some() {
            self.outbox.push(a);
        }
    }

    /// The decoder makes pictures the way they are in the file.
    fn ask_size(&mut self) -> Ask {
        let (w, h) = self.size;
        self.largest = self.largest.max(w as u64 * h as u64);
        let planes = self.planes && self.quarters % 4 == 0;
        if self.quarters % 2 == 1 { Ask::Size(h, w, planes) } else { Ask::Size(w, h, planes) }
    }

    fn resize(&mut self) {
        let lent = self.lent.map_or((0, 0), |l| l.0);
        let size = if area(lent) > area(self.view) { lent } else { self.view };
        // A script that draws the film needs pixels.
        let planes = self.direct && self.lent.is_none();
        if (size, planes) == (self.size, self.planes) {
            return;
        }
        self.planes = planes;
        let grown = size.0 > self.size.0 || size.1 > self.size.1;
        self.size = size;
        let ask = self.ask_size();
        self.say(ask);
        // A still picture is made again when it would be too small.
        if grown && self.since.is_none() && self.seek.is_none() && self.content.as_ref().is_some_and(|c| c.video) {
            self.seek = Some(self.at);
            self.again = self.primed;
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
        self.drawn = Micros::MIN;
        if let (Some((_, size)), Some(c)) = (self.sizes.drain(..).last(), &mut self.content) {
            c.size = size;
        }
        self.say(Ask::Flush { turn: self.turn, from });
    }
}

fn area(size: (u32, u32)) -> u64 {
    size.0 as u64 * size.1 as u64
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
        let (voice, line) = (s.voice.take(), s.line.take());
        drop(s);
        voice.iter().for_each(|v| v.close());
        line.iter().for_each(|l| l.cut());
        self.moved.notify_all();
        (self.news)();
    }

    /// Passes on what the decoder should hear.
    fn post(&self) {
        let Some(line) = self.lock().line.clone() else { return };
        let mut to = line.to.lock().unwrap();
        let mut s = self.lock();
        if s.line.as_ref().is_some_and(|l| Arc::ptr_eq(l, &line)) {
            let list = std::mem::take(&mut s.outbox);
            drop(s);
            // A decoder that has gone is noticed by the thread that listens to it.
            list.iter().for_each(|a| _ = a.send(&mut *to));
        }
    }

    // --- Reading the file ---

    /// Waits until a script has described all the tracks of its film.
    fn described(self: &Arc<Self>, feed: &Arc<Feed>) -> bool {
        let weak = Arc::downgrade(self);
        feed.listen(Some(Arc::new(move || {
            if let Some(c) = weak.upgrade() {
                c.lock().stirred = true;
                c.moved.notify_all();
                (c.news)();
            }
        })));
        let mut s = self.lock();
        s.feed = Some(feed.clone());
        loop {
            if s.closed {
                return false;
            }
            if let Some(t) = feed.failure() {
                drop(s);
                self.fail(blame(t));
                return false;
            }
            if feed.described() {
                return true;
            }
            s = self.moved.wait(s).unwrap();
        }
    }

    fn read(self: Arc<Self>, origin: Origin) {
        // Loading the decoder and the start of the file take about as long, so they go side by side.
        let employ = || self.lock().wanted().then(|| std::thread::Builder::new().stack_size(128 << 10).spawn(Decoder::start));
        match origin {
            Origin::File(fetch) => self.read_file(fetch, employ),
            Origin::Script(feed) => {
                let decoder = employ();
                if self.described(&feed) {
                    self.play_from(Box::new(&[][..]), None, Box::new(Reader::new(feed)), decoder);
                }
            }
        }
    }

    fn read_file(self: &Arc<Self>, fetch: Fetch, employ: impl Fn() -> Option<Coming>) {
        let weak = Arc::downgrade(self);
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
        let decoder = employ();
        let demux = loop {
            match demux::open(&mut stream) {
                Ok(d) => break d,
                // A jump that came before the file was open is made later.
                Err(e) if e.kind() == io::ErrorKind::Interrupted && !self.lock().closed => {}
                Err(e) if matches!(e.kind(), io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof) => return self.fail(Failure::Unsupported(e.to_string())),
                Err(e) => return self.fail(Failure::Network(e.to_string())),
            }
        };
        self.play_from(Box::new(stream), Some(progress), demux, decoder);
    }

    fn play_from(self: &Arc<Self>, mut stream: Box<dyn Source>, progress: Option<Progress>, mut demux: Box<dyn Demux>, decoder: Option<Coming>) {
        let loaded = || progress.as_ref().map(Progress::loaded).unwrap_or_default();
        let feed = self.lock().feed.clone();
        // Its first words say what it can do.
        let mut decoder = decoder.and_then(Result::ok).and_then(|t| t.join().ok()).and_then(Result::ok);
        let able = |c| decoder.is_none() && likely(c) || supported(c);
        let pick = |video: bool| demux.tracks().iter().position(|t| t.codec.is_video() == video && able(t.codec));
        let chosen = [pick(true), pick(false)];
        if chosen == [None, None] {
            let names: Vec<String> = demux.tracks().iter().map(|t| format!("{:?}", t.codec)).collect();
            return self.fail(Failure::Unsupported(format!("no decoder for {}", names.join(" and "))));
        }
        let on: Vec<usize> = chosen.iter().flatten().copied().collect();
        demux.select(&on);
        let mut tracks = chosen.map(|i| i.map(|i| demux.tracks()[i].clone()));
        {
            let mut s = self.lock();
            let video = tracks[0].as_ref();
            s.content = Some(Content { size: video.map_or((0, 0), Track::shown), video: video.is_some(), audio: tracks[1].is_some(), duration: demux.duration() });
            s.lanes = [0, 1].map(|i| Lane { on: chosen[i].is_some(), ..Lane::default() });
            s.quarters = video.map_or(0, |t| t.turn % 4);
            s.rate = tracks[1].as_ref().map_or(0, |t| t.rate);
            s.buffered = demux.times(&loaded().parts, loaded().size);
            // A jump asked for meanwhile wakes it at once.
            if !s.wanted() {
                (s.asleep, s.primed) = (true, true);
            }
        }
        (self.news)();
        let mut published = Instant::now();
        let mut stopped = false;
        // Nothing more has come yet.
        let mut starved = false;
        loop {
            // What to do next.
            let mut s = self.lock();
            if s.closed || s.failure.is_some() {
                return;
            }
            if s.asleep && (s.seek.is_none() || s.dozes()) && decoder.is_some() {
                // Nobody is left to hear what wasn't said yet, and waiting to say it would keep both threads busy.
                (s.line, s.file) = (None, None);
                s.outbox.clear();
                drop(s);
                decoder = None;
                progress.iter().for_each(Progress::rest);
                continue;
            }
            if let Some(f) = feed.as_ref().filter(|_| std::mem::take(&mut s.stirred)) {
                if let Some(t) = f.failure() {
                    drop(s);
                    return self.fail(blame(t));
                }
                s.content.iter_mut().for_each(|c| c.duration = f.length());
                s.lanes.iter_mut().enumerate().for_each(|(i, l)| l.on &= f.has(i));
                // The end was not the end. Decoding has to find its place again.
                if (0..2).any(|i| s.lanes[i].on && s.lanes[i].ended && !demux.over(i == 1)) && s.seek.is_none() {
                    s.at = s.position();
                    (s.seek, s.again) = (Some(s.at), s.primed && !s.ended);
                }
            }
            let jump = if s.dozes() { None } else { s.seek.take() };
            if let Some(to) = jump {
                // The very end shows the last picture.
                let end = s.content.as_ref().and_then(|c| c.duration).unwrap_or(Micros::MAX);
                (s.at, s.since, s.asleep) = (to, None, false);
                progress.iter().for_each(Progress::calm);
                let from = if s.lanes[0].on { to.min(end.saturating_sub(100_000)).max(0) } else { to };
                s.restart(from);
                drop(s);
                self.moved.notify_all();
                stopped = false;
                match demux.seek(&mut *stream, from) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return self.fail(Failure::Network(e.to_string())),
                }
                s = self.lock();
            }
            let needs = tracks.iter().flatten().any(|t| !matches!(t.codec, Codec::Pcm(_)));
            if needs && !s.asleep && s.line.is_none() {
                drop(s);
                let d = match decoder.take().map_or_else(Decoder::start, Ok) {
                    Ok(d) => d,
                    Err(e) => return self.fail(Failure::Decode(e.to_string())),
                };
                // What was only likely is known now.
                let mut s = self.lock();
                for (l, t) in s.lanes.iter_mut().zip(&tracks) {
                    l.on &= t.as_ref().is_some_and(|t| supported(t.codec));
                }
                let none = s.lanes.iter().all(|l| !l.on);
                drop(s);
                if none {
                    return self.fail(Failure::Unsupported("the system has no decoder for this".into()));
                }
                if let Err(e) = self.employ(&d, &tracks) {
                    return self.fail(Failure::Decode(e.to_string()));
                }
                decoder = Some(d);
                continue;
            }
            if feed.is_none() && published.elapsed() > Duration::from_millis(200) {
                let l = loaded();
                s.buffered = demux.times(&l.parts, l.size);
                published = Instant::now();
            }
            let now = s.position();
            let deep = (DEPTH as f64 * s.speed.max(1.0)) as Micros;
            if feed.is_some() {
                demux.until(now, now + deep);
                for i in 0..2 {
                    if s.lanes[i].on && !s.lanes[i].ended && demux.over(i == 1) {
                        s.lanes[i].ended = true;
                        s.say(Ask::End { sound: i == 1 });
                    }
                }
            }
            // One track may be further than the other, but both have to stay ahead of the clock.
            let hungry = s.lanes.iter().any(|l| l.on && !l.ended && l.sent < now + deep) && (s.playing || !s.primed);
            let most = if s.playing { PACKETS } else { SIPS };
            let room = s.lanes.iter().all(|l| l.inside.len() < most && l.inside.iter().sum::<usize>() < WAITING_BYTES);
            if stopped || s.asleep || !hungry || !room || std::mem::take(&mut starved) {
                if !s.outbox.is_empty() {
                    drop(s);
                    self.post();
                    continue;
                }
                drop(self.moved.wait_timeout(s, Duration::from_millis(if stopped || !loaded().loading { 60_000 } else { 250 })).unwrap());
                continue;
            }
            let turn = s.turn;
            drop(s);
            let packet = match demux.next(&mut *stream) {
                Ok(p) => p,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    starved = !self.lock().stirred;
                    continue;
                }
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
                    if std::mem::replace(&mut s.lanes[i].ended, true) {
                        continue;
                    }
                    s.lanes[i].done |= i == 1 && matches!(tracks[1], Some(Track { codec: Codec::Pcm(_), .. }));
                    if s.lanes[i].on && !s.lanes[i].done {
                        s.say(Ask::End { sound: i == 1 });
                    }
                }
                drop(s);
                self.moved.notify_all();
                continue;
            };
            let sound = if feed.is_some() { !demux.tracks()[p.track].codec.is_video() } else { chosen[1] == Some(p.track) };
            // A script may switch to a stream of another size or kind.
            if let Some(t) = demux.tracks().get(p.track).filter(|t| tracks[sound as usize].as_ref() != Some(t)) {
                s.say(Ask::Open { codec: t.codec, setup: t.setup.clone(), size: t.size });
                if !sound {
                    s.sizes.push_back((p.time, t.shown()));
                    s.quarters = t.turn % 4;
                }
                tracks[sound as usize] = Some(t.clone());
            }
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
            lane.inside.push_back(p.data.len());
            s.given += 1;
            let line = s.line.clone();
            drop(s);
            // The packet has to come after what was said before it.
            self.post();
            if let Some(line) = line {
                _ = Ask::Packet { sound, time: p.time, length: p.length, data: p.data }.send(&mut *line.to.lock().unwrap());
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
        s.ask_size().send(&mut to)?;
        Ask::Flush { turn: s.turn, from: s.written }.send(&mut to)?;
        let line = Arc::new(Line { to: Mutex::new(to), plug: d.asks.try_clone()? });
        (s.line, s.file, s.given) = (Some(line.clone()), Some(pictures), 0);
        s.outbox.clear();
        drop(s);
        let (from, core) = (d.asks.try_clone()?, Arc::downgrade(self));
        std::thread::Builder::new().name("media-answers".into()).stack_size(256 << 10).spawn(move || listen(from, &line, &core))?;
        Ok(())
    }

    /// Takes an answer of the decoder. It may have been taken over by a hostile file, so an error ends it: it said something
    /// that a working one never says.
    fn take(&self, a: Answer) -> Result<(), &'static str> {
        let mut s = self.lock();
        let current = s.turn;
        let mut voice = None;
        match a {
            Answer::Picture { turn, time, slot, size, planes, .. } => {
                if size.0 as u64 * size.1 as u64 > s.largest || s.shots.len() >= SLOTS {
                    return Err("the decoder sent pictures nobody asked for");
                }
                if turn == current && (time >= s.drawn || s.feed.is_none()) {
                    let at = s.shots.partition_point(|x| x.time <= time);
                    s.shots.insert(at, Shot { time, slot, size, planes });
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
                let waiting: usize = s.clips.iter().map(|c| c.data.len() * 4).sum();
                if s.clips.len() >= CLIPS || waiting + data.len() * 4 > CLIP_BYTES {
                    return Err("the decoder sent more sound than there is");
                }
                s.clips.push_back(Clip { time, data });
                voice = s.voice.clone();
            }
            Answer::Taken { turn, sound } if turn == current => {
                s.lanes[sound as usize].inside.pop_front();
            }
            Answer::Late { turn } if turn == current => s.dropped += 1,
            Answer::Done { turn, sound } if turn == current => s.lanes[sound as usize].done = true,
            Answer::Failed { sound, why } => {
                // Sound without a picture is still worth something, and the other way round.
                if !std::mem::replace(&mut s.lanes[sound as usize].on, false) {
                    return Err("the decoder failed at what it wasn't doing");
                }
                if s.lanes.iter().all(|l| !l.on) {
                    drop(s);
                    self.fail(Failure::Decode(why));
                    return Ok(());
                }
            }
            _ => {}
        }
        drop(s);
        self.moved.notify_all();
        voice.iter().for_each(|v| v.pump());
        Ok(())
    }

    // --- The clock ---

    fn watch(self: Arc<Self>) {
        let mut places = Places::default();
        let mut s = self.lock();
        loop {
            if s.closed {
                return;
            }
            if !s.outbox.is_empty() {
                drop(s);
                self.post();
                s = self.lock();
                continue;
            }
            let mut news = false;
            if s.dozes() && s.failure.is_none() {
                let mut now = s.seek.unwrap_or(s.position());
                let end = s.content.as_ref().and_then(|c| c.duration).unwrap_or(Micros::MAX);
                let reach = s.feed.as_ref().map_or(Micros::MAX, |f| f.reach(now));
                if now >= reach {
                    // It has to wait for its script, and only the whole machinery knows how.
                    (s.seek, s.asleep) = (Some(now), false);
                    self.moved.notify_all();
                    continue;
                }
                s.feed.iter().for_each(|f| f.pass(now));
                news = s.seek.take().is_some();
                if now >= end {
                    (now, news) = (end, true);
                    (s.ended, s.idle) = (true, Instant::now());
                }
                if news || s.since.is_none() {
                    (s.at, s.since, s.seeking) = (now, (!s.ended).then(Instant::now), false);
                }
                if news {
                    // A film that starts over jumps meanwhile, which needs no decoder either.
                    drop(s);
                    (self.news)();
                    s = self.lock();
                } else {
                    let left = Duration::from_micros(((end.min(reach) - now).max(0) as f64 / s.speed) as u64 + 100);
                    s = self.moved.wait_timeout(s, left.min(HUSH)).unwrap().0;
                }
                continue;
            }
            if s.asleep && s.playing && s.primed && !s.ended && s.seek.is_none() {
                // Somebody looks or listens again.
                (s.seek, s.again) = (Some(s.position()), true);
                self.moved.notify_all();
            }
            if s.content.is_none() || s.seek.is_some() || s.failure.is_some() {
                s = self.moved.wait(s).unwrap();
                continue;
            }
            if !s.primed && !s.asleep && s.can_start() {
                s.primed = true;
                s.again = false;
                s.seeking = false;
                s.idle = Instant::now();
                news = true;
            }
            let run = s.playing && s.primed && !s.ended;
            if s.lent.is_some_and(|l| l.1.elapsed() > LENT) {
                s.lent = None;
                s.resize();
            }
            // A short film that starts over and over is alone all the time.
            if !s.unnoticed() {
                s.alone = None;
            } else if s.alone.get_or_insert_with(Instant::now).elapsed() > HUSH && run && !s.asleep {
                self.dismiss(s);
                places = Places::default();
                s = self.lock();
                continue;
            }
            let audible = s.volume > 0.0 && s.lanes[1].on && !s.mute && sound::allowed();
            if run && audible && s.voice.is_none() && s.opening.is_none() && !s.clips.is_empty() {
                s.opening = Some(Instant::now());
                let (core, rate) = (Arc::downgrade(&self), s.rate);
                _ = std::thread::Builder::new().stack_size(128 << 10).spawn(move || Core::open_voice(&core, rate));
            }
            let wait = s.opening.filter(|_| audible && s.voice.is_none()).map_or(Duration::ZERO, |o| PATIENCE.saturating_sub(o.elapsed()));
            if run && s.since.is_none() && wait.is_zero() {
                s.since = Some(Instant::now());
                if let Some(v) = s.voice.clone() {
                    // The first sample needs a moment to reach the ears, and the picture waits for it.
                    if !s.synced {
                        s.at -= LEAD / 2;
                    }
                    drop(s);
                    v.pause(false);
                } else {
                    drop(s);
                }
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
            // The next picture. The first one after a jump is shown at once. Which of several late ones to leave out is up to the screen.
            let first = s.shown == 0 || news;
            let early = if s.since.is_some() { (EARLY as f64 * s.speed) as Micros } else { 0 };
            if s.primed && let Some(shot) = s.shots.pop_front_if(|x| first || x.time <= now + early) {
                let left = Duration::from_micros(((shot.time - now).max(0) as f64 / s.speed) as u64);
                let late = Duration::from_micros(((now - shot.time).max(0) as f64 / s.speed) as u64);
                let due = s.since.and_then(|_| (Instant::now() + left).checked_sub(late));
                let (file, line, turn, quarters) = (s.file.clone(), s.line.clone(), s.turn, s.quarters);
                drop(s);
                let lent = file.filter(|_| shot.size.0 > 0 && shot.size.1 > 0).and_then(|f| Some((places.at(&f, &shot)?, f))).map(|(memory, file)| {
                    let (core, line, slot) = (Arc::downgrade(&self), line.as_ref().map(Arc::downgrade), shot.slot);
                    let back = move || {
                        if let (Some(core), Some(line)) = (core.upgrade(), line.as_ref().and_then(Weak::upgrade)) {
                            core.free(&line, slot);
                        }
                    };
                    match shot.planes {
                        Some(planar) => Picture::planar(shot.size, memory, Lent { file, at: slot as u64 * SLOT, planar }, back),
                        None => Picture::shared(shot.size, memory, back),
                    }
                });
                let shown = lent.is_some();
                let held = lent.as_ref().map_or((0, 0), |p| if quarters % 2 == 0 { p.size } else { (p.size.1, p.size.0) });
                if let Some(p) = lent {
                    let mut p = if quarters % 4 == 0 { p } else { turned(p.size, p.pixels(), quarters) };
                    (p.due, p.time) = (due, shot.time);
                    self.screen.show(p);
                }
                s = self.lock();
                while s.sizes.front().is_some_and(|x| x.0 <= shot.time) {
                    let (_, size) = s.sizes.pop_front().unwrap();
                    s.content.iter_mut().for_each(|c| c.size = size);
                }
                s.held = held;
                if s.turn == turn {
                    s.drawn = shot.time;
                    s.shown += 1;
                    s.watched = false;
                }
                if !shown {
                    s.free(shot.slot);
                    self.moved.notify_all();
                }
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
                }
                let end = s.content.as_ref().and_then(|c| c.duration);
                let last = if s.lanes[1].on { s.written } else { 0 }.max(if s.lanes[0].on { s.lanes[0].sent } else { 0 });
                // Damaged files may have pictures for times that never come.
                let past = end.is_some_and(|e| now >= e && s.lanes.iter().all(|l| !l.on || l.ended) && s.shots.front().map_or(!s.lanes[0].on || s.lanes[0].done, |x| x.time > e));
                if past || s.finished() && now >= last {
                    s.stop();
                    // Now the length is known for sure. Files are often a little wrong about it, which nobody should notice.
                    let end = end.filter(|e| (e - last).abs() < 1_000_000).unwrap_or(last);
                    s.at = end;
                    for x in std::mem::take(&mut s.shots) {
                        s.free(x.slot);
                    }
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
                // A film from a script waits wherever one of its tracks has a hole.
                let reach = s.feed.as_ref().map_or(Micros::MAX, |f| f.reach(now));
                if silent || blind || now >= reach {
                    s.stop();
                    s.at = s.at.min(reach.max(s.at - 100_000));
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
                self.dismiss(s);
                places = Places::default();
                s = self.lock();
                continue;
            }
            if news {
                drop(s);
                (self.news)();
                s = self.lock();
            }
            // Until the next picture, or until something changes.
            let next = s.shots.front().filter(|_| s.since.is_some()).map(|x| Duration::from_micros(((x.time - early - now) as f64 / s.speed).max(0.0) as u64 + 100));
            let wait = match next {
                None if !wait.is_zero() && run && s.since.is_none() => wait,
                Some(d) => d.min(Duration::from_millis(250)),
                None if s.since.is_some() => Duration::from_millis(50),
                None if !s.asleep && s.primed => REST.saturating_sub(s.idle.elapsed()) + Duration::from_millis(10),
                None => Duration::from_secs(3600),
            };
            s = self.moved.wait_timeout(s, wait).unwrap().0;
        }
    }

    /// Sends the decoder away until it is needed.
    fn dismiss(&self, mut s: MutexGuard<State>) {
        (s.asleep, s.alone) = (true, None);
        // What is still on its way from the decoder comes too late. It would lie here until the film ends, and be shown then.
        s.turn += 1;
        for x in std::mem::take(&mut s.shots) {
            s.free(x.slot);
        }
        s.clips = VecDeque::new();
        let voice = s.voice.take();
        drop(s);
        voice.iter().for_each(|v| v.close());
        self.screen.keep();
        // Where the system showed the film by itself, the window has to be painted once more.
        (self.news)();
        self.moved.notify_all();
    }

    /// A picture has left the screen, so the decoder of this line can use its memory again.
    fn free(&self, line: &Arc<Line>, slot: u32) {
        let mut s = self.lock();
        if s.line.as_ref().is_some_and(|l| Arc::ptr_eq(l, line)) {
            s.free(slot);
            drop(s);
            self.moved.notify_all();
        }
    }

    /// Opens the device, at the start of the film or in the middle.
    fn open_voice(core: &Weak<Core>, rate: u32) {
        let made = sound::open(rate, Arc::new(Feeder(core.clone())));
        let Some(core) = core.upgrade() else { return made.iter().for_each(|v| v.close()) };
        let mut s = core.lock();
        s.opening = None;
        match made {
            Ok(v) if s.rate == rate && !s.closed && s.voice.is_none() => {
                let running = s.since.is_some();
                if running {
                    // What would be late by the time it is heard is left out.
                    s.written = s.position() + LEAD;
                } else if let Some(c) = s.clips.front() {
                    s.written = c.time;
                }
                (s.synced, s.stretch) = (false, None);
                s.marks.clear();
                s.voice = Some(v.clone());
                drop(s);
                if running {
                    v.pause(false);
                }
            }
            Ok(v) => v.close(),
            Err(_) => s.mute = true,
        }
        core.moved.notify_all();
    }
}

/// The memory of the decoder's pictures, as this process sees it.
#[derive(Default)]
struct Places {
    file: Option<Arc<File>>,
    slots: [Option<Arc<Mapped>>; SLOTS],
}

impl Places {
    fn at(&mut self, file: &Arc<File>, shot: &Shot) -> Option<Arc<Mapped>> {
        if !self.file.as_ref().is_some_and(|f| Arc::ptr_eq(f, file)) {
            *self = Places { file: Some(file.clone()), ..Places::default() };
        }
        let len = shot.planes.map_or(shot.size.0 as usize * shot.size.1 as usize * 4, |p| p.len().next_multiple_of(4));
        let place = self.slots.get_mut(shot.slot as usize)?;
        if place.as_ref().is_none_or(|m| m.len() < len) {
            *place = Mapped::new(file, shot.slot as u64 * SLOT, len, false).ok().map(Arc::new);
        }
        place.clone()
    }
}

/// Turns a picture clockwise. Phones record everything one way and leave a note about how they were held.
fn turned((w, h): (u32, u32), from: Vec<u32>, quarters: u8) -> Picture {
    let (wide, tall) = (w as usize, h as usize);
    let columns = |down: bool| (0..wide).flat_map(move |x| (0..tall).map(move |y| if down { (tall - 1 - y) * wide + x } else { y * wide + wide - 1 - x }));
    let (size, pixels) = match quarters {
        1 => ((h, w), columns(true).map(|i| from[i]).collect()),
        2 => ((w, h), from.into_iter().rev().collect()),
        3 => ((h, w), columns(false).map(|i| from[i]).collect()),
        _ => ((w, h), from),
    };
    Picture::own(size, pixels)
}

type Coming = io::Result<std::thread::JoinHandle<io::Result<Decoder>>>;

fn blame(t: Trouble) -> Failure {
    match t {
        Trouble::Network => Failure::Network("the script gave up".into()),
        Trouble::Decode => Failure::Decode("the script gave data that can't be played".into()),
    }
}

fn listen(from: UnixStream, line: &Arc<Line>, core: &Weak<Core>) {
    let mut from = io::BufReader::with_capacity(32 << 10, from);
    let mut said = 0;
    loop {
        let a = Answer::read(&mut from);
        let Some(core) = core.upgrade() else { return };
        let s = core.lock();
        // Sent away on purpose, maybe with another one at work already.
        if s.closed || !s.line.as_ref().is_some_and(|l| Arc::ptr_eq(l, line)) {
            return;
        }
        said += 1;
        let babbles = said > s.given * ANSWERS.0 + ANSWERS.1;
        drop(s);
        let taken = match a {
            _ if babbles => Err("the decoder answers without being asked"),
            Ok(a) => core.take(a),
            Err(_) => Err("the decoder stopped"),
        };
        if let Err(why) = taken {
            return core.fail(Failure::Decode(why.into()));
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
        Player::start(Origin::File(fetch), eager, screen, news)
    }

    /// Plays what a script puts together.
    pub fn of_script(feed: Arc<Feed>, screen: Arc<dyn Screen>, news: impl Fn() + Send + Sync + 'static) -> Player {
        Player::start(Origin::Script(feed), true, screen, news)
    }

    fn start(origin: Origin, eager: bool, screen: Arc<dyn Screen>, news: impl Fn() + Send + Sync + 'static) -> Player {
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
            feed: None,
            stirred: false,
            lanes: Default::default(),
            line: None,
            outbox: vec![],
            given: 0,
            largest: 0,
            direct: false,
            planes: false,
            file: None,
            asleep: false,
            turn: 0,
            size: (0, 0),
            view: (0, 0),
            lent: None,
            held: (0, 0),
            quarters: 0,
            shots: VecDeque::new(),
            clips: VecDeque::new(),
            rate: 0,
            at: 0,
            since: None,
            primed: false,
            again: false,
            seeking: false,
            ended: false,
            idle: Instant::now(),
            alone: None,
            watched: false,
            voice: None,
            opening: None,
            mute: false,
            written: 0,
            marks: VecDeque::new(),
            synced: false,
            stretch: None,
            shown: 0,
            dropped: 0,
            drawn: Micros::MIN,
            sizes: VecDeque::new(),
        };
        let core = Arc::new(Core { state: Mutex::new(state), moved: Condvar::new(), screen, news: Box::new(news) });
        let threads: [(&str, Box<dyn FnOnce(Arc<Core>) + Send>); 2] = [("media-read", Box::new(|c| c.read(origin))), ("media-clock", Box::new(Core::watch))];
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
            s.wake();
        });
    }

    /// Somebody may press play in a moment, so a decoder that was sent away comes back. Without that it is sent away again.
    pub fn expect(&self) {
        self.change(|s| {
            if s.size != (0, 0) && !s.ended {
                s.wake();
            }
        });
    }

    pub fn pause(&self) {
        self.change(|s| s.playing = false);
    }

    /// Asks for the next picture even when nobody sees the film.
    pub fn watch(&self) {
        self.change(|s| s.watched = true);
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
        (s.at, s.since, s.seek, s.seeking, s.ended, s.again) = (to, None, Some(to), true, false, false);
        // Before anybody can take up the jump: a read at the new place that gave up would lose the picture all others build on.
        s.progress.iter().for_each(|p| p.hurry());
        let voice = s.voice.clone();
        drop(s);
        voice.iter().for_each(|v| {
            v.pause(true);
            v.flush();
        });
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

    /// The size of the picture on the screen, in its pixels. Zero when nobody can see it. `direct` when the system can show the
    /// planes of the film by itself.
    pub fn set_size(&self, size: (u32, u32), direct: bool) {
        self.change(|s| {
            (s.view, s.direct) = (size, direct);
            s.resize();
        });
    }

    /// A script is about to draw the picture of this moment, in this size or a larger one if there is one. Nobody else may see the
    /// film, and then no pixels have been made yet: it waits for them a little. Says whether the last picture can be drawn.
    pub fn lend(&self, size: (u32, u32)) -> bool {
        let start = Instant::now();
        let mut s = self.0.lock();
        let fits = |s: &State| area(s.held) >= area(size);
        if s.since.is_some() || !fits(&s) || s.lent.is_some() {
            s.lent = Some((size, start));
            s.resize();
            self.0.moved.notify_all();
        }
        // While it plays, the next picture comes by itself, and until then a smaller one will do.
        while !s.closed && s.failure.is_none() && !s.seeking && !fits(&s) && (s.since.is_none() || s.held == (0, 0)) && start.elapsed() < PIXELS {
            s = self.0.moved.wait_timeout(s, Duration::from_millis(4)).unwrap().0;
        }
        s.held != (0, 0)
    }

    pub fn status(&self) -> Status {
        let s = self.0.lock();
        let l = match &s.feed {
            Some(f) => f.loaded(),
            None => s.progress.as_ref().map(|p| p.loaded()).unwrap_or_default(),
        };
        Status {
            content: s.content.clone(),
            position: s.position(),
            ready: s.ready(),
            seeking: s.seeking,
            ended: s.ended,
            failure: s.failure.clone(),
            buffered: s.feed.as_ref().map_or_else(|| s.buffered.clone(), |f| f.ranges().0),
            loading: l.loading,
            total: l.total,
            shown: s.shown,
            dropped: s.dropped,
            drawn: s.drawn.max(0),
            rests: s.asleep,
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let mut s = self.0.lock();
        s.closed = true;
        let (voice, progress, line, feed) = (s.voice.take(), s.progress.take(), s.line.take(), s.feed.take());
        drop(s);
        feed.iter().for_each(|f| f.listen(None));
        line.iter().for_each(|l| l.cut());
        voice.iter().for_each(|v| v.close());
        progress.iter().for_each(|p| p.close());
        self.0.moved.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_turn_clockwise() {
        // 1 2 3
        // 4 5 6
        let p = || vec![1, 2, 3, 4, 5, 6];
        let turned = |p: Vec<i32>, n| { let p = super::turned((3, 2), p.into_iter().map(|v| v as u32).collect(), n); (p.size, p.pixels()) };
        assert_eq!(turned(p(), 0), ((3, 2), vec![1, 2, 3, 4, 5, 6]));
        assert_eq!(turned(p(), 1), ((2, 3), vec![4, 1, 5, 2, 6, 3]));
        assert_eq!(turned(p(), 2), ((3, 2), vec![6, 5, 4, 3, 2, 1]));
        assert_eq!(turned(p(), 3), ((2, 3), vec![3, 6, 2, 5, 1, 4]));
    }

    #[test]
    fn plain_samples_have_the_right_size() {
        assert_eq!(plain(Pcm::U8, 1, &[128, 0]), [0.0, 0.0, -1.0, -1.0]);
        assert_eq!(plain(Pcm::S16, 2, &[0, 64, 0, 192]), [0.5, -0.5]);
        assert_eq!(plain(Pcm::S24, 1, &[0, 0, 64]), [0.5, 0.5]);
        assert_eq!(plain(Pcm::F32, 1, &f32::NAN.to_le_bytes()), [0.0, 0.0]);
        // Values from the tables of ITU-T G.711.
        assert_eq!(plain(Pcm::MuLaw, 1, &[0xFF, 0x00, 0x80]).iter().step_by(2).map(|v| v * 32768.0).collect::<Vec<_>>(), [0.0, -32124.0, 32124.0]);
        assert_eq!(plain(Pcm::ALaw, 1, &[0xD5, 0x2A, 0xAA]).iter().step_by(2).map(|v| v * 32768.0).collect::<Vec<_>>(), [8.0, -32256.0, 32256.0]);
        assert!(plain(Pcm::S16, 2, &[1, 2, 3]).is_empty());
    }

    /// The decoder goes on for a moment after it was sent away.
    #[test]
    fn a_picture_that_comes_too_late_is_not_kept() {
        struct Nobody;
        impl Screen for Nobody {
            fn show(&self, _: Picture) {
                panic!("nobody is there to see it");
            }
        }
        let silent: Fetch = Arc::new(|_, cancel, _| {
            while !cancel.cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        });
        let p = Player::new(silent, false, Arc::new(Nobody), || {});
        let picture = |turn| Answer::Picture { turn, time: 0, slot: 0, size: (0, 0), full: (0, 0), planes: None };
        let turn = p.0.lock().turn;
        p.0.take(picture(turn)).unwrap();
        assert_eq!(p.0.lock().shots.len(), 1);
        p.0.dismiss(p.0.lock());
        p.0.take(picture(turn)).unwrap();
        assert!(p.0.lock().shots.is_empty());
    }
}
