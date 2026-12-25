//! Containers: from the bytes of a file to compressed packets with their times.
//!
//! Files come from strangers, so everything here is safe Rust: numbers from a file are checked before they are used,
//! and tables have a limit.

mod bytes;
mod frames;
mod mp4;
mod ogg;
pub mod pieces;
mod wav;
mod webm;

use std::{io, ops::Range};

/// Times are in microseconds.
pub type Micros = i64;

/// The longest packet and the longest table we agree to read.
const MAX_PACKET: u64 = 64 << 20;
const MAX_TABLE: u64 = 128 << 20;

/// Where the bytes of a file come from. Reading may wait for the network.
pub trait Source {
    /// Reads some bytes from the place `at`. Zero means the end of the file.
    fn read(&mut self, at: u64, buf: &mut [u8]) -> io::Result<usize>;
    /// The size of the file, if it is known.
    fn size(&self) -> Option<u64>;
}

impl Source for &[u8] {
    fn read(&mut self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        let rest = usize::try_from(at).ok().and_then(|at| self.get(at..)).unwrap_or_default();
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }

    fn size(&self) -> Option<u64> {
        Some(self.len() as u64)
    }
}

/// As many bytes from the place `at` as there are, at most `buf.len()`.
fn fill(s: &mut dyn Source, at: u64, buf: &mut [u8]) -> io::Result<usize> {
    let mut have = 0;
    while have < buf.len() {
        match s.read(at + have as u64, &mut buf[have..])? {
            0 => break,
            n => have += n,
        }
    }
    Ok(have)
}

/// Exactly `len` bytes from the place `at`, no more than `limit`.
fn piece(s: &mut dyn Source, at: u64, len: u64, limit: u64) -> io::Result<Vec<u8>> {
    if len > limit || s.size().is_some_and(|all| at.checked_add(len).is_none_or(|end| end > all)) {
        return Err(broken("a part reaches outside the file"));
    }
    // Memory grows with what really comes, not with what the file claims.
    let mut out = Vec::new();
    while (out.len() as u64) < len {
        let have = out.len();
        out.resize(have + (len as usize - have).min(1 << 20), 0);
        if fill(s, at + have as u64, &mut out[have..])? < out.len() - have {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    Ok(out)
}

fn broken(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Codec {
    H264,
    Hevc,
    Vp8,
    Vp9,
    Av1,
    Aac,
    Mp3,
    Opus,
    Vorbis,
    Flac,
    /// Samples that need no decoder.
    Pcm(Pcm),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Pcm {
    U8,
    S16,
    S24,
    S32,
    F32,
    ALaw,
    MuLaw,
}

impl Codec {
    pub const ALL: [Codec; 10] = [Codec::H264, Codec::Hevc, Codec::Vp8, Codec::Vp9, Codec::Av1, Codec::Aac, Codec::Mp3, Codec::Opus, Codec::Vorbis, Codec::Flac];

    pub fn is_video(self) -> bool {
        matches!(self, Codec::H264 | Codec::Hevc | Codec::Vp8 | Codec::Vp9 | Codec::Av1)
    }
}

/// One picture or sound track of a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub codec: Codec,
    /// What the decoder needs before the first packet.
    pub setup: Vec<u8>,
    /// The size the picture is shown in, before turning.
    pub size: (u32, u32),
    /// Quarter turns clockwise.
    pub turn: u8,
    pub rate: u32,
    pub channels: u16,
}

impl Track {
    fn new(codec: Codec) -> Track {
        Track { codec, setup: vec![], size: (0, 0), turn: 0, rate: 0, channels: 0 }
    }

    /// The size on the page.
    pub fn shown(&self) -> (u32, u32) {
        if self.turn % 2 == 1 { (self.size.1, self.size.0) } else { self.size }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Packet {
    pub track: usize,
    pub time: Micros,
    pub length: Micros,
    /// Whether decoding can start here.
    pub key: bool,
    pub data: Vec<u8>,
}

pub trait Demux: Send {
    fn tracks(&self) -> &[Track];
    /// `None` when the file doesn't say, for example a live stream.
    fn duration(&self) -> Option<Micros>;
    /// Only packets of these tracks are wanted from now on.
    fn select(&mut self, tracks: &[usize]);
    /// The next packet, or `None` at the end.
    fn next(&mut self, s: &mut dyn Source) -> io::Result<Option<Packet>>;
    /// Goes to the last place at or before `to` where all the selected tracks can start.
    fn seek(&mut self, s: &mut dyn Source, to: Micros) -> io::Result<()>;
    /// The film is at `now`, and nothing after `until` is wanted yet.
    fn until(&mut self, _now: Micros, _until: Micros) {}
    /// Whether one of the tracks has ended before the other.
    fn over(&self, _sound: bool) -> bool {
        false
    }
    /// Which times lie in these parts of the file.
    fn times(&self, parts: &[Range<u64>], size: Option<u64>) -> Vec<Range<Micros>> {
        let (Some(all), Some(size)) = (self.duration(), size.filter(|s| *s > 0)) else { return vec![] };
        let at = |b: u64| (b.min(size) as f64 / size as f64 * all as f64) as Micros;
        parts.iter().map(|p| at(p.start)..at(p.end)).collect()
    }
}

/// Recognises a file by its beginning, not by its name or the server's word for it.
pub fn open(s: &mut dyn Source) -> io::Result<Box<dyn Demux>> {
    let mut head = [0; 64];
    let n = fill(s, 0, &mut head)?;
    let head = &head[..n];
    let boxed = |at: usize| head.get(at + 4..at + 8).unwrap_or_default();
    Ok(if matches!(boxed(0), b"ftyp" | b"moov" | b"styp" | b"free" | b"skip" | b"wide" | b"mdat" | b"sidx" | b"moof") {
        Box::new(mp4::Mp4::open(s)?)
    } else if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Box::new(webm::Webm::open(s)?)
    } else if head.starts_with(b"OggS") {
        Box::new(ogg::Ogg::open(s)?)
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WAVE") {
        Box::new(wav::Wav::open(s)?)
    } else {
        Box::new(frames::Frames::open(s)?)
    })
}

/// `part / scale` seconds in microseconds.
fn micros(part: i64, scale: u32) -> Micros {
    (part as i128 * 1_000_000 / scale.max(1) as i128).clamp(i64::MIN as i128 / 4, i64::MAX as i128 / 4) as i64
}

/// The header an Opus decoder expects at the start.
fn opus_head(channels: u8, skip: u16, rate: u32, gain: i16, family: &[u8]) -> Vec<u8> {
    let mut out = b"OpusHead\x01".to_vec();
    out.push(channels);
    out.extend(skip.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend(gain.to_le_bytes());
    out.extend(family);
    out
}

/// How long an Opus packet plays, in samples at 48 kHz.
fn opus_samples(p: &[u8]) -> i64 {
    let Some(&toc) = p.first() else { return 0 };
    let one = match toc >> 3 {
        c @ 0..12 => [480, 960, 1920, 2880][c as usize % 4],
        c @ 12..16 => [480, 960][c as usize % 2],
        c => [120, 240, 480, 960][c as usize % 4],
    };
    let count = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => p.get(1).map_or(0, |b| b & 63) as i64,
    };
    one * count
}

#[cfg(test)]
mod tests;
