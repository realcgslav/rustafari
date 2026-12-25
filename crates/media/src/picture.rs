//! A decoded picture on its way to the screen. At 60 pictures of 1080p a second, each needless copy costs a tenth of a core.

use crate::decoder::Mapped;
use std::{sync::Arc, time::Instant};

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
    Shared(Arc<Mapped>, Box<dyn Fn() + Send + Sync>),
}

impl Picture {
    pub fn own(size: (u32, u32), pixels: Vec<u32>) -> Picture {
        assert_eq!(pixels.len(), size.0 as usize * size.1 as usize);
        Picture { size, due: None, time: 0, source: Source::Own(pixels) }
    }

    /// `back` is called when nobody needs the memory any more.
    pub(crate) fn shared(size: (u32, u32), memory: Arc<Mapped>, back: impl Fn() + Send + Sync + 'static) -> Picture {
        Picture { size, due: None, time: 0, source: Source::Shared(memory, Box::new(back)) }
    }

    /// Copies a part of row `y` that begins at `x`.
    pub fn row(&self, x: usize, y: usize, out: &mut [u32]) {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        assert!(x + out.len() <= w && y < h);
        let at = y * w + x;
        match &self.source {
            Source::Own(p) => out.copy_from_slice(&p[at..at + out.len()]),
            Source::Shared(m, _) => m.read(at, out),
        }
    }

    pub fn pixels(&self) -> Vec<u32> {
        let w = self.size.0 as usize;
        let mut out = vec![0; w * self.size.1 as usize];
        out.chunks_mut(w.max(1)).enumerate().for_each(|(y, row)| self.row(0, y, row));
        out
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        if let Source::Shared(_, back) = &self.source {
            back();
        }
    }
}
