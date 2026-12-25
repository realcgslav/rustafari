//! A picture that changes many times a second. Another thread puts pictures in, and the page paints the last one.

use crate::scene::{Picture, Pixels, Scene};
use rf_layout::Natural;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

#[derive(Default)]
pub struct Film {
    /// The picture to show and the one before it, whose memory goes back for the next.
    pictures: Mutex<[Option<Arc<Pixels>>; 2]>,
    /// The size in which it was last painted, in pixels of the screen.
    painted: AtomicU64,
    /// Whether a picture has come that nobody has painted yet.
    fresh: AtomicBool,
}

impl Film {
    /// Puts a new picture in, and gives back memory for the next one.
    pub fn show(&self, (w, h): (u32, u32), data: Vec<u32>) -> Vec<u32> {
        let mut p = self.pictures.lock().unwrap();
        let old = p[1].take();
        p[1] = p[0].replace(Arc::new(Pixels { w, h, data }));
        self.fresh.store(true, Ordering::Relaxed);
        old.and_then(|p| Arc::try_unwrap(p).ok()).map(|p| p.data).unwrap_or_default()
    }

    pub fn pixels(&self) -> Option<Arc<Pixels>> {
        self.pictures.lock().unwrap()[0].clone()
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

    pub(crate) fn paint(&self, w: f32, h: f32) {
        self.painted.store((w as u64) << 32 | h as u64, Ordering::Relaxed);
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
