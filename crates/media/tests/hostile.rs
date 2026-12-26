//! A decoder that a hostile file has taken over. Whatever it says, only its film may suffer.

use rf_media::picture::Picture;
use rf_media::{
    decoder::{self, Answer, Ask},
    player::{Failure, Player, Screen},
    stream::{Fetch, Part},
};
use std::{
    io::Write,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::Arc,
    time::{Duration, Instant},
};

struct Dark;

impl Screen for Dark {
    fn show(&self, _: Picture) {}
}

/// The height of the picture says what the decoder should do.
const TRICKS: [&str; 7] = ["sound", "taken", "pictures", "huge", "long", "times", "failures"];
const DEAF: u32 = 100;

/// The other side, started by the test below.
#[test]
fn decoder_process() {
    if std::env::var_os("RUSTAFARI_DECODER").is_none() {
        return;
    }
    let mut line = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned().unwrap());
    let mut from = line.try_clone().unwrap();
    Answer::Hello { closed: true, codecs: u32::MAX }.send(&mut line).unwrap();
    let (mut turn, mut trick, mut fed) = (0, 0, false);
    while !fed || trick == 0 {
        match Ask::read(&mut from).unwrap() {
            Ask::Size(_, h, _) => trick = h,
            Ask::Flush { turn: t, .. } => turn = t,
            Ask::Packet { .. } => fed = true,
            _ => {}
        }
    }
    loop {
        if trick == DEAF {
            std::thread::sleep(Duration::from_secs(60));
        }
        let said = match TRICKS[trick as usize - 1] {
            "sound" => Answer::Sound { turn, time: 0, rate: 48_000, data: vec![0.5; 900_000] },
            "taken" => Answer::Taken { turn, sound: false },
            "pictures" => Answer::Picture { turn, time: 1 << 40, slot: 0, size: (1, 1), full: (1, 1), planes: None },
            "huge" => Answer::Picture { turn, time: 0, slot: 0, size: (8000, 8000), full: (1, 1), planes: None },
            "times" => Answer::Sound { turn, time: i64::MAX, rate: 48_000, data: vec![0.5; 100] },
            "failures" => Answer::Failed { sound: false, why: "x\n".repeat(1 << 20) },
            _ => {
                _ = line.write_all(&(60u32 << 20).to_le_bytes());
                continue;
            }
        };
        if said.send(&mut line).is_err() {
            std::process::exit(0);
        }
    }
}

fn film(trick: u32) -> Player {
    let data = std::fs::read(format!("{}/tests/data/a.mp4", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let fetch: Fetch = Arc::new(move |from, _, sink| {
        _ = sink(Part::Head { from, size: Some(data.len() as u64) }) && sink(Part::Data(&data[from as usize..]));
        Ok(())
    });
    let p = Player::new(fetch, true, Arc::new(Dark), || {});
    p.set_size((64, trick), false);
    p.play();
    p
}

#[test]
fn a_decoder_that_was_taken_over_ends_only_its_film() {
    let me = std::env::current_exe().unwrap().to_str().unwrap().to_string();
    decoder::PROGRAM.set(("/usr/bin/env".into(), ["RUSTAFARI_DECODER=1", &me, "--exact", "decoder_process", "--nocapture"].map(String::from).to_vec())).unwrap();
    for (i, name) in TRICKS.iter().enumerate() {
        let (p, start) = (film(i as u32 + 1), Instant::now());
        let why = loop {
            if let Some(f) = p.status().failure {
                break f;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "{name} goes on: {:?}", p.status());
            std::thread::sleep(Duration::from_millis(5));
        };
        let Failure::Decode(text) = why else { panic!("{name}: {why:?}") };
        assert!(text.len() <= 200 && !text.contains('\n'), "{name}: {text}");
    }
    // One that doesn't listen any more keeps nobody waiting.
    let p = film(DEAF);
    std::thread::sleep(Duration::from_millis(700));
    let start = Instant::now();
    for i in 0..60_000 {
        p.set_size((64 + i % 9, DEAF), false);
        p.status();
    }
    drop(p);
    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
}
