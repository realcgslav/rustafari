//! Pieces of films come straight from a page, and they are taken apart in the browser's own process. No damage may stop it.

use crate::{
    demux::Demux,
    mse::{Feed, Form, Reader},
};
use std::sync::Arc;

struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n.max(1)
    }
}

/// `SEED` and `COUNT` run other cases and more of them.
#[test]
fn damaged_pieces_never_panic() {
    let var = |name: &str, or: u64| std::env::var(name).map_or(or, |v| v.parse().unwrap());
    let files = ["frag.mp4", "a.mp4", "vp9.webm", "av1.webm", "a.mp3", "a.aac"].map(|n| (n, std::fs::read(format!("{}/tests/data/{n}", env!("CARGO_MANIFEST_DIR"))).unwrap()));
    let (from, mut frames) = (var("SEED", 1), 0);
    for seed in from..from + var("COUNT", 300) {
        let mut d = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut got = 0;
            let feed = Arc::new(Feed::new());
            let (name, clean) = &files[d.below(6)];
            let id = feed.add(match *name {
                "vp9.webm" | "av1.webm" => Form::Webm,
                "a.mp3" | "a.aac" => Form::Bare,
                _ => Form::Mp4,
            });
            for _ in 0..3 {
                let mut data = clean.clone();
                // Tables are a small part of a file, so most of the damage goes to its start and to names of boxes.
                for _ in 0..d.below(6) {
                    let boxes: Vec<usize> = data.windows(4).enumerate().filter(|(_, w)| matches!(*w, b"trun" | b"tfhd" | b"tfdt" | b"trex" | b"mdhd" | b"moof")).map(|(i, _)| i).collect();
                    let at = match d.below(4) {
                        0 => d.below(data.len()),
                        1 => d.below(900.min(data.len())),
                        _ if boxes.is_empty() => d.below(data.len()),
                        _ => boxes[d.below(boxes.len())] + 4 + d.below(28),
                    };
                    let Some(b) = data.get_mut(at) else { continue };
                    *b = [0, 1, 0x7F, 0x80, 0xFF, d.0 as u8][d.below(6)];
                }
                let times = [0.0, -1.0, 0.3, 1.0, 5.0, 1e9, -1e300, f64::INFINITY];
                let mut time = |d: &mut Dice| times[d.below(times.len())];
                match d.below(6) {
                    0 => feed.set_offset(id, time(&mut d)),
                    1 => feed.set_window(id, time(&mut d), time(&mut d)),
                    2 => feed.set_sequence(id, true),
                    3 => feed.remove(id, 0.2, time(&mut d).max(0.3)),
                    _ => {}
                }
                let part = 1 + d.below(5000);
                for part in data.chunks(part) {
                    if !feed.append(id, part) || feed.parse(id).is_err() {
                        feed.reset(id);
                        break;
                    }
                }
                feed.buffered(id);
                feed.highest();
                feed.ranges();
                feed.set_ended(d.below(2) == 0);
                if feed.described() {
                    let mut r = Reader::new(feed.clone());
                    r.until(0, i64::MAX);
                    r.seek(&mut &[][..], [0, 100_000, 1_000_000, -5, i64::MAX / 2][d.below(5)]).unwrap();
                    // As many frames as there can be, and a few to spare.
                    got += (0..2000).take_while(|_| matches!(r.next(&mut &[][..]), Ok(Some(_)))).count();
                    r.over(d.below(2) == 0);
                }
            }
            got
        }));
        frames += run.unwrap_or_else(|_| panic!("seed {seed}"));
    }
    assert!(frames > 1000, "only {frames} frames came out, so little was tested");
}

/// A run of samples without data takes a few bytes of a table, whatever number it gives.
#[test]
fn empty_frames_are_not_free() {
    let clean = std::fs::read(format!("{}/tests/data/frag.mp4", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let made = |name: &[u8; 4], body: Vec<u8>| [&(body.len() as u32 + 8).to_be_bytes()[..], name, &body].concat();
    let words = |w: &[u32]| w.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
    let feed = Feed::new();
    let id = feed.add(Form::Mp4);
    let first = clean.windows(4).position(|w| w == b"moof").unwrap() - 4;
    assert!(feed.append(id, &clean[..first]) && feed.parse(id).is_ok());
    let mut failed = false;
    for turn in 0..12u32 {
        // Length 1, size 0, half a million samples.
        let traf = [made(b"tfhd", words(&[0x2_0038, 1, 1, 0, 0])), made(b"tfdt", words(&[0, turn * 500_000])), made(b"trun", words(&[0, 500_000]))].concat();
        failed |= !feed.append(id, &made(b"moof", made(b"traf", traf)));
        failed |= feed.parse(id).is_err();
    }
    assert!(failed);
}
