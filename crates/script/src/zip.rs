//! `CompressionStream` and `DecompressionStream`.

use crate::world::{R, arg_text};
use flate2::{Compress, Compression, Crc, Decompress, FlushCompress, FlushDecompress, Status};
use rf_js::{Args, HostClass, ObjId, Value, Vm};
use std::rc::Rc;

/// The most that comes out at once, so a small file that unpacks to gigabytes grows only as it is read.
const PIECE: usize = 64 << 10;

enum Work {
    Pack(Compress),
    Unpack(Decompress),
}

struct Zip {
    work: Work,
    /// For `gzip`, whose frame is written and read here: the checksum and the length of the plain content.
    gzip: Option<Crc>,
    input: Vec<u8>,
    at: usize,
    /// The frame at the beginning is behind.
    begun: bool,
    /// The compressed content is over. Only the frame at the end may come after it.
    over: bool,
    last: bool,
    done: bool,
}

struct Class;
impl HostClass for Class {}

/// `$.zipNew(format, unpacks)`.
pub(crate) fn new(vm: &mut Vm, a: Args) -> R {
    let (format, unpacks) = (arg_text(vm, &a, 0, "zip")?, a.at(vm, 1));
    let (zlib, gzip) = (format == "deflate", format == "gzip");
    let work = if vm.truthy(unpacks) { Work::Unpack(Decompress::new(zlib)) } else { Work::Pack(Compress::new(Compression::default(), zlib)) };
    let z = Zip { work, gzip: gzip.then(Crc::new), input: vec![], at: 0, begun: !gzip, over: false, last: false, done: false };
    Ok(vm.new_host_object(Rc::new(Class), ObjId::NONE, Box::new(z)).into())
}

/// `$.zip(state, bytes, last)` takes bytes and gives the first piece of what came out; without bytes the next piece.
/// `null` means that there is no more for now.
pub(crate) fn step(vm: &mut Vm, a: Args) -> R {
    let state = a.at(vm, 0);
    let input = a.at(vm, 1).as_obj().and_then(|o| vm.bytes(o)).map(<[u8]>::to_vec);
    let last = a.at(vm, 2);
    let last = vm.truthy(last);
    let z = vm.host_data_mut::<Zip>(state).expect("made by zipNew");
    if let Some(b) = input {
        z.input.drain(..z.at);
        z.at = 0;
        z.input.extend(b);
    }
    z.last |= last;
    match z.piece() {
        Some(b) if b.is_empty() => Ok(Value::NULL),
        Some(b) => Ok(vm.uint8_array(b).into()),
        None => Err(vm.type_error("The compressed data was not valid.")),
    }
}

impl Zip {
    /// The next piece, empty when more input is needed or everything is out. `None` is an error.
    fn piece(&mut self) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(PIECE);
        if !self.begun {
            match self.work {
                Work::Pack(_) => out.extend([31, 139, 8, 0, 0, 0, 0, 0, 0, 255]),
                Work::Unpack(_) => match header(&self.input[self.at..])? {
                    Some(n) => self.at += n,
                    None => return (!self.last).then_some(out),
                },
            }
            self.begun = true;
        }
        while !self.over && out.len() < out.capacity() {
            let input = &self.input[self.at..];
            let (before, start) = (out.len(), self.at);
            let status = match &mut self.work {
                Work::Pack(c) => {
                    let from = c.total_in();
                    let s = c.compress_vec(input, &mut out, if self.last { FlushCompress::Finish } else { FlushCompress::None }).ok()?;
                    self.at += (c.total_in() - from) as usize;
                    s
                }
                Work::Unpack(d) => {
                    let from = d.total_in();
                    let s = d.decompress_vec(input, &mut out, FlushDecompress::None).ok()?;
                    self.at += (d.total_in() - from) as usize;
                    s
                }
            };
            if let Some(crc) = &mut self.gzip {
                crc.update(if matches!(self.work, Work::Pack(_)) { &self.input[start..self.at] } else { &out[before..] });
            }
            self.over = status == Status::StreamEnd;
            if out.len() == before && self.at == start {
                break;
            }
        }
        if self.over && !self.done {
            let sums = self.gzip.as_ref().map(|c| [c.sum().to_le_bytes(), c.amount().to_le_bytes()].concat()).unwrap_or_default();
            match self.work {
                Work::Pack(_) => {
                    out.extend(sums);
                    self.done = true;
                }
                Work::Unpack(_) if self.input.len() - self.at >= sums.len() => {
                    if self.input[self.at..][..sums.len()] != sums {
                        return None;
                    }
                    self.at += sums.len();
                    self.done = true;
                }
                Work::Unpack(_) => {}
            }
        }
        // Neither anything after the end nor an end too early is right.
        let extra = self.done && self.at < self.input.len();
        let short = self.last && !self.done && out.is_empty();
        (out.is_empty() && !extra && !short || !out.is_empty()).then_some(out)
    }
}

/// The length of the frame that a `gzip` file begins with, or `Some(None)` when not all of it has come.
fn header(b: &[u8]) -> Option<Option<usize>> {
    let known = [31, 139, 8];
    if b.iter().zip(known).any(|(a, b)| *a != b) || b.get(3).is_some_and(|f| f & 0xe0 != 0) {
        return None;
    }
    let Some(&flags) = b.get(3) else { return Some(None) };
    let mut at = 10;
    if flags & 4 != 0 {
        let Some(n) = b.get(at..at + 2) else { return Some(None) };
        at += 2 + u16::from_le_bytes([n[0], n[1]]) as usize;
    }
    // A name and a comment end with a zero.
    for _ in 0..(flags >> 3 & 1) + (flags >> 4 & 1) {
        let Some(n) = b.get(at..).and_then(|b| b.iter().position(|&c| c == 0)) else { return Some(None) };
        at += n + 1;
    }
    at += (flags & 2) as usize;
    Some((at <= b.len()).then_some(at))
}
