//! Films played from start to end, with a real decoder in its own process. No sound leaves: `sound::allow` is never called.

use rf_media::{
    decoder::{self, Answer, Ask, Decoder},
    demux::{self, Codec},
    player::{Failure, Player, Ready, Screen, Status},
    stream::{Fetch, Part},
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// The other side: this program started once more by the tests below.
#[test]
fn decoder_process() {
    if std::env::var_os("RUSTAFARI_DECODER").is_some() {
        decoder::serve();
    }
}

/// Whether this computer can play films at all.
fn able() -> bool {
    decoder::PROGRAM.get_or_init(|| {
        // Only the child may see the variable, so another program sets it.
        let me = std::env::current_exe().unwrap().to_str().unwrap().to_string();
        ("/usr/bin/env".into(), ["RUSTAFARI_DECODER=1", &me, "--exact", "decoder_process", "--nocapture"].map(String::from).to_vec())
    });
    let able = decoder::supported(Codec::H264);
    if !able {
        eprintln!("no FFmpeg here, so nothing is tested");
    }
    able
}

fn file(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Remembers how many pictures came and the last one.
#[derive(Default)]
struct Seen(Mutex<(usize, (u32, u32), Vec<u32>)>);

impl Screen for Seen {
    fn show(&self, size: (u32, u32), pixels: Vec<u32>) -> Vec<u32> {
        let mut s = self.0.lock().unwrap();
        s.0 += 1;
        s.1 = size;
        std::mem::replace(&mut s.2, pixels)
    }
}

fn player(data: Vec<u8>) -> (Player, Arc<Seen>) {
    let fetch: Fetch = Arc::new(move |from, _, sink| {
        if sink(Part::Head { from, size: Some(data.len() as u64) }) {
            sink(Part::Data(&data[(from as usize).min(data.len())..]));
        }
        Ok(())
    });
    let seen = Arc::new(Seen::default());
    let p = Player::new(fetch, true, seen.clone(), || {});
    p.set_size((64, 48));
    (p, seen)
}

fn until(p: &Player, what: impl Fn(&Status) -> bool) -> Status {
    let start = Instant::now();
    loop {
        let s = p.status();
        if what(&s) {
            return s;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "waited too long: {s:?}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

/// Three at a time, because playing takes as long as it takes.
fn together<T: Send>(items: impl Iterator<Item = T> + Send, each: impl Fn(T) + Sync) {
    let items = Mutex::new(items);
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                loop {
                    let next = items.lock().unwrap().next();
                    let Some(item) = next else { return };
                    each(item);
                }
            });
        }
    });
}

#[test]
fn every_kind_of_file_plays_to_its_end() {
    if !able() {
        return;
    }
    together(["a.mp4", "frag.mp4", "vp9.webm", "av1.webm", "a.mp3", "a.ogg", "a.opus", "a.flac", "a.wav", "a.aac"].into_iter(), |name| {
        let (p, seen) = player(file(name));
        let content = until(&p, |s| s.content.is_some() || s.failure.is_some()).content.unwrap();
        p.play();
        until(&p, |s| s.ready == Ready::Enough);
        let start = Instant::now();
        let s = until(&p, |s| s.ended || s.failure.is_some());
        assert_eq!(s.failure, None, "{name}");
        let duration = s.content.unwrap().duration.unwrap();
        assert_eq!(s.position, duration, "{name}");
        // Neither faster nor much slower than real time, also on a busy computer.
        let off = start.elapsed().as_micros() as i64 - duration;
        assert!((-150_000..1_500_000).contains(&off), "{name}: {off}");
        assert_eq!(content.video, seen.0.lock().unwrap().0 > 5, "{name}");
    });
}

#[test]
fn a_pause_holds_the_place_and_a_seek_is_exact() {
    if !able() {
        return;
    }
    let (p, seen) = player(file("a.mp4"));
    until(&p, |s| s.shown == 1);
    p.play();
    until(&p, |s| s.position > 200_000);
    p.pause();
    std::thread::sleep(Duration::from_millis(100));
    let (held, pictures) = (p.status().position, seen.0.lock().unwrap().0);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!((p.status().position, seen.0.lock().unwrap().0), (held, pictures));

    // The same place gives the same picture, whichever way we get there.
    let picture = |to| {
        let before = p.status().shown;
        p.seek(to);
        let s = until(&p, |s| !s.seeking && s.shown > before);
        assert_eq!(s.position, to);
        seen.0.lock().unwrap().2.clone()
    };
    let (a, b) = (picture(700_000), picture(100_000));
    assert_ne!(a, b);
    assert_eq!(picture(700_000), a);
    // Several jumps in a row end in the last one.
    (0..10).for_each(|i| p.seek(i * 50_000));
    assert_eq!(picture(100_000), b);
}

#[test]
fn a_faster_film_ends_sooner_and_a_finished_one_starts_again() {
    if !able() {
        return;
    }
    let (p, _) = player(file("vp9.webm"));
    let duration = until(&p, |s| s.content.is_some()).content.unwrap().duration.unwrap();
    p.set_speed(2.0);
    p.play();
    until(&p, |s| s.position > 0);
    let start = Instant::now();
    until(&p, |s| s.ended);
    assert!((start.elapsed().as_micros() as i64) < duration * 9 / 10, "{:?}", start.elapsed());
    p.seek(0);
    until(&p, |s| !s.ended && s.position > 100_000);
    until(&p, |s| s.ended);
}

#[test]
fn the_decoder_starts_at_the_picture_on_screen() {
    if !able() {
        return;
    }
    let data = file("a.mp4");
    let s = &mut &data[..];
    let mut d = demux::open(s).unwrap();
    let video = d.tracks().iter().position(|t| t.codec.is_video()).unwrap();
    let track = d.tracks()[video].clone();
    d.select(&[video]);
    d.seek(s, 510_000).unwrap();
    let dec = Decoder::start().unwrap();
    let mut to = &dec.asks;
    Ask::Open { codec: track.codec, setup: track.setup.clone(), size: track.size }.send(&mut to).unwrap();
    Ask::Size(32, 24).send(&mut to).unwrap();
    Ask::Flush { turn: 7, from: 510_000 }.send(&mut to).unwrap();
    let mut wanted = i64::MAX;
    while let Some(p) = d.next(s).unwrap() {
        if p.time + p.length > 510_100 {
            wanted = wanted.min(p.time);
        }
        Ask::Packet { sound: false, time: p.time, length: p.length, data: p.data }.send(&mut to).unwrap();
    }
    Ask::End { sound: false }.send(&mut to).unwrap();
    let mut from = &dec.asks;
    let mut last = None;
    loop {
        match Answer::read(&mut from).unwrap() {
            Answer::Picture { turn, time, slot, size, full } => {
                assert_eq!((turn, size, full), (7, (32, 24), track.size));
                assert!(last.map_or(time == wanted, |l| time > l), "{last:?} {time} {wanted}");
                last = Some(time);
                Ask::Free(slot, time).send(&mut to).unwrap();
            }
            Answer::Done { .. } => break,
            Answer::Failed { why, .. } => panic!("{why}"),
            _ => {}
        }
    }
    assert!(last.is_some());
}

#[test]
fn damaged_films_play_on_or_say_why_not() {
    if !able() {
        return;
    }
    let files = ["a.mp4", "vp9.webm", "av1.webm", "frag.mp4", "a.mp3", "a.opus"].into_iter().cycle().take(18).enumerate();
    together(files, |(i, name)| {
        let mut x = 7 + i as u32;
        let mut data = file(name);
        for _ in 0..3 + i * 4 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let at = 600 + (x >> 8) as usize % (data.len() - 600);
            data[at] ^= (x & 0xFF) as u8;
        }
        let (p, _) = player(data);
        p.set_speed(4.0);
        p.play();
        until(&p, |s| s.ended || s.failure.is_some());
    });
}

#[test]
fn what_is_not_a_film_is_refused() {
    let (p, _) = player(b"<html>This page doesn't exist</html>".repeat(100));
    assert!(matches!(until(&p, |s| s.failure.is_some()).failure, Some(Failure::Unsupported(_))));
}

/// Libraries of the window system, of graphics and of sound open files without asking for them to be closed in new programs.
#[test]
fn the_decoder_gets_no_files_of_the_browser() {
    if !able() {
        return;
    }
    unsafe extern "C" {
        fn dup(file: i32) -> i32;
        fn close(file: i32) -> i32;
    }
    let secret = std::fs::File::open(format!("{}/Cargo.toml", env!("CARGO_MANIFEST_DIR"))).unwrap();
    // SAFETY: a copy of an open file, which unlike the original stays open in a new program.
    let open = unsafe { dup(std::os::fd::AsRawFd::as_raw_fd(&secret)) };
    assert!(open > 2);
    let d = Decoder::start().unwrap();
    let files: Vec<String> = std::fs::read_dir(format!("/proc/{}/fd", d.id())).unwrap().map(|f| std::fs::read_link(f.unwrap().path()).unwrap().to_str().unwrap().to_owned()).collect();
    // SAFETY: nobody else knows this copy.
    unsafe { close(open) };
    let expected = |f: &String| f.starts_with("socket:") || f.contains("/rustafari-") || f == "/dev/null";
    assert!(files.len() >= 3 && files.iter().all(expected), "{files:?}");
    let sockets: std::collections::HashSet<_> = files.iter().filter(|f| f.starts_with("socket:")).collect();
    assert_eq!(sockets.len(), 1, "{files:?}");
}
