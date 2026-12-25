//! Faster and slower sound that keeps its pitch: overlapping pieces are laid closer together or further apart,
//! each moved a little to where its waves meet those before it (WSOLA).

/// Moments of sound in a piece's overlap at 48 kHz, and how far it may be moved.
const HOP: usize = 960;
const SEARCH: usize = 480;

pub struct Stretch {
    speed: f64,
    /// Input that is still needed, in pairs of samples, and where in it the next piece should start.
    input: Vec<[f32; 2]>,
    at: f64,
    /// The second half of the last piece, which fades out under the next one.
    tail: Vec<[f32; 2]>,
}

impl Stretch {
    pub fn new(speed: f64) -> Stretch {
        Stretch { speed, input: vec![], at: 0.0, tail: vec![] }
    }

    /// Takes sound in and gives back what is ready.
    pub fn feed(&mut self, sound: &[f32], out: &mut Vec<f32>) {
        self.input.extend(sound.chunks_exact(2).map(|c| [c[0], c[1]]));
        loop {
            let start = self.at as usize;
            if self.input.len() < start + SEARCH + 2 * HOP {
                break;
            }
            let best = if self.tail.is_empty() { start } else { start + self.fit(&self.input[start..start + SEARCH + HOP]) };
            let piece = &self.input[best..best + 2 * HOP];
            if self.tail.is_empty() {
                out.extend(piece[..HOP].iter().flatten());
            } else {
                for (i, (old, new)) in self.tail.iter().zip(piece).enumerate() {
                    let k = i as f32 / HOP as f32;
                    out.extend([old[0] * (1.0 - k) + new[0] * k, old[1] * (1.0 - k) + new[1] * k]);
                }
            }
            self.tail.clear();
            self.tail.extend_from_slice(&piece[HOP..]);
            self.at += HOP as f64 * self.speed;
            let done = (self.at as usize).min(self.input.len());
            if done > 48_000 {
                self.input.drain(..done);
                self.at -= done as f64;
            }
        }
    }

    /// Where in `near` the waves look most like the tail.
    fn fit(&self, near: &[[f32; 2]]) -> usize {
        // Every fourth sample is enough to tell.
        let score = |by: usize| {
            let (mut both, mut own) = (0.0f32, 1e-6f32);
            for (a, b) in self.tail.iter().step_by(4).zip(near[by..].iter().step_by(4)) {
                let (a, b) = (a[0] + a[1], b[0] + b[1]);
                (both, own) = (both + a * b, own + b * b);
            }
            both / own.sqrt()
        };
        (0..SEARCH).step_by(4).map(|by| (by, score(by))).max_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |b| b.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pitch as the number of times the sound goes up through zero in a second.
    fn pitch(s: &[f32]) -> f32 {
        let one: Vec<f32> = s.iter().step_by(2).copied().collect();
        one.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32 / one.len() as f32 * 48_000.0
    }

    #[test]
    fn the_length_changes_and_the_pitch_does_not() {
        let tone: Vec<f32> = (0..96_000).flat_map(|i| [(i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin(); 2]).collect();
        for speed in [0.5, 1.5, 2.0, 4.0] {
            let mut s = Stretch::new(speed);
            let mut out = Vec::new();
            tone.chunks(2048).for_each(|c| s.feed(c, &mut out));
            let ratio = tone.len() as f64 / out.len() as f64;
            assert!((ratio / speed - 1.0).abs() < 0.1, "{speed}: {ratio}");
            assert!((pitch(&out) - 440.0).abs() < 8.0, "{speed}: {}", pitch(&out));
        }
    }
}
