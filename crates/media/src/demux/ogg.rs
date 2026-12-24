//! Ogg with sound: Opus, Vorbis or FLAC.

use super::{Codec, Demux, Micros, Packet, Source, Track, broken, bytes::Bytes, fill, micros, opus_samples, piece};
use std::{collections::VecDeque, io};

/// The largest page there can be, with its header.
const PAGE: u64 = 27 + 255 + 255 * 255;

struct Page {
    /// The number of samples from the start to the end of the last packet that ends here. `None` when none does.
    until: Option<i64>,
    serial: u32,
    /// Whether the first piece goes on from the previous page.
    joined: bool,
    lacing: Vec<u8>,
    body: u64,
    next: u64,
}

pub struct Ogg {
    track: [Track; 1],
    serial: u32,
    /// Samples a second in the file's own count, and samples to throw away at the start.
    rate: u32,
    skip: i64,
    duration: Option<Micros>,
    first: u64,
    at: u64,
    /// Where the next packet starts, when known.
    clock: Option<i64>,
    /// The beginning of a packet that goes on in the next page.
    part: Vec<u8>,
    queue: VecDeque<Packet>,
}

fn page(s: &mut dyn Source, at: u64) -> io::Result<Option<Page>> {
    let mut b = [0; 27];
    if fill(s, at, &mut b)? < 27 {
        return Ok(None);
    }
    if b[..4] != *b"OggS" {
        return Err(broken("a damaged page"));
    }
    let lacing = piece(s, at + 27, b[26] as u64, 255)?;
    let body = at + 27 + b[26] as u64;
    let until = i64::from_le_bytes(b[6..14].try_into().unwrap());
    let serial = u32::from_le_bytes(b[14..18].try_into().unwrap());
    let next = body + lacing.iter().map(|l| *l as u64).sum::<u64>();
    Ok(Some(Page { until: (until >= 0).then_some(until), serial, joined: b[5] & 1 != 0, lacing, body, next }))
}

/// The first page at or after `at`.
fn find(s: &mut dyn Source, mut at: u64, end: u64, serial: u32) -> io::Result<Option<(u64, Page)>> {
    let mut b = vec![0; 8192];
    while at < end {
        let n = fill(s, at, &mut b)?;
        if n < 27 {
            return Ok(None);
        }
        match b[..n].windows(4).position(|w| w == b"OggS") {
            Some(i) => {
                at += i as u64;
                if let Ok(Some(p)) = page(s, at)
                    && p.serial == serial
                {
                    return Ok(Some((at, p)));
                }
                at += 4;
            }
            None => at += n as u64 - 3,
        }
    }
    Ok(None)
}

impl Ogg {
    pub fn open(s: &mut dyn Source) -> io::Result<Ogg> {
        // The first pages name all the streams. The first one with sound is played.
        let mut at = 0;
        let mut found = None;
        while let Some(p) = page(s, at)? {
            let head = piece(s, p.body, p.next - p.body, PAGE)?;
            found = stream(&head).map(|f| (f, p.serial));
            if found.is_some() || at > 1 << 20 {
                break;
            }
            at = p.next;
        }
        let ((track, rate, skip, headers), serial) = found.ok_or_else(|| broken("no sound we can play"))?;
        let mut o = Ogg { track: [track], serial, rate, skip, duration: None, first: 0, at, clock: Some(0), part: vec![], queue: VecDeque::new() };
        // Packets with the title and the setup of the decoder come before the sound.
        let mut heads: Vec<Vec<u8>> = Vec::new();
        while heads.len() < headers {
            o.clock = None;
            if !o.step(s)? {
                return Err(broken("the file ends in its header"));
            }
            heads.extend(o.queue.drain(..).map(|p| p.data));
        }
        if o.track[0].codec == Codec::Vorbis {
            o.track[0].setup = laced(&heads[..headers]);
        }
        // Sound starts on a page of its own.
        (o.first, o.clock) = (o.at, Some(0));
        o.part.clear();
        if let Some(all) = s.size() {
            // Its last page says how long the file is.
            let mut from = all.saturating_sub(PAGE);
            let mut last = None;
            while let Some((at, p)) = find(s, from, all, serial)? {
                last = p.until.or(last);
                from = at + 27;
            }
            o.duration = last.map(|n| micros((n - skip).max(0), rate));
        }
        Ok(o)
    }

    /// How long a packet plays, when it says so itself.
    fn samples(&self, data: &[u8]) -> Option<i64> {
        (self.track[0].codec == Codec::Opus).then(|| opus_samples(data))
    }

    /// Reads a page. `false` at the end.
    fn step(&mut self, s: &mut dyn Source) -> io::Result<bool> {
        let p = match page(s, self.at) {
            Ok(Some(p)) => p,
            Ok(None) => return Ok(false),
            // After a damaged place the sound goes on from the next whole page.
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let end = s.size().unwrap_or(self.at + (1 << 20));
                let Some((at, p)) = find(s, self.at + 1, end, self.serial)? else { return Ok(false) };
                (self.at, self.clock) = (at, None);
                self.part.clear();
                p
            }
            Err(e) => return Err(e),
        };
        self.at = p.next;
        if p.serial != self.serial {
            return Ok(true);
        }
        let body = piece(s, p.body, p.next - p.body, PAGE)?;
        let mut b = Bytes(&body);
        if !p.joined {
            self.part.clear();
        }
        // The end of a packet whose beginning we haven't seen is worth nothing.
        let mut lost = p.joined && self.part.is_empty();
        let mut list = Vec::new();
        for &len in &p.lacing {
            let Some(piece) = b.take(len as usize) else { break };
            self.part.extend_from_slice(piece);
            if len < 255 {
                let data = std::mem::take(&mut self.part);
                if !std::mem::take(&mut lost) && !data.is_empty() {
                    list.push(data);
                }
            }
        }
        if lost {
            self.part.clear();
        }
        if list.is_empty() {
            return Ok(true);
        }
        // Packets of an unknown length share the time of their page.
        let known: Option<i64> = list.iter().map(|d| self.samples(d)).sum();
        let start = match (self.clock, p.until) {
            (Some(c), _) => c,
            (None, Some(u)) => u - known.unwrap_or(0),
            (None, None) => 0,
        };
        let all = known.unwrap_or_else(|| p.until.map_or(0, |u| (u - start).max(0)));
        let n = list.len() as i64;
        let mut time = start;
        for (i, data) in list.into_iter().enumerate() {
            let end = match self.samples(&data) {
                Some(l) => time + l,
                None => start + all * (i as i64 + 1) / n,
            };
            let at = |t: i64| micros(t.saturating_sub(self.skip), self.rate);
            self.queue.push_back(Packet { track: 0, time: at(time), length: at(end) - at(time), key: true, data });
            time = end;
        }
        // The last page may end earlier than its packets, so only the count of the packets goes on.
        self.clock = Some(if known.is_some() { time } else { p.until.unwrap_or(time) });
        Ok(true)
    }
}

/// The sound of a stream by its first packet: the track, its rate, the samples to skip and the number of header packets.
fn stream(head: &[u8]) -> Option<(Track, u32, i64, usize)> {
    let mut b = Bytes(head);
    if head.starts_with(b"OpusHead") {
        b.skip(9)?;
        let (channels, skip) = (b.u8()?, b.le16()?);
        let t = Track { setup: head.to_vec(), rate: 48_000, channels: channels as u16, ..Track::new(Codec::Opus) };
        Some((t, 48_000, skip as i64, 2))
    } else if head.starts_with(b"\x01vorbis") {
        b.skip(11)?;
        let (channels, rate) = (b.u8()?, b.le32()?);
        (rate > 0 && rate <= 768_000).then(|| (Track { rate, channels: channels as u16, ..Track::new(Codec::Vorbis) }, rate, 0, 3))
    } else if head.starts_with(b"\x7FFLAC") {
        b.skip(7)?;
        let headers = b.u16()? as usize;
        b.skip(8)?;
        let setup = b.take(34)?.to_vec();
        let (rate, channels) = super::frames::flac_info(&setup)?;
        Some((Track { setup, rate, channels, ..Track::new(Codec::Flac) }, rate, 0, headers.clamp(1, 64) + 1))
    } else {
        None
    }
}

/// Three header packets in one piece, as Matroska keeps them and as the decoder takes them.
fn laced(heads: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![heads.len() as u8 - 1];
    for h in &heads[..heads.len() - 1] {
        out.extend(std::iter::repeat_n(255, h.len() / 255));
        out.push((h.len() % 255) as u8);
    }
    out.extend(heads.iter().flatten());
    out
}

impl Demux for Ogg {
    fn tracks(&self) -> &[Track] {
        &self.track
    }

    fn duration(&self) -> Option<Micros> {
        self.duration
    }

    fn select(&mut self, _: &[usize]) {}

    fn next(&mut self, s: &mut dyn Source) -> io::Result<Option<Packet>> {
        while self.queue.is_empty() {
            if !self.step(s)? {
                return Ok(None);
            }
        }
        Ok(self.queue.pop_front())
    }

    fn seek(&mut self, s: &mut dyn Source, to: Micros) -> io::Result<()> {
        self.queue.clear();
        self.part.clear();
        (self.at, self.clock) = (self.first, Some(0));
        let Some(all) = s.size() else { return Ok(()) };
        // Decoders need a moment of sound before the place to settle.
        let want = ((to - 80_000).max(0) as i128 * self.rate as i128 / 1_000_000) as i64 + self.skip;
        // The page after which the place comes lies between `lo` and `hi`.
        let (mut lo, mut hi) = (self.first, all);
        while hi.saturating_sub(lo) > PAGE {
            let mid = lo + (hi - lo) / 2;
            let mut from = mid;
            let hit = loop {
                match find(s, from, hi, self.serial)? {
                    Some((_, p)) if p.until.is_none() => from = p.next,
                    other => break other,
                }
            };
            match hit {
                Some((_, p)) if p.until.unwrap_or(0) < want => {
                    lo = p.next;
                    (self.at, self.clock) = (p.next, p.until);
                }
                _ => hi = mid,
            }
        }
        // The rest is short enough to walk.
        while let Some(p) = page(s, self.at).unwrap_or(None) {
            match p.until {
                Some(u) if u < want && p.serial == self.serial => (self.at, self.clock) = (p.next, Some(u)),
                None if p.serial != self.serial => self.at = p.next,
                _ => break,
            }
        }
        Ok(())
    }
}
