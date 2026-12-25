//! A file that a script hands over in pieces of any size, for Media Source Extensions. Frames come out as soon as their
//! bytes are there. The tables are read by the same code as in whole files.

use super::{MAX_PACKET, MAX_TABLE, Micros, Packet, Track, broken, bytes::Bytes, frames::{Head, describes, known}, micros, mp4::{Listed, Mp4}, webm::{Webm, id}};
use std::{collections::VecDeque, io};

/// What the pieces are pieces of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    Mp4,
    Webm,
    /// MP3 or AAC with nothing around the frames. They don't say when they should be heard, only their order does.
    Bare,
}

/// What has been found in the bytes.
#[derive(Debug)]
pub enum Piece {
    /// The description of the tracks that follow, and how long all of it is.
    Head { tracks: Vec<Track>, duration: Option<Micros> },
    /// A packet and when it should be decoded.
    Frame { packet: Packet, order: Micros },
}

pub struct Pieces {
    data: Vec<u8>,
    /// The place of the first byte of `data` among all that came.
    base: u64,
    /// Where the bytes that nobody needs end.
    skip: u64,
    /// The end of the current cluster, when it said how long it is.
    until: Option<u64>,
    kind: Kind,
}

enum Kind {
    Mp4 { file: Option<Mp4>, list: VecDeque<Listed> },
    /// `held`: packets whose length only the next one will tell. `usual`: the last length seen in each track.
    Webm { file: Option<Box<Webm>>, held: Vec<Option<Packet>>, usual: Vec<Micros>, out: VecDeque<Packet> },
    /// `last`: the header of the last frame. `clock`: samples since `from`, where the rate last changed. `done`: how much of the
    /// data has been read. Frames are small, so it isn't moved away after each of them.
    Bare { last: Option<Head>, clock: i64, from: Micros, done: usize },
}

/// So many bytes that are no frame may stand between frames.
const LOST: u64 = 128 << 10;

/// Boxes that may stand between fragments.
const BOXES: [&[u8; 4]; 20] = [b"ftyp", b"styp", b"moov", b"moof", b"mdat", b"sidx", b"ssix", b"pdin", b"free", b"skip", b"wide", b"meta", b"mfra", b"emsg", b"prft", b"uuid", b"udta", b"meco", b"pssh", b"bloc"];

impl Pieces {
    pub fn new(form: Form) -> Pieces {
        let kind = match form {
            Form::Mp4 => Kind::Mp4 { file: None, list: VecDeque::new() },
            Form::Webm => Kind::Webm { file: None, held: vec![], usual: vec![], out: VecDeque::new() },
            Form::Bare => Kind::Bare { last: None, clock: 0, from: 0, done: 0 },
        };
        Pieces { data: vec![], base: 0, skip: 0, until: None, kind }
    }

    pub fn push(&mut self, data: &[u8]) {
        self.data.extend_from_slice(data);
    }

    pub fn waiting(&self) -> usize {
        self.data.len()
    }

    /// Whether a part of a fragment has come and the rest is still missing.
    pub fn inside(&self) -> bool {
        !self.data.is_empty() || self.skip > self.base || self.until.is_some() || matches!(&self.kind, Kind::Mp4 { list, .. } if !list.is_empty())
    }

    /// Forgets an unfinished fragment. The description of the tracks stays.
    pub fn reset(&mut self) {
        self.base += self.data.len() as u64;
        self.data = vec![];
        (self.skip, self.until) = (self.base, None);
        match &mut self.kind {
            Kind::Mp4 { list, .. } => list.clear(),
            Kind::Webm { held, out, .. } => {
                held.iter_mut().for_each(|h| *h = None);
                out.clear();
            }
            Kind::Bare { done, .. } => *done = 0,
        }
    }

    fn drop_until(&mut self, place: u64) {
        let n = (place.saturating_sub(self.base)).min(self.data.len() as u64);
        self.data.drain(..n as usize);
        self.base += n;
    }

    /// The next thing whose bytes have all come. Leaves only what is still needed when there is none.
    pub fn next(&mut self) -> io::Result<Option<Piece>> {
        let found = match self.kind {
            Kind::Mp4 { .. } => self.next_mp4(),
            Kind::Webm { .. } => self.next_webm(),
            Kind::Bare { .. } => self.next_bare(),
        };
        if let Ok(None) = found {
            if let Kind::Mp4 { list, .. } = &self.kind {
                let needed = list.iter().map(|x| x.offset).min().unwrap_or(u64::MAX).min(self.skip);
                self.drop_until(needed);
            }
            self.data.shrink_to(self.data.len() * 2);
        }
        found
    }

    fn next_mp4(&mut self) -> io::Result<Option<Piece>> {
        let Pieces { data, base, skip, kind: Kind::Mp4 { file, list }, .. } = self else { return Ok(None) };
        loop {
            let have = *base + data.len() as u64;
            if let Some(x) = list.front() {
                let end = x.offset.checked_add(x.size).filter(|_| x.size <= MAX_PACKET && x.offset >= *base).ok_or_else(|| broken("a sample outside its fragment"))?;
                if end > have {
                    return Ok(None);
                }
                let from = (x.offset - *base) as usize;
                let bytes = data[from..(end - *base) as usize].to_vec();
                let x = list.pop_front().unwrap();
                return Ok(Some(Piece::Frame { packet: Packet { data: bytes, ..x.packet }, order: x.order }));
            }
            if *skip > *base {
                let n = (*skip - *base).min(data.len() as u64);
                data.drain(..n as usize);
                *base += n;
                if *skip > *base {
                    return Ok(None);
                }
            }
            let mut b = Bytes(data);
            let (Some(size), Some(name)) = (b.u32(), b.take(4)) else { return Ok(None) };
            let name: [u8; 4] = name.try_into().unwrap();
            if !BOXES.contains(&&name) {
                return Err(broken("this isn't an MP4 fragment"));
            }
            let (head, size) = match size {
                1 => match b.u64() {
                    Some(n) => (16, n),
                    None => return Ok(None),
                },
                n => (8, n as u64),
            };
            let end = base.checked_add(size).filter(|_| size >= head).ok_or_else(|| broken("a box shorter than its header"))?;
            if !matches!(&name, b"moov" | b"moof") {
                if name == *b"mdat" && file.is_none() {
                    return Err(broken("data before its description"));
                }
                *skip = end;
                // Samples of the fragment that has just been listed lie in here, and the loop takes them first.
                continue;
            }
            if size > MAX_TABLE {
                return Err(broken("a table too long"));
            }
            if end > *base + data.len() as u64 {
                return Ok(None);
            }
            let body = &data[head as usize..size as usize];
            *skip = end;
            if name == *b"moov" {
                let m = Mp4::from_tables(body).ok_or_else(|| broken("damaged tables"))?;
                let found = Piece::Head { tracks: m.known().to_vec(), duration: m.length() };
                *file = Some(m);
                return Ok(Some(found));
            }
            let m = file.as_mut().ok_or_else(|| broken("a fragment before its description"))?;
            *list = m.list(body, *base).ok_or_else(|| broken("a damaged fragment"))?.into();
            // The samples come after the table, so it can go, but not a byte more.
        }
    }

    fn next_bare(&mut self) -> io::Result<Option<Piece>> {
        let Pieces { data, base, skip, kind: Kind::Bare { last, clock, from, done }, .. } = self else { return Ok(None) };
        *done = ((*skip).saturating_sub(*base) as usize).min(data.len()).max(*done);
        // How many bytes were no frame.
        let mut lost = 0;
        let found = loop {
            let b = &data[*done..];
            // As long as the longest header.
            if b.len() < 10 {
                break Ok(None);
            }
            if b[..3] == *b"ID3" {
                let len = 10 + b[6..10].iter().fold(0, |n, v| n << 7 | (*v as u64 & 127)) + if b[5] & 16 != 0 { 10 } else { 0 };
                *skip = *base + *done as u64 + len;
                *done = done.saturating_add(len as usize).min(data.len());
                continue;
            }
            if b[..3] == *b"TAG" {
                *skip = *base + *done as u64 + 128;
                *done = (*done + 128).min(data.len());
                continue;
            }
            let Some(h) = known(b) else {
                (*done, lost) = (*done + 1, lost + 1);
                if lost > LOST {
                    break Err(broken("this is neither MP3 nor AAC"));
                }
                continue;
            };
            if b.len() < h.size as usize {
                break Ok(None);
            }
            if !last.as_ref().is_some_and(|l| (l.codec, l.rate, l.channels) == (h.codec, h.rate, h.channels)) {
                if let Some(l) = last.replace(h) {
                    (*from, *clock) = (from.saturating_add(micros(*clock, l.rate)), 0);
                }
                let track = Track { rate: h.rate, channels: h.channels, ..Track::new(h.codec) };
                break Ok(Some(Piece::Head { tracks: vec![track], duration: None }));
            }
            let frame = &b[..h.size as usize];
            *done += frame.len();
            // A frame that describes the file is silent.
            if describes(&h, frame) {
                continue;
            }
            let time = from.saturating_add(micros(*clock, h.rate));
            *clock += h.samples as i64;
            let length = from.saturating_add(micros(*clock, h.rate)) - time;
            break Ok(Some(Piece::Frame { packet: Packet { track: 0, time, length, key: true, data: frame.to_vec() }, order: time }));
        };
        if *done > data.len() / 2 || matches!(found, Ok(None)) {
            data.drain(..*done);
            *base += *done as u64;
            *done = 0;
        }
        found
    }

    fn next_webm(&mut self) -> io::Result<Option<Piece>> {
        loop {
            let Pieces { data, base, skip, until, kind: Kind::Webm { file, held, usual, out } } = self else { return Ok(None) };
            if let Some(packet) = out.pop_front() {
                let order = packet.time;
                return Ok(Some(Piece::Frame { packet, order }));
            }
            if *skip > *base {
                let n = (*skip - *base).min(data.len() as u64);
                data.drain(..n as usize);
                *base += n;
                if *skip > *base {
                    return Ok(None);
                }
            }
            let flush = |held: &mut Vec<Option<Packet>>, out: &mut VecDeque<Packet>| {
                for (h, usual) in held.iter_mut().zip(usual.iter()) {
                    out.extend(h.take().map(|p| Packet { length: *usual, ..p }));
                }
            };
            if until.is_some_and(|u| *base >= u) {
                *until = None;
                flush(held, out);
                continue;
            }
            let mut b = Bytes(data);
            let (id, before) = (b.vint(true), b.0.len());
            let size = b.vint(false);
            let (Some(id), Some(size)) = (id, size) else {
                return if data.len() >= 12 { Err(broken("this isn't WebM")) } else { Ok(None) };
            };
            let digits = before - b.0.len();
            let head = (data.len() - b.0.len()) as u64;
            let unknown = size == (1u64 << (7 * digits)) - 1;
            let end = base.checked_add(head + size).ok_or_else(|| broken("a damaged element"))?;
            let id = id as u32;
            if file.is_none() && id != id::EBML {
                return Err(broken("this isn't WebM"));
            }
            match id {
                id::SEGMENT => *skip = *base + head,
                id::CLUSTER => {
                    if file.as_ref().is_none_or(|f| f.known().is_empty()) {
                        return Err(broken("data before its description"));
                    }
                    flush(held, out);
                    *skip = *base + head;
                    *until = Some(if unknown { u64::MAX } else { end });
                }
                _ if unknown => return Err(broken("an element without a length")),
                id::EBML | id::INFO | id::TRACKS | 0xE7 | 0xA3 | 0xA0 => {
                    if size > MAX_PACKET {
                        return Err(broken("an element too long"));
                    }
                    if end > *base + data.len() as u64 {
                        return Ok(None);
                    }
                    *skip = end;
                    let whole = &data[..(end - *base) as usize];
                    let body = &whole[head as usize..];
                    match id {
                        id::EBML => {
                            flush(held, out);
                            (*file, *until) = (Some(Box::new(Webm::empty())), None);
                        }
                        id::INFO => file.as_mut().unwrap().read_info(Bytes(body)),
                        id::TRACKS => {
                            let f = file.as_mut().unwrap();
                            f.describe(body);
                            if f.known().is_empty() {
                                return Err(broken("no tracks that can be played"));
                            }
                            *held = f.known().iter().map(|_| None).collect();
                            *usual = f.known().iter().map(|t| if t.codec.is_video() { 33_333 } else { 20_000 }).collect();
                            return Ok(Some(Piece::Head { tracks: f.known().to_vec(), duration: f.length() }));
                        }
                        _ => {
                            for p in file.as_mut().unwrap().blocks(whole)? {
                                let t = p.track;
                                if let Some(last) = held[t].take() {
                                    let length = p.time - last.time;
                                    if (1..1_000_000).contains(&length) {
                                        usual[t] = length;
                                    }
                                    out.push_back(Packet { length: usual[t], ..last });
                                }
                                if p.length > 0 { out.push_back(p) } else { held[t] = Some(p) }
                            }
                        }
                    }
                }
                // Inside a cluster anything unknown is passed over, as the format wants. Outside it would hide garbage.
                _ if until.is_some() || id::OTHERS.contains(&id) => *skip = end,
                _ => return Err(broken("this isn't WebM")),
            }
        }
    }
}
