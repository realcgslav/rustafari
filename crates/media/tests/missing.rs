//! A computer without FFmpeg, or with a decoder that doesn't start.

use rf_media::{
    decoder,
    demux::Codec,
    player::{Failure, Player, Screen},
    stream::{Fetch, Part},
};
use std::{path::PathBuf, sync::Arc, time::Duration};

struct Dark;

impl Screen for Dark {
    fn show(&self, _: (u32, u32), pixels: Vec<u32>) -> Vec<u32> {
        pixels
    }
}

#[test]
fn a_missing_decoder_is_a_plain_message_and_sound_without_one_still_plays() {
    decoder::PROGRAM.set((PathBuf::from("/bin/false"), vec![])).unwrap();
    assert!(!decoder::supported(Codec::H264));
    let play = |name: &str| {
        let data = std::fs::read(format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let fetch: Fetch = Arc::new(move |from, _, sink| {
            _ = sink(Part::Head { from, size: Some(data.len() as u64) }) && sink(Part::Data(&data[from as usize..]));
            Ok(())
        });
        let p = Player::new(fetch, true, Arc::new(Dark), || {});
        p.play();
        for _ in 0..2000 {
            let s = p.status();
            if s.ended || s.failure.is_some() {
                return s;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("{:?}", p.status());
    };
    assert_eq!(play("a.mp4").failure, Some(Failure::Unsupported("no decoder for H264 and Aac".into())));
    assert!(play("a.wav").ended);
}
