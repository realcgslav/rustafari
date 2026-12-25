//! A picture that changes many times a second. Another thread puts pictures in, and the page paints the last one.

use crate::{
    photo,
    scene::{Picture, Pixels, Scene},
};
use rf_layout::Natural;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

/// Pixels that lie in memory lent to us, so they are only ever copied out.
pub trait Rows: Send + Sync {
    /// Copies a part of row `y` that begins at `x`.
    fn row(&self, x: usize, y: usize, out: &mut [u32]);
}

/// One picture of a film.
pub struct Still {
    pub w: u32,
    pub h: u32,
    /// Gone once we have the pixels ourselves.
    lent: Mutex<Option<Arc<dyn Rows>>>,
    own: OnceLock<Arc<Pixels>>,
    /// Whether it has ever been painted.
    seen: AtomicBool,
    /// Left out of the painting, because whoever shows the frame takes the pixels from here, see [`crate::Frame::row`].
    pub(crate) aside: AtomicBool,
}

impl Still {
    pub(crate) fn rows(&self) -> Arc<dyn Rows> {
        let lent = self.lent.lock().unwrap().clone();
        lent.unwrap_or_else(|| self.pixels())
    }

    /// The pixels in memory of our own. Only an unusual way of painting needs them.
    pub fn pixels(&self) -> Arc<Pixels> {
        let copy = || {
            let mut data = vec![0; self.w as usize * self.h as usize];
            if let Some(rows) = &*self.lent.lock().unwrap() {
                data.chunks_mut(self.w.max(1) as usize).enumerate().for_each(|(y, row)| rows.row(0, y, row));
            }
            Arc::new(Pixels { w: self.w, h: self.h, data })
        };
        self.own.get_or_init(copy).clone()
    }
}

impl Still {
    /// The pixels halved in size `level` times, for whoever needs a much smaller picture.
    pub fn smaller(&self, level: u32) -> Arc<Pixels> {
        if level == 0 {
            return self.pixels();
        }
        let rows = self.rows();
        Arc::new(photo::shrink(self.w, self.h, level, |y, row| rows.row(0, y as usize, row)))
    }

    /// How many times it can be halved before it is less than twice as large as `w` by `h`, see [`crate::Photo::level`].
    pub fn level(&self, w: u32, h: u32) -> u32 {
        photo::level((self.w, self.h), (w as f32, h as f32))
    }
}

impl Rows for Pixels {
    fn row(&self, x: usize, y: usize, out: &mut [u32]) {
        out.copy_from_slice(&self.data[y * self.w as usize + x..][..out.len()]);
    }
}

#[derive(Default)]
pub struct Film {
    picture: Mutex<Option<Arc<Still>>>,
    /// The size in which it was last painted, in pixels of the screen.
    painted: AtomicU64,
    /// Whether a picture has come that nobody has painted yet.
    fresh: AtomicBool,
    /// Pictures that gave way to the next one before they were painted: since the last painting, and all that should have been seen.
    passed: AtomicU64,
    missed: AtomicU64,
}

impl Film {
    pub fn show(&self, (w, h): (u32, u32), rows: Arc<dyn Rows>) {
        let new = Arc::new(Still { w, h, lent: Mutex::new(Some(rows)), own: OnceLock::new(), seen: AtomicBool::new(false), aside: AtomicBool::new(false) });
        let old = self.picture.lock().unwrap().replace(new);
        if old.as_ref().is_some_and(|o| !o.seen.load(Ordering::Relaxed)) {
            self.passed.fetch_add(1, Ordering::Relaxed);
        }
        self.fresh.store(true, Ordering::Relaxed);
        // Whoever has lent it does something when it comes back.
        drop(old);
    }

    /// Copies the picture and gives the lent memory back, wherever the picture still is.
    pub fn keep(&self) {
        if let Some(p) = self.still() {
            p.pixels();
            let lent = p.lent.lock().unwrap().take();
            drop(lent);
        }
    }

    pub fn still(&self) -> Option<Arc<Still>> {
        self.picture.lock().unwrap().clone()
    }

    /// Whether there is something new to paint. Asking settles it.
    pub fn is_fresh(&self) -> bool {
        self.fresh.swap(false, Ordering::Relaxed)
    }

    /// The size in which the film was painted since the last question. Zero when it was out of sight.
    pub fn painted(&self) -> (u32, u32) {
        let v = self.painted.swap(0, Ordering::Relaxed);
        ((v >> 32) as u32, v as u32)
    }

    /// The picture to paint in this size.
    pub(crate) fn paint(&self, w: f32, h: f32) -> Option<Arc<Still>> {
        self.painted.store((w as u64) << 32 | h as u64, Ordering::Relaxed);
        self.missed.fetch_add(self.passed.swap(0, Ordering::Relaxed), Ordering::Relaxed);
        let still = self.still()?;
        still.seen.store(true, Ordering::Relaxed);
        Some(still)
    }

    /// Nobody was looking, so the pictures since the last painting were not missed.
    pub fn forgive(&self) {
        self.passed.store(0, Ordering::Relaxed);
    }

    /// How many pictures came and went although the film was on the screen, because painting was too slow.
    pub fn missed(&self) -> u64 {
        self.missed.load(Ordering::Relaxed)
    }
}

/// What a film's element shows: the film and the controls above it.
#[derive(Clone, Default)]
pub struct Player {
    pub film: Arc<Film>,
    /// The size of its picture, once it is known.
    pub size: Option<(u32, u32)>,
    /// Shown in place of the film until it plays.
    pub poster: Option<Picture>,
    /// Drawn over the whole content of the element, in its CSS pixels.
    pub controls: Rc<RefCell<Option<Rc<Scene>>>>,
}

impl Player {
    pub(crate) fn natural(&self) -> Natural {
        let size = self.size.map(|(w, h)| Natural::fixed(w as f32, h as f32));
        size.or_else(|| Some(self.poster.as_ref()?.natural())).unwrap_or_default()
    }
}
