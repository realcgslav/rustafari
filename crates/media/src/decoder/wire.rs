//! What the browser and the decoder say to each other. Both ends are the same program, so the numbers have no versions.

use super::paint::Colours;
use crate::demux::{Codec, Micros};
use std::io::{self, Read, Write};

/// How many pictures can be ready at once, and the room for each in the shared file. It is sparse, so only what is
/// written takes memory.
pub const SLOTS: usize = 6;
pub const SLOT: u64 = 256 << 20;
/// The longest message to the decoder and from it. A frame of sound is the largest thing it has to say.
const ASK: u32 = 65 << 20;
const ANSWER: u32 = 4 << 20;
/// More of an explanation nobody reads.
const WHY: usize = 200;

/// From the browser to the decoder. `sound` says which of the two decoders is meant.
#[derive(Debug, PartialEq)]
pub enum Ask {
    Open { codec: Codec, setup: Vec<u8>, size: (u32, u32) },
    Packet { sound: bool, time: Micros, length: Micros, data: Vec<u8> },
    /// No more packets for now: everything that is still inside should come out.
    End { sound: bool },
    /// Forget everything and start at `from`. What ends before it isn't shown.
    Flush { turn: u32, from: Micros },
    /// The size of pictures, in pixels of the screen. Zero means that nobody looks. The last one asks for planes, because somebody else
    /// makes pixels of them.
    Size(u32, u32, bool),
    /// The picture in this slot is no longer needed.
    /// The slot can be used again. The time is that of the film's clock, so the decoder knows whether it keeps up.
    Free(u32, Micros),
}

/// From the decoder to the browser.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// What it can decode, and whether it is closed in its sandbox.
    Hello { closed: bool, codecs: u32 },
    /// It has `size`, but as planes it may be smaller and has to be stretched.
    Picture { turn: u32, time: Micros, slot: u32, size: (u32, u32), full: (u32, u32), planes: Option<Planar> },
    /// Two channels, one sample of each after another.
    Sound { turn: u32, time: Micros, rate: u32, data: Vec<f32> },
    /// A packet has been taken in.
    Taken { turn: u32, sound: bool },
    Done { turn: u32, sound: bool },
    /// A picture was left out, because its time had passed.
    Late { turn: u32 },
    Failed { sound: bool, why: String },
}

/// A picture left as planes of 8 bits: brightness, then two of colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Planar {
    pub size: (u32, u32),
    /// Whether colour has a sample for each pixel, and not half of them across and down.
    pub dense: bool,
    pub colours: Colours,
}

impl Planar {
    /// The sides that brightness has in memory, and those of each colour.
    pub fn sides(&self) -> [(usize, usize); 2] {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        if self.dense {
            return [(w, h); 2];
        }
        let half = (w.div_ceil(2), h.div_ceil(2));
        [(half.0 * 2, half.1 * 2), half]
    }

    /// Bytes of all three planes.
    pub fn len(&self) -> usize {
        let [light, colour] = self.sides();
        light.0 * light.1 + colour.0 * colour.1 * 2
    }
}

pub fn number(c: Codec) -> u32 {
    Codec::ALL.iter().position(|x| *x == c).unwrap_or(31) as u32
}

struct Message(Vec<u8>);

impl Message {
    fn new(kind: u8) -> Message {
        Message(vec![0, 0, 0, 0, kind])
    }

    fn u32(mut self, v: u32) -> Message {
        self.0.extend(v.to_le_bytes());
        self
    }

    fn time(mut self, v: Micros) -> Message {
        self.0.extend(v.to_le_bytes());
        self
    }

    fn bytes(mut self, b: &[u8]) -> Message {
        self.0.extend(b);
        self
    }

    fn send(mut self, to: &mut impl Write) -> io::Result<()> {
        let n = self.0.len() as u32 - 4;
        self.0[..4].copy_from_slice(&n.to_le_bytes());
        to.write_all(&self.0)
    }
}

struct Reader(Vec<u8>, usize);

impl Reader {
    fn next(from: &mut impl Read, most: u32) -> io::Result<Reader> {
        let mut n = [0; 4];
        from.read_exact(&mut n)?;
        let n = u32::from_le_bytes(n);
        if n == 0 || n > most {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut b = vec![0; n as usize];
        from.read_exact(&mut b)?;
        Ok(Reader(b, 1))
    }

    fn take<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let b = self.0.get(self.1..self.1 + N).ok_or(io::ErrorKind::InvalidData)?;
        self.1 += N;
        Ok(b.try_into().unwrap())
    }

    fn u32(&mut self) -> io::Result<u32> {
        self.take().map(u32::from_le_bytes)
    }

    fn time(&mut self) -> io::Result<Micros> {
        self.take().map(i64::from_le_bytes)
    }

    /// A time from the other side. Far from the ends of its type, so it can be added to.
    fn sane_time(&mut self) -> io::Result<Micros> {
        self.time().ok().filter(|t| t.unsigned_abs() < 1 << 60).ok_or(io::ErrorKind::InvalidData.into())
    }

    fn rest(mut self) -> Vec<u8> {
        self.0.split_off(self.1.min(self.0.len()))
    }
}

impl Ask {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Ask::Open { codec, setup, size } => Message::new(0).u32(number(*codec)).u32(size.0).u32(size.1).bytes(setup),
            Ask::Packet { sound, time, length, data } => Message::new(1).u32(*sound as u32).time(*time).time(*length).bytes(data),
            Ask::End { sound } => Message::new(2).u32(*sound as u32),
            Ask::Flush { turn, from } => Message::new(3).u32(*turn).time(*from),
            Ask::Size(w, h, planes) => Message::new(4).u32(*w).u32(*h).u32(*planes as u32),
            Ask::Free(slot, now) => Message::new(5).u32(*slot).time(*now),
        }
        .send(to)
    }

    pub fn read(from: &mut impl Read) -> io::Result<Ask> {
        let mut r = Reader::next(from, ASK)?;
        Ok(match r.0[0] {
            0 => {
                let codec = *Codec::ALL.get(r.u32()? as usize).ok_or(io::ErrorKind::InvalidData)?;
                let size = (r.u32()?, r.u32()?);
                Ask::Open { codec, setup: r.rest(), size }
            }
            1 => Ask::Packet { sound: r.u32()? != 0, time: r.time()?, length: r.time()?, data: r.rest() },
            2 => Ask::End { sound: r.u32()? != 0 },
            3 => Ask::Flush { turn: r.u32()?, from: r.time()? },
            4 => Ask::Size(r.u32()?, r.u32()?, r.u32()? != 0),
            5 => Ask::Free(r.u32()?, r.time()?),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        })
    }
}

impl Answer {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Answer::Hello { closed, codecs } => Message::new(0).u32(*closed as u32).u32(*codecs),
            Answer::Picture { turn, time, slot, size, full, planes } => {
                let m = Message::new(1).u32(*turn).time(*time).u32(*slot).u32(size.0).u32(size.1).u32(full.0).u32(full.1);
                match planes {
                    Some(p) => m.u32(p.size.0).u32(p.size.1).u32(p.dense as u32).u32(p.colours.matrix as u32).u32(p.colours.full as u32),
                    None => m.u32(0),
                }
            }
            Answer::Sound { turn, time, rate, data } => {
                let mut m = Message::new(2).u32(*turn).time(*time).u32(*rate);
                m.0.extend(data.iter().flat_map(|v| v.to_le_bytes()));
                m
            }
            Answer::Taken { turn, sound } => Message::new(3).u32(*turn).u32(*sound as u32),
            Answer::Late { turn } => Message::new(9).u32(*turn),
            Answer::Done { turn, sound } => Message::new(4).u32(*turn).u32(*sound as u32),
            Answer::Failed { sound, why } => Message::new(5).u32(*sound as u32).bytes(why.as_bytes()),
        }
        .send(to)
    }

    /// The decoder may have been taken over by a hostile file, so its answers are checked like any other data.
    pub fn read(from: &mut impl Read) -> io::Result<Answer> {
        let mut r = Reader::next(from, ANSWER)?;
        Ok(match r.0[0] {
            0 => Answer::Hello { closed: r.u32()? != 0, codecs: r.u32()? },
            1 => {
                let (turn, time, slot) = (r.u32()?, r.sane_time()?, r.u32()?);
                let (size, full) = ((r.u32()?, r.u32()?), (r.u32()?, r.u32()?));
                if slot as usize >= SLOTS || size.0 as u64 * size.1 as u64 * 4 > SLOT || full.0.max(full.1) > 1 << 16 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let planes = match r.u32()? {
                    0 => None,
                    w => Some(Planar { size: (w, r.u32()?), dense: r.u32()? != 0, colours: Colours { matrix: r.u32()? as i64, full: r.u32()? != 0 } }),
                };
                if planes.is_some_and(|p| p.size.0 > size.0 || p.size.1 > size.1 || p.size.1 == 0) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                Answer::Picture { turn, time, slot, size, full, planes }
            }
            2 => {
                let (turn, time, rate) = (r.u32()?, r.sane_time()?, r.u32()?);
                if !(1000..=768_000).contains(&rate) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let fine = |v: f32| if v.is_finite() { v.clamp(-8.0, 8.0) } else { 0.0 };
                let mut data: Vec<f32> = r.rest().chunks_exact(4).map(|b| fine(f32::from_le_bytes(b.try_into().unwrap()))).collect();
                data.truncate(data.len() & !1);
                Answer::Sound { turn, time, rate, data }
            }
            3 => Answer::Taken { turn: r.u32()?, sound: r.u32()? != 0 },
            9 => Answer::Late { turn: r.u32()? },
            4 => Answer::Done { turn: r.u32()?, sound: r.u32()? != 0 },
            5 => Answer::Failed { sound: r.u32()? != 0, why: String::from_utf8_lossy(&r.rest()).chars().filter(|c| !c.is_control()).take(WHY).collect() },
            _ => return Err(io::ErrorKind::InvalidData.into()),
        })
    }
}
