//! Touchpad scrolling: the page speeds up with the fingers and keeps rolling after they lift.

use rf_engine::FLING;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// How far the page moves for one unit of finger movement: slowly for precision, and at `BRISK` finger speed.
const GAIN: (f32, f32) = (2.0, 4.0);
/// Units per second.
const BRISK: f32 = 1000.0;
/// The part of the gesture that says how fast the fingers are moving now.
const WINDOW: Duration = Duration::from_millis(80);
/// Fingers that rested this long before lifting wanted the page to stay.
const REST: Duration = Duration::from_millis(50);
/// The slowest and the fastest roll, in pixels per second.
const ROLL: (f32, f32) = (120.0, 16000.0);

type Pair = (f32, f32);

#[derive(Default)]
pub struct Touchpad {
    /// Recent finger movements.
    moves: VecDeque<(Instant, Pair)>,
    /// The last roll: when it started and how fast.
    rolled: Option<(Instant, Pair)>,
}

impl Touchpad {
    /// Finger speed in units per second.
    fn speed(&self) -> Pair {
        let (Some(first), Some(last)) = (self.moves.front(), self.moves.back()) else { return (0.0, 0.0) };
        // Reports held up by a slow frame arrive together. Real ones are at least 6 ms apart.
        let time = (last.0 - first.0).as_secs_f32().max((self.moves.len() - 1) as f32 * 0.006).max(0.001);
        let sum = self.moves.iter().skip(1).fold((0.0, 0.0), |s, (_, d)| (s.0 + d.0, s.1 + d.1));
        (sum.0 / time, sum.1 / time)
    }

    fn gain(speed: Pair) -> f32 {
        GAIN.0 + (GAIN.1 - GAIN.0) * (speed.0.hypot(speed.1) / BRISK).min(1.0)
    }

    /// Turns a finger movement into a page movement.
    pub fn slide(&mut self, d: Pair, now: Instant) -> Pair {
        self.moves.retain(|m| now - m.0 <= WINDOW);
        self.moves.push_back((now, d));
        let gain = Touchpad::gain(self.speed());
        (d.0 * gain, d.1 * gain)
    }

    /// The fingers lifted. Returns the speed at which the page should keep rolling.
    pub fn lift(&mut self, now: Instant) -> Option<Pair> {
        let still = self.moves.back().is_none_or(|m| now - m.0 > REST);
        let speed = self.speed();
        self.moves.clear();
        let last = self.rolled.take();
        if still {
            return None;
        }
        let gain = Touchpad::gain(speed);
        let mut v = (speed.0 * gain, speed.1 * gain);
        // The hand rarely moves in a perfectly straight line, but usually means to.
        if v.0.abs() * 2.0 < v.1.abs() {
            v.0 = 0.0;
        } else if v.1.abs() * 2.0 < v.0.abs() {
            v.1 = 0.0;
        }
        // Flicking again in the same direction adds to what is left of the previous roll.
        if let Some((t, old)) = last.filter(|l| l.1.0 * v.0 + l.1.1 * v.1 > 0.0) {
            let left = (-(now - t).as_secs_f32() / FLING).exp();
            v = (v.0 + old.0 * left, v.1 + old.1 * left);
        }
        let size = v.0.hypot(v.1);
        if size < ROLL.0 {
            return None;
        }
        let k = (ROLL.1 / size).min(1.0);
        v = (v.0 * k, v.1 * k);
        self.rolled = Some((now, v));
        Some(v)
    }

    /// A click stopped the page, so the next flick starts from zero.
    pub fn stop(&mut self) {
        self.rolled = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gesture of `n` movements every 8 ms, ended after `rest` ms.
    fn flick(t: &mut Touchpad, at: &mut Instant, n: usize, d: Pair, rest: u64) -> (f32, Option<Pair>) {
        let mut moved = 0.0;
        for _ in 0..n {
            *at += Duration::from_millis(8);
            moved += t.slide(d, *at).1;
        }
        *at += Duration::from_millis(rest);
        (moved, t.lift(*at))
    }

    #[test]
    fn faster_fingers_move_the_page_further() {
        let (mut t, mut at) = (Touchpad::default(), Instant::now());
        let (slow, _) = flick(&mut t, &mut at, 100, (0.0, 1.0), 200);
        let (fast, _) = flick(&mut t, &mut at, 10, (0.0, 10.0), 200);
        assert!(slow < 240.0 && fast > 350.0, "{slow} {fast}");
    }

    #[test]
    fn rolling_after_a_flick() {
        let (mut t, mut at) = (Touchpad::default(), Instant::now());
        assert_eq!(flick(&mut t, &mut at, 10, (0.0, 8.0), 200).1, None, "the fingers rested before lifting");
        let one = flick(&mut t, &mut at, 10, (1.0, 8.0), 8).1.unwrap();
        assert!(one.0 == 0.0 && one.1 > 3000.0, "{one:?}");
        let two = flick(&mut t, &mut at, 10, (0.0, 8.0), 8).1.unwrap();
        assert!(two.1 > one.1 * 1.4, "{two:?} after {one:?}");
        let back = flick(&mut t, &mut at, 10, (0.0, -8.0), 8).1.unwrap();
        assert!((back.1 + one.1).abs() < one.1 * 0.1, "{back:?}");
    }

    #[test]
    fn late_reports_do_not_launch_the_page() {
        let (mut t, at) = (Touchpad::default(), Instant::now());
        for _ in 0..10 {
            t.slide((0.0, 2.0), at);
        }
        assert!(t.lift(at).unwrap().1 < 1400.0);
    }
}
