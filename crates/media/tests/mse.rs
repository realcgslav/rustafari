//! Films that a script puts together from pieces.

mod common;

use common::{Seen, able, file, until};
use rf_media::{
    mse::{Feed, Form, Found},
    player::{Player, Ready},
};
use std::{sync::Arc, time::Duration};

/// Gives everything in pieces of an awkward size.
fn feed(f: &Feed, id: u32, data: &[u8]) {
    for part in data.chunks(777) {
        assert!(f.append(id, part));
        f.parse(id).unwrap();
    }
}

fn near(got: &[(f64, f64)], want: &[(f64, f64)]) {
    let same = got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a.0 - b.0).abs() < 0.03 && (a.1 - b.1).abs() < 0.03);
    assert!(same, "{got:?} instead of {want:?}");
}

fn start(f: &Arc<Feed>) -> (Player, Arc<Seen>) {
    let seen = Arc::new(Seen::default());
    let p = Player::of_script(f.clone(), seen.clone(), || {});
    p.set_size((64, 48), false);
    (p, seen)
}

#[test]
fn pieces_of_any_size_play_to_the_end() {
    if !able() {
        return;
    }
    for (name, form) in [("frag.mp4", Form::Mp4), ("vp9.webm", Form::Webm)] {
        let f = Arc::new(Feed::new());
        let id = f.add(form);
        let (p, seen) = start(&f);
        let data = file(name);
        assert!(f.append(id, &data[..data.len() / 2]));
        assert_eq!(f.parse(id), Ok(Some(Found { video: true, audio: true })), "{name}");
        p.play();
        // It stops where the data does, and goes on when the rest comes.
        until(&p, |s| s.ready == Ready::Now && s.position > 500_000);
        std::thread::sleep(Duration::from_millis(200));
        let stood = p.status().position;
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(p.status().position, stood, "{name}");
        feed(&f, id, &data[data.len() / 2..]);
        f.set_ended(true);
        let s = until(&p, |s| s.ended || s.failure.is_some());
        assert_eq!(s.failure, None);
        assert!(s.shown + s.dropped >= 48, "{name}: {s:?}");
        assert!(!seen.0.lock().unwrap().2.is_empty());
        // More comes after the end.
        f.set_ended(false);
        f.set_offset(id, 2.2);
        f.set_duration(5.0);
        f.reset(id);
        feed(&f, id, &data);
        p.seek(3_000_000);
        until(&p, |s| !s.seeking && s.position > 3_200_000);
    }
}

#[test]
fn buffered_follows_what_is_added_and_removed() {
    if !able() {
        return;
    }
    let f = Feed::new();
    let id = f.add(Form::Webm);
    let data = file("vp9.webm");
    feed(&f, id, &data);
    f.set_ended(true);
    near(&f.buffered(id), &[(0.0, 2.0)]);
    f.set_ended(false);
    // Up to the next key frame, which is at one second. Sound is cut there too.
    f.remove(id, 0.5, 0.7);
    near(&f.buffered(id), &[(0.0, 0.5), (1.0, 2.0)]);
    f.set_offset(id, 10.0);
    f.reset(id);
    feed(&f, id, &data);
    assert_eq!(f.buffered(id).len(), 3);
    f.set_offset(id, 0.0);
    f.reset(id);
    feed(&f, id, &data);
    assert_eq!(f.buffered(id).len(), 2, "the hole is filled");
    // Only the order counts: the copy lands behind the latest time so far.
    f.set_sequence(id, true);
    feed(&f, id, &data);
    near(&f.buffered(id)[1..], &[(10.0, 14.02)]);
    // A window lets nothing else in, and pictures start with a key frame.
    f.set_sequence(id, false);
    f.remove(id, 0.0, f64::INFINITY);
    f.set_offset(id, 0.0);
    f.set_window(id, 0.5, 1.5);
    f.reset(id);
    feed(&f, id, &data);
    near(&f.buffered(id), &[(1.0, 1.5)]);
}

#[test]
fn garbage_is_an_error_and_a_full_buffer_says_so() {
    if !able() {
        return;
    }
    for form in [Form::Mp4, Form::Webm] {
        let f = Feed::new();
        let id = f.add(form);
        f.append(id, &[7; 100]);
        assert!(f.parse(id).is_err());
        let other = f.add(form);
        f.append(other, &file(if form == Form::Webm { "frag.mp4" } else { "vp9.webm" }));
        assert!(f.parse(other).is_err());
    }
    let f = Feed::new();
    let id = f.add(Form::Mp4);
    let data = file("frag.mp4");
    f.set_sequence(id, true);
    let mut n = 0;
    while f.append(id, &data) && n < 10_000 {
        f.parse(id).unwrap();
        n += 1;
    }
    // 64 MB in all. Each time about 16 kB of data come, and over a hundred tiny frames that cost 160 bytes each.
    assert!((1500..3000).contains(&n), "{n}");
}

#[test]
fn a_better_stream_takes_over_in_the_middle() {
    if !able() {
        return;
    }
    let f = Arc::new(Feed::new());
    let id = f.add(Form::Mp4);
    let first = file("frag.mp4");
    feed(&f, id, &first);
    let (p, _) = start(&f);
    p.play();
    until(&p, |s| s.position > 300_000);
    // The same place again, in another container and with another decoder. The group being played goes on.
    f.retype(id, Form::Webm);
    feed(&f, id, &file("vp9.webm"));
    f.set_ended(true);
    let s = until(&p, |s| s.ended || s.failure.is_some());
    assert_eq!(s.failure, None);
    assert!(s.dropped < 10 && s.shown > 30, "{s:?}");
}

/// Frames without a container say nothing about time: each piece follows the one before it.
#[test]
fn bare_sound_plays_in_the_order_it_comes() {
    if !able() {
        return;
    }
    for name in ["a.mp3", "a.aac"] {
        let whole = file(name);
        // Its length without the frame that only describes the file.
        let lone = |data: &[u8], times: usize| {
            let f = Arc::new(Feed::new());
            let id = f.add(Form::Bare);
            f.set_sequence(id, true);
            (0..times).for_each(|_| feed(&f, id, data));
            assert_eq!(f.buffered(id).len(), 1, "{name}");
            (f.buffered(id)[0].1, f)
        };
        let (once, _) = lone(&whole, 1);
        let (thrice, f) = lone(&whole, 3);
        assert!((1.9..2.3).contains(&once) && (thrice - 3.0 * once).abs() < 0.001, "{name} {once} {thrice}");
        // A title in front, and rubbish between frames.
        let title = [&b"ID3\x04\0\0\0\0\x02\x05"[..], &[0xFF; 261]].concat();
        let (titled, _) = lone(&[&title[..], &[1, 2, 3], &whole].concat(), 1);
        assert_eq!(titled, once, "{name}");
        f.set_ended(true);
        let (p, _) = start(&f);
        p.seek(5_500_000);
        p.play();
        let s = until(&p, |s| s.ended || s.failure.is_some());
        assert_eq!((s.failure.clone(), s.content.unwrap().audio), (None, true), "{name}");
    }
}
