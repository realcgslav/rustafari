//! WAV: plain samples behind a short header.

use super::{Codec, Demux, Micros, Packet, Pcm, Source, Track, broken, bytes::Bytes, fill, micros, piece};
use std::io;

pub struct Wav {
    track: [Track; 1],
    /// Bytes in one moment of all channels.
    step: u64,
    start: u64,
    end: u64,
    at: u64,
}

impl Wav {
    pub fn open(s: &mut dyn Source) -> io::Result<Wav> {
        let mut at = 12;
        let mut format = None;
        loop {
            let mut b = [0; 8];
            if fill(s, at, &mut b)? < 8 {
                return Err(broken("no sound in the file"));
            }
            let len = u32::from_le_bytes(b[4..].try_into().unwrap()) as u64;
            let from = at + 8;
            match &b[..4] {
                b"fmt " => format = read_format(&piece(s, from, len, 4096)?),
                b"data" => {
                    let (track, step) = format.ok_or_else(|| broken("an unknown kind of samples"))?;
                    // A recording that was cut off has a length of zero or of everything.
                    let end = if len == 0 || len >= u32::MAX as u64 - 64 { u64::MAX } else { from + len };
                    let end = end.min(s.size().unwrap_or(u64::MAX));
                    return Ok(Wav { track: [track], step, start: from, end, at: from });
                }
                _ => {}
            }
            at = from + len + (len & 1);
        }
    }

    fn time(&self, at: u64) -> Micros {
        micros(((at - self.start) / self.step) as i64, self.track[0].rate)
    }
}

fn read_format(b: &[u8]) -> Option<(Track, u64)> {
    let mut b = Bytes(b);
    let (mut kind, channels, rate) = (b.le16()?, b.le16()?, b.le32()?);
    b.skip(4)?;
    let (step, bits) = (b.le16()?, b.le16()?);
    if kind == 0xFFFE {
        b.skip(8)?;
        kind = b.le16()?;
    }
    let pcm = match (kind, bits) {
        (1, 8) => Pcm::U8,
        (1, 16) => Pcm::S16,
        (1, 24) => Pcm::S24,
        (1, 32) => Pcm::S32,
        (3, 32) => Pcm::F32,
        (6, 8) => Pcm::ALaw,
        (7, 8) => Pcm::MuLaw,
        _ => return None,
    };
    let fits = step as u32 == channels as u32 * bits as u32 / 8;
    (fits && (1..=8).contains(&channels) && (1000..=768_000).contains(&rate)).then(|| (Track { rate, channels, ..Track::new(Codec::Pcm(pcm)) }, step as u64))
}

impl Demux for Wav {
    fn tracks(&self) -> &[Track] {
        &self.track
    }

    fn duration(&self) -> Option<Micros> {
        (self.end < u64::MAX).then(|| self.time(self.end.max(self.start)))
    }

    fn select(&mut self, _: &[usize]) {}

    fn next(&mut self, s: &mut dyn Source) -> io::Result<Option<Packet>> {
        // A twentieth of a second.
        let len = (self.track[0].rate as u64 / 20 * self.step).min(self.end.saturating_sub(self.at));
        let mut data = vec![0; len as usize];
        let n = fill(s, self.at, &mut data)?;
        data.truncate(n - n % self.step as usize);
        if data.is_empty() {
            return Ok(None);
        }
        let time = self.time(self.at);
        self.at += data.len() as u64;
        Ok(Some(Packet { track: 0, time, length: self.time(self.at) - time, key: true, data }))
    }

    fn seek(&mut self, _: &mut dyn Source, to: Micros) -> io::Result<()> {
        let n = (to.max(0) as u128 * self.track[0].rate as u128 / 1_000_000) as u64;
        self.at = self.start.saturating_add(n.saturating_mul(self.step)).min(self.end);
        Ok(())
    }
}
