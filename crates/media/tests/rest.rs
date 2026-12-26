//! What a film costs while nobody watches it. This is a program of its own, because it counts the processor time of all its threads.

mod common;

use common::{Seen, able, file, until};
use rf_media::{
    player::{Player, Ready},
    stream::{Fetch, Part},
};
use std::{sync::Arc, time::Duration};

/// The processor time of this process, in hundredths of a second.
fn spent() -> u64 {
    let s = std::fs::read_to_string("/proc/self/stat").unwrap();
    let f: Vec<&str> = s.rsplit_once(')').unwrap().1.split_whitespace().collect();
    f[11].parse::<u64>().unwrap() + f[12].parse::<u64>().unwrap()
}

#[test]
fn a_resting_film_costs_nothing() {
    if !able() {
        return;
    }
    let data = file("a.mp4");
    let fetch: Fetch = Arc::new(move |from, _, sink| {
        if sink(Part::Head { from, size: Some(data.len() as u64) }) {
            sink(Part::Data(&data[(from as usize).min(data.len())..]));
        }
        Ok(())
    });
    let p = Player::new(fetch, true, Arc::new(Seen::default()), || {});
    let cost = || {
        let before = spent();
        std::thread::sleep(Duration::from_secs(1));
        spent() - before
    };
    p.set_size((64, 48), false);
    until(&p, |s| s.ready == Ready::Enough);
    // It plays for nobody.
    p.set_volume(0.0);
    p.set_speed(0.1);
    p.play();
    until(&p, |s| s.position > 20_000);
    p.set_size((0, 0), false);
    std::thread::sleep(Duration::from_millis(1500));
    let c = cost();
    assert!(c <= 5, "playing for nobody took {c}% of a core");
    // Somebody looked, and paused it long ago.
    p.set_size((64, 48), false);
    let shown = p.status().shown;
    until(&p, |s| s.shown > shown + 1);
    p.pause();
    std::thread::sleep(Duration::from_millis(8500));
    let c = cost();
    assert!(c <= 5, "a paused film took {c}% of a core");
    // The mouse comes near, and the decoder is back before anybody plays the film.
    let old = until(&p, |s| s.rests);
    p.expect();
    let new = until(&p, |s| s.shown > old.shown);
    assert_eq!((new.rests, new.position, new.ready), (false, old.position, old.ready));
}
