//! A decoded picture on its way to the screen. At 60 pictures of 1080p a second, each needless copy costs a tenth of a core.

use crate::decoder::{Mapped, Painter, Planar, Plane, SLOT, SLOTS};
use std::{
    fs::File,
    sync::{Arc, OnceLock},
    time::Instant,
};

/// Pixels as the system wants them, still in the memory that the decoder wrote them to. Dropping it gives that memory back.
pub struct Picture {
    pub size: (u32, u32),
    /// When it should be on the screen. `None` means now, whatever still waits.
    pub due: Option<Instant>,
    /// Its place in the film.
    pub time: i64,
    source: Source,
}

enum Source {
    Own(Vec<u32>),
    Shared { memory: Arc<Mapped>, _back: Back },
    /// Planes for the system's own hands. The pixels are made of them only when somebody asks.
    Planes { memory: Arc<Mapped>, lent: Lent, pixels: OnceLock<Vec<u32>>, _back: Back },
}

/// Planes in a file that several processes can read.
#[derive(Clone)]
pub struct Lent {
    pub file: Arc<File>,
    /// Where they begin.
    pub at: u64,
    pub planar: Planar,
}

impl Lent {
    /// The length of the whole file.
    pub const FILE: u64 = SLOT * SLOTS as u64;
}

/// Is called when nobody needs the memory any more.
struct Back(Box<dyn Fn() + Send + Sync>);

impl Drop for Back {
    fn drop(&mut self) {
        self.0();
    }
}

impl Picture {
    fn new(size: (u32, u32), source: Source) -> Picture {
        Picture { size, due: None, time: 0, source }
    }

    pub fn own(size: (u32, u32), pixels: Vec<u32>) -> Picture {
        assert_eq!(pixels.len(), size.0 as usize * size.1 as usize);
        Picture::new(size, Source::Own(pixels))
    }

    /// `back` is called when nobody needs the memory any more.
    pub(crate) fn shared(size: (u32, u32), memory: Arc<Mapped>, back: impl Fn() + Send + Sync + 'static) -> Picture {
        Picture::new(size, Source::Shared { memory, _back: Back(Box::new(back)) })
    }

    pub(crate) fn planar(size: (u32, u32), memory: Arc<Mapped>, lent: Lent, back: impl Fn() + Send + Sync + 'static) -> Picture {
        Picture::new(size, Source::Planes { memory, lent, pixels: OnceLock::new(), _back: Back(Box::new(back)) })
    }

    /// The planes, when the decoder has left them as they are.
    pub fn lent(&self) -> Option<&Lent> {
        if let Source::Planes { lent, .. } = &self.source { Some(lent) } else { None }
    }

    /// Copies a part of row `y` that begins at `x`.
    pub fn row(&self, x: usize, y: usize, out: &mut [u32]) {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        assert!(x + out.len() <= w && y < h);
        let at = y * w + x;
        match &self.source {
            Source::Own(p) => out.copy_from_slice(&p[at..at + out.len()]),
            Source::Shared { memory, .. } => memory.read(at, out),
            Source::Planes { memory, lent, pixels, .. } => out.copy_from_slice(&pixels.get_or_init(|| painted(memory, &lent.planar, (w, h)))[at..at + out.len()]),
        }
    }

    pub fn pixels(&self) -> Vec<u32> {
        let w = self.size.0 as usize;
        let mut out = vec![0; w * self.size.1 as usize];
        out.chunks_mut(w.max(1)).enumerate().for_each(|(y, row)| self.row(0, y, row));
        out
    }
}

/// Pixels made of planes in this process, when something lies on the film after all.
fn painted(memory: &Mapped, p: &Planar, to: (usize, usize)) -> Vec<u32> {
    let [(w, h), colour] = p.sides();
    // The other process could change them while they are read.
    let mut words = vec![0; p.len().div_ceil(4)];
    memory.read(0, &mut words);
    let bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    let (light, rest) = bytes[..p.len()].split_at(w * h);
    let (u, v) = rest.split_at(rest.len() / 2);
    let size = (p.size.0 as usize, p.size.1 as usize);
    let half = |data| Plane { data, stride: colour.0, size: colour };
    let mut out = vec![0; to.0 * to.1 * 4];
    Painter::default().paint(&[Plane { data: light, stride: w, size }, half(u), half(v)], 8, p.colours, false, to, &mut out);
    out.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()
}
