//! Plays a file without a sound and says how it went: `play FILE [WIDTHxHEIGHT] [SECONDS] [SEEK] [loud]`.
//! `loud` lets the sound out to the server named by `PULSE_SERVER`, and only to that one.

use rf_media::picture::Picture;
use rf_media::{
    player::{Player, Screen},
    stream::{Fetch, Part},
};
use std::{
    os::unix::fs::FileExt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::channel,
    },
    time::{Duration, Instant},
};

struct Last(Mutex<Vec<u32>>, AtomicU64, AtomicBool);

impl Screen for Last {
    fn show(&self, p: Picture) {
        let pixels = p.pixels();
        let sum = pixels.iter().step_by(997).fold(0u64, |a, p| a.wrapping_mul(31).wrapping_add(*p as u64));
        self.1.store(sum, Ordering::Relaxed);
        // For measuring the offset of the sound: a film that flashes.
        let bright = pixels[pixels.len() / 2] & 0xFF > 128;
        if self.2.swap(bright, Ordering::Relaxed) != bright && bright {
            println!("flash {:.4}", std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs_f64());
        }
        *self.0.lock().unwrap() = pixels;
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args[0] == rf_media::decoder::ARGUMENT {
        rf_media::decoder::serve();
    }
    let file = Arc::new(std::fs::File::open(&args[0]).expect("a file"));
    let size = args.get(1).and_then(|a| a.split_once('x')).map_or((1280, 720), |(w, h)| (w.parse().unwrap(), h.parse().unwrap()));
    let secs: f32 = args.get(2).map_or(3.0, |a| a.parse().unwrap());
    let seek: f64 = args.get(3).map_or(0.0, |a| a.parse().unwrap());
    if args.iter().any(|a| a == "loud") {
        assert!(std::env::var_os("PULSE_SERVER").is_some(), "only to a server of our own");
        rf_media::sound::allow();
    }
    let fetch: Fetch = Arc::new(move |from, cancel, sink| {
        let all = file.metadata()?.len();
        let mut at = from;
        let mut b = vec![0; 64 << 10];
        let mut go = sink(Part::Head { from, size: Some(all) });
        while go && !cancel.cancelled() {
            let n = file.read_at(&mut b, at)?;
            if n == 0 {
                break;
            }
            at += n as u64;
            go = sink(Part::Data(&b[..n]));
        }
        Ok(())
    });
    let (tx, rx) = channel();
    let start = Instant::now();
    let screen = Arc::new(Last(Mutex::default(), AtomicU64::new(0), AtomicBool::new(false)));
    let p = Player::new(fetch, false, screen.clone(), move || _ = tx.send(()));
    p.set_size(size, false);
    if seek > 0.0 {
        p.seek((seek * 1e6) as i64);
    }
    p.play();
    let (mut first, mut last, mut told) = (None, p.status(), 0);
    while start.elapsed().as_secs_f32() < secs {
        _ = rx.recv_timeout(Duration::from_millis(100));
        let s = p.status();
        if s.shown > 0 && first.is_none() {
            first = Some(start.elapsed());
        }
        if s.ready != last.ready || s.ended != last.ended || s.seeking != last.seeking || s.failure != last.failure || start.elapsed().as_secs() > told {
            told = start.elapsed().as_secs();
            println!("{:6.0} ms  at {:.3}  {:?} seeking {} ended {} shown {} dropped {} {:?} {:?} sum {:x}", start.elapsed().as_secs_f32() * 1000.0, s.position as f64 / 1e6, s.ready, s.seeking, s.ended, s.shown, s.dropped, s.failure, s.buffered, screen.1.load(Ordering::Relaxed));
        }
        last = s;
    }
    println!("first picture {first:?}, {:?}", last.content);
    if let Ok(name) = std::env::var("SAVE") {
        let px = screen.0.lock().unwrap();
        let mut out = format!("P6 {} {} 255\n", size.0, size.1).into_bytes();
        out.extend(px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
        std::fs::write(name, out).unwrap();
    }
}
