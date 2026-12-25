//! WebM, and the part of Matroska that has the same shape.

use super::{Codec, Demux, MAX_PACKET, MAX_TABLE, Micros, Packet, Source, Track, broken, bytes::Bytes, fill, piece};
use std::{collections::VecDeque, io, ops::Range};

pub(super) mod id {
    pub const EBML: u32 = 0x1A45_DFA3;
    pub const SEGMENT: u32 = 0x1853_8067;
    pub const SEEK_HEAD: u32 = 0x114D_9B74;
    pub const INFO: u32 = 0x1549_A966;
    pub const TRACKS: u32 = 0x1654_AE6B;
    pub const CLUSTER: u32 = 0x1F43_B675;
    pub const CUES: u32 = 0x1C53_BB6B;
    /// What may stand between clusters: padding, a checksum, the index, tags, chapters and attachments.
    pub const OTHERS: [u32; 7] = [0xEC, 0xBF, SEEK_HEAD, CUES, 0x1254_C367, 0x1043_A770, 0x1941_A469];
}

/// A length the writer didn't know yet.
const UNKNOWN: u64 = u64::MAX;

struct Lane {
    number: u64,
    /// How much later sound comes out of the decoder, already taken off the times.
    delay: Micros,
    /// The usual length of a packet.
    length: Micros,
    on: bool,
}

pub struct Webm {
    tracks: Vec<Track>,
    lanes: Vec<Lane>,
    duration: Option<Micros>,
    /// Nanoseconds in a unit of time.
    scale: u64,
    /// Where the segment's content starts; places in the file are counted from here.
    base: u64,
    end: u64,
    first: u64,
    at: u64,
    cluster: u64,
    cues_at: Option<u64>,
    /// Times and places of clusters. Read when somebody first jumps.
    cues: Option<Vec<(Micros, u64)>>,
    queue: VecDeque<Packet>,
}

/// The name of the element at `at`, where its content starts and how long it is.
fn header(s: &mut dyn Source, at: u64) -> io::Result<Option<(u32, u64, u64)>> {
    let mut b = [0; 12];
    let n = fill(s, at, &mut b)?;
    let mut r = Bytes(&b[..n]);
    if n < 2 {
        return Ok(None);
    }
    let bad = || broken("a damaged element");
    let id = r.vint(true).ok_or_else(bad)? as u32;
    let used = n - r.0.len();
    let size = r.vint(false).ok_or_else(bad)?;
    let digits = n - r.0.len() - used;
    let unknown = size == (1u64 << (7 * digits)) - 1;
    Ok(Some((id, at + (n - r.0.len()) as u64, if unknown { UNKNOWN } else { size })))
}

impl Webm {
    pub(super) fn empty() -> Webm {
        Webm { tracks: vec![], lanes: vec![], duration: None, scale: 1_000_000, base: 0, end: u64::MAX, first: 0, at: 0, cluster: 0, cues_at: None, cues: None, queue: VecDeque::new() }
    }

    pub(super) fn known(&self) -> &[Track] {
        &self.tracks
    }

    pub(super) fn length(&self) -> Option<Micros> {
        self.duration
    }

    /// Takes the tracks of a file that comes in pieces. There the times stay as they are, because one stream may follow another.
    pub(super) fn describe(&mut self, tracks: &[u8]) {
        self.tracks.clear();
        self.lanes.clear();
        self.read_tracks(Bytes(tracks));
        self.lanes.iter_mut().for_each(|l| l.delay = 0);
    }

    /// The packets from a single whole element of a cluster.
    pub(super) fn blocks(&mut self, mut element: &[u8]) -> io::Result<impl Iterator<Item = Packet>> {
        self.at = 0;
        self.step(&mut element)?;
        Ok(self.queue.drain(..))
    }

    pub fn open(s: &mut dyn Source) -> io::Result<Webm> {
        let mut w = Webm::empty();
        let mut at = 0;
        loop {
            let Some((id, from, size)) = header(s, at)? else { return Err(broken("no tracks in the file")) };
            let end = from.checked_add(if size == UNKNOWN { 0 } else { size }).ok_or_else(|| broken("a damaged element"))?;
            match id {
                id::SEGMENT => {
                    (w.base, at) = (from, from);
                    w.end = if size == UNKNOWN { u64::MAX } else { end };
                    continue;
                }
                id::CLUSTER => break,
                id::SEEK_HEAD | id::INFO | id::TRACKS | id::CUES => {
                    let b = piece(s, from, size, MAX_TABLE)?;
                    let b = Bytes(&b);
                    match id {
                        id::SEEK_HEAD => w.read_seek_head(b),
                        id::INFO => w.read_info(b),
                        id::CUES => w.read_cues(b),
                        _ => w.read_tracks(b),
                    }
                }
                _ => {}
            }
            at = end;
        }
        if w.tracks.is_empty() {
            return Err(broken("no tracks in the file"));
        }
        (w.first, w.at) = (at, at);
        Ok(w)
    }

    fn read_seek_head(&mut self, mut b: Bytes) {
        while let Some((id, seek)) = b.element() {
            let (mut name, mut place) = (0, None);
            let mut seek = Bytes(if id == 0x4DBB { seek.0 } else { &[] });
            while let Some((id, v)) = seek.element() {
                match id {
                    0x53AB => name = v.uint() as u32,
                    0x53AC => place = Some(v.uint()),
                    _ => {}
                }
            }
            if name == id::CUES {
                self.cues_at = place.and_then(|p| self.base.checked_add(p));
            }
        }
    }

    pub(super) fn read_info(&mut self, mut b: Bytes) {
        let mut length = 0.0;
        while let Some((id, v)) = b.element() {
            match id {
                0x2AD7B1 => self.scale = v.uint().clamp(1, 1_000_000_000),
                0x4489 => length = v.float(),
                _ => {}
            }
        }
        let us = length * self.scale as f64 / 1000.0;
        self.duration = (us > 0.0 && us < 1e17).then_some(us as Micros);
    }

    fn read_tracks(&mut self, mut b: Bytes) {
        while let Some((id, entry)) = b.element() {
            if id == 0xAE {
                _ = self.read_track(entry);
            }
        }
    }

    fn read_track(&mut self, mut b: Bytes) -> Option<()> {
        let (mut number, mut name, mut setup, mut delay, mut length) = (0, &[][..], &[][..], 0, 0);
        let (mut size, mut shown, mut unit, mut rate, mut out_rate, mut channels, mut bits) = ((0, 0), (0, 0), 0, 8000.0, 0.0, 1, 0);
        while let Some((id, v)) = b.element() {
            match id {
                0xD7 => number = v.uint(),
                0x86 => name = v.0,
                0x63A2 => setup = v.0,
                0x56AA => delay = v.uint(),
                0x23E383 => length = v.uint(),
                // Packed or encrypted tracks.
                0x6D80 => return None,
                0xE0 | 0xE1 => {
                    let mut v = v;
                    while let Some((id, v)) = v.element() {
                        match id {
                            0xB0 => size.0 = v.uint(),
                            0xBA => size.1 = v.uint(),
                            0x54B0 => shown.0 = v.uint(),
                            0x54BA => shown.1 = v.uint(),
                            0x54B2 => unit = v.uint(),
                            0xB5 => rate = v.float(),
                            0x78B5 => out_rate = v.float(),
                            0x9F => channels = v.uint(),
                            0x6264 => bits = v.uint(),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        let codec = match name {
            b"V_VP8" => Codec::Vp8,
            b"V_VP9" => Codec::Vp9,
            b"V_AV1" => Codec::Av1,
            b"V_MPEG4/ISO/AVC" => Codec::H264,
            b"V_MPEGH/ISO/HEVC" => Codec::Hevc,
            b"A_OPUS" => Codec::Opus,
            b"A_VORBIS" => Codec::Vorbis,
            b"A_FLAC" => Codec::Flac,
            b"A_MPEG/L3" => Codec::Mp3,
            b"A_PCM/INT/LIT" if bits == 16 => Codec::Pcm(super::Pcm::S16),
            n if n.starts_with(b"A_AAC") => Codec::Aac,
            _ => return None,
        };
        let mut t = Track::new(codec);
        // A FLAC decoder wants only the numbers from the file's header.
        t.setup = if codec == Codec::Flac { setup.get(8..42)?.to_vec() } else { setup.to_vec() };
        // The picture's proportions, when they differ from those of its pixels.
        let ratio = shown.0 as f64 / shown.1 as f64;
        let picture: (u64, u64) = match shown {
            (w, h) if w > 0 && h > 0 && unit == 3 => ((size.1 as f64 * ratio).round() as u64, size.1),
            (w, h) if w > 0 && h > 0 && unit == 0 => (w, h),
            _ => size,
        };
        let small = |v: u64| v.min(1 << 16) as u32;
        t.size = (small(picture.0), small(picture.1));
        t.rate = if out_rate > 0.0 { out_rate } else { rate } as u32;
        t.channels = channels.min(64) as u16;
        self.lanes.push(Lane { number, delay: (delay / 1000).min(10_000_000) as Micros, length: (length / 1000).min(1 << 40) as Micros, on: true });
        self.tracks.push(t);
        Some(())
    }

    fn read_cues(&mut self, mut b: Bytes) {
        let mut cues: Vec<(Micros, u64)> = Vec::new();
        while let Some((id, mut point)) = b.element() {
            if id != 0xBB {
                continue;
            }
            let (mut time, mut place) = (0, None);
            while let Some((id, mut v)) = point.element() {
                match id {
                    0xB3 => time = v.uint(),
                    0xB7 => {
                        while let Some((id, v)) = v.element() {
                            if id == 0xF1 {
                                place = Some(v.uint());
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let Some(at) = place.and_then(|p| self.base.checked_add(p)) {
                cues.push((self.micros(time as i64), at));
            }
        }
        cues.sort_unstable();
        cues.dedup_by_key(|c| c.1);
        self.cues = Some(cues);
    }

    fn micros(&self, units: i64) -> Micros {
        (units as i128 * self.scale as i128 / 1000).clamp(-(1 << 60), 1 << 60) as Micros
    }

    fn load_cues(&mut self, s: &mut dyn Source) {
        if self.cues.is_some() {
            return;
        }
        self.cues = Some(vec![]);
        // A wrong place for the index costs only a slower jump.
        if let Some(at) = self.cues_at
            && let Ok(Some((id::CUES, from, size))) = header(s, at)
            && let Ok(b) = piece(s, from, size, MAX_TABLE)
        {
            self.read_cues(Bytes(&b));
        }
    }

    /// Reads the next element. `false` at the end.
    fn step(&mut self, s: &mut dyn Source) -> io::Result<bool> {
        if self.at >= self.end {
            return Ok(false);
        }
        let Some((id, from, size)) = header(s, self.at)? else { return Ok(false) };
        if matches!(id, id::CLUSTER | id::SEGMENT) {
            self.at = from;
            return Ok(true);
        }
        if size == UNKNOWN {
            return Err(broken("an element without a length"));
        }
        let end = from.checked_add(size).ok_or_else(|| broken("a damaged element"))?;
        match id {
            0xE7 => self.cluster = Bytes(&piece(s, from, size, 8)?).uint(),
            0xA3 => {
                // The number of the track says whether the rest is worth reading.
                let mut b = [0; 8];
                let n = fill(s, from, &mut b)?;
                if Bytes(&b[..n]).vint(false).is_some_and(|t| self.wanted(t).is_some()) {
                    let b = piece(s, from, size, MAX_PACKET)?;
                    self.read_block(&b, None, None);
                }
            }
            0xA0 => {
                let b = piece(s, from, size, MAX_PACKET)?;
                let (mut group, mut block, mut length, mut key) = (Bytes(&b), None, None, true);
                while let Some((id, v)) = group.element() {
                    match id {
                        0xA1 => block = Some(v.0),
                        0x9B => length = Some(self.micros(v.uint().min(1 << 40) as i64)),
                        0xFB => key = false,
                        _ => {}
                    }
                }
                if let Some(b) = block {
                    self.read_block(b, length, Some(key));
                }
            }
            _ => {}
        }
        self.at = end;
        Ok(true)
    }

    fn wanted(&self, number: u64) -> Option<usize> {
        self.lanes.iter().position(|l| l.number == number && l.on)
    }

    fn read_block(&mut self, data: &[u8], length: Option<Micros>, key: Option<bool>) -> Option<()> {
        let mut b = Bytes(data);
        let number = b.vint(false)?;
        let track = self.wanted(number)?;
        let time = b.u16()? as i16 as i64;
        let flags = b.u8()?;
        let time = self.micros((self.cluster.min(1 << 60) as i64).saturating_add(time)) - self.lanes[track].delay;
        let mut sizes = Vec::new();
        let lacing = flags >> 1 & 3;
        if lacing != 0 {
            let n = b.u8()? as usize;
            match lacing {
                1 => {
                    for _ in 0..n {
                        let mut len = 0;
                        loop {
                            let v = b.u8()? as usize;
                            len += v;
                            if v < 255 {
                                break;
                            }
                        }
                        sizes.push(len);
                    }
                }
                2 => sizes = vec![b.0.len() / (n + 1); n],
                _ => {
                    let mut len = 0i64;
                    for i in 0..n {
                        let before = b.0.len();
                        let v = b.vint(false)? as i64;
                        // The first one is a size, the next ones tell how it changes.
                        len = if i == 0 { v } else { len + v - ((1i64 << (7 * (before - b.0.len()) - 1)) - 1) };
                        sizes.push(usize::try_from(len).ok()?);
                    }
                }
            }
        }
        let count = sizes.len() + 1;
        let codec = self.tracks[track].codec;
        let whole = length.unwrap_or(self.lanes[track].length * count as i64);
        let mut start = time;
        for i in 0..count {
            let data = if i + 1 < count { b.take(sizes[i])? } else { b.0 };
            let length = if codec == Codec::Opus { super::opus_samples(data) * 1000 / 48 } else { whole / count as i64 };
            self.queue.push_back(Packet { track, time: start, length, key: key.unwrap_or(flags & 0x80 != 0) || !codec.is_video(), data: data.to_vec() });
            start += length;
        }
        Some(())
    }
}

impl Demux for Webm {
    fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    fn duration(&self) -> Option<Micros> {
        self.duration
    }

    fn select(&mut self, tracks: &[usize]) {
        self.lanes.iter_mut().enumerate().for_each(|(i, l)| l.on = tracks.contains(&i));
        self.queue.retain(|p| tracks.contains(&p.track));
    }

    fn next(&mut self, s: &mut dyn Source) -> io::Result<Option<Packet>> {
        while self.queue.is_empty() {
            if !self.step(s)? {
                return Ok(None);
            }
        }
        Ok(self.queue.pop_front())
    }

    fn seek(&mut self, s: &mut dyn Source, to: Micros) -> io::Result<()> {
        self.load_cues(s);
        self.queue.clear();
        let cues = self.cues.as_deref().unwrap_or_default();
        self.at = cues[..cues.partition_point(|c| c.0 <= to)].last().map_or(self.first, |c| c.1);
        if cues.is_empty() {
            // Without an index: the last cluster that starts in time. Only its header and time have to be read.
            let (mut at, mut last) = (self.first, self.first);
            while let Some((id, from, size)) = header(s, at)? {
                if id == id::CLUSTER {
                    if size == UNKNOWN {
                        break;
                    }
                    let time = match header(s, from)? {
                        Some((0xE7, from, size)) => Bytes(&piece(s, from, size, 8)?).uint(),
                        _ => 0,
                    };
                    if self.micros(time.min(1 << 60) as i64) > to {
                        break;
                    }
                    last = at;
                }
                let Some(next) = from.checked_add(size).filter(|n| *n < self.end && size != UNKNOWN) else { break };
                at = next;
            }
            self.at = last;
        }
        Ok(())
    }

    fn times(&self, parts: &[Range<u64>], size: Option<u64>) -> Vec<Range<Micros>> {
        let (Some(all), Some(size)) = (self.duration, size.filter(|s| *s > 0)) else { return vec![] };
        let cues = self.cues.as_deref().unwrap_or_default();
        // Between two known places the bytes are taken to be spread evenly.
        let at = |b: u64| {
            let i = cues.partition_point(|c| c.1 <= b);
            let (t0, b0) = i.checked_sub(1).map_or((0, self.first.min(size)), |i| cues[i]);
            let (t1, b1) = cues.get(i).copied().unwrap_or((all, size));
            t0 + ((t1 - t0) as f64 * (b.clamp(b0, b1.max(b0)) - b0) as f64 / (b1.saturating_sub(b0)).max(1) as f64) as Micros
        };
        parts.iter().map(|p| at(p.start)..at(p.end)).filter(|r| r.start < r.end).collect()
    }
}
