//! What the tests of films share: a decoder in a process of its own, and a screen that remembers.
#![allow(dead_code)]

use rf_media::{
    decoder,
    demux::Codec,
    player::{Player, Screen, Status},
};
use std::{
    sync::Mutex,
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
pub fn able() -> bool {
    decoder::PROGRAM.get_or_init(|| {
        // Only the child may see the variable, so another program sets it.
        let me = std::env::current_exe().unwrap().to_str().unwrap().to_string();
        ("/usr/bin/env".into(), ["RUSTAFARI_DECODER=1", &me, "--exact", "common::decoder_process", "--nocapture"].map(String::from).to_vec())
    });
    let able = decoder::supported(Codec::H264);
    if !able {
        eprintln!("no FFmpeg here, so nothing is tested");
    }
    able
}

pub fn file(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Remembers how many pictures came and the last one.
#[derive(Default)]
pub struct Seen(pub Mutex<(usize, (u32, u32), Vec<u32>)>);

impl Screen for Seen {
    fn show(&self, size: (u32, u32), pixels: Vec<u32>) -> Vec<u32> {
        let mut s = self.0.lock().unwrap();
        s.0 += 1;
        s.1 = size;
        std::mem::replace(&mut s.2, pixels)
    }
}

pub fn until(p: &Player, what: impl Fn(&Status) -> bool) -> Status {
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
