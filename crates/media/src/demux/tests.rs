use super::*;
use std::time::{Duration, Instant};

fn file(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

const FILES: [&str; 10] = ["a.aac", "a.flac", "a.mp3", "a.mp4", "a.ogg", "a.opus", "a.wav", "av1.webm", "frag.mp4", "vp9.webm"];

fn all(d: &mut dyn Demux, s: &mut dyn Source) -> io::Result<Vec<Packet>> {
    let mut out = vec![];
    while let Some(p) = d.next(s)? {
        out.push(p);
    }
    Ok(out)
}

#[test]
fn every_container_gives_its_tracks_and_packets() {
    use Codec::*;
    let want: [(&str, &[Codec]); 10] = [
        ("a.aac", &[Aac]),
        ("a.flac", &[Flac]),
        ("a.mp3", &[Mp3]),
        ("a.mp4", &[H264, Aac]),
        ("a.ogg", &[Vorbis]),
        ("a.opus", &[Opus]),
        ("a.wav", &[Pcm(super::Pcm::S16)]),
        ("av1.webm", &[Av1]),
        ("frag.mp4", &[H264, Aac]),
        ("vp9.webm", &[Vp9, Opus]),
    ];
    for (name, codecs) in want {
        let data = file(name);
        let s = &mut &data[..];
        let mut d = open(s).unwrap();
        assert!(codecs.iter().all(|c| d.tracks().iter().any(|t| t.codec == *c)), "{name}: {:?}", d.tracks());
        let packets = all(&mut *d, s).unwrap();
        for (i, t) in d.tracks().iter().enumerate() {
            let own: Vec<&Packet> = packets.iter().filter(|p| p.track == i).collect();
            assert!(own.first().is_some_and(|p| p.key && p.time.abs() < 100_000), "{name} {:?}", own.first().map(|p| p.time));
            let end = own.iter().map(|p| p.time + p.length).max().unwrap();
            if let Some(duration) = d.duration() {
                assert!((end - duration).abs() < 150_000, "{name} {:?}: {end} and {duration}", t.codec);
            }
        }
    }
}

#[test]
fn a_seek_lands_on_a_key_before_the_place_and_loses_nothing() {
    for name in FILES {
        let data = file(name);
        let s = &mut &data[..];
        let mut d = open(s).unwrap();
        let whole = all(&mut *d, s).unwrap();
        let end = whole.iter().map(|p| p.time + p.length).max().unwrap();
        for to in [0, end / 3, end / 2, end - 1000, end / 5, 0] {
            d.seek(s, to).unwrap();
            let rest = all(&mut *d, s).unwrap();
            for i in 0..d.tracks().len() {
                let first = rest.iter().find(|p| p.track == i);
                assert!(first.is_none_or(|p| p.key), "{name} to {to}");
                // Everything that plays at the place or later is there.
                let late = |v: &[Packet]| v.iter().filter(|p| p.track == i && p.time + p.length > to + 1000).count();
                // Ogg says times only for whole pages, and plain AAC and MP3 don't say them at all, so after a jump they are a little off.
                let slack = if ["a.ogg", "a.aac", "a.mp3"].contains(&name) { 6 } else { 1 };
                assert!(late(&rest) + slack > late(&whole), "{name} track {i} to {to}: {} of {}, first {:?}", late(&rest), late(&whole), first.map(|p| p.time));
            }
        }
    }
}

/// Numbers that look random and are the same every time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

#[test]
fn hostile_files_end_in_an_error_and_not_in_a_crash_or_a_loop() {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    let mut opened = 0;
    for name in FILES {
        let good = file(name);
        for round in 0..400 {
            let mut data = good.clone();
            // Headers are where the numbers are, so half of the damage goes there.
            let area = if round % 2 == 0 { data.len().min(1500) } else { data.len() };
            for _ in 0..1 + dice.roll(6) {
                let at = dice.roll(area.min(data.len()));
                match dice.roll(5) {
                    0 => data[at] = 0xFF,
                    1 => data[at] = 0,
                    2 => data[at] ^= 1 << dice.roll(8),
                    3 => {
                        let end = (at + 4).min(data.len());
                        data[at..end].fill([0xFF, 0x7F, 0x80, 0][dice.roll(4)]);
                    }
                    _ => data.truncate(at.max(16)),
                }
            }
            let area = data.len();
            let s = &mut &data[..];
            let start = Instant::now();
            if let Ok(mut d) = open(s) {
                opened += 1;
                let mut n = 0;
                while let Ok(Some(p)) = d.next(s) {
                    assert!(p.data.len() <= area && p.track < d.tracks().len());
                    n += 1;
                    assert!(n < 200_000, "{name} round {round} has no end");
                }
                for _ in 0..3 {
                    _ = d.seek(s, dice.roll(5_000_000) as i64);
                    _ = d.next(s);
                }
                _ = d.times(&[0..area as u64 / 2], Some(area as u64));
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{name} round {round} took {:?}", start.elapsed());
        }
    }
    // Otherwise the test would check only the first few bytes.
    assert!(opened > 1000, "{opened}");
}

#[test]
fn other_files_are_refused() {
    for data in [&b""[..], b"<!DOCTYPE html><html><body>not a film</body></html>", &[0; 4096], b"RIFF\xFF\xFF\xFF\xFFWAVE", b"\x1A\x45\xDF\xA3", b"OggS", b"\0\0\0\x08ftyp"] {
        assert!(open(&mut &data[..]).is_err(), "{:?}", &data[..data.len().min(8)]);
    }
}
