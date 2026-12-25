//! Files that are nothing but frames one after another: MP3, AAC in ADTS and FLAC.

use super::{Codec, Demux, Micros, Packet, Source, Track, broken, bytes::Bytes, fill, micros};
use std::io;

/// How far the first frame may be from where it should start.
const LOST: u64 = 128 << 10;

/// The header of one frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Head {
    pub codec: Codec,
    /// Bytes with the header. Zero when only the next frame tells, as in FLAC.
    pub size: u32,
    pub rate: u32,
    pub channels: u16,
    pub samples: u32,
    /// The number of the first sample, where the frame says it.
    first: Option<u64>,
}

fn mp3(b: &[u8]) -> Option<Head> {
    let h = u32::from_be_bytes(b.get(..4)?.try_into().ok()?);
    let (version, layer, bits, rate) = (h >> 19 & 3, h >> 17 & 3, h >> 12 & 15, h >> 10 & 3);
    if h >> 21 != 0x7FF || version == 1 || layer != 1 || bits == 0 || bits == 15 || rate == 3 {
        return None;
    }
    let new = version == 3;
    let kbps = if new { [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320] } else { [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160] }[bits as usize];
    let rate = [44_100, 48_000, 32_000][rate as usize] >> [2, 0, 1, 0][version as usize];
    let samples = if new { 1152 } else { 576 };
    Some(Head { codec: Codec::Mp3, size: samples / 8 * kbps * 1000 / rate + (h >> 9 & 1), rate, channels: if h >> 6 & 3 == 3 { 1 } else { 2 }, samples, first: None })
}

fn adts(b: &[u8]) -> Option<Head> {
    let b = b.get(..7)?;
    if b[0] != 0xFF || b[1] & 0xF6 != 0xF0 {
        return None;
    }
    let rate = *[96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8000, 7350].get(b[2] as usize >> 2 & 15)?;
    let size = (b[3] as u32 & 3) << 11 | (b[4] as u32) << 3 | b[5] as u32 >> 5;
    let channels = (b[2] as u16 & 1) << 2 | b[3] as u16 >> 6;
    (size > 7).then_some(Head { codec: Codec::Aac, size, rate, channels: channels.max(1), samples: 1024 * (b[6] as u32 % 4 + 1), first: None })
}

/// The header of a frame of MP3 or AAC.
pub(super) fn known(b: &[u8]) -> Option<Head> {
    mp3(b).or_else(|| adts(b))
}

/// What an MP3 frame that describes the file says, from the word that marks it.
fn description<'a>(h: &Head, data: &'a [u8]) -> Option<Bytes<'a>> {
    let side = match (h.samples, h.channels) {
        (1152, 1) => 17,
        (1152, _) => 32,
        (_, 1) => 9,
        _ => 17,
    };
    let marked = |at: usize, marks: &[&[u8; 4]]| data.get(at..).filter(|b| marks.iter().any(|m| b.starts_with(*m))).map(Bytes);
    marked(4 + side, &[b"Xing", b"Info"]).or_else(|| marked(36, &[b"VBRI"]))
}

pub(super) fn describes(h: &Head, data: &[u8]) -> bool {
    h.codec == Codec::Mp3 && description(h, data).is_some()
}

/// The rate and the channels from the header of a FLAC file.
pub(super) fn flac_info(info: &[u8]) -> Option<(u32, u16)> {
    let v = u32::from_be_bytes(info.get(10..14)?.try_into().ok()?);
    let rate = v >> 12;
    (rate > 0).then_some((rate, (v >> 9 & 7) as u16 + 1))
}

fn flac(b: &[u8], info: &[u8]) -> Option<Head> {
    if b.len() < 6 || b[0] != 0xFF || b[1] & 0xFE != 0xF8 || b[3] & 1 != 0 {
        return None;
    }
    let mut r = Bytes(&b[4..]);
    // The number of the frame is written like a letter in UTF-8.
    let lead = r.u8()?;
    let more = lead.leading_ones() as usize;
    if more == 1 || more > 7 {
        return None;
    }
    let mut number = if more == 0 { lead as u64 } else { lead as u64 & (0x7Fu64 >> more) };
    for v in r.take(more.saturating_sub(1))? {
        if v & 0xC0 != 0x80 {
            return None;
        }
        number = number << 6 | (*v as u64 & 63);
    }
    let samples = match b[2] >> 4 {
        0 => return None,
        1 => 192,
        n @ 2..=5 => 576 << (n - 2),
        6 => r.u8()? as u32 + 1,
        7 => r.u16()? as u32 + 1,
        n => 256 << (n - 8),
    };
    match b[2] & 15 {
        12 => r.skip(1)?,
        13 | 14 => r.skip(2)?,
        15 => return None,
        _ => {}
    }
    let used = b.len() - r.0.len();
    let crc = b[..used].iter().fold(0u8, |c, v| (0..8).fold(c ^ v, |c, _| if c & 0x80 != 0 { c << 1 ^ 7 } else { c << 1 }));
    if r.u8()? != crc {
        return None;
    }
    let (rate, channels) = flac_info(info)?;
    // All frames but the last are as long as the header of the file says.
    let block = u16::from_be_bytes([info[2], info[3]]) as u64;
    let first = if b[1] & 1 == 1 { number } else { number * block.max(1) };
    Some(Head { codec: Codec::Flac, size: 0, rate, channels, samples, first: Some(first) })
}

pub struct Frames {
    track: [Track; 1],
    start: u64,
    at: u64,
    /// The number of the next sample, before `skip` is taken off.
    clock: i64,
    skip: i64,
    total: Option<i64>,
    /// How many bytes a second takes on average.
    speed: f64,
    /// From the header of an MP3 of changing quality: where each hundredth of the time lies, in 256ths of the file.
    places: Option<Vec<u8>>,
    bytes: u64,
}

impl Frames {
    pub fn open(s: &mut dyn Source) -> io::Result<Frames> {
        let mut at = 0;
        let mut b = [0; 10];
        // The title and the picture of the cover come first.
        while fill(s, at, &mut b)? == 10 && b[..3] == *b"ID3" {
            let len = b[6..].iter().fold(0, |n, v| n << 7 | (*v as u64 & 127));
            at += 10 + len + if b[5] & 16 != 0 { 10 } else { 0 };
        }
        let mut setup = Vec::new();
        let mut total = None;
        if b[..4] == *b"fLaC" {
            at += 4;
            loop {
                let mut b = [0; 4];
                if fill(s, at, &mut b)? < 4 {
                    return Err(broken("the file ends in its header"));
                }
                let len = u32::from_be_bytes([0, b[1], b[2], b[3]]) as u64;
                if b[0] & 127 == 0 {
                    setup = super::piece(s, at + 4, len.min(34), 34)?;
                    let low = setup.get(14..18).map_or(0, |v| u32::from_be_bytes(v.try_into().unwrap()));
                    let count = (setup.get(13).copied().unwrap_or(0) as i64 & 15) << 32 | low as i64;
                    total = (count > 0).then_some(count);
                }
                at += 4 + len;
                if b[0] & 128 != 0 {
                    break;
                }
            }
        }
        let track = Track { setup, ..Track::new(Codec::Mp3) };
        let mut f = Frames { track: [track], start: at, at, clock: 0, skip: 0, total, speed: 0.0, places: None, bytes: 0 };
        let (at, h, data) = f.frame(s, at, true)?.ok_or_else(|| broken("not a kind of file we can play"))?;
        (f.track[0].codec, f.track[0].rate, f.track[0].channels) = (h.codec, h.rate, h.channels);
        (f.start, f.at) = (at, at);
        f.bytes = s.size().map_or(0, |n| n.saturating_sub(at));
        f.speed = data.len() as f64 * h.rate as f64 / h.samples as f64;
        if h.codec == Codec::Mp3 && f.read_xing(&h, &data).is_some() {
            f.start += data.len() as u64;
            f.at = f.start;
        } else if h.codec == Codec::Aac {
            f.average(s)?;
        }
        if let (Some(n), true) = (f.total, f.bytes > 0) {
            f.speed = f.bytes as f64 * h.rate as f64 / n.max(1) as f64;
        } else if f.bytes > 0 && f.speed > 0.0 {
            f.total = Some((f.bytes as f64 / f.speed * h.rate as f64) as i64);
        }
        Ok(f)
    }

    /// Frames of AAC differ in size, so the length of the file comes from the first couple of seconds.
    fn average(&mut self, s: &mut dyn Source) -> io::Result<()> {
        let (mut at, mut samples) = (self.start, 0);
        for _ in 0..100 {
            let Some((from, h, data)) = self.frame(s, at, false)? else { break };
            at = from + data.len() as u64;
            samples += h.samples as u64;
        }
        self.speed = (at - self.start) as f64 * self.track[0].rate as f64 / samples.max(1) as f64;
        Ok(())
    }

    /// The first frame of many MP3 files is silent and describes the file.
    fn read_xing(&mut self, h: &Head, data: &[u8]) -> Option<()> {
        let mut b = description(h, data)?;
        if b.take(4)? == b"VBRI" {
            b.skip(10)?;
            self.total = Some(b.u32()? as i64 * h.samples as i64);
            return Some(());
        }
        let flags = b.u32()?;
        if flags & 1 != 0 {
            self.total = Some(b.u32()? as i64 * h.samples as i64);
        }
        if flags & 2 != 0 {
            b.skip(4)?;
        }
        if flags & 4 != 0 {
            self.places = Some(b.take(100)?.to_vec()).filter(|p| p.is_sorted());
        }
        if flags & 8 != 0 {
            b.skip(4)?;
        }
        // The encoder adds silence at both ends and says how much. The decoder adds 529 samples of its own.
        if b.take(9).is_some_and(|n| n[0] != 0) && b.skip(12).is_some() {
            let v = b.take(3)?;
            let (before, after) = ((v[0] as i64) << 4 | v[1] as i64 >> 4, (v[1] as i64 & 15) << 8 | v[2] as i64);
            self.skip = before + 529;
            self.total = self.total.map(|t| (t - before - after).max(0));
        }
        Some(())
    }

    /// The first frame at or after `at`. `sure` asks for another one right behind it, because chance bytes can look like a header.
    fn frame(&self, s: &mut dyn Source, at: u64, sure: bool) -> io::Result<Option<(u64, Head, Vec<u8>)>> {
        let fits = |b: &[u8]| {
            let h = if self.track[0].setup.is_empty() { known(b) } else { flac(b, &self.track[0].setup) }?;
            (self.track[0].rate == 0 || h.codec == self.track[0].codec).then_some(h)
        };
        let mut b = vec![0; 16 << 10];
        let mut have = fill(s, at, &mut b)?;
        let mut i = 0;
        loop {
            if i + 16 > have {
                if have < b.len() || i as u64 > LOST {
                    // The last frame may be shorter than any header we look for.
                    if i >= have || fits(&b[i..have]).is_none() {
                        return Ok(None);
                    }
                } else {
                    b.resize(b.len() * 2, 0);
                    have += fill(s, at + have as u64, &mut b[have..])?;
                    continue;
                }
            }
            let Some(h) = fits(&b[i..have]) else {
                i += 1;
                continue;
            };
            let mut size = h.size as usize;
            if size == 0 {
                // FLAC: until the next header that goes on from this one.
                let mut j = i + 10;
                let next = |h2: Head| h2.first == h.first.map(|f| f + h.samples as u64);
                loop {
                    if j + 16 > have {
                        if have < b.len() {
                            j = have;
                            break;
                        }
                        if b.len() > 4 << 20 {
                            return Err(broken("a frame without an end"));
                        }
                        b.resize(b.len() * 2, 0);
                        have += fill(s, at + have as u64, &mut b[have..])?;
                        continue;
                    }
                    if fits(&b[j..have]).is_some_and(next) {
                        break;
                    }
                    j += 1;
                }
                size = j - i;
            }
            if i + size + 16 > have && have == b.len() {
                b.resize(b.len() * 2, 0);
                have += fill(s, at + have as u64, &mut b[have..])?;
                continue;
            }
            let end = (i + size).min(have);
            let follows = || end >= have || fits(&b[end..have]).is_some_and(|n| n.codec == h.codec && n.rate == h.rate);
            if (sure || i > 0) && !follows() {
                i += 1;
                continue;
            }
            return Ok(Some((at + i as u64, h, b[i..end].to_vec())));
        }
    }

    fn time(&self, samples: i64) -> Micros {
        micros(samples - self.skip, self.track[0].rate)
    }
}

impl Demux for Frames {
    fn tracks(&self) -> &[Track] {
        &self.track
    }

    fn duration(&self) -> Option<Micros> {
        self.total.map(|n| micros(n, self.track[0].rate))
    }

    fn select(&mut self, _: &[usize]) {}

    fn next(&mut self, s: &mut dyn Source) -> io::Result<Option<Packet>> {
        let Some((at, h, data)) = self.frame(s, self.at, false)? else { return Ok(None) };
        self.clock = h.first.map_or(self.clock, |f| f.min(1 << 60) as i64);
        let time = self.time(self.clock);
        self.clock += h.samples as i64;
        self.at = at + data.len() as u64;
        Ok(Some(Packet { track: 0, time, length: self.time(self.clock) - time, key: true, data }))
    }

    fn seek(&mut self, _: &mut dyn Source, to: Micros) -> io::Result<()> {
        // A little earlier, because the first frame after a jump comes out damaged.
        let to = to - 60_000;
        if to <= 0 || self.speed <= 0.0 {
            (self.at, self.clock) = (self.start, 0);
            return Ok(());
        }
        let secs = to as f64 / 1e6;
        let whole = self.total.unwrap_or(0) as f64 / self.track[0].rate as f64;
        let part = match &self.places {
            Some(p) if whole > 0.0 => {
                let x = (secs / whole * 100.0).clamp(0.0, 99.99);
                let (a, b) = (p[x as usize] as f64, p.get(x as usize + 1).map_or(256.0, |v| *v as f64));
                (a + (b - a) * x.fract()) / 256.0 * self.bytes as f64
            }
            _ => secs * self.speed,
        };
        let step = if self.track[0].codec == Codec::Mp3 && self.track[0].rate < 32_000 { 576 } else if self.track[0].codec == Codec::Mp3 { 1152 } else { 1024 };
        self.at = self.start + part as u64;
        self.clock = (secs * self.track[0].rate as f64) as i64 / step * step;
        Ok(())
    }
}
