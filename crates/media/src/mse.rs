//! Media Source Extensions: a film that a script puts together from pieces.
//!
//! A [`Feed`] is a `MediaSource`. The script's thread puts bytes in, the player takes packets out through a [`Reader`], and both
//! only ever hold the lock for a moment. Nothing outside is called while it is held.

use crate::{
    decoder::likely,
    demux::{
        Demux, Micros, Packet, Source, Track,
        pieces::{Piece, Pieces},
    },
    stream::Loaded,
};
pub use crate::demux::pieces::Form;
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    ops::Range,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// How much one buffer may keep. Chrome allows more than twice as much, but a page is told when it is full and waits.
const PICTURES: usize = 64 << 20;
const SOUND: usize = 8 << 20;
/// What a frame costs besides its data, so that a small file can't describe millions of empty ones for free.
const FRAME: usize = 160;
/// Playing may start this far before the first frame.
pub(crate) const NEAR: Micros = 250_000;
/// A step in time longer than this and than two frames starts a new group.
const JUMP: Micros = 100_000;

struct Frame {
    time: Micros,
    length: Micros,
    key: bool,
    /// The number of its track in [`State::tracks`].
    setup: usize,
    /// Frames of one group follow each other without a break. After a break decoding starts anew.
    group: u32,
    data: Vec<u8>,
}

/// Where the reader is.
#[derive(Clone, Copy)]
struct Place {
    order: Micros,
    end: Micros,
    group: u32,
}

/// The pictures or the sound of one buffer.
#[derive(Default)]
struct Lane {
    setup: usize,
    /// By the time of decoding.
    frames: BTreeMap<Micros, Frame>,
    bytes: usize,
    longest: Micros,
    /// How far apart the times of showing and decoding of a frame have been.
    apart: Micros,
    /// The last frame that came: when it is decoded and how long it is, and where the latest one of its group ends.
    last: Option<(Micros, Micros)>,
    highest: Option<Micros>,
    thirsty: bool,
    group: u32,
    /// `None` until something changes the frames.
    ranges: Option<Vec<Range<Micros>>>,

    place: Option<Place>,
    /// The rest of the group being played, when newer frames have taken its place. It plays until the new ones have a start.
    tail: VecDeque<(Micros, Frame)>,
}

impl Lane {
    fn ranges(&mut self) -> &[Range<Micros>] {
        let (frames, slack) = (&self.frames, self.longest.max(1000));
        self.ranges.get_or_insert_with(|| {
            let mut all: Vec<Range<Micros>> = frames.values().map(|f| f.time..f.time + f.length).collect();
            all.sort_by_key(|r| r.start);
            let mut out: Vec<Range<Micros>> = vec![];
            for r in all {
                match out.last_mut() {
                    Some(l) if r.start <= l.end + slack => l.end = l.end.max(r.end),
                    _ => out.push(r),
                }
            }
            out
        })
    }

    fn take(&mut self, order: Micros) -> Option<Frame> {
        let f = self.frames.remove(&order)?;
        self.bytes -= f.data.len() + FRAME;
        self.ranges = None;
        Some(f)
    }

    /// Takes out the frames shown in `gone`, and those that can't be decoded without them. Frames of the group `but` stay.
    /// `replaced`: something newer comes in their place, so what is just being played may go on.
    fn cut(&mut self, gone: Range<Micros>, but: Option<u32>, replaced: bool) {
        if gone.is_empty() {
            return;
        }
        let reach = gone.start.saturating_sub(self.apart)..gone.end.saturating_add(self.apart);
        let hit: Vec<Micros> = self.frames.range(reach).filter(|(_, f)| gone.contains(&f.time) && Some(f.group) != but).map(|(o, _)| *o).collect();
        for first in hit {
            if !self.frames.contains_key(&first) {
                continue;
            }
            let mut rest = vec![];
            for (o, f) in self.frames.range(first..) {
                if Some(f.group) == but {
                    continue;
                }
                if f.key && *o != first && !gone.contains(&f.time) {
                    break;
                }
                rest.push(*o);
            }
            // Whether these belong to the pictures being played, with no fresh start in between.
            let mut playing = self.place.is_some_and(|p| replaced && !self.frames.range(p.order + 1..first.max(p.order + 1)).any(|(_, f)| f.key && f.group == p.group));
            for o in rest {
                let f = self.take(o).unwrap();
                let after = self.place.is_some_and(|p| p.group == f.group && o > p.order);
                playing &= !(after && f.key);
                if playing && after && self.tail.back().is_none_or(|t| t.0 < o) {
                    self.tail.push_back((o, f));
                }
            }
        }
    }

    fn start(&mut self, to: Micros, ended: bool) -> Option<Micros> {
        let r = self.ranges().iter().find(|r| r.start <= to + NEAR && to < r.end).cloned();
        let r = r.or_else(|| self.ranges().last().filter(|r| ended && to >= r.end).cloned())?;
        // A frame may have no length.
        let to = to.min(r.end - 1).max(r.start);
        self.frames.range(..=to).rev().find(|(_, f)| f.key && f.time <= to).filter(|(_, f)| f.time >= r.start).map(|(o, _)| *o)
    }

    /// The next frame to decode, or `None` when it hasn't come.
    fn next(&mut self, to: Micros, ended: bool) -> Option<(Micros, bool)> {
        let Some(p) = self.place else { return self.start(to, ended).map(|o| (o, false)) };
        if let Some((o, f)) = self.tail.front() {
            let (o, time) = (*o, f.time);
            match self.frames.range(p.order + 1..).find(|(_, f)| f.key) {
                Some((k, f)) if f.time <= time => {
                    let k = *k;
                    self.tail.clear();
                    return Some((k, false));
                }
                _ => return Some((o, true)),
            }
        }
        let (o, f) = self.frames.range(p.order + 1..).next()?;
        if f.key || f.group == p.group {
            return (*o <= p.end + self.longest.max(JUMP)).then_some((*o, false));
        }
        // The frames after the current one belong to something new. It has to be decoded from its start, and what has been shown
        // already is passed over.
        let group = f.group;
        self.frames.range(..=*o).rev().take_while(|(_, f)| f.group == group).find(|(_, f)| f.key).map(|(o, _)| (*o, false))
    }

    /// Whether everything has been read.
    fn over(&self) -> bool {
        self.frames.is_empty() || self.tail.is_empty() && self.place.is_some_and(|p| self.frames.range(p.order + 1..).next().is_none())
    }
}

/// `SourceBuffer.mode`, and what goes with it.
struct Buffer {
    id: u32,
    pieces: Pieces,
    /// Which lane each track of the file goes to.
    lanes: [Option<Lane>; 2],
    routes: Vec<Option<usize>>,
    described: bool,
    sequence: bool,
    offset: Micros,
    window: Range<Micros>,
    /// Where the next group starts when only the order counts, and where the last one ends.
    group_start: Option<Micros>,
    group_end: Micros,
}

impl Buffer {
    fn bytes(&self) -> usize {
        self.pieces.waiting() + self.lanes.iter().flatten().map(|l| l.bytes).sum::<usize>()
    }

    fn empty(&self) -> bool {
        self.lanes.iter().flatten().all(|l| l.frames.is_empty())
    }

    /// What is there of all its tracks. At the end the shorter ones count as long as the longest.
    fn ranges(&mut self, ended: bool) -> Vec<Range<Micros>> {
        let lists: Vec<Vec<Range<Micros>>> = self.lanes.iter_mut().flatten().map(|l| l.ranges().to_vec()).collect();
        common(lists, ended)
    }

    fn new_group(&mut self) {
        for l in self.lanes.iter_mut().flatten() {
            (l.last, l.highest, l.thirsty) = (None, None, true);
        }
    }

    /// The "coded frame processing" of the specification.
    fn put(&mut self, lane: usize, order: Micros, p: Packet) {
        let (mut time, mut at) = (p.time.saturating_add(self.offset), order.saturating_add(self.offset));
        if self.sequence && let Some(start) = self.group_start.take() {
            self.offset = start - p.time;
            self.group_end = start;
            self.lanes.iter_mut().flatten().for_each(|l| l.thirsty = true);
            (time, at) = (p.time + self.offset, order.saturating_add(self.offset));
        }
        let Some(l) = &self.lanes[lane] else { return };
        if l.last.is_some_and(|(last, length)| at < last || at - last > (2 * length.max(l.longest)).max(JUMP)) {
            self.new_group();
            if self.sequence {
                self.offset = self.group_end - p.time;
                (time, at) = (p.time + self.offset, order.saturating_add(self.offset));
            } else {
                self.group_end = time;
            }
        }
        let l = self.lanes[lane].as_mut().unwrap();
        let end = time + p.length;
        // Times are rounded to microseconds, so a frame may seem to miss the window by one.
        if time < self.window.start - 1 || end > self.window.end.saturating_add(1) {
            l.thirsty = true;
            return;
        }
        if l.thirsty {
            if !p.key {
                return;
            }
            l.thirsty = false;
            l.group += 1;
        }
        let group = l.group;
        l.longest = l.longest.max(p.length.min(1_000_000));
        // Pictures out of order fall into a place that the one before them has already cleared.
        let from = l.highest.unwrap_or(time);
        if from <= time {
            l.cut(from..end, Some(group), true);
        }
        l.take(at);
        l.apart = l.apart.max(time.saturating_sub(at).saturating_abs());
        l.bytes += p.data.len() + FRAME;
        l.ranges = None;
        l.frames.insert(at, Frame { time, length: p.length, key: p.key, setup: l.setup, group, data: p.data });
        l.last = Some((at, p.length));
        l.highest = Some(l.highest.map_or(end, |h| h.max(end)));
        self.group_end = self.group_end.max(end);
    }
}

/// The times all the lists have.
fn common(lists: Vec<Vec<Range<Micros>>>, ended: bool) -> Vec<Range<Micros>> {
    let highest = lists.iter().filter_map(|l| l.last()).map(|r| r.end).max();
    let lists = lists.into_iter().map(|mut l| {
        if let (true, Some(h), Some(r)) = (ended, highest, l.last_mut()) {
            r.end = h;
        }
        l
    });
    let both = |a: Vec<Range<Micros>>, b: Vec<Range<Micros>>| {
        let (mut i, mut j, mut out) = (0, 0, vec![]);
        while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
            let r = x.start.max(y.start)..x.end.min(y.end);
            if r.start < r.end {
                out.push(r);
            }
            if x.end < y.end { i += 1 } else { j += 1 }
        }
        out
    };
    lists.reduce(both).unwrap_or_default()
}

struct State {
    /// All the descriptions of tracks so far.
    tracks: Vec<Track>,
    buffers: Vec<Buffer>,
    made: u32,
    /// In seconds, as scripts see it: not a number before anything is known, infinite for live streams.
    duration: f64,
    ended: bool,
    failure: Option<Trouble>,
    now: Micros,
    /// How many bytes have come and when the last ones did.
    total: u64,
    came: Option<Instant>,
    live: Option<(f64, f64)>,
}

/// Why a script, or its data, ended the film.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trouble {
    Network,
    Decode,
}

type News = Arc<dyn Fn() + Send + Sync>;

pub struct Feed {
    state: Mutex<State>,
    news: Mutex<Option<News>>,
}

impl PartialEq for Feed {
    fn eq(&self, other: &Feed) -> bool {
        std::ptr::eq(self, other)
    }
}

impl std::fmt::Debug for Feed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Feed")
    }
}

/// What the first description in a buffer says about its tracks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    pub video: bool,
    pub audio: bool,
}

fn seconds(list: Vec<Range<Micros>>) -> Vec<(f64, f64)> {
    list.into_iter().map(|r| (r.start as f64 / 1e6, r.end as f64 / 1e6)).collect()
}

/// Seconds from a script in microseconds. Infinity becomes a time that never comes.
fn micros(s: f64) -> Micros {
    (s * 1e6).round().clamp(-1e15, 1e15) as Micros
}

impl Feed {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Feed {
        Feed { state: Mutex::new(State::new()), news: Mutex::new(None) }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Does something to a buffer and tells the player. A buffer that has been removed is no trouble.
    fn change<T: Default>(&self, id: u32, f: impl FnOnce(&mut Buffer) -> T) -> T {
        let done = self.lock().buffers.iter_mut().find(|b| b.id == id).map(f).unwrap_or_default();
        self.tell();
        done
    }

    fn tell(&self) {
        let news = self.news.lock().unwrap().clone();
        news.iter().for_each(|n| n());
    }

    pub(crate) fn listen(&self, news: Option<News>) {
        *self.news.lock().unwrap() = news;
    }

    // --- For scripts ---

    pub fn add(&self, form: Form) -> u32 {
        let mut s = self.lock();
        s.made += 1;
        let id = s.made;
        let lanes = [None, None];
        s.buffers.push(Buffer { id, pieces: Pieces::new(form), lanes, routes: vec![], described: false, sequence: false, offset: 0, window: 0..Micros::MAX, group_start: None, group_end: 0 });
        id
    }

    pub fn drop_buffer(&self, id: u32) {
        self.lock().buffers.retain(|b| b.id != id);
        self.tell();
    }

    /// The film has let go of it: everything is forgotten.
    pub fn close(&self) {
        let mut s = self.lock();
        *s = State { made: s.made, ..State::new() };
    }

    /// Takes bytes, to be looked at by [`Feed::parse`]. `false` when there is no room, even without what has been played.
    pub fn append(&self, id: u32, data: &[u8]) -> bool {
        let mut s = self.lock();
        let now = s.now;
        let Some(b) = s.buffers.iter_mut().find(|b| b.id == id) else { return true };
        let most = if b.lanes[0].is_some() || !b.described { PICTURES } else { SOUND };
        if b.bytes() + data.len() > most {
            for l in b.lanes.iter_mut().flatten() {
                make_room(l, now);
            }
        }
        if b.bytes() + data.len() > most {
            return false;
        }
        b.pieces.push(data);
        s.total += data.len() as u64;
        s.came = Some(Instant::now());
        true
    }

    /// Looks through the bytes that have come. Says what the first description contained.
    pub fn parse(&self, id: u32) -> Result<Option<Found>, String> {
        let done = self.lock().parse(id);
        self.tell();
        done
    }

    /// Forgets the unfinished rest of what has come.
    pub fn reset(&self, id: u32) {
        self.change(id, |b| {
            b.pieces.reset();
            if b.sequence {
                b.group_start = Some(b.group_end);
            }
            b.new_group();
        });
    }

    /// The data that comes next is of another kind.
    pub fn retype(&self, id: u32, form: Form) {
        self.reset(id);
        self.change(id, |b| b.pieces = Pieces::new(form));
    }

    /// Removes the frames from `from` to `to`, in seconds.
    pub fn remove(&self, id: u32, from: f64, to: f64) {
        self.change(id, |b| {
            for l in b.lanes.iter_mut().flatten() {
                // Up to the next place where decoding can start.
                let (from, to) = (micros(from), micros(to));
                let to = l.frames.values().filter(|f| f.key && f.time >= to).map(|f| f.time).min().unwrap_or(Micros::MAX);
                l.cut(from..to, None, false);
            }
        });
    }

    pub fn buffered(&self, id: u32) -> Vec<(f64, f64)> {
        let mut s = self.lock();
        let ended = s.ended;
        seconds(s.buffers.iter_mut().find(|b| b.id == id).map(|b| b.ranges(ended)).unwrap_or_default())
    }

    /// Whether a part of a fragment has come and the rest is still missing.
    pub fn inside(&self, id: u32) -> bool {
        self.lock().buffers.iter().any(|b| b.id == id && b.pieces.inside())
    }

    pub fn offset(&self, id: u32) -> f64 {
        self.lock().buffers.iter().find(|b| b.id == id).map_or(0.0, |b| b.offset as f64 / 1e6)
    }

    pub fn set_offset(&self, id: u32, offset: f64) {
        self.change(id, |b| {
            b.offset = micros(offset);
            if b.sequence {
                b.group_start = Some(b.offset);
            }
        });
    }

    pub fn set_sequence(&self, id: u32, on: bool) {
        self.change(id, |b| {
            b.sequence = on;
            b.group_start = on.then_some(b.group_end);
        });
    }

    pub fn set_window(&self, id: u32, from: f64, to: f64) {
        self.change(id, |b| b.window = micros(from)..if to.is_finite() { micros(to) } else { Micros::MAX });
    }

    pub fn duration(&self) -> f64 {
        self.lock().duration
    }

    pub fn set_duration(&self, seconds: f64) {
        self.lock().duration = seconds;
        self.tell();
    }

    /// The latest start and the latest end of a frame in all the buffers.
    pub fn highest(&self) -> (f64, f64) {
        let s = self.lock();
        let all = || s.buffers.iter().flat_map(|b| &b.lanes).flatten().flat_map(|l| l.frames.values().rev().take(32));
        (all().map(|f| f.time).max().unwrap_or(0) as f64 / 1e6, all().map(|f| f.time + f.length).max().unwrap_or(0) as f64 / 1e6)
    }

    /// Nothing more will come, or something will after all.
    pub fn set_ended(&self, ended: bool) {
        self.lock().ended = ended;
        self.tell();
    }

    pub fn set_live(&self, range: Option<(f64, f64)>) {
        self.lock().live = range;
    }

    pub fn fail(&self, why: Trouble) {
        self.lock().failure = Some(why);
        self.tell();
    }

    // --- For the player ---

    pub fn live(&self) -> Option<(f64, f64)> {
        self.lock().live
    }

    pub(crate) fn loaded(&self) -> Loaded {
        let s = self.lock();
        Loaded { loading: !s.ended && s.came.is_some_and(|c| c.elapsed() < Duration::from_secs(1)), total: s.total, ..Loaded::default() }
    }

    pub(crate) fn failure(&self) -> Option<Trouble> {
        self.lock().failure
    }

    /// The length in the player's units, `None` for a live stream.
    pub(crate) fn length(&self) -> Option<Micros> {
        Some(self.duration()).filter(|d| d.is_finite()).map(micros)
    }

    /// Whether every buffer knows its tracks.
    pub fn described(&self) -> bool {
        let s = self.lock();
        !s.buffers.is_empty() && s.buffers.iter().all(|b| b.described)
    }

    /// The times that are there in all the buffers, and whether nothing more will come.
    pub(crate) fn ranges(&self) -> (Vec<Range<Micros>>, bool) {
        let mut s = self.lock();
        let ended = s.ended;
        let lists = s.buffers.iter_mut().filter(|b| b.described).map(|b| b.ranges(ended)).collect();
        (common(lists, ended), ended)
    }

    /// Tells the time to a film whose decoder rests, so that it knows which frames it still needs.
    pub(crate) fn pass(&self, now: Micros) {
        self.lock().now = now;
    }

    /// How far playing can go on from `now` without a break.
    pub(crate) fn reach(&self, now: Micros) -> Micros {
        let (ranges, ended) = self.ranges();
        let Some(i) = ranges.iter().position(|r| r.start <= now + NEAR && now < r.end) else {
            return if ended && ranges.last().is_none_or(|r| now >= r.end) { Micros::MAX } else { now };
        };
        if ended && i + 1 == ranges.len() { Micros::MAX } else { ranges[i].end }
    }

    pub(crate) fn has(&self, lane: usize) -> bool {
        self.lock().lane(lane).is_some()
    }
}

/// Lets go of what has been played, and of pieces that lie apart further on.
fn make_room(l: &mut Lane, now: Micros) {
    // The group on the screen stays.
    let keep = l.frames.range(..=now).rev().find(|(_, f)| f.key && f.time <= now).map(|(_, f)| f.time);
    if let Some(keep) = keep {
        l.cut(Micros::MIN / 2..keep.min(now - 1_000_000), None, false);
    }
    let fresh = l.highest.unwrap_or(now);
    let apart: Vec<_> = l.ranges().iter().filter(|r| r.start > now + NEAR && !(r.start..=r.end).contains(&fresh)).cloned().collect();
    let here = l.ranges().iter().any(|r| r.contains(&now));
    if here {
        apart.into_iter().for_each(|r| l.cut(r, None, false));
    }
}

impl State {
    fn new() -> State {
        State { tracks: vec![], buffers: vec![], made: 0, duration: f64::NAN, ended: false, failure: None, now: 0, total: 0, came: None, live: None }
    }

    fn lane(&mut self, kind: usize) -> Option<&mut Lane> {
        self.buffers.iter_mut().find_map(|b| b.lanes[kind].as_mut())
    }

    fn parse(&mut self, id: u32) -> Result<Option<Found>, String> {
        let State { tracks, buffers, duration, .. } = self;
        let Some(b) = buffers.iter_mut().find(|b| b.id == id) else { return Ok(None) };
        let mut found = None;
        // Frames of all the tracks go in by their time, however the file has them. A step back starts a new batch.
        let mut batch: Vec<(usize, Micros, Packet)> = vec![];
        let put = |b: &mut Buffer, batch: &mut Vec<(usize, Micros, Packet)>| {
            batch.sort_by_key(|x| x.1);
            batch.drain(..).for_each(|(lane, order, p)| b.put(lane, order, p));
        };
        loop {
            let piece = match b.pieces.next() {
                Ok(Some(p)) => p,
                Ok(None) => break,
                Err(e) => {
                    put(b, &mut batch);
                    return Err(e.to_string());
                }
            };
            match piece {
                Piece::Head { tracks: list, duration: length } => {
                    put(b, &mut batch);
                    let pick = |video: bool| list.iter().position(|t| t.codec.is_video() == video && likely(t.codec));
                    let picked = [pick(true), pick(false)];
                    if picked == [None, None] {
                        return Err("nothing here can be decoded".into());
                    }
                    if b.described && [0, 1].iter().any(|&i| picked[i].is_some() != b.lanes[i].is_some()) {
                        return Err("the tracks differ from those before".into());
                    }
                    b.routes = list.iter().enumerate().map(|(i, _)| picked.iter().position(|p| *p == Some(i))).collect();
                    for (i, t) in picked.iter().enumerate().filter_map(|(i, p)| p.map(|p| (i, &list[p]))) {
                        let l = b.lanes[i].get_or_insert_default();
                        l.setup = tracks.iter().position(|k| k == t).unwrap_or_else(|| {
                            tracks.push(t.clone());
                            tracks.len() - 1
                        });
                        // What follows can't lean on what came before.
                        l.thirsty = true;
                    }
                    if duration.is_nan() {
                        *duration = length.map_or(f64::INFINITY, |l| l as f64 / 1e6);
                    }
                    if !std::mem::replace(&mut b.described, true) {
                        found = Some(Found { video: picked[0].is_some(), audio: picked[1].is_some() });
                    }
                }
                Piece::Frame { packet, order } => {
                    if b.bytes() + batch.len() * FRAME > 3 * PICTURES {
                        put(b, &mut batch);
                        return Err("too many frames".into());
                    }
                    if let Some(lane) = b.routes.get(packet.track).copied().flatten() {
                        if batch.iter().rev().find(|x| x.0 == lane).is_some_and(|x| x.1 > order) {
                            put(b, &mut batch);
                        }
                        batch.push((lane, order, packet));
                    }
                }
            }
        }
        put(b, &mut batch);
        // What came may last longer than was promised.
        if b.group_end as f64 / 1e6 > *duration && !b.empty() {
            *duration = b.group_end as f64 / 1e6;
        }
        Ok(found)
    }
}

/// The player's end of a [`Feed`].
pub(crate) struct Reader {
    feed: Arc<Feed>,
    tracks: Vec<Track>,
    /// Where to start, and how far ahead anything is wanted.
    to: Micros,
    until: Micros,
}

impl Reader {
    pub fn new(feed: Arc<Feed>) -> Reader {
        let tracks = feed.lock().tracks.clone();
        let mut r = Reader { feed, tracks, to: 0, until: Micros::MAX };
        r.start(0);
        r
    }

    fn start(&mut self, to: Micros) {
        self.to = to;
        let mut s = self.feed.lock();
        s.now = to;
        for l in s.buffers.iter_mut().flat_map(|b| &mut b.lanes).flatten() {
            l.place = None;
            l.tail.clear();
        }
    }
}

impl Demux for Reader {
    fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    fn duration(&self) -> Option<Micros> {
        self.feed.length()
    }

    fn select(&mut self, _: &[usize]) {}

    fn next(&mut self, _: &mut dyn Source) -> io::Result<Option<Packet>> {
        let mut s = self.feed.lock();
        let ended = s.ended;
        let mut best: Option<(Micros, usize, bool)> = None;
        let mut over = true;
        for i in 0..2 {
            let Some(l) = s.lane(i) else { continue };
            over &= l.over();
            if let Some((order, tail)) = l.next(self.to, ended)
                && order <= self.until
                && best.is_none_or(|b| order < b.0)
            {
                best = Some((order, i, tail));
            }
        }
        let Some((order, i, tail)) = best else {
            return if ended && over { Ok(None) } else { Err(io::ErrorKind::WouldBlock.into()) };
        };
        let l = s.lane(i).unwrap();
        let taken = if tail { l.tail.pop_front() } else { None };
        let f = taken.as_ref().map(|t| &t.1).unwrap_or_else(|| &l.frames[&order]);
        let place = Place { order, end: order + f.length, group: f.group };
        let p = Packet { track: f.setup, time: f.time, length: f.length, key: f.key, data: f.data.clone() };
        l.place = Some(place);
        if p.track >= self.tracks.len() {
            self.tracks = s.tracks.clone();
        }
        Ok(Some(p))
    }

    fn seek(&mut self, _: &mut dyn Source, to: Micros) -> io::Result<()> {
        self.start(to);
        Ok(())
    }

    fn until(&mut self, now: Micros, until: Micros) {
        self.until = until;
        self.feed.lock().now = now;
    }

    fn over(&self, sound: bool) -> bool {
        let mut s = self.feed.lock();
        s.ended && s.lane(sound as usize).is_none_or(|l| l.over())
    }
}
