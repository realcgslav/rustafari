//! The decoder's side: one thread reads commands, one decodes pictures and one sound.

use super::{
    SLOT, SLOTS,
    ffmpeg::{Decoder, Ffmpeg},
    sandbox::{self, Mapped},
    wire::{Answer, Ask},
};
use crate::demux::{Codec, Micros};
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, BufReader},
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// What one of the two decoding threads has to do.
enum Work {
    Open { codec: Codec, setup: Vec<u8>, size: (u32, u32) },
    /// When it plays, for how long, and its data.
    Packet(Micros, Micros, Vec<u8>),
    End,
    Flush,
}

#[derive(Default)]
struct Lane {
    work: VecDeque<Work>,
    /// From where frames are wanted.
    from: Micros,
    turn: u32,
}

#[derive(Default)]
struct State {
    /// Pictures and sound.
    lanes: [Lane; 2],
    size: (u32, u32),
    /// Whether pictures are wanted as planes.
    planes: bool,
    /// The film's clock when it was last heard of.
    now: Micros,
    /// Slots that nobody reads.
    free: Vec<u32>,
}

struct Shared {
    state: Mutex<State>,
    moved: Condvar,
    out: Mutex<UnixStream>,
}

impl Shared {
    fn answer(&self, a: Answer) {
        // Without the browser there is nobody to work for.
        if a.send(&mut *self.out.lock().unwrap()).is_err() {
            std::process::exit(0);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Whether what is being decoded has been called off.
    fn stale(&self, lane: usize, turn: u32) -> bool {
        self.lock().lanes[lane].turn != turn
    }
}

/// Runs the decoder until the browser hangs up. The program calls it when started with [`super::ARGUMENT`].
pub fn serve() -> ! {
    // The end of the socket is how the browser says goodbye.
    if let Err(e) = run()
        && e.kind() != io::ErrorKind::UnexpectedEof
    {
        eprintln!("the decoder stops: {e}");
    }
    std::process::exit(0)
}

fn run() -> io::Result<()> {
    // Before the libraries, which open files of their own.
    let alone = sandbox::drop_files();
    let asks = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    let pictures = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    let mut out = asks.try_clone()?;
    let lib = Ffmpeg::load();
    // From here on nothing from the network has been looked at, and nothing outside can be touched.
    let closed = alone && sandbox::close_in(SLOT * SLOTS as u64);
    // Without walls nothing is decoded.
    let lib = lib.filter(|_| closed);
    Answer::Hello { closed, codecs: lib.as_ref().map_or(0, |l| l.codecs()) }.send(&mut out)?;
    let Some(lib) = lib else { return Ok(()) };
    let shared = Arc::new(Shared { state: Mutex::new(State { free: (0..SLOTS as u32).rev().collect(), ..State::default() }), moved: Condvar::new(), out: Mutex::new(out) });
    let mut started = [false; 2];
    let mut pictures = Some(pictures);
    let mut asks = BufReader::with_capacity(64 << 10, asks);
    loop {
        let ask = Ask::read(&mut asks)?;
        let mut s = shared.lock();
        match ask {
            Ask::Open { codec, setup, size } => {
                let lane = !codec.is_video() as usize;
                s.lanes[lane].work.push_back(Work::Open { codec, setup, size });
                if !std::mem::replace(&mut started[lane], true) {
                    let (shared, lib) = (shared.clone(), lib.clone());
                    let thread = std::thread::Builder::new().name(["pictures", "sound"][lane].into());
                    match pictures.take_if(|_| lane == 0) {
                        Some(file) => thread.spawn(move || see(&shared, &lib, &file))?,
                        None => thread.spawn(move || hear(&shared, &lib))?,
                    };
                }
            }
            Ask::Packet { sound, time, length, data } => s.lanes[sound as usize].work.push_back(Work::Packet(time, length, data)),
            Ask::End { sound } => s.lanes[sound as usize].work.push_back(Work::End),
            Ask::Flush { turn, from } => {
                for l in &mut s.lanes {
                    // An unfinished opening still counts.
                    l.work.retain(|w| matches!(w, Work::Open { .. }));
                    l.work.push_back(Work::Flush);
                    (l.turn, l.from) = (turn, from);
                }
                s.now = from;
            }
            Ask::Size(w, h, planes) => (s.size, s.planes) = ((w, h), planes),
            Ask::Free(slot, now) => {
                s.now = now;
                if !s.free.contains(&slot) && (slot as usize) < SLOTS {
                    s.free.push(slot);
                }
            }
        }
        drop(s);
        shared.moved.notify_all();
    }
}

/// Takes the next piece of work for a lane, with the turn it belongs to.
fn next(shared: &Shared, lane: usize) -> (Work, u32, Micros) {
    let mut s = shared.lock();
    loop {
        if let Some(w) = s.lanes[lane].work.pop_front() {
            return (w, s.lanes[lane].turn, s.lanes[lane].from);
        }
        s = shared.moved.wait(s).unwrap();
    }
}

/// The loop both lanes share. `each` takes the frames out of the decoder and passes on those wanted from
/// the given time. It also learns the length of the last packet.
fn decode(shared: &Shared, lib: &Arc<Ffmpeg>, lane: usize, mut each: impl FnMut(&mut Decoder, u32, Micros, Micros)) {
    let mut decoder: Option<Decoder> = None;
    let sound = lane == 1;
    // At the end the decoder has to be woken up before it takes more.
    let mut ended = false;
    let mut length = 0;
    // On the way from the last key picture to the place asked for, most pictures are needed by nobody.
    let mut far = false;
    loop {
        let (work, turn, from) = next(shared, lane);
        match work {
            Work::Open { codec, setup, size } => {
                // More threads make a picture ready sooner, but each keeps a few pictures in memory.
                let threads = if sound { 1 } else if size.0 as u64 * size.1 as u64 <= 1280 * 720 { 2 } else { 4 };
                let threads = threads.min(std::thread::available_parallelism().map_or(1, |n| n.get()));
                // The tracks change in the middle of a film: what the old decoder still holds comes out first.
                if let Some(d) = decoder.as_mut().filter(|_| !ended) {
                    _ = d.send(None);
                    each(d, turn, from, length);
                }
                decoder = None;
                match Decoder::open(lib, codec, &setup, threads) {
                    Ok(d) => decoder = Some(d),
                    Err(e) => shared.answer(Answer::Failed { sound, why: e.into() }),
                }
                ended = false;
            }
            Work::Flush => {
                decoder.iter_mut().for_each(|d| d.flush());
                ended = false;
            }
            Work::Packet(time, long, data) => {
                length = long;
                if let Some(d) = &mut decoder {
                    if std::mem::take(&mut ended) {
                        d.flush();
                    }
                    if std::mem::replace(&mut far, !sound && time + long + 100_000 < from) || far {
                        d.hurry(far);
                    }
                    let mut tries = 0;
                    while !shared.stale(lane, turn) && tries < 3 {
                        let taken = d.send(Some((time, &data)));
                        each(d, turn, from, length);
                        if taken != Ok(false) {
                            break;
                        }
                        tries += 1;
                    }
                }
                shared.answer(Answer::Taken { turn, sound });
            }
            Work::End => {
                if let Some(d) = decoder.as_mut().filter(|_| !std::mem::replace(&mut ended, true)) {
                    _ = d.send(None);
                    each(d, turn, from, length);
                }
                shared.answer(Answer::Done { turn, sound });
            }
        }
    }
}

/// Times come from files in various units, so they can be off by this much.
const ROUNDING: Micros = 100;
/// Up to here nobody notices that a picture comes after its sound.
const LATE: Micros = 45_000;

fn see(shared: &Shared, lib: &Arc<Ffmpeg>, file: &File) {
    let mut slots: [Option<Mapped>; SLOTS] = Default::default();
    let mut last = Instant::now();
    decode(shared, lib, 0, |d, turn, from, length| {
        while let Some(mut f) = d.frame() {
            let time = f.time().unwrap_or(from);
            // The one on screen at `from` may have started earlier.
            if time < from && time + length <= from + ROUNDING {
                continue;
            }
            let mut s = shared.lock();
            // A computer that can't keep up shows fewer pictures, but those at the right time. Painting is the smaller part of the
            // work, so leaving out more of them would not help.
            let late = s.now - time;
            f.hurry(late > 100_000);
            if late > LATE && last.elapsed() < Duration::from_millis(33) {
                drop(s);
                shared.answer(Answer::Late { turn });
                continue;
            }
            last = Instant::now();
            let slot = loop {
                if s.lanes[0].turn != turn {
                    break None;
                }
                if let Some(i) = s.free.pop() {
                    break Some(i);
                }
                s = shared.moved.wait(s).unwrap();
            };
            let (full, mut size, wanted) = (f.size(), s.size, s.planes);
            drop(s);
            let Some(slot) = slot else { return };
            let mut planes = None;
            if size.0 > 0 && size.1 > 0 {
                let len = size.0 as usize * size.1 as usize * 4 + 64;
                let place = &mut slots[slot as usize];
                if place.as_ref().is_none_or(|p| p.len() < len) {
                    *place = None;
                    *place = if len as u64 <= SLOT { Mapped::new(file, slot as u64 * SLOT, len, true).ok() } else { None };
                }
                match place {
                    Some(p) => {
                        planes = if wanted { f.leave(size, p.bytes()) } else { None };
                        if planes.is_none() && f.scale(size, p.bytes()).is_err() {
                            size = (0, 0);
                        }
                    }
                    None => size = (0, 0),
                }
            }
            shared.answer(Answer::Picture { turn, time, slot, size, full, planes });
        }
    })
}

fn hear(shared: &Shared, lib: &Arc<Ffmpeg>) {
    decode(shared, lib, 1, |d, turn, from, _| {
        loop {
            let Some(f) = d.frame() else { return };
            let (mut time, sound) = (f.time().unwrap_or(from), f.sound());
            let rate = d.rate();
            let (Ok(mut data), 1000..=768_000) = (sound, rate) else { continue };
            // Cut to the sample, so sound and picture start together.
            let early = ((from - time).max(0) as i128 * rate as i128 / 1_000_000) as usize * 2;
            if early >= data.len() {
                continue;
            }
            if early > 0 {
                data.drain(..early);
                time = from;
            }
            shared.answer(Answer::Sound { turn, time, rate, data });
        }
    })
}
